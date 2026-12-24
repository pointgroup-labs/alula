//! Native twins of the withdraw and remove-collateral rules (`exit_rules.rs`) and of the two parts of the
//! underwater-withdrawal rule in `modular_steps_rules.rs`. `remove_collateral` caps an over-ask and succeeds
//! where `withdraw` refuses, and a position whose asset is scaled out of the health computation cannot be
//! withdrawn while the obligation holds a borrow position.
#![cfg(test)]

use market::{
    error::MCError,
    obligation::{BorrowPosition, DepositPosition, Obligation, ObligationKey},
    oracle::Prices,
    pool::{Pool, PoolConfig, PoolHealthConfig},
    processors::process_withdraw,
    storage,
};
use soroban_sdk::{
    Address, Env,
    testutils::{Address as _, Ledger as _},
};

use crate::{
    DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture, get_deposit_position, get_obligation_j_tokens,
    get_pool_operation_fees_sum, get_pool_total_available, get_pool_total_collateral,
    get_pool_total_j_tokens, get_pool_total_supply,
};

const MONTH_SECONDS: u64 = 30 * 24 * 60 * 60;

/// Puts the USDC pool's share rate above one (a lender, a GOLD-backed borrower, a month of accrual), so the
/// withdrawal's rounding bites; at a rate of exactly one every conversion is exact.
fn accrue_on_usdc(
    e: &Env,
    contract_client: &market::contract::MarketClient,
    users: &[Address],
    usdc_pool_address: &Address,
    gold_pool_address: &Address,
) {
    contract_client.deposit(
        &ObligationKey::new(users[1].clone()),
        usdc_pool_address,
        &(100 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    let borrower = ObligationKey::new(users[2].clone());
    contract_client.add_collateral(
        &borrower,
        gold_pool_address,
        &(10 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    contract_client.borrow(&borrower, usdc_pool_address, &(2 * DEFAULT_DEPOSIT_AMOUNT), &None);
    e.ledger().with_mut(|li| li.timestamp += MONTH_SECONDS);
    contract_client.refresh_pool(usdc_pool_address);
}

fn withdraw_amounts() -> Vec<i128> {
    vec![1, 7, 1_000, DEFAULT_DEPOSIT_AMOUNT / 2, DEFAULT_DEPOSIT_AMOUNT, i128::MAX]
}

#[test]
fn prop_a_withdrawal_never_lowers_the_share_rate() {
    let mut rose = 0;
    for amount in withdraw_amounts() {
        let TestMarketFixture {
            e,
            contract_client,
            users,
            usdc_pool_address,
            gold_pool_address,
            ..
        } = TestMarketFixture::new();
        let lender = ObligationKey::new(users[0].clone());
        contract_client.deposit(&lender, &usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
        accrue_on_usdc(&e, &contract_client, &users, &usdc_pool_address, &gold_pool_address);

        let supply_before = get_pool_total_supply(&contract_client, &usdc_pool_address).unwrap();
        let shares_before = get_pool_total_j_tokens(&contract_client, &usdc_pool_address);

        if contract_client.try_withdraw(&lender, &usdc_pool_address, &amount, &None).is_err() {
            continue;
        }

        let supply_after = get_pool_total_supply(&contract_client, &usdc_pool_address).unwrap();
        let shares_after = get_pool_total_j_tokens(&contract_client, &usdc_pool_address);

        assert!(shares_after <= shares_before, "withdrawing {amount} minted shares");
        assert!(
            supply_after * shares_before >= supply_before * shares_after,
            "withdrawing {amount} lowered the share rate"
        );
        if supply_after * shares_before > supply_before * shares_after {
            rose += 1;
        }
    }
    assert!(rose > 0, "the rate never rose, so the ceiling in the share conversion never bit");
}

#[test]
fn prop_a_withdrawal_debits_only_the_withdrawer() {
    let mut moved = 0;
    for amount in withdraw_amounts() {
        let TestMarketFixture {
            e,
            contract_client,
            users,
            usdc_pool_address,
            gold_pool_address,
            ..
        } = TestMarketFixture::new();
        let lender = ObligationKey::new(users[0].clone());
        contract_client.deposit(&lender, &usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
        accrue_on_usdc(&e, &contract_client, &users, &usdc_pool_address, &gold_pool_address);

        let shares_before = get_pool_total_j_tokens(&contract_client, &usdc_pool_address);
        let available_before = get_pool_total_available(&contract_client, &usdc_pool_address);
        let position_before =
            get_deposit_position(&contract_client, &users[0], &usdc_pool_address).unwrap();
        let position_worth = crate::get_obligation_j_tokens_as_tokens(
            &e,
            &contract_client,
            &users[0],
            &usdc_pool_address,
        )
        .unwrap();

        if contract_client.try_withdraw(&lender, &usdc_pool_address, &amount, &None).is_err() {
            continue;
        }

        let shares_after = get_pool_total_j_tokens(&contract_client, &usdc_pool_address);
        let available_after = get_pool_total_available(&contract_client, &usdc_pool_address);
        // A fully withdrawn position is removed, and with it the obligation.
        let j_tokens_after =
            get_obligation_j_tokens(&contract_client, &users[0], &usdc_pool_address).unwrap_or(0);

        assert_eq!(
            shares_before - shares_after,
            position_before.j_tokens - j_tokens_after,
            "withdrawing {amount} moved shares that were not the withdrawer's"
        );
        assert!(
            available_before - available_after <= position_worth,
            "withdrawing {amount} drained {} against a position worth {position_worth}",
            available_before - available_after
        );
        if shares_before > shares_after {
            moved += 1;
        }
    }
    assert!(moved > 0, "no withdrawal burned a share, so the rule proves nothing");
}

#[test]
fn prop_withdrawing_without_a_deposit_is_refused() {
    let TestMarketFixture { contract_client, users, usdc_pool_address, gold_pool_address, .. } =
        TestMarketFixture::new();
    // An obligation that exists but holds nothing in the named pool.
    let stranger = ObligationKey::new(users[0].clone());
    contract_client.add_collateral(&stranger, &gold_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    let lender = ObligationKey::new(users[1].clone());
    contract_client.deposit(&lender, &usdc_pool_address, &(10 * DEFAULT_DEPOSIT_AMOUNT), &None);

    for amount in [1i128, 1_000, DEFAULT_DEPOSIT_AMOUNT] {
        assert_eq!(
            contract_client.try_withdraw(&stranger, &usdc_pool_address, &amount, &None).err(),
            Some(Ok(MCError::DepositPositionDoesNotExist)),
            "a withdrawal of {amount} invented a deposit"
        );
        assert_ne!(
            contract_client.try_withdraw(&lender, &usdc_pool_address, &amount, &None).err(),
            Some(Ok(MCError::DepositPositionDoesNotExist)),
            "a real position was treated as missing"
        );
    }
}

#[test]
fn prop_withdrawing_more_than_the_pool_can_pay_is_refused() {
    // The default utilization limit lets the pool be lent down until the gate bites within the lender's position.
    let TestMarketFixture {
        e, contract_client, users, usdc_pool_address, gold_pool_address, ..
    } = TestMarketFixture::new();
    let lender = ObligationKey::new(users[0].clone());
    contract_client.deposit(&lender, &usdc_pool_address, &(10 * DEFAULT_DEPOSIT_AMOUNT), &None);
    let borrower = ObligationKey::new(users[2].clone());
    contract_client.add_collateral(
        &borrower,
        &gold_pool_address,
        &(100 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    contract_client.borrow(&borrower, &usdc_pool_address, &(9 * DEFAULT_DEPOSIT_AMOUNT), &None);
    let _ = &e;

    // The refusals first: they move nothing, so the gate's input stays put.
    let payable = get_pool_total_available(&contract_client, &usdc_pool_address);
    let mut refused = 0;
    for amount in [payable + 1, 2 * payable, 10 * DEFAULT_DEPOSIT_AMOUNT] {
        assert!(amount > payable, "the grid lost its refusing case");
        assert_eq!(
            contract_client.try_withdraw(&lender, &usdc_pool_address, &amount, &None).err(),
            Some(Ok(MCError::NotEnoughPoolFunds)),
            "{amount} was paid out of {payable}"
        );
        refused += 1;
    }
    assert!(refused > 0, "the liquidity gate never fired");

    // The allowed side runs last because each withdrawal shrinks the pool: re-read the gate's input each time.
    let mut allowed = 0;
    for _ in 0..2 {
        let payable = get_pool_total_available(&contract_client, &usdc_pool_address);
        assert_ne!(
            contract_client.try_withdraw(&lender, &usdc_pool_address, &payable, &None).err(),
            Some(Ok(MCError::NotEnoughPoolFunds)),
            "{payable} was refused for liquidity the pool had"
        );
        allowed += 1;
    }
    assert!(allowed > 0, "the liquidity gate never let anything through");
}

#[test]
fn prop_a_withdrawal_that_would_burn_no_shares_is_refused() {
    let TestMarketFixture { contract_client, users, usdc_pool_address, gold_pool_address, .. } =
        TestMarketFixture::new();
    // Plain collateral only: no shares to burn.
    let poster = ObligationKey::new(users[0].clone());
    contract_client.add_collateral(&poster, &gold_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    let lender = ObligationKey::new(users[1].clone());
    contract_client.deposit(&lender, &usdc_pool_address, &(10 * DEFAULT_DEPOSIT_AMOUNT), &None);

    for amount in [1i128, 1_000, DEFAULT_DEPOSIT_AMOUNT] {
        assert_eq!(
            contract_client.try_withdraw(&poster, &gold_pool_address, &amount, &None).err(),
            Some(Ok(MCError::NonPositiveSharesAmount)),
            "a withdrawal of {amount} against no shares was accepted"
        );
        assert_ne!(
            contract_client.try_withdraw(&lender, &usdc_pool_address, &amount, &None).err(),
            Some(Ok(MCError::NonPositiveSharesAmount)),
            "a share position was treated as worthless"
        );
    }

    // Below a share rate of one a share floors to zero yet burns whole; the loss stands in for socialized bad debt.
    let mut worthless = 0;
    for amount in [1i128, 1_000, DEFAULT_DEPOSIT_AMOUNT] {
        let TestMarketFixture {
            e,
            contract_client,
            contract_id,
            users,
            usdc_pool_address,
            usdc_token_client,
            ..
        } = TestMarketFixture::new();
        contract_client.deposit(
            &ObligationKey::new(users[1].clone()),
            &usdc_pool_address,
            &(10 * DEFAULT_DEPOSIT_AMOUNT),
            &None,
        );
        let holder = ObligationKey::new(users[0].clone());
        contract_client.deposit(&holder, &usdc_pool_address, &1, &None);
        e.as_contract(&contract_id, || {
            let mut pool = Pool::try_get(&e, &usdc_pool_address).unwrap();
            pool.total_available /= 2;
            pool.set(&e);
        });

        let j_tokens =
            get_obligation_j_tokens(&contract_client, &users[0], &usdc_pool_address).unwrap();
        let worth = crate::get_obligation_j_tokens_as_tokens(
            &e,
            &contract_client,
            &users[0],
            &usdc_pool_address,
        )
        .unwrap();
        assert!(j_tokens > 0 && worth == 0, "the holder's shares were not worth zero");
        let shares_before = get_pool_total_j_tokens(&contract_client, &usdc_pool_address);
        let available_before = get_pool_total_available(&contract_client, &usdc_pool_address);
        let wallet_before = usdc_token_client.balance(&users[0]);

        let outcome = contract_client.try_withdraw(&holder, &usdc_pool_address, &amount, &None);
        assert!(outcome.is_ok(), "withdrawing {amount} against worthless shares: {outcome:?}");
        assert_eq!(
            shares_before - get_pool_total_j_tokens(&contract_client, &usdc_pool_address),
            j_tokens,
            "the worthless shares were not burned whole"
        );
        assert_eq!(
            get_pool_total_available(&contract_client, &usdc_pool_address),
            available_before
        );
        assert_eq!(usdc_token_client.balance(&users[0]), wallet_before, "worthless shares paid");
        worthless += 1;
    }
    assert!(worthless > 0, "no worthless position was withdrawn");
}

#[test]
fn prop_a_refused_withdrawal_leaves_the_pool_untouched() {
    let TestMarketFixture {
        e,
        contract_client,
        users,
        usdc_pool_address,
        gold_pool_address,
        btc_pool_address,
        ..
    } = TestMarketFixture::new();
    contract_client.deposit(
        &ObligationKey::new(users[1].clone()),
        &btc_pool_address,
        &(100 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    let borrower = ObligationKey::new(users[0].clone());
    contract_client.deposit(&borrower, &usdc_pool_address, &(10 * DEFAULT_DEPOSIT_AMOUNT), &None);
    contract_client.add_collateral(&borrower, &gold_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    contract_client.borrow(&borrower, &btc_pool_address, &(5 * DEFAULT_DEPOSIT_AMOUNT), &None);
    let _ = &e;

    let stranger = ObligationKey::new(users[3].clone());
    let cases: Vec<(&ObligationKey, &Address, i128)> = vec![
        // Non-positive amount, no obligation, no position in this pool, past the health limit.
        (&borrower, &usdc_pool_address, 0),
        (&borrower, &usdc_pool_address, -1),
        (&stranger, &usdc_pool_address, 1),
        (&borrower, &btc_pool_address, 1),
        (&borrower, &usdc_pool_address, 10 * DEFAULT_DEPOSIT_AMOUNT),
    ];

    let mut refused = 0;
    for (key, pool_address, amount) in cases {
        let before = (
            get_pool_total_available(&contract_client, pool_address),
            get_pool_total_j_tokens(&contract_client, pool_address),
            get_pool_total_collateral(&contract_client, pool_address),
            get_pool_operation_fees_sum(&contract_client, pool_address),
        );
        let Err(error) = contract_client.try_withdraw(key, pool_address, &amount, &None) else {
            panic!("a withdrawal of {amount} was expected to be refused");
        };
        let after = (
            get_pool_total_available(&contract_client, pool_address),
            get_pool_total_j_tokens(&contract_client, pool_address),
            get_pool_total_collateral(&contract_client, pool_address),
            get_pool_operation_fees_sum(&contract_client, pool_address),
        );
        assert_eq!(before, after, "a refusal ({error:?}) moved the pool");
        refused += 1;
    }
    assert!(refused > 0, "nothing was refused, so the rule proves nothing");
}

#[test]
fn prop_removing_collateral_leaves_the_share_rate_untouched() {
    let mut moved = 0;
    for amount in withdraw_amounts() {
        let TestMarketFixture {
            e,
            contract_client,
            users,
            usdc_pool_address,
            gold_pool_address,
            ..
        } = TestMarketFixture::new();
        // A pool with a live share rate above one, so a change would be visible.
        let poster = ObligationKey::new(users[0].clone());
        contract_client.add_collateral(&poster, &usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
        accrue_on_usdc(&e, &contract_client, &users, &usdc_pool_address, &gold_pool_address);

        let supply_before = get_pool_total_supply(&contract_client, &usdc_pool_address).unwrap();
        let shares_before = get_pool_total_j_tokens(&contract_client, &usdc_pool_address);
        let available_before = get_pool_total_available(&contract_client, &usdc_pool_address);
        let collateral_before = get_pool_total_collateral(&contract_client, &usdc_pool_address);

        contract_client.remove_collateral(&poster, &usdc_pool_address, &amount, &None);

        assert_eq!(
            get_pool_total_supply(&contract_client, &usdc_pool_address).unwrap(),
            supply_before,
            "removing {amount} of collateral moved the supply base"
        );
        assert_eq!(get_pool_total_j_tokens(&contract_client, &usdc_pool_address), shares_before);
        assert_eq!(
            get_pool_total_available(&contract_client, &usdc_pool_address),
            available_before
        );
        if get_pool_total_collateral(&contract_client, &usdc_pool_address) < collateral_before {
            moved += 1;
        }
    }
    assert!(moved > 0, "no collateral ever moved, so the rule proves nothing");
}

#[test]
fn prop_removing_collateral_debits_only_the_named_obligation() {
    let mut moved = 0;
    for amount in withdraw_amounts() {
        let TestMarketFixture { contract_client, users, gold_pool_address, .. } =
            TestMarketFixture::new();
        let poster = ObligationKey::new(users[0].clone());
        contract_client.add_collateral(&poster, &gold_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
        let other = ObligationKey::new(users[1].clone());
        contract_client.add_collateral(&other, &gold_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);

        let collateral_before = get_pool_total_collateral(&contract_client, &gold_pool_address);
        let position_before =
            get_deposit_position(&contract_client, &users[0], &gold_pool_address).unwrap();

        contract_client.remove_collateral(&poster, &gold_pool_address, &amount, &None);

        let collateral_after = get_pool_total_collateral(&contract_client, &gold_pool_address);
        let position_after = get_deposit_position(&contract_client, &users[0], &gold_pool_address)
            .map(|position| position.collateral)
            .unwrap_or(0);

        assert_eq!(
            collateral_before - collateral_after,
            position_before.collateral - position_after,
            "removing {amount} moved collateral that was not the caller's"
        );
        assert_eq!(
            get_deposit_position(&contract_client, &users[1], &gold_pool_address)
                .unwrap()
                .collateral,
            DEFAULT_DEPOSIT_AMOUNT,
            "removing {amount} touched another holder's balance"
        );
        if collateral_after < collateral_before {
            moved += 1;
        }
    }
    assert!(moved > 0, "no collateral ever moved, so the rule proves nothing");
}

#[test]
fn prop_removing_more_collateral_than_is_held_is_capped_not_refused() {
    let TestMarketFixture { contract_client, users, gold_pool_address, .. } =
        TestMarketFixture::new();
    // Each over-ask empties and removes its obligation, so each case needs its own holder.
    let mut capped = 0;
    for (index, over_ask) in
        [DEFAULT_DEPOSIT_AMOUNT + 1, 2 * DEFAULT_DEPOSIT_AMOUNT, i128::MAX].into_iter().enumerate()
    {
        let key = ObligationKey::new(users[index].clone());
        contract_client.add_collateral(&key, &gold_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
        let collateral_before = get_pool_total_collateral(&contract_client, &gold_pool_address);

        contract_client.remove_collateral(&key, &gold_pool_address, &over_ask, &None);

        assert_eq!(
            collateral_before - get_pool_total_collateral(&contract_client, &gold_pool_address),
            DEFAULT_DEPOSIT_AMOUNT,
            "an over-ask of {over_ask} took more or less than the balance"
        );
        assert!(
            get_deposit_position(&contract_client, &users[index], &gold_pool_address).is_err(),
            "the emptied position survived an over-ask of {over_ask}"
        );
        capped += 1;
    }
    assert!(capped > 0, "no over-ask was ever capped, so the rule proves nothing");
}

#[test]
fn prop_removing_collateral_without_a_position_is_refused() {
    let TestMarketFixture { contract_client, users, usdc_pool_address, gold_pool_address, .. } =
        TestMarketFixture::new();
    let stranger = ObligationKey::new(users[0].clone());
    contract_client.add_collateral(&stranger, &gold_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    let holder = ObligationKey::new(users[1].clone());
    contract_client.add_collateral(&holder, &usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);

    for amount in [1i128, 1_000] {
        assert_eq!(
            contract_client
                .try_remove_collateral(&stranger, &usdc_pool_address, &amount, &None)
                .err(),
            Some(Ok(MCError::DepositPositionDoesNotExist)),
            "a removal of {amount} invented a position"
        );
        assert_ne!(
            contract_client
                .try_remove_collateral(&holder, &usdc_pool_address, &amount, &None)
                .err(),
            Some(Ok(MCError::DepositPositionDoesNotExist)),
            "a real position was treated as missing"
        );
    }
}

#[test]
fn prop_a_refused_collateral_removal_leaves_the_pool_untouched() {
    let TestMarketFixture { contract_client, users, usdc_pool_address, gold_pool_address, .. } =
        TestMarketFixture::new();
    let holder = ObligationKey::new(users[0].clone());
    contract_client.add_collateral(&holder, &gold_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    let stranger = ObligationKey::new(users[3].clone());

    let cases: Vec<(&ObligationKey, &Address, i128)> = vec![
        (&holder, &gold_pool_address, 0),
        (&holder, &gold_pool_address, -1),
        (&stranger, &gold_pool_address, 1),
        (&holder, &usdc_pool_address, 1),
    ];

    let mut refused = 0;
    for (key, pool_address, amount) in cases {
        let before = (
            get_pool_total_collateral(&contract_client, pool_address),
            get_pool_total_available(&contract_client, pool_address),
            get_pool_total_j_tokens(&contract_client, pool_address),
            get_pool_operation_fees_sum(&contract_client, pool_address),
        );
        let Err(error) = contract_client.try_remove_collateral(key, pool_address, &amount, &None)
        else {
            panic!("a removal of {amount} was expected to be refused");
        };
        let after = (
            get_pool_total_collateral(&contract_client, pool_address),
            get_pool_total_available(&contract_client, pool_address),
            get_pool_total_j_tokens(&contract_client, pool_address),
            get_pool_operation_fees_sum(&contract_client, pool_address),
        );
        assert_eq!(before, after, "a refusal ({error:?}) moved the pool");
        refused += 1;
    }
    assert!(refused > 0, "nothing was refused, so the rule proves nothing");
}

/// Moves a live pool to a supply-only config (both LTVs zero) through the queue: the reachable route by
/// which every position in that pool comes to back nothing.
fn make_supply_only(
    e: &Env,
    contract_client: &market::contract::MarketClient,
    pool_address: &Address,
) {
    let config = PoolConfig {
        health_config: PoolHealthConfig { open_ltv_bps: 0, close_ltv_bps: 0, ..Default::default() },
        ..Default::default()
    };
    contract_client.queue_in_pool_set(pool_address, &config);
    let period = contract_client.get_global_state().update_in_queue_period;
    e.ledger().with_mut(|li| li.timestamp += period);
    contract_client.apply_pool_set(pool_address);
}

#[test]
fn prop_withdrawing_against_an_underwater_position_is_refused() {
    let TestMarketFixture {
        e, contract_client, users, usdc_pool_address, btc_pool_address, ..
    } = TestMarketFixture::new();
    contract_client.deposit(
        &ObligationKey::new(users[1].clone()),
        &btc_pool_address,
        &(100 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    let borrower = ObligationKey::new(users[0].clone());
    contract_client.deposit(&borrower, &usdc_pool_address, &(10 * DEFAULT_DEPOSIT_AMOUNT), &None);
    contract_client.borrow(&borrower, &btc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    make_supply_only(&e, &contract_client, &usdc_pool_address);

    for amount in [1i128, 1_000, DEFAULT_DEPOSIT_AMOUNT, 10 * DEFAULT_DEPOSIT_AMOUNT] {
        assert_eq!(
            contract_client.try_withdraw(&borrower, &usdc_pool_address, &amount, &None).err(),
            Some(Ok(MCError::UnhealthyOperation)),
            "a withdrawal of {amount} left the obligation backing its debt with nothing"
        );
    }
}

/// Asserts that one withdrawal at the underwater rule's seeding is refused as unhealthy: two
/// `seeded_supply_only_pool`s at an `i64::MAX` supply, the deposit pool all cash, the borrow pool all lent.
fn an_underwater_withdrawal_at_the_seeding_is_refused(
    e: &Env,
    contract_id: &Address,
    (j_tokens, d_tokens, price, amount): (i128, i128, i128, i128),
) {
    let max = i64::MAX as i128;
    e.as_contract(contract_id, || {
        let mut prices = Prices::new(e);
        let [deposit_pool, borrow_pool] = [(max, 0), (0, max)].map(|(available, borrowed)| {
            let address = Address::generate(e);
            let pool = Pool {
                pool_address: address.clone(),
                token_address: address.clone(),
                token_symbol: soroban_sdk::String::from_str(e, "S"),
                token_decimals: 7,
                total_borrowed: borrowed,
                total_d_tokens: borrowed,
                total_j_tokens: max,
                total_available: available,
                total_collateral: 0,
                name: soroban_sdk::String::from_str(e, "N"),
                config: PoolConfig {
                    health_config: PoolHealthConfig {
                        open_ltv_bps: 0,
                        close_ltv_bps: 0,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                last_accrual_timestamp: e.ledger().timestamp(),
                borrow_apr_bps: 0,
                supply_apr_bps: 0,
                operation_fees_sum: 0,
                take_rate_fees_sum: 0,
                interest_rate_modifier_bps: 0,
                farm_supply: None,
                farm_debt: None,
                bad_debt_lock_d: 0,
                bad_debt_request_count: 0,
            };
            assert_eq!(pool.total_supply(), Ok(max));
            storage::set_pool(e, &address, &pool);
            prices.set(address, price);
            pool
        });

        let key = ObligationKey::new(Address::generate(e));
        let mut obligation = Obligation::new(e);
        obligation.deposits.set(
            deposit_pool.pool_address.clone(),
            DepositPosition {
                j_tokens,
                collateral: 0,
                originally_deposited: 0,
                last_scarcity_withdraw_ts: 0,
            },
        );
        obligation.borrows.set(
            borrow_pool.pool_address.clone(),
            BorrowPosition { d_tokens, originally_borrowed: 0 },
        );
        obligation.positions_count = 2;
        obligation.set(e, &key);

        let worth = deposit_pool.compute_tokens_from_j_tokens_floor(e, j_tokens).unwrap();
        assert!(0 < worth && worth <= max, "a worth of {worth} is outside the rule's seeding");

        let outcome =
            process_withdraw(e, &mut prices, &key, &deposit_pool.pool_address, amount, &None);
        assert_eq!(
            outcome.err(),
            Some(MCError::UnhealthyOperation),
            "worth {worth}, debt shares {d_tokens}, price {price}, amount {amount}"
        );
    });
}

/// **An underwater withdrawal is refused as unhealthy at six corners of the seeding of
/// `withdrawing_against_an_underwater_position_is_refused_over_modular`**, its largest worth and price among them.
#[test]
fn test_an_underwater_withdrawal_up_to_the_seedings_largest_worth_is_refused_as_unhealthy() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let max = i64::MAX as i128;
    for case in [
        (max, max, max, max),
        (max, max, max, 1),
        (max, 0, max, max),
        (max, 1, 1, max),
        (1, max, max, 1),
        (1, 0, 1, max),
    ] {
        an_underwater_withdrawal_at_the_seeding_is_refused(&e, &contract_id, case);
    }
}

#[test]
fn prop_withdrawing_against_an_underwater_position_owing_no_debt_share_is_refused() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let max = i64::MAX as i128;
    for case in [(max, 0, max, max), (max, 0, 1, 1), (1, 0, 1, max), (1_000, 0, 10_000_000, 7)] {
        an_underwater_withdrawal_at_the_seeding_is_refused(&e, &contract_id, case);
    }
}

#[test]
fn prop_withdrawing_against_an_underwater_position_owing_debt_shares_is_refused() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let max = i64::MAX as i128;
    for case in
        [(max, max, max, max), (max, 1, 1, max), (1, max, max, 1), (1_000, 3, 10_000_000, 7)]
    {
        an_underwater_withdrawal_at_the_seeding_is_refused(&e, &contract_id, case);
    }
}

#[test]
fn prop_removing_collateral_against_an_underwater_position_removes_nothing() {
    let TestMarketFixture {
        e,
        contract_client,
        users,
        usdc_pool_address,
        btc_pool_address,
        usdc_token_client,
        ..
    } = TestMarketFixture::new();
    contract_client.deposit(
        &ObligationKey::new(users[1].clone()),
        &btc_pool_address,
        &(100 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    let borrower = ObligationKey::new(users[0].clone());
    contract_client.add_collateral(
        &borrower,
        &usdc_pool_address,
        &(10 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    contract_client.borrow(&borrower, &btc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    make_supply_only(&e, &contract_client, &usdc_pool_address);

    let mut no_ops = 0;
    for amount in [1i128, 1_000, DEFAULT_DEPOSIT_AMOUNT, i128::MAX] {
        let collateral_before = get_pool_total_collateral(&contract_client, &usdc_pool_address);
        let position_before =
            get_deposit_position(&contract_client, &users[0], &usdc_pool_address).unwrap();
        let wallet_before = usdc_token_client.balance(&users[0]);

        // The asymmetry with `withdraw`: this succeeds, and moves nothing.
        contract_client.remove_collateral(&borrower, &usdc_pool_address, &amount, &None);

        assert_eq!(
            usdc_token_client.balance(&users[0]),
            wallet_before,
            "a removal of {amount} paid out collateral it never debited"
        );

        assert_eq!(
            get_pool_total_collateral(&contract_client, &usdc_pool_address),
            collateral_before,
            "a removal of {amount} moved collateral the health limit forbade"
        );
        assert_eq!(
            get_deposit_position(&contract_client, &users[0], &usdc_pool_address)
                .unwrap()
                .collateral,
            position_before.collateral
        );
        no_ops += 1;
    }
    assert!(no_ops > 0, "no capped removal ran, so the rule proves nothing");
}

/// **The position's own balance still caps an over-ask when a borrow is open.** With `open_ltv_bps` zero the
/// health limit is `i128::MAX` while the scaled collateral exceeds the scaled debt, and zero otherwise.
#[test]
fn prop_removing_more_collateral_than_is_held_is_capped_even_with_a_borrow() {
    let TestMarketFixture {
        e,
        contract_client,
        users,
        usdc_pool_address,
        gold_pool_address,
        btc_pool_address,
        ..
    } = TestMarketFixture::new();
    let borrower = ObligationKey::new(users[0].clone());
    let lender = ObligationKey::new(users[1].clone());

    // BTC is scaled out of the health computation, so the health limit on removing it is unbounded.
    let supply_only = PoolConfig {
        health_config: PoolHealthConfig { open_ltv_bps: 0, close_ltv_bps: 0, ..Default::default() },
        ..Default::default()
    };
    contract_client.queue_in_pool_set(&btc_pool_address, &supply_only);
    // Read before the ledger is borrowed mutably: a contract call inside the closure re-borrows it.
    let queue_period = contract_client.get_global_state().update_in_queue_period;
    e.ledger().with_mut(|li| li.timestamp += queue_period);
    contract_client.apply_pool_set(&btc_pool_address);

    contract_client.deposit(&lender, &usdc_pool_address, &(10 * DEFAULT_DEPOSIT_AMOUNT), &None);
    // GOLD carries the health; BTC is the balance the over-ask must be capped against.
    contract_client.add_collateral(
        &borrower,
        &gold_pool_address,
        &(4 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    contract_client.add_collateral(&borrower, &btc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    contract_client.borrow(&borrower, &usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);

    let held =
        get_deposit_position(&contract_client, &users[0], &btc_pool_address).unwrap().collateral;
    assert!(held > 0, "no collateral to over-ask against, so the cap proves nothing");
    let pool_before = get_pool_total_collateral(&contract_client, &btc_pool_address);

    let removed =
        contract_client.try_remove_collateral(&borrower, &btc_pool_address, &(10 * held), &None);
    assert!(removed.is_ok(), "an over-ask with a borrow open was refused: {removed:?}");

    assert_eq!(
        get_deposit_position(&contract_client, &users[0], &btc_pool_address)
            .map_or(0, |position| position.collateral),
        0,
        "the over-ask left collateral behind"
    );
    assert_eq!(
        pool_before - get_pool_total_collateral(&contract_client, &btc_pool_address),
        held,
        "the pool lost a different amount than the position held"
    );

    // The rule's scope edge, zero debt shares on one GOLD unit: valued at two units, the open-LTV share floors
    // to one and caps the over-ask at the balance; at one unit it floors to zero and nothing moves.
    for (price, removes_all) in [(2 * 10_000_000i128, true), (2 * 10_000_000 - 1, false)] {
        let TestMarketFixture {
            e,
            contract_client,
            contract_id,
            oracle_client,
            users,
            usdc_pool_address,
            gold_pool_address,
            btc_pool_address,
            ..
        } = TestMarketFixture::new();
        let borrower = ObligationKey::new(users[0].clone());
        contract_client.queue_in_pool_set(&btc_pool_address, &supply_only);
        let queue_period = contract_client.get_global_state().update_in_queue_period;
        e.ledger().with_mut(|li| li.timestamp += queue_period);
        contract_client.apply_pool_set(&btc_pool_address);

        contract_client.add_collateral(
            &borrower,
            &btc_pool_address,
            &DEFAULT_DEPOSIT_AMOUNT,
            &None,
        );
        contract_client.add_collateral(&borrower, &gold_pool_address, &1, &None);
        e.as_contract(&contract_id, || {
            let mut obligation = Obligation::try_get(&e, &borrower).unwrap();
            obligation.borrows.set(
                usdc_pool_address.clone(),
                BorrowPosition { d_tokens: 0, originally_borrowed: 0 },
            );
            obligation.positions_count += 1;
            obligation.set(&e, &borrower);
        });
        crate::make_oracle_prices_uniform(&e, &oracle_client, price);

        let pool_before = get_pool_total_collateral(&contract_client, &btc_pool_address);
        let removed = contract_client.try_remove_collateral(
            &borrower,
            &btc_pool_address,
            &(10 * DEFAULT_DEPOSIT_AMOUNT),
            &None,
        );
        assert!(removed.is_ok(), "price {price}: the over-ask was refused: {removed:?}");
        assert_eq!(
            pool_before - get_pool_total_collateral(&contract_client, &btc_pool_address),
            if removes_all { DEFAULT_DEPOSIT_AMOUNT } else { 0 },
            "price {price}: the backing's worth did not decide the cap"
        );
    }
}
