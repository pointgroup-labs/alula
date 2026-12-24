//! Native twins of liquidation (`liquidation_rules.rs`), admin-gate (`admin_gate_rules.rs`), view
//! (`view_rules.rs`) and price-read (`error_branch_rules.rs`) rules: the slippage floor and pool
//! conservation of a liquidation, what an admin call may move, pool-getter agreement, price reuse.
//! Only the price twin moves a real feed under a held entry; the rules answer `lastprice` from `external.rs`'s
//! model.

#![cfg(test)]

use market::{
    constants::{
        BPS_FACTOR, DEFAULT_BAD_DEBT_LOCK_D, DEFAULT_MAX_POSITIONS, POOL_STATUS_ALL_ENABLED,
    },
    error::MCError,
    obligation::ObligationKey,
    oracle::Prices,
    pool::{Pool, PoolConfig, PoolFeeConfig},
};
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::{
    Address, Env, Map, Vec, map,
    testutils::{Address as _, Ledger},
};

use crate::{
    DEFAULT_COLLATERAL_AMOUNT, DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture,
    make_oracle_prices_uniform, make_oracle_prices_zero,
};

/// The five accounting totals plus the two fee buckets, in the order the rules assert them.
fn accounting(f: &TestMarketFixture, pool: &Address) -> [i128; 7] {
    let p = f.contract_client.get_pool(pool);
    [
        p.total_available,
        p.total_borrowed,
        p.total_j_tokens,
        p.total_d_tokens,
        p.total_collateral,
        p.take_rate_fees_sum,
        p.operation_fees_sum,
    ]
}

/// Native copy of `admin_gate_rules::accrued_once_at_the_outgoing_curve`.
pub(crate) fn accrued_once_at_the_outgoing_curve(now: u64, read: &Pool, written: &Pool) -> bool {
    let share = written.total_borrowed.checked_sub(read.total_borrowed).and_then(|growth| {
        growth.fixed_mul_floor(read.config.fee_config.take_rate_bps as i128, BPS_FACTOR)
    });
    written.last_accrual_timestamp == now
        && (read.total_borrowed < 0 || written.total_borrowed >= read.total_borrowed)
        && share.and_then(|share| read.take_rate_fees_sum.checked_add(share))
            == Some(written.take_rate_fees_sum)
        && written.total_available == read.total_available
        && written.total_j_tokens == read.total_j_tokens
        && written.total_d_tokens == read.total_d_tokens
        && written.total_collateral == read.total_collateral
        && written.operation_fees_sum == read.operation_fees_sum
}

/// `read` accrued once at the ledger's time and its own config, as `apply_pool_set` accrues it.
pub(crate) fn accrued_now(e: &Env, contract: &Address, read: &Pool) -> Pool {
    e.as_contract(contract, || {
        let mut pool = read.clone();
        pool.accrue_interest(e).unwrap();
        pool
    })
}

/// A set that differs from `config` in its take rate, so an accrual at the incoming config would show.
pub(crate) fn with_another_take_rate(config: &PoolConfig) -> PoolConfig {
    let take_rate_bps = (config.fee_config.take_rate_bps + 1_000) % BPS_FACTOR as u32;
    PoolConfig {
        fee_config: PoolFeeConfig { take_rate_bps, ..config.fee_config.clone() },
        ..config.clone()
    }
}

/// What a pool owes its lenders: the supply the shares are a claim on.
fn lenders_claim(f: &TestMarketFixture, pool: &Address) -> i128 {
    f.contract_client.get_pool(pool).total_supply().unwrap()
}

/// A market carrying a real debt in USDC against GOLD collateral.
fn funded<'a>() -> TestMarketFixture<'a> {
    let f = TestMarketFixture::new();
    let (lender, borrower) =
        (ObligationKey::new(f.users[0].clone()), ObligationKey::new(f.users[1].clone()));
    f.contract_client.deposit(
        &lender,
        &f.usdc_pool_address,
        &(100 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    f.contract_client.add_collateral(
        &borrower,
        &f.gold_pool_address,
        &(100 * DEFAULT_COLLATERAL_AMOUNT),
        &None,
    );
    f.contract_client.borrow(
        &borrower,
        &f.usdc_pool_address,
        &(10 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    f
}

/// A borrower whose collateral is held entirely as supply shares, gone unhealthy on interest.
fn share_collateral_liquidation<'a>() -> (TestMarketFixture<'a>, ObligationKey, Address) {
    let f = TestMarketFixture::new();
    let (borrow_pool, collateral_pool) = (f.usdc_pool_address.clone(), f.gold_pool_address.clone());
    let (borrower, lender) = (f.users[0].clone(), f.users[1].clone());

    f.contract_client.deposit(
        &ObligationKey::new(lender),
        &borrow_pool,
        &(2 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    f.contract_client.deposit(
        &ObligationKey::new(borrower.clone()),
        &collateral_pool,
        &DEFAULT_DEPOSIT_AMOUNT,
        &None,
    );
    f.contract_client.borrow(
        &ObligationKey::new(borrower.clone()),
        &borrow_pool,
        &((DEFAULT_DEPOSIT_AMOUNT * 65) / 100),
        &None,
    );
    f.pass_time(3 * 365 * 24 * 60 * 60);
    f.contract_client.refresh_pool(&borrow_pool);
    f.contract_client.refresh_pool(&collateral_pool);

    let liquidator = f.users[2].clone();
    (f, ObligationKey::new(borrower), liquidator)
}

fn shares_held(f: &TestMarketFixture, who: &Address, pool: &Address) -> i128 {
    f.contract_client
        .try_get_user_obligation(&ObligationKey::new(who.clone()))
        .ok()
        .and_then(|r| r.ok())
        .and_then(|o| o.deposits.get(pool.clone()))
        .map_or(0, |d| d.j_tokens)
}

fn debt_shares_held(f: &TestMarketFixture, who: &Address, pool: &Address) -> i128 {
    f.contract_client
        .try_get_user_obligation(&ObligationKey::new(who.clone()))
        .ok()
        .and_then(|r| r.ok())
        .and_then(|o| o.borrows.get(pool.clone()))
        .map_or(0, |b| b.d_tokens)
}

/// **A liquidation delivers at least the collateral the liquidator demanded**: a demand of 11 000 is met,
/// and one of 20 000 on the same repayment is refused `LiquidationExcessiveDemandedCollateral`.
#[test]
fn prop_a_liquidation_delivers_at_least_the_collateral_the_liquidator_demanded() {
    let (f, borrower, liquidator) = share_collateral_liquidation();
    let (borrow_pool, collateral_pool) = (f.usdc_pool_address.clone(), f.gold_pool_address.clone());

    let held_before = shares_held(&f, &borrower.user, &collateral_pool);
    assert!(held_before > 0, "the borrower held no shares, so the demand proves nothing");

    let demanded = 11_000i128;
    f.contract_client.liquidate(
        &liquidator,
        &borrower,
        &borrow_pool,
        &collateral_pool,
        &10_000,
        &demanded,
    );

    let seized = held_before - shares_held(&f, &borrower.user, &collateral_pool);
    let pool = f.contract_client.get_pool(&collateral_pool);
    let delivered = pool.total_supply().unwrap() * seized / pool.total_j_tokens;
    assert!(seized > 0, "nothing was seized, so the floor was never tested");
    assert!(delivered >= demanded, "delivered {delivered} is below the demanded {demanded}");

    let (g, borrower, liquidator) = share_collateral_liquidation();
    assert_eq!(
        g.contract_client.try_liquidate(
            &liquidator,
            &borrower,
            &g.usdc_pool_address,
            &g.gold_pool_address,
            &10_000,
            &20_000,
        ),
        Err(Ok(MCError::LiquidationExcessiveDemandedCollateral))
    );
}

/// **A liquidation moves supply shares without minting or burning them.** The pool's share supply
/// stays put, and the liquidator gains exactly the shares the borrower loses.
#[test]
fn prop_a_liquidation_moves_supply_shares_without_minting_or_burning_them() {
    let (f, borrower, liquidator) = share_collateral_liquidation();
    let (borrow_pool, collateral_pool) = (f.usdc_pool_address.clone(), f.gold_pool_address.clone());

    let supply_before = f.contract_client.get_pool(&collateral_pool).total_j_tokens;
    let borrower_before = shares_held(&f, &borrower.user, &collateral_pool);
    let liquidator_before = shares_held(&f, &liquidator, &collateral_pool);

    f.contract_client.liquidate(
        &liquidator,
        &borrower,
        &borrow_pool,
        &collateral_pool,
        &10_000,
        &0,
    );

    let borrower_after = shares_held(&f, &borrower.user, &collateral_pool);
    let liquidator_after = shares_held(&f, &liquidator, &collateral_pool);
    assert!(
        borrower_before - borrower_after > 0,
        "no shares were seized, so the transfer proves nothing"
    );
    assert_eq!(f.contract_client.get_pool(&collateral_pool).total_j_tokens, supply_before);
    assert_eq!(borrower_before - borrower_after, liquidator_after - liquidator_before);
}

/// **A liquidation repays debt without retiring the pool's value.** Available plus borrowed stays
/// put, and the pool retires exactly the debt shares the borrower loses.
#[test]
fn prop_a_liquidation_repays_debt_without_retiring_the_pools_value() {
    let (f, borrower, liquidator) = share_collateral_liquidation();
    let (borrow_pool, collateral_pool) = (f.usdc_pool_address.clone(), f.gold_pool_address.clone());

    let before = f.contract_client.get_pool(&borrow_pool);
    let borrower_before = debt_shares_held(&f, &borrower.user, &borrow_pool);

    f.contract_client.liquidate(
        &liquidator,
        &borrower,
        &borrow_pool,
        &collateral_pool,
        &10_000,
        &0,
    );

    let after = f.contract_client.get_pool(&borrow_pool);
    let borrower_after = debt_shares_held(&f, &borrower.user, &borrow_pool);
    assert!(
        borrower_before - borrower_after > 0,
        "no debt was repaid, so the conservation proves nothing"
    );
    assert_eq!(
        after.total_available + after.total_borrowed,
        before.total_available + before.total_borrowed
    );
    assert_eq!(
        before.total_d_tokens - after.total_d_tokens,
        borrower_before - borrower_after,
        "the pool retired a different number of debt shares than the borrower lost"
    );
}

/// **No admin configuration call moves a pool's accounting but by the apply's accrual**: of the eleven
/// calls, `apply_pool_set` writes the pool accrued once at its outgoing config, and the other ten leave its
/// five totals and two fee buckets as they were.
#[test]
fn prop_no_admin_configuration_call_moves_the_pool_accounting() {
    let names = [
        "queue_in_market_update",
        "cancel_market_update",
        "apply_market_update",
        "update_market_status",
        "fund_update_market_status",
        "queue_in_pool_set",
        "cancel_pool_set",
        "apply_pool_set",
        "update_pool_status",
        "propose_new_admin",
        "accept_proposed_admin",
    ];

    for (which, name) in names.iter().enumerate() {
        let f = funded();
        // Unpersisted interest, so a call that accrued would be visible.
        f.pass_time(365 * 24 * 60 * 60);
        let pool = f.usdc_pool_address.clone();
        let delay = f.contract_client.get_global_state().update_in_queue_period;
        let before = accounting(&f, &pool);
        assert!(before[0] > 0 && before[1] > 0, "an empty pool would make the bound prove nothing");

        match which {
            0 => f.contract_client.queue_in_market_update(
                &DEFAULT_MAX_POSITIONS,
                &0,
                &DEFAULT_BAD_DEBT_LOCK_D,
            ),
            1 => {
                f.contract_client.queue_in_market_update(
                    &DEFAULT_MAX_POSITIONS,
                    &0,
                    &DEFAULT_BAD_DEBT_LOCK_D,
                );
                f.contract_client.cancel_market_update();
            }
            2 => {
                f.contract_client.queue_in_market_update(
                    &DEFAULT_MAX_POSITIONS,
                    &0,
                    &DEFAULT_BAD_DEBT_LOCK_D,
                );
                f.e.ledger().with_mut(|li| li.timestamp += delay);
                f.contract_client.apply_market_update();
            }
            3 => f.contract_client.update_market_status(&1),
            4 => f.contract_client.fund_update_market_status(&1),
            5 => {
                let config = f.contract_client.get_pool(&pool).config;
                f.contract_client.queue_in_pool_set(&pool, &config);
            }
            6 => {
                let config = f.contract_client.get_pool(&pool).config;
                f.contract_client.queue_in_pool_set(&pool, &config);
                f.contract_client.cancel_pool_set(&pool);
            }
            7 => {
                let read = f.contract_client.get_pool(&pool);
                let queued = with_another_take_rate(&read.config);
                f.contract_client.queue_in_pool_set(&pool, &queued);
                f.e.ledger().with_mut(|li| li.timestamp += delay);
                let expected = accrued_now(&f.e, &f.contract_id, &read);
                f.contract_client.apply_pool_set(&pool);
                let written = f.contract_client.get_pool(&pool);
                let now = f.e.ledger().timestamp();
                assert!(accrued_once_at_the_outgoing_curve(now, &read, &written), "{name}");
                assert!(written.take_rate_fees_sum > read.take_rate_fees_sum, "nothing accrued");
                assert_eq!(written, Pool { config: queued, ..expected }, "{name}");
                continue;
            }
            8 => f.full_contract_client.update_pool_status(&pool, &POOL_STATUS_ALL_ENABLED),
            9 => f.full_contract_client.propose_new_admin(&Address::generate(&f.e)),
            _ => {
                f.full_contract_client.propose_new_admin(&Address::generate(&f.e));
                f.full_contract_client.accept_proposed_admin();
            }
        }

        assert_eq!(accounting(&f, &pool), before, "{name} moved a pool total");
    }
}

/// **Redirecting a pool's fees never moves the lenders' claim.** With both fee buckets filled, either
/// setter pays out take-rate fees, and `total_available` falls by exactly that payout.
#[test]
fn prop_redirecting_a_pools_fees_never_moves_the_lenders_claim() {
    for take_rate in [true, false] {
        let mut config = PoolConfig::default();
        config.fee_config.borrow_fee_bps = 500;
        let f = TestMarketFixture::new_with_pool_config(config);
        let pool = f.usdc_pool_address.clone();
        let (lender, borrower) =
            (ObligationKey::new(f.users[0].clone()), ObligationKey::new(f.users[1].clone()));

        let incumbent: Map<Address, u32> = map![&f.e, (Address::generate(&f.e), 10_000u32)];
        f.contract_client.set_take_rate_fees_beneficiaries(&pool, &incumbent);
        f.contract_client.set_operation_fees_beneficiaries(&pool, &incumbent);

        f.contract_client.deposit(&lender, &pool, &(100 * DEFAULT_DEPOSIT_AMOUNT), &None);
        f.contract_client.add_collateral(
            &borrower,
            &f.gold_pool_address,
            &(100 * DEFAULT_COLLATERAL_AMOUNT),
            &None,
        );
        f.contract_client.borrow(&borrower, &pool, &(10 * DEFAULT_DEPOSIT_AMOUNT), &None);
        f.pass_time(365 * 24 * 60 * 60);
        f.contract_client.refresh_pool(&pool);

        let before = accounting(&f, &pool);
        let claim_before = lenders_claim(&f, &pool);
        assert!(
            before[5] > 0 && before[6] > 0,
            "no fees were pending, so the payout proves nothing"
        );

        let incoming: Map<Address, u32> = map![&f.e, (Address::generate(&f.e), 10_000u32)];
        if take_rate {
            f.contract_client.set_take_rate_fees_beneficiaries(&pool, &incoming);
        } else {
            f.contract_client.set_operation_fees_beneficiaries(&pool, &incoming);
        }

        let after = accounting(&f, &pool);
        assert!(after[5] < before[5], "the take-rate bucket was not paid out");
        assert_eq!(lenders_claim(&f, &pool), claim_before, "a fee payout moved the lenders' claim");
        assert_eq!([after[2], after[3], after[4]], [before[2], before[3], before[4]]);
        assert!(after[6] <= before[6]);
        assert_eq!(
            after[0] - before[0],
            after[5] - before[5],
            "the take-rate payout and the available balance moved by different amounts"
        );
    }
}

/// **Redirecting the take-rate fees settles the interest accrued so far under the outgoing map**: the bucket
/// empties with the outgoing beneficiary paid, and a same-ledger payout gives the incoming one nothing.
#[test]
fn prop_redirecting_the_take_rate_settles_the_accrual_before_it_pays() {
    let f = TestMarketFixture::new();
    let pool = f.usdc_pool_address.clone();
    let (lender, borrower) =
        (ObligationKey::new(f.users[0].clone()), ObligationKey::new(f.users[1].clone()));
    let (outgoing, incoming) = (Address::generate(&f.e), Address::generate(&f.e));
    f.contract_client
        .set_take_rate_fees_beneficiaries(&pool, &map![&f.e, (outgoing.clone(), 10_000u32)]);
    f.contract_client.deposit(&lender, &pool, &(100 * DEFAULT_DEPOSIT_AMOUNT), &None);
    f.contract_client.add_collateral(
        &borrower,
        &f.gold_pool_address,
        &(100 * DEFAULT_COLLATERAL_AMOUNT),
        &None,
    );
    f.contract_client.borrow(&borrower, &pool, &(50 * DEFAULT_DEPOSIT_AMOUNT), &None);
    f.pass_time(30 * 24 * 60 * 60);
    let stale = f.contract_client.get_pool(&pool);
    assert!(stale.last_accrual_timestamp < f.e.ledger().timestamp());

    f.contract_client
        .set_take_rate_fees_beneficiaries(&pool, &map![&f.e, (incoming.clone(), 10_000u32)]);

    let after = f.contract_client.get_pool(&pool);
    assert_eq!(
        after.last_accrual_timestamp,
        f.e.ledger().timestamp(),
        "the accrual was not settled"
    );
    assert_eq!(
        after.take_rate_fees_sum, 0,
        "the incoming map inherited fees the outgoing one earned"
    );
    let owed = f.usdc_token_client.balance(&outgoing);
    assert!(owed > 0, "no take-rate fee accrued, so the switch proves nothing");

    f.contract_client.refresh_pool(&pool);
    f.contract_client.distribute_pool_fees(&pool);
    assert_eq!(f.usdc_token_client.balance(&incoming), 0, "the incoming map was paid old interest");
}

/// **`get_pool_data` agrees with the pool and the price the other two getters report.** It embeds
/// `get_pool` and `get_pool_asset_oracle_price` verbatim for each of the fixture's three pools.
#[test]
fn prop_the_pool_data_getter_agrees_with_the_pool_and_the_price_it_reports() {
    let f = funded();
    for pool in [&f.usdc_pool_address, &f.gold_pool_address, &f.btc_pool_address] {
        let data = f.contract_client.get_pool_data(pool);
        assert_eq!(data.pool, f.contract_client.get_pool(pool));
        assert_eq!(data.oracle_asset_price, f.contract_client.get_pool_asset_oracle_price(pool));
        assert!(data.total_available_adjusted <= data.pool.total_available);
    }
    assert!(
        f.contract_client.get_pool_data(&f.usdc_pool_address).pool.total_available > 0,
        "every pool was empty, so the agreement proves nothing"
    );
}

/// **The market data reports each pool at the address it is listed under.** Runs four listed pools and checks
/// each entry against `get_pool_data`.
#[test]
fn prop_the_market_data_reports_each_pool_at_the_address_it_is_listed_under() {
    let f = funded();
    let fourth = crate::setup_test_asset(&f.e, &Address::generate(&f.e), &f.users).token_address;
    f.contract_client.queue_in_pool_set(&fourth, &PoolConfig::default());
    f.e.ledger().with_mut(|l| l.timestamp += crate::DEFAULT_UPDATE_POOL_CONFIG_IN_QUEUE_SECONDS);
    f.contract_client.apply_pool_set(&fourth);
    let assets = [&f.gold_pool_address, &f.btc_pool_address, &f.usdc_pool_address, &fourth]
        .map(|a| sep_40_oracle::testutils::Asset::Stellar(a.clone()));
    f.oracle_client.set_data(
        &f.contract_admin,
        &sep_40_oracle::testutils::Asset::Other(soroban_sdk::Symbol::new(&f.e, "USD")),
        &Vec::from_array(&f.e, assets),
        &14,
        &123,
    );
    f.oracle_client.set_price_stable(&Vec::from_array(&f.e, [1_00000000000000; 4]));
    let data = f.contract_client.get_market_data();
    let listed: Vec<Address> = f.contract_client.get_all_pools();

    assert!(listed.len() >= 4, "fewer than four pools listed, so the fourth goes unchecked");
    assert_eq!(data.pools_data.len(), listed.len());
    for (i, address) in listed.iter().enumerate() {
        let entry = data.pools_data.get(i as u32).unwrap();
        assert_eq!(entry.pool.pool_address, address, "pools_data[{i}] is not the listed pool");
        assert_eq!(entry, f.contract_client.get_pool_data(&address));
    }
    assert_eq!(data.global_state, f.contract_client.get_global_state());
    assert_eq!(data.oracle_price_decimals, f.contract_client.get_oracle_price_decimals());
}

/// **A price is read from the feed at most once per invocation and never served to the next.** An
/// invocation's map keeps its first answer through a moved or refusing feed; a fresh map sees both.
#[test]
fn prop_a_price_is_read_once_per_invocation_and_never_served_to_the_next() {
    let f = funded();
    let (e, pool) = (&f.e, f.usdc_pool_address.clone());
    let read = |prices: &mut Prices| {
        e.as_contract(&f.contract_id, || market::oracle::get_asset_price(e, prices, &pool))
    };

    let mut invocation = Prices::new(e);
    let first = read(&mut invocation).unwrap();
    let moved = 7_777_777_777_777i128;
    assert_ne!(first, moved, "the feed already sat at the new price, so moving it proves nothing");

    make_oracle_prices_uniform(e, &f.oracle_client, moved);
    assert_eq!(read(&mut invocation), Ok(first), "one invocation read the feed twice");
    assert_eq!(
        read(&mut Prices::new(e)),
        Ok(moved),
        "the next invocation was served the first price"
    );
    assert_eq!(f.contract_client.get_pool_asset_oracle_price(&pool), moved);

    make_oracle_prices_zero(e, &f.oracle_client);
    assert_eq!(read(&mut invocation), Ok(first), "a refusing feed reached a price already read");
    assert_eq!(read(&mut Prices::new(e)), Err(MCError::NonPositiveOraclePrice));
    assert_eq!(
        f.contract_client.try_get_pool_asset_oracle_price(&pool),
        Err(Ok(MCError::NonPositiveOraclePrice)),
        "a refused price was masked by an earlier call's"
    );
}

fn collateral_held(f: &TestMarketFixture, who: &Address, pool: &Address) -> i128 {
    f.contract_client
        .try_get_user_obligation(&ObligationKey::new(who.clone()))
        .ok()
        .and_then(|r| r.ok())
        .and_then(|o| o.deposits.get(pool.clone()))
        .map_or(0, |d| d.collateral)
}

/// Like `share_collateral_liquidation`, but a tenth of the collateral is plain, so a seizure takes
/// all of it and shares for the rest.
fn mixed_collateral_liquidation<'a>() -> (TestMarketFixture<'a>, ObligationKey, Address) {
    let f = TestMarketFixture::new();
    let (borrow_pool, collateral_pool) = (f.usdc_pool_address.clone(), f.gold_pool_address.clone());
    let (borrower, lender) = (f.users[0].clone(), f.users[1].clone());

    f.contract_client.deposit(
        &ObligationKey::new(lender),
        &borrow_pool,
        &(2 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    f.contract_client.add_collateral(
        &ObligationKey::new(borrower.clone()),
        &collateral_pool,
        &(DEFAULT_DEPOSIT_AMOUNT / 10),
        &None,
    );
    f.contract_client.deposit(
        &ObligationKey::new(borrower.clone()),
        &collateral_pool,
        &(DEFAULT_DEPOSIT_AMOUNT - DEFAULT_DEPOSIT_AMOUNT / 10),
        &None,
    );
    f.contract_client.borrow(
        &ObligationKey::new(borrower.clone()),
        &borrow_pool,
        &((DEFAULT_DEPOSIT_AMOUNT * 65) / 100),
        &None,
    );
    f.pass_time(3 * 365 * 24 * 60 * 60);
    f.contract_client.refresh_pool(&borrow_pool);
    f.contract_client.refresh_pool(&collateral_pool);

    let liquidator = f.users[2].clone();
    (f, ObligationKey::new(borrower), liquidator)
}

/// **A liquidation debits the collateral pool's total by exactly what it takes from the position.**
/// The seizure exceeds the plain collateral, so the shares taken beside it must not be debited too.
#[test]
fn prop_a_liquidation_debits_the_collateral_pools_total() {
    let (f, borrower, liquidator) = mixed_collateral_liquidation();
    let (borrow_pool, collateral_pool) = (f.usdc_pool_address.clone(), f.gold_pool_address.clone());

    let before = f.contract_client.get_pool(&collateral_pool).total_collateral;
    let position_before = collateral_held(&f, &borrower.user, &collateral_pool);
    let shares_before = shares_held(&f, &borrower.user, &collateral_pool);

    f.contract_client.liquidate(
        &liquidator,
        &borrower,
        &borrow_pool,
        &collateral_pool,
        &10_000,
        &0,
    );

    let after = f.contract_client.get_pool(&collateral_pool).total_collateral;
    let position_after = collateral_held(&f, &borrower.user, &collateral_pool);

    assert!(
        position_before - position_after > 0,
        "no plain collateral was seized, so the conservation proves nothing"
    );
    assert!(
        shares_before - shares_held(&f, &borrower.user, &collateral_pool) > 0,
        "no shares were seized beside the plain collateral, so the mixed case was never reached"
    );
    assert_eq!(
        before - after,
        position_before - position_after,
        "the collateral pool's total moved by a different amount than the position lost"
    );
}
