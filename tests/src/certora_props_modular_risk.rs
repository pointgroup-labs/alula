//! Native twins of the `certora-modular` build's liquidation, bad-debt and batch rules and facts
//! (`modular_risk_rules.rs`) and of its ceiling-sign facts (`modular_repayment_rules.rs`). Natively the
//! summarized functions are the originals, so a fact's twin runs the code the fact is about.
#![cfg(test)]

use market::{
    error::MCError,
    obligation::{Obligation, ObligationKey},
    oracle,
    pool::Pool,
    processors::process_flash_borrow,
    request::{RequestTransfers, StandardRequest},
    storage,
};
use soroban_sdk::{Address, Env, Map, testutils::Address as _};

use crate::{
    DEFAULT_COLLATERAL_AMOUNT, DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture,
    certora_props_modular_admin::every_entry,
};

type Conversion = fn(&Env, &mut oracle::Prices, i128, &Address, u32) -> Result<i128, MCError>;

/// Asks each conversion amounts and decimals spanning its arithmetic over the fixture's two tokens, asserting it
/// answers or overflows past a price read that succeeds and refuses as a failed read does: first as the feed prices
/// the tokens, then past the market's refusal of the zero price the feed then answers.
fn assert_past_the_price_read(conversions: [Conversion; 2]) {
    let f = TestMarketFixture::new();
    let (mut answered, mut refused) = (0, 0);
    for zeroed in [false, true] {
        if zeroed {
            // A refusal is not cached: each read calls the feed again, past one invocation's default budget.
            f.e.cost_estimate().budget().reset_unlimited();
            crate::make_oracle_prices_zero(&f.e, &f.oracle_client);
        }
        let mut prices = oracle::Prices::new(&f.e);
        f.e.as_contract(&f.contract_id, || {
            for token in [f.usdc_token_address.clone(), f.gold_token_address.clone()] {
                for amount in [-1, 0, 1, 10_000_000, i128::MAX, i128::MIN] {
                    for decimals in [0, 7, 18, 38] {
                        let price = oracle::get_asset_price(&f.e, &mut prices, &token);
                        for convert in conversions {
                            let converted = convert(&f.e, &mut prices, amount, &token, decimals);
                            match &price {
                                Ok(_) => assert!(
                                    converted.is_ok() || converted == Err(MCError::OverOrUnderflow),
                                    "{amount} at 10^{decimals}: {converted:?}"
                                ),
                                Err(_) => {
                                    assert_eq!(converted.as_ref().err(), price.as_ref().err());
                                    refused += 1;
                                }
                            }
                            answered += converted.is_ok() as u32;
                        }
                    }
                }
            }
        });
    }
    assert!(answered > 0, "no conversion answered, so the arithmetic was never reached");
    assert!(refused > 0, "no price read refused, so its refusal was never compared");
}

#[test]
fn prop_a_valuation_past_its_price_read_answers_or_overflows() {
    assert_past_the_price_read([oracle::get_asset_value_floor, oracle::get_asset_amount_floor]);
}

#[test]
fn prop_a_ceiling_conversion_past_its_price_read_answers_or_overflows() {
    assert_past_the_price_read([oracle::get_asset_value_ceil, oracle::get_asset_amount_ceil]);
}

/// Asks a ceiling conversion non-negative amounts at seven decimals, asserts each answer is
/// non-negative, and returns how many were positive.
fn ceilings_at_seven(
    convert: impl Fn(&Env, &mut oracle::Prices, i128, &Address) -> Result<i128, MCError>,
) -> u32 {
    let f = TestMarketFixture::new();
    let mut prices = oracle::Prices::new(&f.e);
    let mut positive = 0;
    f.e.as_contract(&f.contract_id, || {
        for token in [f.usdc_token_address.clone(), f.gold_token_address.clone()] {
            for asked in [0, 1, 3, 10_000_000, i64::MAX as i128, i128::MAX] {
                if let Ok(answered) = convert(&f.e, &mut prices, asked, &token) {
                    assert!(answered >= 0, "{asked} answered {answered}");
                    positive += (answered > 0) as u32;
                }
            }
        }
    });
    positive
}

#[test]
fn prop_a_ceiling_valuation_of_nothing_negative_is_nothing_negative() {
    let positive = ceilings_at_seven(|e, prices, amount, token| {
        oracle::get_asset_value_ceil(e, prices, amount, token, 7)
    });
    assert!(positive > 0, "no valuation came back above zero, so its sign was never at stake");
}

#[test]
fn prop_an_asset_amount_ceiling_of_nothing_negative_is_nothing_negative() {
    let positive = ceilings_at_seven(|e, prices, value, token| {
        oracle::get_asset_amount_ceil(e, prices, value, token, 7)
    });
    assert!(positive > 0, "no amount came back above zero, so its sign was never at stake");
}

/// A borrower whose GOLD supply shares and plain collateral back a USDC debt gone unhealthy on three years of
/// interest, so a liquidation can seize shares or none.
fn liquidatable<'a>() -> (TestMarketFixture<'a>, ObligationKey) {
    let f = TestMarketFixture::new();
    let (borrower, lender) = (f.users[0].clone(), f.users[1].clone());
    f.contract_client.deposit(
        &ObligationKey::new(lender),
        &f.usdc_pool_address,
        &(2 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    let key = ObligationKey::new(borrower);
    f.contract_client.deposit(&key, &f.gold_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    f.contract_client.add_collateral(
        &key,
        &f.gold_pool_address,
        &(DEFAULT_COLLATERAL_AMOUNT / 10),
        &None,
    );
    f.contract_client.borrow(
        &key,
        &f.usdc_pool_address,
        &((DEFAULT_DEPOSIT_AMOUNT * 65) / 100),
        &None,
    );
    f.pass_time(3 * 365 * 24 * 60 * 60);
    f.contract_client.refresh_pool(&f.usdc_pool_address);
    f.contract_client.refresh_pool(&f.gold_pool_address);
    (f, key)
}

fn liquidate_writes_nothing() {
    let (f, key) = liquidatable();
    let mut prices = oracle::Prices::new(&f.e);
    let mut landed = 0;
    for repay_amount in [1, 1_000, 10_000, 30_000, i64::MAX as i128] {
        for demanded in [0, 100, 5_000, 1_000_000] {
            f.e.as_contract(&f.contract_id, || {
                let borrow_pool = Pool::try_get(&f.e, &f.usdc_pool_address).unwrap();
                let collateral_pool = Pool::try_get(&f.e, &f.gold_pool_address).unwrap();
                let stored = storage::get_obligation(&f.e, &key).unwrap();
                let mut obligation = stored.clone();
                let outcome = obligation.liquidate(
                    &f.e,
                    &mut prices,
                    &borrow_pool,
                    &collateral_pool,
                    repay_amount,
                    demanded,
                );
                landed += outcome.is_ok() as u32;
                assert_eq!(Pool::try_get(&f.e, &f.usdc_pool_address).unwrap(), borrow_pool);
                assert_eq!(Pool::try_get(&f.e, &f.gold_pool_address).unwrap(), collateral_pool);
                assert_eq!(storage::get_obligation(&f.e, &key).unwrap(), stored);
            });
        }
    }
    assert!(landed > 0, "no liquidation landed");
}

fn transfers_of<'a>(
    e: &'a Env,
    user: &Address,
    entries: &[(Address, i128)],
) -> RequestTransfers<'a> {
    let mut market = Map::new(e);
    for (token, amount) in entries {
        market.set(token.clone(), *amount);
    }
    RequestTransfers::new(e, user.clone(), None, market.clone(), market, Map::new(e), None)
}

#[test]
fn prop_a_batch_opens_owing_nothing_and_holding_no_flash_borrow() {
    let e = Env::default();
    let user = Address::generate(&e);
    for referrer in [None, Some(Address::generate(&e))] {
        let transfers = RequestTransfers::new(
            &e,
            user.clone(),
            referrer,
            Map::new(&e),
            Map::new(&e),
            Map::new(&e),
            None,
        );
        assert!(transfers.market_transfers.is_empty() && transfers.user_transfers.is_empty());
        assert!(transfers.referrer_fee_transfers.is_empty());
        assert!(transfers.flash_borrow_request.is_none());
    }
}

fn merge_grid() {
    let e = Env::default();
    let user = Address::generate(&e);
    let (a, b) = (Address::generate(&e), Address::generate(&e));
    for (mine, theirs) in [(5, 7), (i128::MAX, 1), (-3, 3), (0, i128::MIN)] {
        let mut transfers = transfers_of(&e, &user, &[(a.clone(), mine), (b.clone(), 11)]);
        let other = transfers_of(&e, &user, &[(a.clone(), theirs)]);
        let outcome = transfers.merge(other);
        match mine.checked_add(theirs) {
            Some(sum) => {
                assert_eq!(outcome, Ok(()));
                assert_eq!(transfers.market_transfers.get(a.clone()), Some(sum));
                assert_eq!(transfers.user_transfers.get(a.clone()), Some(sum));
                assert_eq!(transfers.market_transfers.get(b.clone()), Some(11));
            }
            None => assert_eq!(outcome, Err(MCError::OverOrUnderflow)),
        }
    }
}

#[test]
fn prop_merging_registers_at_most_one_flash_borrow() {
    let e = Env::default();
    let (user, pool) = (Address::generate(&e), Address::generate(&e));
    let flash = |amount| Some(StandardRequest { amount, pool_address: pool.clone() });
    for (mine, theirs) in [(None, None), (flash(1), None), (None, flash(2)), (flash(1), flash(2))] {
        let had = (mine.is_some(), theirs.is_some());
        let mut transfers = transfers_of(&e, &user, &[]);
        transfers.flash_borrow_request = mine;
        let mut other = transfers_of(&e, &user, &[]);
        other.flash_borrow_request = theirs;
        let outcome = transfers.merge(other);
        match had {
            (true, true) => assert_eq!(outcome, Err(MCError::FlashBorrowAlreadyRegistered)),
            (false, false) => assert!(transfers.flash_borrow_request.is_none()),
            (true, false) => assert_eq!(transfers.flash_borrow_request.map(|r| r.amount), Some(1)),
            (false, true) => assert_eq!(transfers.flash_borrow_request.map(|r| r.amount), Some(2)),
        }
    }
}

/// A market whose USDC pool holds a lender's deposit, so a flash borrow has something to hand out.
fn funded_market<'a>() -> TestMarketFixture<'a> {
    let f = TestMarketFixture::new();
    f.contract_client.deposit(
        &ObligationKey::new(f.users[1].clone()),
        &f.usdc_pool_address,
        &(10 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    f
}

#[test]
fn prop_flushing_empties_the_transfers_and_keeps_the_flash_borrow() {
    let f = funded_market();
    let user = f.users[0].clone();
    f.e.as_contract(&f.contract_id, || {
        let reserved = storage::get_flash_reserved(&f.e, &f.usdc_pool_address);
        let before = Pool::try_get(&f.e, &f.usdc_pool_address).unwrap();
        let mut transfers = transfers_of(&f.e, &user, &[(f.usdc_token_address.clone(), 100)]);
        transfers.flash_borrow_request =
            Some(StandardRequest { amount: 9, pool_address: f.usdc_pool_address.clone() });
        assert_eq!(transfers.flush_transfers(&f.e), Ok(()));
        assert!(transfers.market_transfers.is_empty() && transfers.user_transfers.is_empty());
        assert!(transfers.referrer_fee_transfers.is_empty());
        assert_eq!(transfers.flash_borrow_request.map(|r| r.amount), Some(9));
        assert_eq!(storage::get_flash_reserved(&f.e, &f.usdc_pool_address), reserved);
        assert_eq!(Pool::try_get(&f.e, &f.usdc_pool_address).unwrap(), before);
    });
}

#[test]
fn prop_a_flash_borrow_reserves_its_amount_and_registers_itself() {
    let f = funded_market();
    let user = f.users[0].clone();
    f.e.as_contract(&f.contract_id, || {
        let request =
            |amount| StandardRequest { amount, pool_address: f.usdc_pool_address.clone() };
        let before = Pool::try_get(&f.e, &f.usdc_pool_address).unwrap();
        let other = storage::get_flash_reserved(&f.e, &f.gold_pool_address);
        let transfers = process_flash_borrow(&f.e, &user, request(1_000)).unwrap();
        assert_eq!(storage::get_flash_reserved(&f.e, &f.usdc_pool_address), 1_000);
        assert_eq!(storage::get_flash_reserved(&f.e, &f.gold_pool_address), other);
        assert_eq!(
            transfers.flash_borrow_request.map(|r| (r.amount, r.pool_address)),
            Some((1_000, f.usdc_pool_address.clone()))
        );
        assert!(transfers.market_transfers.is_empty() && transfers.user_transfers.is_empty());
        assert!(transfers.referrer_fee_transfers.is_empty());
        let after = Pool::try_get(&f.e, &f.usdc_pool_address).unwrap();
        assert_eq!(after, before);
        assert!(after.total_available >= 1_000);
        assert_eq!(
            process_flash_borrow(&f.e, &user, request(1)).err(),
            Some(MCError::FlashBorrowAlreadyRegistered)
        );
        assert_eq!(storage::get_flash_reserved(&f.e, &f.usdc_pool_address), 1_000);
    });
}

#[test]
fn prop_no_adjustment_takes_the_available_total_below_the_reservation() {
    let f = funded_market();
    f.e.as_contract(&f.contract_id, || {
        let pool = Pool::try_get(&f.e, &f.usdc_pool_address).unwrap();
        storage::set_flash_reserved(&f.e, &f.usdc_pool_address, pool.total_available / 2);
        let reserved = storage::get_flash_reserved(&f.e, &f.usdc_pool_address);
        let mut refused = 0;
        for delta in [-pool.total_available, -reserved, -reserved - 1, 0, 1, i128::MIN] {
            let mut adjusted = pool.clone();
            match adjusted.adjust_total_available(&f.e, delta) {
                Ok(()) => assert!(adjusted.total_available >= reserved),
                Err(_) => refused += 1,
            }
        }
        assert!(refused > 0, "no adjustment was refused, so the floor was never at stake");
    });
}

fn settle_a_flash_borrow() {
    let f = funded_market();
    let user = f.users[0].clone();
    f.e.as_contract(&f.contract_id, || {
        let mut pool = Pool::try_get(&f.e, &f.usdc_pool_address).unwrap();
        pool.config.fee_config.flash_loan_fee_bps = 70;
        storage::set_pool(&f.e, &f.usdc_pool_address, &pool);
        storage::set_flash_reserved(&f.e, &f.gold_pool_address, 300);
        storage::set_flash_reserved(&f.e, &f.btc_pool_address, 5);
        let transfers = process_flash_borrow(
            &f.e,
            &user,
            StandardRequest { amount: 100_000, pool_address: f.usdc_pool_address.clone() },
        )
        .unwrap();
        let pools = storage::get_all_pools(&f.e);
        let read =
            || pools.iter().map(|pool| Pool::try_get(&f.e, &pool).unwrap()).collect::<Vec<_>>();
        let before = read();
        let reserved = |pool: &Address| storage::get_flash_reserved(&f.e, pool);
        let reserved_before: Vec<i128> = pools.iter().map(|pool| reserved(&pool)).collect();
        assert_eq!(reserved(&f.usdc_pool_address), 100_000);
        assert_eq!(transfers.execute_transfers(&f.e), Ok(()));
        let after = read();
        assert_eq!(pools.len(), 3);
        for (pool, was) in pools.iter().zip(reserved_before) {
            let want = if pool == f.usdc_pool_address { 0 } else { was };
            assert_eq!(reserved(&pool), want, "a settlement moved another pool's reservation");
        }
        for (pool, (was, now)) in pools.iter().zip(before.into_iter().zip(after)) {
            let fee = if pool == f.usdc_pool_address { 700 } else { 0 };
            assert_eq!(now.operation_fees_sum - was.operation_fees_sum, fee);
            assert_eq!(
                Pool { operation_fees_sum: was.operation_fees_sum, ..now },
                was,
                "the settlement moved more than the settled pool's fee bucket"
            );
        }
    });
}

/// A borrower driven to bad debt on USDC, its cover recorded with the controlled fund as request 0:
/// one open request, as a claim pass sees it.
fn recorded_cover<'a>() -> (TestMarketFixture<'a>, ObligationKey) {
    let f = TestMarketFixture::new();
    let borrower = ObligationKey::new(f.users[0].clone());
    let lender = ObligationKey::new(f.users[1].clone());
    f.contract_client.set_take_rate_fees_beneficiaries(
        &f.usdc_pool_address,
        &soroban_sdk::map![&f.e, (f.insurance_fund.clone(), 10_000)],
    );
    f.contract_client.add_collateral(
        &borrower,
        &f.gold_pool_address,
        &DEFAULT_DEPOSIT_AMOUNT,
        &None,
    );
    f.contract_client.deposit(&lender, &f.usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    f.contract_client.borrow(&borrower, &f.usdc_pool_address, &i128::MAX, &None);
    f.pass_time(5 * 365 * 24 * 60 * 60);
    f.contract_client.refresh_pool(&f.usdc_pool_address);
    f.contract_client.distribute_all_pools_fees();
    let debt = crate::get_obligation_d_tokens_as_tokens(
        &f.e,
        &f.contract_client,
        &f.users[0],
        &f.usdc_pool_address,
    )
    .unwrap();
    f.contract_client.liquidate(
        &f.users[2],
        &borrower,
        &f.usdc_pool_address,
        &f.gold_pool_address,
        &(debt * 90 / 100 + 1),
        &DEFAULT_DEPOSIT_AMOUNT,
    );
    f.contract_client.issue_cover_bad_debt(&borrower);
    (f, borrower)
}

#[test]
fn prop_a_claim_pass_that_settles_nothing_writes_nothing() {
    let (f, borrower) = recorded_cover();
    let pool = f.contract_client.get_pool(&f.usdc_pool_address);
    let held = f.contract_client.get_user_obligation(&borrower);
    assert_eq!(held.insurance_fund_requests_ids.len(), 1, "no request was open");
    f.contract_client.claim_cover_bad_debt_results(&borrower);
    assert_eq!(f.contract_client.get_pool(&f.usdc_pool_address), pool);
    assert_eq!(f.contract_client.get_user_obligation(&borrower), held);
}

#[test]
fn prop_a_claim_pass_settles_exactly_the_request_it_marks_done() {
    for approved in [0, 1_000] {
        let (f, borrower) = recorded_cover();
        let before = f.contract_client.get_pool(&f.usdc_pool_address);
        let held = f.contract_client.get_user_obligation(&borrower);
        let owed = held.borrows.get(f.usdc_pool_address.clone()).unwrap();
        f.controlled_insurance_fund_client.mark_ready(&0, &approved);
        f.contract_client.claim_cover_bad_debt_results(&borrower);
        let after = f.contract_client.get_pool(&f.usdc_pool_address);
        let (debt, credit) = (
            before.total_borrowed - after.total_borrowed,
            after.total_available - before.total_available,
        );
        assert!(debt > 0, "nothing was written off");
        assert!(credit <= debt && credit >= debt.min(0));
        assert_eq!(after.total_d_tokens, before.total_d_tokens - owed.d_tokens);
        assert_eq!(after.bad_debt_request_count, before.bad_debt_request_count - 1);
        assert_eq!(after.bad_debt_lock_d, 0, "the last request settled and the lock stayed");
        assert_eq!(
            Pool {
                total_borrowed: before.total_borrowed,
                total_available: before.total_available,
                total_d_tokens: before.total_d_tokens,
                bad_debt_request_count: before.bad_debt_request_count,
                bad_debt_lock_d: before.bad_debt_lock_d,
                ..after
            },
            before,
            "a settlement moved another pool field"
        );
        let obligation = f.contract_client.try_get_user_obligation(&borrower);
        if let Ok(Ok(obligation)) = obligation {
            assert!(!obligation.borrows.contains_key(f.usdc_pool_address.clone()));
            assert_eq!(obligation.positions_count + 1, held.positions_count);
            assert_eq!(obligation.deposits, held.deposits);
        }
    }
}

#[test]
fn prop_settling_without_a_flash_borrow_writes_nothing() {
    let f = funded_market();
    let user = f.users[0].clone();
    f.e.as_contract(&f.contract_id, || {
        storage::set_flash_reserved(&f.e, &f.gold_pool_address, 5);
        let before = Pool::try_get(&f.e, &f.usdc_pool_address).unwrap();
        let transfers = transfers_of(&f.e, &user, &[(f.usdc_token_address.clone(), 100)]);
        assert_eq!(transfers.execute_transfers(&f.e), Ok(()));
        assert_eq!(Pool::try_get(&f.e, &f.usdc_pool_address).unwrap(), before);
        assert_eq!(storage::get_flash_reserved(&f.e, &f.gold_pool_address), 5);
    });
}

#[test]
fn prop_merging_adds_each_market_amount_into_its_token_or_refuses_the_overflow() {
    merge_grid();
}

#[test]
fn prop_merging_adds_each_user_amount_into_its_token_or_refuses_the_overflow() {
    merge_grid();
}

#[test]
fn prop_merging_adds_each_referrer_fee_into_its_token_or_refuses_the_overflow() {
    let e = Env::default();
    let user = Address::generate(&e);
    let token = Address::generate(&e);
    for (mine, theirs) in [(5, 7), (i128::MAX, 1)] {
        let mut transfers = transfers_of(&e, &user, &[]);
        transfers.referrer_fee_transfers.set(token.clone(), mine);
        let mut other = transfers_of(&e, &user, &[]);
        other.referrer_fee_transfers.set(token.clone(), theirs);
        match (transfers.merge(other), mine.checked_add(theirs)) {
            (Ok(()), Some(sum)) => {
                assert_eq!(transfers.referrer_fee_transfers.get(token.clone()), Some(sum))
            }
            (outcome, None) => assert_eq!(outcome, Err(MCError::OverOrUnderflow)),
            (outcome, sum) => panic!("{outcome:?} for {sum:?}"),
        }
    }
}

#[test]
fn prop_settling_a_flash_borrow_clears_its_reservation_and_no_other() {
    settle_a_flash_borrow();
}

#[test]
fn prop_settling_a_flash_borrow_moves_no_pool_total_but_the_fee_bucket() {
    settle_a_flash_borrow();
}

/// Pool totals, the borrower's positions, and the liquidator's shares and plain collateral, each
/// before and after one liquidation through the entry point.
type AroundALiquidation = ([i128; 4], [i128; 4], [i128; 3], [i128; 3], [i128; 2], [i128; 2]);

/// One liquidation through the entry point.
fn liquidated_through_the_entry_point() -> AroundALiquidation {
    let around = liquidated_at(20_000, false).expect("the liquidation refused");
    assert_ne!(around.2, around.3, "the liquidation moved nothing");
    around
}

/// One liquidation of `repay` through the entry point, the liquidator first holding a GOLD deposit
/// when `known`; `None` when it refused.
fn liquidated_at(repay: i128, known: bool) -> Option<AroundALiquidation> {
    liquidated_at_gold_price(repay, known, None)
}

/// `liquidated_at`, with GOLD repriced to `gold` (14 decimals) before the liquidation when given.
fn liquidated_at_gold_price(
    repay: i128,
    known: bool,
    gold: Option<i128>,
) -> Option<AroundALiquidation> {
    let (f, key) = liquidatable();
    if let Some(gold) = gold {
        f.oracle_client.set_price_stable(&soroban_sdk::vec![
            &f.e,
            gold,
            1_00000000000000,
            1_00000000000000
        ]);
    }
    let liquidator = f.users[2].clone();
    if known {
        f.contract_client.deposit(
            &ObligationKey::new(liquidator.clone()),
            &f.gold_pool_address,
            &DEFAULT_DEPOSIT_AMOUNT,
            &None,
        );
    }
    let totals = |f: &TestMarketFixture| {
        let (b, c) = (
            f.contract_client.get_pool(&f.usdc_pool_address),
            f.contract_client.get_pool(&f.gold_pool_address),
        );
        [
            b.total_available + b.total_borrowed,
            b.total_d_tokens,
            c.total_j_tokens,
            c.total_collateral,
        ]
    };
    let held = |f: &TestMarketFixture, who: &ObligationKey| {
        f.contract_client.try_get_user_obligation(who).ok().and_then(|r| r.ok()).map_or(
            [0; 3],
            |o| {
                [
                    o.deposits.get(f.gold_pool_address.clone()).map_or(0, |d| d.j_tokens),
                    o.deposits.get(f.gold_pool_address.clone()).map_or(0, |d| d.collateral),
                    o.borrows.get(f.usdc_pool_address.clone()).map_or(0, |b| b.d_tokens),
                ]
            },
        )
    };
    let liquidator_key = ObligationKey::new(liquidator.clone());
    let (pools_before, borrower_before, liquidator_before) =
        (totals(&f), held(&f, &key), held(&f, &liquidator_key));
    f.contract_client
        .try_liquidate(&liquidator, &key, &f.usdc_pool_address, &f.gold_pool_address, &repay, &0)
        .ok()?
        .ok()?;
    let (pools_after, borrower_after, liquidator_after) =
        (totals(&f), held(&f, &key), held(&f, &liquidator_key));
    Some((
        pools_before,
        pools_after,
        borrower_before,
        borrower_after,
        [liquidator_before[0], liquidator_before[1]],
        [liquidator_after[0], liquidator_after[1]],
    ))
}

/// The landed liquidations, over a grid of offers, in one part of the `*_unrolled` rules: seizing
/// shares (`shares`) or none and, unless `known` is `None`, with (`known`) or without the liquidator's
/// own deposit. Each goes to `check`; at least one must land in the part.
fn liquidations_in_part(shares: bool, known: Option<bool>, check: impl Fn(&AroundALiquidation)) {
    let mut met = 0;
    for with_deposit in [false, true] {
        if known.is_some_and(|known| known != with_deposit) {
            continue;
        }
        for repay in [500, 2_000, 20_000] {
            if let Some(around) = liquidated_at(repay, with_deposit)
                && (around.2[0] > around.3[0]) == shares
            {
                check(&around);
                met += 1;
            }
        }
    }
    assert!(met > 0, "no liquidation landed in this part");
}

/// The landed share seizures, over a grid of offers and two GOLD prices, with (`known`) or without the
/// liquidator's own deposit, taking the whole GOLD position (`whole`) or part. Each goes to `check`; at
/// least one must land in the part. The quarter-dollar price is there for the whole-position parts.
fn share_seizures_taking(whole: bool, known: bool, check: impl Fn(&AroundALiquidation)) {
    let mut met = 0;
    for (repay, gold) in [500, 2_000, 20_000, i64::MAX as i128]
        .into_iter()
        .flat_map(|repay| [(repay, None), (repay, Some(25_000_000_000_000))])
    {
        if let Some(around) = liquidated_at_gold_price(repay, known, gold)
            && around.2[0] > around.3[0]
            && (around.3[0] == 0 && around.3[1] == 0) == whole
        {
            check(&around);
            met += 1;
        }
    }
    assert!(met > 0, "no liquidation landed in this part");
}

fn moves_supply_shares(around: &AroundALiquidation) {
    let (
        pools_before,
        pools_after,
        borrower_before,
        borrower_after,
        liquidator_before,
        liquidator_after,
    ) = around;
    assert_eq!(pools_after[2], pools_before[2]);
    assert_eq!(borrower_before[0] - borrower_after[0], liquidator_after[0] - liquidator_before[0]);
}

fn repays_debt(around: &AroundALiquidation) {
    let (pools_before, pools_after, borrower_before, borrower_after, _, _) = around;
    assert_eq!(pools_after[0], pools_before[0]);
    assert_eq!(pools_before[1] - pools_after[1], borrower_before[2] - borrower_after[2]);
}

fn debits_collateral(around: &AroundALiquidation) {
    let (pools_before, pools_after, borrower_before, borrower_after, _, _) = around;
    assert_eq!(pools_before[3] - pools_after[3], borrower_before[1] - borrower_after[1]);
}

#[test]
fn prop_a_liquidation_moves_supply_shares_without_minting_or_burning_them_seizing_no_shares() {
    liquidations_in_part(false, None, moves_supply_shares);
}

#[test]
fn prop_a_liquidation_moves_supply_shares_without_minting_or_burning_them_seizing_shares_for_a_new_liquidator()
 {
    liquidations_in_part(true, Some(false), moves_supply_shares);
}

#[test]
fn prop_a_liquidation_moves_supply_shares_without_minting_or_burning_them_seizing_shares_for_a_known_liquidator()
 {
    liquidations_in_part(true, Some(true), moves_supply_shares);
}

#[test]
fn prop_a_liquidation_moves_supply_shares_without_minting_or_burning_them_seizing_the_whole_position_for_a_new_liquidator()
 {
    share_seizures_taking(true, false, moves_supply_shares);
}

#[test]
fn prop_a_liquidation_moves_supply_shares_without_minting_or_burning_them_seizing_part_of_the_position_for_a_new_liquidator()
 {
    share_seizures_taking(false, false, moves_supply_shares);
}

#[test]
fn prop_a_liquidation_moves_supply_shares_without_minting_or_burning_them_seizing_the_whole_position_for_a_known_liquidator()
 {
    share_seizures_taking(true, true, moves_supply_shares);
}

#[test]
fn prop_a_liquidation_moves_supply_shares_without_minting_or_burning_them_seizing_part_of_the_position_for_a_known_liquidator()
 {
    share_seizures_taking(false, true, moves_supply_shares);
}

#[test]
fn prop_a_liquidation_repays_debt_without_retiring_the_pools_value_seizing_no_shares() {
    liquidations_in_part(false, None, repays_debt);
}

#[test]
fn prop_a_liquidation_repays_debt_without_retiring_the_pools_value_seizing_shares_for_a_new_liquidator()
 {
    liquidations_in_part(true, Some(false), repays_debt);
}

#[test]
fn prop_a_liquidation_repays_debt_without_retiring_the_pools_value_seizing_shares_for_a_known_liquidator()
 {
    liquidations_in_part(true, Some(true), repays_debt);
}

#[test]
fn prop_a_liquidation_debits_the_collateral_pools_total_seizing_no_shares() {
    liquidations_in_part(false, None, debits_collateral);
}

#[test]
fn prop_a_liquidation_debits_the_collateral_pools_total_seizing_shares_for_a_new_liquidator() {
    liquidations_in_part(true, Some(false), debits_collateral);
}

#[test]
fn prop_a_liquidation_debits_the_collateral_pools_total_seizing_shares_for_a_known_liquidator() {
    liquidations_in_part(true, Some(true), debits_collateral);
}

#[test]
fn prop_a_liquidation_moves_supply_shares_without_minting_or_burning_them_unrolled() {
    let (
        pools_before,
        pools_after,
        borrower_before,
        borrower_after,
        liquidator_before,
        liquidator_after,
    ) = liquidated_through_the_entry_point();
    assert_eq!(pools_after[2], pools_before[2]);
    assert_eq!(borrower_before[0] - borrower_after[0], liquidator_after[0] - liquidator_before[0]);
}

#[test]
fn prop_a_liquidation_repays_debt_without_retiring_the_pools_value_unrolled() {
    let (pools_before, pools_after, borrower_before, borrower_after, _, _) =
        liquidated_through_the_entry_point();
    assert_eq!(pools_after[0], pools_before[0]);
    assert_eq!(pools_before[1] - pools_after[1], borrower_before[2] - borrower_after[2]);
}

#[test]
fn prop_a_liquidation_debits_the_collateral_pools_total_unrolled() {
    let (pools_before, pools_after, borrower_before, borrower_after, _, _) =
        liquidated_through_the_entry_point();
    assert_eq!(pools_before[3] - pools_after[3], borrower_before[1] - borrower_after[1]);
}

/// Runs `Obligation::liquidate` on the stored borrower over a grid of offers, handing each landed
/// result, with the positions and pools it ran on, to `check`.
fn landed_liquidations(
    check: impl Fn(&market::obligation::LiquidationResult, i128, &Pool, &Pool, &Obligation),
) {
    let (f, key) = liquidatable();
    let mut prices = oracle::Prices::new(&f.e);
    let mut landed = 0;
    for repay_amount in [1, 1_000, 10_000, 30_000, i64::MAX as i128] {
        f.e.as_contract(&f.contract_id, || {
            let borrow_pool = Pool::try_get(&f.e, &f.usdc_pool_address).unwrap();
            let collateral_pool = Pool::try_get(&f.e, &f.gold_pool_address).unwrap();
            let held = storage::get_obligation(&f.e, &key).unwrap();
            let mut obligation = held.clone();
            if let Ok(result) = obligation.liquidate(
                &f.e,
                &mut prices,
                &borrow_pool,
                &collateral_pool,
                repay_amount,
                0,
            ) {
                landed += 1;
                check(&result, repay_amount, &borrow_pool, &collateral_pool, &held);
            }
        });
    }
    assert!(landed > 0, "no liquidation landed");
}

#[test]
fn prop_the_liquidation_seizure_takes_no_more_than_the_position_holds() {
    landed_liquidations(|result, _, _, collateral_pool, held| {
        let position = held.deposits.get(collateral_pool.pool_address.clone()).unwrap();
        let shares_value = Pool::compute_tokens_from_shares_floor(
            &soroban_sdk::Env::default(),
            position.j_tokens,
            collateral_pool.total_j_tokens,
            collateral_pool.total_supply().unwrap(),
        )
        .unwrap();
        assert!(
            result.plain_collateral_seized + result.tokens_from_j_tokens_seized
                <= position.collateral + shares_value
        );
    });
}

#[test]
fn prop_the_liquidation_gate_writes_no_pool_and_no_obligation() {
    liquidate_writes_nothing();
}

/// **The health gate leaves every entry the contract holds**: natively it runs inside `Obligation::liquidate`, which
/// leaves them all at the offers of `liquidate_writes_nothing`. The price cache is not checked: natively the gate
/// prices the positions.
#[test]
fn prop_the_liquidation_gate_leaves_every_entry_and_an_empty_price_cache() {
    let (f, key) = liquidatable();
    let before = f.e.as_contract(&f.contract_id, || every_entry(&f.e));
    let mut landed = 0;
    for repay_amount in [1, 1_000, 10_000, 30_000, i64::MAX as i128] {
        for demanded in [0, 100, 5_000, 1_000_000] {
            f.e.as_contract(&f.contract_id, || {
                let borrow_pool = Pool::try_get(&f.e, &f.usdc_pool_address).unwrap();
                let collateral_pool = Pool::try_get(&f.e, &f.gold_pool_address).unwrap();
                let outcome = storage::get_obligation(&f.e, &key).unwrap().liquidate(
                    &f.e,
                    &mut oracle::Prices::new(&f.e),
                    &borrow_pool,
                    &collateral_pool,
                    repay_amount,
                    demanded,
                );
                landed += outcome.is_ok() as u32;
            });
        }
    }
    assert_eq!(f.e.as_contract(&f.contract_id, || every_entry(&f.e)), before);
    assert!(landed > 0, "no liquidation landed");
}
