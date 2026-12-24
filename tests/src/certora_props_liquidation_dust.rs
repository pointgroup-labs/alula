//! Native twins of the liquidation seizure facts (`liquidation_dust_rules.rs`, `modular_repayment_rules.rs`,
//! `modular_risk_rules.rs`) and the cover criterion (`cover_insolvency_rules.rs`, `modular_cover_rules.rs`).
//! Natively the conversions the prover summarizes are the originals.
#![cfg(test)]

use market::{
    constants::{
        BPS_FACTOR, DEFAULT_CLOSE_FACTOR_BPS, DEFAULT_INSOLVENCY_LTV_BPS,
        DEFAULT_MAX_LIQUIDATION_INCENTIVE_BPS,
    },
    error::MCError,
    obligation::{LiquidationResult, Obligation, ObligationKey},
    oracle,
    pool::Pool,
    processors::process_issue_cover_bad_debt,
    storage,
};
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::{Env, I256};

use crate::{
    TestMarketFixture,
    bad_debt::{ONE, lend_btc_and_usdc},
};

/// One dollar in the oracle's fourteen decimals, and the seven-decimal scale of every pool here.
const USD: i128 = 1_00000000000000;
const TOKEN_SCALE: i128 = 10_000_000;

/// A borrower owing `debt` USDC against `collateral` plain GOLD under a `cents` floor, opened at GOLD
/// price `gold` past the open-LTV gate, which deducts the floor. Nothing accrues: the debt is as borrowed.
fn borrower_at(
    f: &TestMarketFixture,
    cents: i128,
    gold: i128,
    collateral: i128,
    debt: i128,
) -> ObligationKey {
    f.set_min_collateral_value_cents(cents);
    lend_btc_and_usdc(f);
    set_gold_price(f, gold);
    let key = ObligationKey::new(f.users[0].clone());
    f.contract_client.add_collateral(&key, &f.gold_pool_address, &collateral, &None);
    f.contract_client.borrow(&key, &f.usdc_pool_address, &debt, &None);
    key
}

/// The same with GOLD at a dollar while the position is opened.
fn borrower(f: &TestMarketFixture, cents: i128, collateral: i128, debt: i128) -> ObligationKey {
    borrower_at(f, cents, USD, collateral, debt)
}

/// The GOLD price, with BTC and USDC at a dollar, in the oracle's own asset order.
fn set_gold_price(f: &TestMarketFixture, gold: i128) {
    f.oracle_client.set_price_stable(&soroban_sdk::vec![&f.e, gold, USD, USD]);
}

/// The dust floor as the contract scales it: cents of a dollar in the oracle's decimals.
fn floor_value(cents: i128) -> i128 {
    cents * (USD / 100)
}

fn value_floor(amount: i128, price: i128) -> i128 {
    amount * price / TOKEN_SCALE
}

fn value_ceil(amount: i128, price: i128) -> i128 {
    (amount * price + TOKEN_SCALE - 1) / TOKEN_SCALE
}

fn amount_floor(value: i128, price: i128) -> i128 {
    value * TOKEN_SCALE / price
}

fn amount_ceil(value: i128, price: i128) -> i128 {
    (value * TOKEN_SCALE + price - 1) / price
}

/// What `repaid` of a debt priced at `debt_price` buys of a collateral priced at `collateral_price`, at the
/// full incentive: the seizure's cap, floored at every step as the body floors it.
fn redeemed_with_incentive(repaid: i128, debt_price: i128, collateral_price: i128) -> i128 {
    amount_floor(value_floor(repaid, debt_price), collateral_price)
        * (BPS_FACTOR + DEFAULT_MAX_LIQUIDATION_INCENTIVE_BPS)
        / BPS_FACTOR
}

/// The repay a whole collateral position costs at the full incentive, ceiled at every step.
fn whole_position_repay(collateral: i128, collateral_price: i128, debt_price: i128) -> i128 {
    let discounted = (value_ceil(collateral, collateral_price) * BPS_FACTOR
        + BPS_FACTOR
        + DEFAULT_MAX_LIQUIDATION_INCENTIVE_BPS
        - 1)
        / (BPS_FACTOR + DEFAULT_MAX_LIQUIDATION_INCENTIVE_BPS);
    amount_ceil(discounted, debt_price)
}

/// Runs `Obligation::liquidate` on the stored borrower for each offer and hands every landed result to
/// `check` with what the position held and owed. Returns how many landed.
fn landed(
    f: &TestMarketFixture,
    key: &ObligationKey,
    offers: &[i128],
    mut check: impl FnMut(&LiquidationResult, i128, i128, i128),
) -> u32 {
    let mut count = 0;
    for &offered in offers {
        f.e.as_contract(&f.contract_id, || {
            let borrow_pool = Pool::try_get(&f.e, &f.usdc_pool_address).unwrap();
            let collateral_pool = Pool::try_get(&f.e, &f.gold_pool_address).unwrap();
            let held = storage::get_obligation(&f.e, key).unwrap();
            let deposit = held.deposits.get(f.gold_pool_address.clone()).unwrap();
            let collateral = deposit.collateral
                + collateral_pool
                    .compute_tokens_from_j_tokens_floor(&f.e, deposit.j_tokens)
                    .unwrap();
            let debt = borrow_pool
                .compute_tokens_from_d_tokens_ceil(
                    &f.e,
                    held.borrows.get(f.usdc_pool_address.clone()).unwrap().d_tokens,
                )
                .unwrap();
            let mut obligation = held.clone();
            let mut prices = oracle::Prices::new(&f.e);
            if let Ok(result) =
                obligation.liquidate(&f.e, &mut prices, &borrow_pool, &collateral_pool, offered, 0)
            {
                count += 1;
                check(&result, offered, collateral, debt);
            }
        });
    }
    count
}

/// The code `Obligation::liquidate` refuses `offered` with, or `None` where it lands.
fn refusal(f: &TestMarketFixture, key: &ObligationKey, offered: i128) -> Option<MCError> {
    f.e.as_contract(&f.contract_id, || {
        let borrow_pool = Pool::try_get(&f.e, &f.usdc_pool_address).unwrap();
        let collateral_pool = Pool::try_get(&f.e, &f.gold_pool_address).unwrap();
        let mut obligation = storage::get_obligation(&f.e, key).unwrap();
        let mut prices = oracle::Prices::new(&f.e);
        obligation.liquidate(&f.e, &mut prices, &borrow_pool, &collateral_pool, offered, 0).err()
    })
}

/// `Obligation::liquidate` of `offered` on the stored borrower: its outcome, what the position held and
/// owed, and whether the deposit position outlived it.
fn liquidation(
    f: &TestMarketFixture,
    key: &ObligationKey,
    offered: i128,
) -> (Result<LiquidationResult, MCError>, i128, i128, bool) {
    f.e.as_contract(&f.contract_id, || {
        let borrow_pool = Pool::try_get(&f.e, &f.usdc_pool_address).unwrap();
        let collateral_pool = Pool::try_get(&f.e, &f.gold_pool_address).unwrap();
        let mut obligation = storage::get_obligation(&f.e, key).unwrap();
        let deposit = obligation.deposits.get(f.gold_pool_address.clone()).unwrap();
        let collateral = deposit.collateral
            + collateral_pool.compute_tokens_from_j_tokens_floor(&f.e, deposit.j_tokens).unwrap();
        let debt = borrow_pool
            .compute_tokens_from_d_tokens_ceil(
                &f.e,
                obligation.borrows.get(f.usdc_pool_address.clone()).unwrap().d_tokens,
            )
            .unwrap();
        let mut prices = oracle::Prices::new(&f.e);
        let outcome =
            obligation.liquidate(&f.e, &mut prices, &borrow_pool, &collateral_pool, offered, 0);
        let kept = obligation.deposits.contains_key(f.gold_pool_address.clone());
        (outcome, collateral, debt, kept)
    })
}

fn seized(result: &LiquidationResult) -> i128 {
    result.plain_collateral_seized + result.tokens_from_j_tokens_seized
}

/// Whether the gate finds `debt_value` against `collateral_value` insolvent, at the default threshold.
fn insolvent(debt_value: i128, collateral_value: i128) -> bool {
    debt_value.fixed_div_ceil(collateral_value, BPS_FACTOR).unwrap() >= DEFAULT_INSOLVENCY_LTV_BPS
}

#[test]
fn prop_the_liquidation_seizure_takes_no_more_than_the_repaid_value_with_its_incentive() {
    let mut tight = 0;
    // (floor cents, GOLD at origination, GOLD collateral, USDC debt, GOLD at the liquidation)
    for (cents, opened_at, collateral, debt, gold) in [
        (1, USD, 10 * ONE, 5 * ONE, 60 * (USD / 100)),
        (500, USD, 10 * ONE, ONE, 45 * (USD / 100)),
        (500, 3 * USD, 12 * ONE, 6 * ONE, USD / 3),
    ] {
        let f = TestMarketFixture::new();
        let key = borrower_at(&f, cents, opened_at, collateral, debt);
        set_gold_price(&f, gold);
        let offers = [1, debt / 4, debt / 2, debt, 2 * debt];
        let count = landed(&f, &key, &offers, |result, _, collateral, _| {
            let seized = result.plain_collateral_seized + result.tokens_from_j_tokens_seized;
            let cap = redeemed_with_incentive(result.debt_repaid, USD, gold);
            assert!(seized <= cap, "seized {seized} over the cap {cap}");
            assert!(seized <= collateral);
            tight += (seized == cap) as u32;
        });
        assert!(count > 0, "no liquidation landed at {cents} cents");
    }
    assert!(tight > 0, "the incentive cap never bound, so the bound was never measured tight");
}

#[test]
fn prop_a_landed_liquidation_seizure_leaves_no_remainder_below_the_floor() {
    let mut both_left = 0;
    for (cents, opened_at, collateral, debt, gold) in [
        (1, USD, 10 * ONE, 5 * ONE, 60 * (USD / 100)),
        (100, USD, 10 * ONE, 5 * ONE, 60 * (USD / 100)),
        (500, 3 * USD, 12 * ONE, 6 * ONE, USD / 3),
    ] {
        let f = TestMarketFixture::new();
        let key = borrower_at(&f, cents, opened_at, collateral, debt);
        set_gold_price(&f, gold);
        let offers = [1, debt / 4, debt / 2, debt, 2 * debt];
        let count = landed(&f, &key, &offers, |result, _, collateral, debt| {
            let seized = result.plain_collateral_seized + result.tokens_from_j_tokens_seized;
            let (collateral_left, debt_left) = (collateral - seized, debt - result.debt_repaid);
            assert!(collateral_left >= 0 && debt_left >= 0);
            if collateral_left > 0 && debt_left > 0 {
                both_left += 1;
                assert!(value_floor(collateral_left, gold) >= floor_value(cents));
                assert!(value_ceil(debt_left, USD) >= floor_value(cents));
            }
        });
        assert!(count > 0, "no liquidation landed at {cents} cents");
    }
    assert!(both_left > 0, "no liquidation left both positions, so no remainder was measured");
}

#[test]
fn prop_a_seizure_that_would_leave_dust_refuses_with_its_own_code() {
    // $4.50 of GOLD against $1 under the $5 floor: a 10-stroop repay leaves both sides as dust.
    let f = TestMarketFixture::new();
    let key = borrower(&f, 500, 10 * ONE, ONE);
    set_gold_price(&f, 45 * (USD / 100));
    assert_eq!(refusal(&f, &key, 10), Some(MCError::LiquidationLeavesDust));
    // The whole debt leaves no debt behind, so it lands.
    assert_eq!(refusal(&f, &key, 2 * ONE), None);
    // Half of a $3 debt against $6.20 of GOLD leaves both sides as dust; the whole debt lands.
    let f = TestMarketFixture::new();
    let key = borrower(&f, 500, 20 * ONE, 3 * ONE);
    set_gold_price(&f, 31 * (USD / 100));
    assert_eq!(refusal(&f, &key, 3 * ONE / 2), Some(MCError::LiquidationLeavesDust));
    assert_eq!(refusal(&f, &key, 3 * ONE), None);
    // One dusty side suffices: $14.40 of GOLD against $16, insolvent; $10 leaves $3.40 and $6.
    let f = TestMarketFixture::new();
    let key = borrower_at(&f, 500, 3 * USD, 12 * ONE, 16 * ONE);
    set_gold_price(&f, 120 * (USD / 100));
    assert_eq!(refusal(&f, &key, 10 * ONE), Some(MCError::LiquidationLeavesDust));
    // $8 leaves $5.60 and $8, both over the floor.
    assert_eq!(refusal(&f, &key, 8 * ONE), None);
}

#[test]
fn prop_a_seizure_that_buys_a_small_position_whole_lands_as_priced() {
    // $4 of GOLD against $6 of debt, insolvent and under twice the $5 floor: either offer buys it whole.
    let f = TestMarketFixture::new();
    let key = borrower_at(&f, 500, 3 * USD, 12 * ONE, 6 * ONE);
    let gold = USD / 3;
    set_gold_price(&f, gold);
    for offered in [6 * ONE, 12 * ONE] {
        let (outcome, collateral, debt, kept) = liquidation(&f, &key, offered);
        assert!(insolvent(value_ceil(debt, USD), value_floor(collateral, gold)));
        let result = outcome.unwrap();
        assert_eq!(seized(&result), collateral);
        let whole = whole_position_repay(collateral, gold, USD);
        assert_eq!(result.debt_repaid, offered.min(debt).min(whole));
        assert!(result.debt_repaid < debt, "the repayment was never cut");
        assert!(!kept, "a position bought whole under a positive floor was not drained");
    }
}

#[test]
fn prop_a_seizure_that_clears_either_side_lands_as_priced() {
    // $20 of GOLD against $30, insolvent, over twice the floor: a $20 repay clears the collateral as offered.
    let f = TestMarketFixture::new();
    let key = borrower_at(&f, 500, 6 * USD, 10 * ONE, 30 * ONE);
    let gold = 2 * USD;
    set_gold_price(&f, gold);
    let (outcome, collateral, debt, kept) = liquidation(&f, &key, 20 * ONE);
    assert!(insolvent(value_ceil(debt, USD), value_floor(collateral, gold)));
    let result = outcome.unwrap();
    assert_eq!((seized(&result), result.debt_repaid, kept), (collateral, 20 * ONE, false));

    // No insolvent pair clears its debt with collateral left; this branch takes $4.50 against $1, solvent.
    let f = TestMarketFixture::new();
    let key = borrower(&f, 500, 10 * ONE, ONE);
    let gold = 45 * (USD / 100);
    set_gold_price(&f, gold);
    let (outcome, collateral, debt, kept) = liquidation(&f, &key, 2 * ONE);
    let result = outcome.unwrap();
    assert_eq!(result.debt_repaid, debt);
    assert_eq!(seized(&result), redeemed_with_incentive(debt, USD, gold));
    assert!(seized(&result) < collateral && kept);
}

#[test]
fn prop_a_seizure_leaving_both_sides_at_or_over_the_floor_lands_as_priced() {
    // $14.40 of GOLD against $16 of debt, insolvent: $8 leaves $5.60 of collateral and $8 of debt.
    let f = TestMarketFixture::new();
    let key = borrower_at(&f, 500, 3 * USD, 12 * ONE, 16 * ONE);
    let gold = 120 * (USD / 100);
    set_gold_price(&f, gold);
    let (outcome, collateral, debt, kept) = liquidation(&f, &key, 8 * ONE);
    assert!(insolvent(value_ceil(debt, USD), value_floor(collateral, gold)));
    let result = outcome.unwrap();
    assert_eq!(result.debt_repaid, 8 * ONE);
    assert_eq!(seized(&result), redeemed_with_incentive(8 * ONE, USD, gold));
    assert!(value_floor(collateral - seized(&result), gold) >= floor_value(500));
    assert!(value_ceil(debt - 8 * ONE, USD) >= floor_value(500));
    assert!(kept);
}

#[test]
fn prop_a_seizure_that_would_leave_collateral_dust_refuses_with_its_own_code() {
    // The same position: $10 would leave $3.40 of collateral, under the floor, and $6 of debt over it.
    let f = TestMarketFixture::new();
    let key = borrower_at(&f, 500, 3 * USD, 12 * ONE, 16 * ONE);
    let gold = 120 * (USD / 100);
    set_gold_price(&f, gold);
    let (outcome, collateral, debt, _) = liquidation(&f, &key, 10 * ONE);
    assert!(insolvent(value_ceil(debt, USD), value_floor(collateral, gold)));
    assert_eq!(outcome.err(), Some(MCError::LiquidationLeavesDust));
    let left = collateral - redeemed_with_incentive(10 * ONE, USD, gold);
    assert!(left > 0 && value_floor(left, gold) < floor_value(500));
    assert!(value_ceil(debt - 10 * ONE, USD) >= floor_value(500));
}

#[test]
fn prop_a_seizure_that_would_leave_only_debt_dust_refuses_with_its_own_code() {
    // $5.20 of GOLD against $5.15, insolvent: $0.17 leaves $5.013 of collateral but $4.98 of debt.
    let f = TestMarketFixture::new();
    let key = borrower_at(&f, 500, 3 * USD, 10 * ONE, 515 * ONE / 100);
    let gold = 52 * (USD / 100);
    set_gold_price(&f, gold);
    let offered = 17 * ONE / 100;
    let (outcome, collateral, debt, _) = liquidation(&f, &key, offered);
    assert!(insolvent(value_ceil(debt, USD), value_floor(collateral, gold)));
    assert_eq!(outcome.err(), Some(MCError::LiquidationLeavesDust));
    let left = collateral - redeemed_with_incentive(offered, USD, gold);
    assert!(value_floor(left, gold) >= floor_value(500));
    assert!(value_ceil(debt - offered, USD) < floor_value(500));
}

/// Which side, if either, puts the USDC/GOLD pair under twice the floor.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Regime {
    Large,
    SmallInCollateral,
    SmallInDebtAlone,
}

/// `borrower_at` with a BTC debt beside the USDC one: the obligation is insolvent where the USDC/GOLD pair
/// alone would not be, so the pair's regime and remainders are free of the gate's.
fn borrower_owing_btc_too(
    f: &TestMarketFixture,
    cents: i128,
    opened_at: i128,
    collateral: i128,
    debt: i128,
    btc: i128,
) -> ObligationKey {
    let key = borrower_at(f, cents, opened_at, collateral, debt);
    f.contract_client.borrow(&key, &f.btc_pool_address, &btc, &None);
    key
}

/// Liquidates `offered` USDC of the stored borrower (owing `btc` BTC beside it), then asserts the case the
/// both-sides parts take: insolvent, in `regime`, both sides left. Returns the outcome and the floored/ceiled
/// remainder values.
fn both_left_case(
    f: &TestMarketFixture,
    key: &ObligationKey,
    cents: i128,
    gold: i128,
    offered: i128,
    btc: i128,
    regime: Regime,
) -> (Result<LiquidationResult, MCError>, i128, i128) {
    let (outcome, collateral, debt, _) = liquidation(f, key, offered);
    assert!(insolvent(value_ceil(debt + btc, USD), value_floor(collateral, gold)));
    let twice = floor_value(2 * cents);
    let found = if value_floor(collateral, gold) < twice {
        Regime::SmallInCollateral
    } else if value_ceil(debt, USD) < twice {
        Regime::SmallInDebtAlone
    } else {
        Regime::Large
    };
    assert_eq!(found, regime);
    let seized = redeemed_with_incentive(offered, USD, gold);
    let (collateral_left, debt_left) = (collateral - seized, debt - offered);
    assert!(collateral_left > 0 && debt_left > 0);
    (outcome, value_floor(collateral_left, gold), value_ceil(debt_left, USD))
}

/// The seizure takes what the incentive cap gives and repays the whole offer.
fn lands_with_the_offer(outcome: Result<LiquidationResult, MCError>, offered: i128, gold: i128) {
    let result = outcome.unwrap();
    assert_eq!(result.debt_repaid, offered);
    assert_eq!(seized(&result), redeemed_with_incentive(offered, USD, gold));
}

#[test]
fn prop_a_large_seizure_leaving_both_sides_at_or_over_the_floor_lands_as_priced() {
    // $14.40 of GOLD against $16: $8 leaves $5.60 and $8.
    let f = TestMarketFixture::new();
    let key = borrower_at(&f, 500, 3 * USD, 12 * ONE, 16 * ONE);
    let gold = 120 * (USD / 100);
    set_gold_price(&f, gold);
    let (outcome, collateral_value, debt_value) =
        both_left_case(&f, &key, 500, gold, 8 * ONE, 0, Regime::Large);
    assert!(collateral_value >= floor_value(500) && debt_value >= floor_value(500));
    lands_with_the_offer(outcome, 8 * ONE, gold);
}

#[test]
fn prop_a_seizure_small_in_collateral_leaving_both_sides_at_or_over_the_floor_lands_as_priced() {
    // $9.90 of GOLD against $10.50: $1 leaves $8.80 and $9.50.
    let f = TestMarketFixture::new();
    let key = borrower_at(&f, 500, 3 * USD, 10 * ONE, 105 * ONE / 10);
    let gold = 99 * (USD / 100);
    set_gold_price(&f, gold);
    let (outcome, collateral_value, debt_value) =
        both_left_case(&f, &key, 500, gold, ONE, 0, Regime::SmallInCollateral);
    assert!(collateral_value >= floor_value(500) && debt_value >= floor_value(500));
    lands_with_the_offer(outcome, ONE, gold);
}

#[test]
fn prop_a_seizure_small_in_debt_alone_leaving_both_sides_at_or_over_the_floor_lands_as_priced() {
    // $10.05 of GOLD against $9.95, past the insolvency threshold: $1 leaves $8.95 of each.
    let f = TestMarketFixture::new();
    let key = borrower_at(&f, 500, 3 * USD, 10 * ONE, 995 * ONE / 100);
    let gold = 1005 * (USD / 1000);
    set_gold_price(&f, gold);
    let (outcome, collateral_value, debt_value) =
        both_left_case(&f, &key, 500, gold, ONE, 0, Regime::SmallInDebtAlone);
    assert!(collateral_value >= floor_value(500) && debt_value >= floor_value(500));
    lands_with_the_offer(outcome, ONE, gold);
}

#[test]
fn prop_a_large_seizure_that_would_leave_collateral_dust_refuses_with_its_own_code() {
    // $14.40 of GOLD against $16: $10 would leave $3.40 of collateral and $6 of debt.
    let f = TestMarketFixture::new();
    let key = borrower_at(&f, 500, 3 * USD, 12 * ONE, 16 * ONE);
    let gold = 120 * (USD / 100);
    set_gold_price(&f, gold);
    let (outcome, collateral_value, _) =
        both_left_case(&f, &key, 500, gold, 10 * ONE, 0, Regime::Large);
    assert!(collateral_value < floor_value(500));
    assert_eq!(outcome.err(), Some(MCError::LiquidationLeavesDust));
}

#[test]
fn prop_a_seizure_small_in_collateral_that_would_leave_collateral_dust_refuses_with_its_own_code() {
    // $9.90 of GOLD against $10.50: $4.50 would leave $4.95 of collateral and $6 of debt.
    let f = TestMarketFixture::new();
    let key = borrower_at(&f, 500, 3 * USD, 10 * ONE, 105 * ONE / 10);
    let gold = 99 * (USD / 100);
    set_gold_price(&f, gold);
    let (outcome, collateral_value, _) =
        both_left_case(&f, &key, 500, gold, 45 * ONE / 10, 0, Regime::SmallInCollateral);
    assert!(collateral_value < floor_value(500));
    assert_eq!(outcome.err(), Some(MCError::LiquidationLeavesDust));
}

#[test]
fn prop_a_seizure_small_in_debt_alone_that_would_leave_collateral_dust_refuses_with_its_own_code() {
    // $10.05 of GOLD against $9.95: $4.60 would leave $4.99 of collateral and $5.35 of debt.
    let f = TestMarketFixture::new();
    let key = borrower_at(&f, 500, 3 * USD, 10 * ONE, 995 * ONE / 100);
    let gold = 1005 * (USD / 1000);
    set_gold_price(&f, gold);
    let (outcome, collateral_value, _) =
        both_left_case(&f, &key, 500, gold, 46 * ONE / 10, 0, Regime::SmallInDebtAlone);
    assert!(collateral_value < floor_value(500));
    assert_eq!(outcome.err(), Some(MCError::LiquidationLeavesDust));
}

#[test]
fn prop_a_large_seizure_that_would_leave_only_debt_dust_refuses_with_its_own_code() {
    // $30 of GOLD against $12 of USDC and $19 of BTC: $8 of the USDC would leave $21.20 and $4.
    let f = TestMarketFixture::new();
    let key = borrower_owing_btc_too(&f, 500, 6 * USD, 10 * ONE, 12 * ONE, 19 * ONE);
    let gold = 3 * USD;
    set_gold_price(&f, gold);
    let (outcome, collateral_value, debt_value) =
        both_left_case(&f, &key, 500, gold, 8 * ONE, 19 * ONE, Regime::Large);
    assert!(collateral_value >= floor_value(500) && debt_value < floor_value(500));
    assert_eq!(outcome.err(), Some(MCError::LiquidationLeavesDust));
}

#[test]
fn prop_a_seizure_small_in_collateral_that_would_leave_only_debt_dust_refuses_with_its_own_code() {
    // $5.20 of GOLD against $5.15: $0.17 would leave $5.013 of collateral and $4.98 of debt.
    let f = TestMarketFixture::new();
    let key = borrower_at(&f, 500, 3 * USD, 10 * ONE, 515 * ONE / 100);
    let gold = 52 * (USD / 100);
    set_gold_price(&f, gold);
    let (outcome, collateral_value, debt_value) =
        both_left_case(&f, &key, 500, gold, 17 * ONE / 100, 0, Regime::SmallInCollateral);
    assert!(collateral_value >= floor_value(500) && debt_value < floor_value(500));
    assert_eq!(outcome.err(), Some(MCError::LiquidationLeavesDust));
}

#[test]
fn prop_a_seizure_small_in_debt_alone_that_would_leave_only_debt_dust_refuses_with_its_own_code() {
    // $20 of GOLD against $9 of USDC and $11 of BTC: $4.50 of the USDC would leave $15.05 and $4.50.
    let f = TestMarketFixture::new();
    let key = borrower_owing_btc_too(&f, 500, 3 * USD, 20 * ONE, 9 * ONE, 11 * ONE);
    let gold = USD;
    set_gold_price(&f, gold);
    let (outcome, collateral_value, debt_value) =
        both_left_case(&f, &key, 500, gold, 45 * ONE / 10, 11 * ONE, Regime::SmallInDebtAlone);
    assert!(collateral_value >= floor_value(500) && debt_value < floor_value(500));
    assert_eq!(outcome.err(), Some(MCError::LiquidationLeavesDust));
}

/// $4 of GOLD against $6 of debt, insolvent and under twice the $5 floor, bought whole by a $6 offer.
#[test]
fn witness_a_seizure_that_buys_a_small_position_whole_is_reachable() {
    let f = TestMarketFixture::new();
    let key = borrower_at(&f, 500, 3 * USD, 12 * ONE, 6 * ONE);
    let gold = USD / 3;
    set_gold_price(&f, gold);
    let (outcome, collateral, debt, kept) = liquidation(&f, &key, 6 * ONE);
    assert!(insolvent(value_ceil(debt, USD), value_floor(collateral, gold)));
    assert!(value_floor(collateral, gold) < floor_value(1000));
    let result = outcome.unwrap();
    assert_eq!(seized(&result), collateral);
    assert_eq!(result.debt_repaid, (6 * ONE).min(whole_position_repay(collateral, gold, USD)));
    assert!(!kept);
}

#[test]
fn prop_the_close_factor_binds_only_outside_the_small_position_regime() {
    // $7 of collateral against $6 of debt, unhealthy and solvent, and a repay over the close factor.
    let over_the_close_factor = 6 * ONE * (DEFAULT_CLOSE_FACTOR_BPS + 1) / BPS_FACTOR;

    // Outside the regime, at a zero floor, the close factor refuses it.
    let f = TestMarketFixture::new();
    let key = borrower(&f, 0, 10 * ONE, 6 * ONE);
    set_gold_price(&f, 70 * (USD / 100));
    assert_eq!(refusal(&f, &key, over_the_close_factor), Some(MCError::InvalidLiquidationInputs));

    // Inside it, where $7 is under twice the $5 floor, the close factor does not refuse the same repay.
    let f = TestMarketFixture::new();
    let key = borrower_at(&f, 500, 2 * USD, 10 * ONE, 6 * ONE);
    set_gold_price(&f, 70 * (USD / 100));
    assert_ne!(refusal(&f, &key, over_the_close_factor), Some(MCError::InvalidLiquidationInputs));
    // And the whole debt, far over the close factor, lands.
    assert_eq!(refusal(&f, &key, 6 * ONE), None);
}

#[test]
fn prop_a_whole_position_purchase_repays_no_more_than_the_position_is_worth() {
    // $4 of GOLD against $6 under the $5 floor goes whole at its discounted value; the rest is refunded.
    let f = TestMarketFixture::new();
    let key = borrower_at(&f, 500, 3 * USD, 12 * ONE, 6 * ONE);
    let gold = USD / 3;
    set_gold_price(&f, gold);
    let count = landed(&f, &key, &[2 * 6 * ONE], |result, offered, collateral, _| {
        let seized = result.plain_collateral_seized + result.tokens_from_j_tokens_seized;
        assert_eq!(seized, collateral, "the whole position was not bought");
        let whole = whole_position_repay(collateral, gold, USD);
        assert_eq!(result.debt_repaid, offered.min(whole));
        assert_eq!(result.amount_to_send_back, offered - result.debt_repaid);
        assert!(result.amount_to_send_back > 0, "nothing was refunded");
    });
    assert_eq!(count, 1);
}

/// $4 of GOLD against $6 of debt under the $5 floor, offered four amounts from just over the whole position's
/// repay to twice the debt; asserts that all four land and passes each result to `check`.
fn whole_purchases(check: impl FnMut(&LiquidationResult, i128, i128, i128)) {
    let f = TestMarketFixture::new();
    let key = borrower_at(&f, 500, 3 * USD, 12 * ONE, 6 * ONE);
    set_gold_price(&f, USD / 3);
    let offers = [4 * ONE, 5 * ONE, 6 * ONE, 12 * ONE];
    assert_eq!(landed(&f, &key, &offers, check), offers.len() as u32);
}

#[test]
fn prop_the_liquidation_seizure_never_raises_the_repayment() {
    whole_purchases(|result, offered, _, debt| assert!(result.debt_repaid <= offered.min(debt)));
}

#[test]
fn prop_the_liquidation_seizure_keeps_a_repayment_at_or_over_zero() {
    whole_purchases(|result, _, _, _| assert!(result.debt_repaid >= 0));
}

/// Offers five amounts from a stroop to twice the debt to three positions, where the incentive cap binds, the
/// floor guards and a small position goes whole; passes each landed result to `check`, asserts at least
/// one lands per position, and counts repayments under `min(offer, debt)`.
fn every_repayment(mut check: impl FnMut(&LiquidationResult, i128, i128)) -> u32 {
    let mut cut = 0;
    for (cents, opened_at, collateral, debt, gold) in [
        (1, USD, 10 * ONE, 5 * ONE, 60 * (USD / 100)),
        (500, USD, 10 * ONE, ONE, 45 * (USD / 100)),
        (500, 3 * USD, 12 * ONE, 6 * ONE, USD / 3),
    ] {
        let f = TestMarketFixture::new();
        let key = borrower_at(&f, cents, opened_at, collateral, debt);
        set_gold_price(&f, gold);
        let offers = [1, debt / 4, debt / 2, debt, 2 * debt];
        let count = landed(&f, &key, &offers, |result, offered, _, debt| {
            check(result, offered, debt);
            cut += (result.debt_repaid < offered.min(debt)) as u32;
        });
        assert!(count > 0, "no liquidation landed at {cents} cents");
    }
    cut
}

#[test]
fn prop_a_liquidation_repays_at_most_the_smaller_of_its_offer_and_the_debt() {
    let cut =
        every_repayment(|result, offered, debt| assert!(result.debt_repaid <= offered.min(debt)));
    assert!(cut > 0, "no repayment fell under the offer, so the bound was never met below it");
}

/// `the_liquidation_gate_answers_the_smaller_incentive_cap_of_its_pools`, read off the seizure the cap prices:
/// $14.40 of GOLD against $16, insolvent, repaid $8 with the two pools' caps in either order and equal.
#[test]
fn prop_the_liquidation_gate_answers_the_smaller_incentive_cap_of_its_pools() {
    let f = TestMarketFixture::new();
    let key = borrower_at(&f, 500, 3 * USD, 12 * ONE, 16 * ONE);
    let gold = 120 * (USD / 100);
    set_gold_price(&f, gold);
    let bought = amount_floor(value_floor(8 * ONE, USD), gold);
    for (borrow_cap, collateral_cap) in [(500, 1_500), (1_500, 500), (1_000, 1_000)] {
        let taken = f.e.as_contract(&f.contract_id, || {
            let mut borrow_pool = Pool::try_get(&f.e, &f.usdc_pool_address).unwrap();
            let mut collateral_pool = Pool::try_get(&f.e, &f.gold_pool_address).unwrap();
            borrow_pool.config.health_config.max_liquidation_incentive_bps = borrow_cap;
            collateral_pool.config.health_config.max_liquidation_incentive_bps = collateral_cap;
            let mut obligation = storage::get_obligation(&f.e, &key).unwrap();
            let mut prices = oracle::Prices::new(&f.e);
            seized(
                &obligation
                    .liquidate(&f.e, &mut prices, &borrow_pool, &collateral_pool, 8 * ONE, 0)
                    .unwrap(),
            )
        });
        let cap = borrow_cap.min(collateral_cap);
        assert_eq!(
            taken,
            bought * (BPS_FACTOR + cap) / BPS_FACTOR,
            "caps {borrow_cap}, {collateral_cap}"
        );
    }
}

/// **A seizure that drains a position takes all of it, and the deposit goes with it**: $4 of GOLD under the
/// $5 floor against $6 of debt, offered twice the debt.
#[test]
fn prop_the_liquidation_seizure_takes_all_of_a_drained_position() {
    let f = TestMarketFixture::new();
    let key = borrower_at(&f, 500, 3 * USD, 12 * ONE, 6 * ONE);
    set_gold_price(&f, USD / 3);
    f.e.as_contract(&f.contract_id, || {
        let borrow_pool = Pool::try_get(&f.e, &f.usdc_pool_address).unwrap();
        let collateral_pool = Pool::try_get(&f.e, &f.gold_pool_address).unwrap();
        let mut obligation = storage::get_obligation(&f.e, &key).unwrap();
        let held = obligation.deposits.get(f.gold_pool_address.clone()).unwrap().collateral;
        let mut prices = oracle::Prices::new(&f.e);
        let result = obligation
            .liquidate(&f.e, &mut prices, &borrow_pool, &collateral_pool, 12 * ONE, 0)
            .unwrap();
        assert_eq!(result.plain_collateral_seized + result.tokens_from_j_tokens_seized, held);
        assert!(!obligation.deposits.contains_key(f.gold_pool_address.clone()));
    });
}

#[test]
fn prop_the_liquidation_seizure_takes_all_of_a_drained_insolvent_position() {
    // $4 of GOLD against $6 of debt is insolvent, and bought whole.
    let f = TestMarketFixture::new();
    let key = borrower_at(&f, 500, 3 * USD, 12 * ONE, 6 * ONE);
    let gold = USD / 3;
    set_gold_price(&f, gold);
    let (outcome, collateral, debt, kept) = liquidation(&f, &key, 12 * ONE);
    assert!(insolvent(value_ceil(debt, USD), value_floor(collateral, gold)));
    assert_eq!(seized(&outcome.unwrap()), collateral);
    assert!(!kept);
}

#[test]
fn prop_the_liquidation_seizure_takes_all_of_a_drained_solvent_position() {
    // $4 of GOLD against $3.80 of debt is solvent, and small, so its whole debt buys it whole.
    let f = TestMarketFixture::new();
    let key = borrower_at(&f, 500, 3 * USD, 10 * ONE, 38 * ONE / 10);
    let gold = 40 * (USD / 100);
    set_gold_price(&f, gold);
    let (outcome, collateral, debt, kept) = liquidation(&f, &key, 38 * ONE / 10);
    assert!(!insolvent(value_ceil(debt, USD), value_floor(collateral, gold)));
    assert_eq!(seized(&outcome.unwrap()), collateral);
    assert!(!kept);
}

#[test]
fn prop_an_asset_amount_answers_alike_for_one_price_value_and_scale() {
    let f = TestMarketFixture::new();
    let mut answered = 0;
    f.e.as_contract(&f.contract_id, || {
        for value in [0, 1, 10_000_000, i64::MAX as i128] {
            for price in [1, USD, 3 * USD] {
                for decimals in [0, 7, 18] {
                    let (mut first, mut second) =
                        (oracle::Prices::new(&f.e), oracle::Prices::new(&f.e));
                    first.set(f.gold_pool_address.clone(), price);
                    second.set(f.btc_pool_address.clone(), price);
                    let one = oracle::get_asset_amount_floor(
                        &f.e,
                        &mut first,
                        value,
                        &f.gold_pool_address,
                        decimals,
                    );
                    let other = oracle::get_asset_amount_floor(
                        &f.e,
                        &mut second,
                        value,
                        &f.btc_pool_address,
                        decimals,
                    );
                    assert_eq!(one, other, "{value} at 10^{decimals} and price {price}");
                    answered += one.is_ok() as u32;
                }
            }
        }
    });
    assert!(answered > 0, "no conversion answered, so the arithmetic was never reached");
}

/// `redeemed_collateral_amount_with_max_incentive` over the conversion itself, for a repaid value at a
/// price the caller pins.
fn buys_with_incentive(f: &TestMarketFixture, price: i128, value: i128) -> i128 {
    let mut prices = oracle::Prices::new(&f.e);
    prices.set(f.gold_pool_address.clone(), price);
    oracle::get_asset_amount_floor(&f.e, &mut prices, value, &f.gold_pool_address, 7)
        .unwrap()
        .fixed_mul_floor(BPS_FACTOR + DEFAULT_MAX_LIQUIDATION_INCENTIVE_BPS, BPS_FACTOR)
        .unwrap()
}

/// Both ceiling conversions, like their floor twins, answer alike for one price, value and scale.
fn ceiling_conversions_answer_alike() {
    let f = TestMarketFixture::new();
    let mut answered = 0;
    f.e.as_contract(&f.contract_id, || {
        for value in [0, 1, 10_000_000, i64::MAX as i128] {
            for price in [1, USD, 3 * USD] {
                for decimals in [0, 7, 18] {
                    let (mut first, mut second) =
                        (oracle::Prices::new(&f.e), oracle::Prices::new(&f.e));
                    first.set(f.gold_pool_address.clone(), price);
                    second.set(f.btc_pool_address.clone(), price);
                    let valued = (
                        oracle::get_asset_value_ceil(
                            &f.e,
                            &mut first,
                            value,
                            &f.gold_pool_address,
                            decimals,
                        ),
                        oracle::get_asset_value_ceil(
                            &f.e,
                            &mut second,
                            value,
                            &f.btc_pool_address,
                            decimals,
                        ),
                    );
                    let converted = (
                        oracle::get_asset_amount_ceil(
                            &f.e,
                            &mut first,
                            value,
                            &f.gold_pool_address,
                            decimals,
                        ),
                        oracle::get_asset_amount_ceil(
                            &f.e,
                            &mut second,
                            value,
                            &f.btc_pool_address,
                            decimals,
                        ),
                    );
                    assert_eq!(valued.0, valued.1, "{value} at 10^{decimals} and price {price}");
                    assert_eq!(converted.0, converted.1);
                    answered += (valued.0.is_ok() && converted.0.is_ok()) as u32;
                }
            }
        }
    });
    assert!(answered > 0, "no conversion answered, so the arithmetic was never reached");
}

#[test]
fn prop_a_ceiling_valuation_answers_alike_for_one_price_amount_and_scale() {
    ceiling_conversions_answer_alike();
}

#[test]
fn prop_an_asset_amount_ceiling_answers_alike_for_one_price_value_and_scale() {
    ceiling_conversions_answer_alike();
}

#[test]
fn prop_splitting_a_repayment_never_buys_more_collateral_than_paying_it_at_once() {
    let f = TestMarketFixture::new();
    let mut measured = 0;
    f.e.as_contract(&f.contract_id, || {
        for price in [1, 3 * USD / 7, USD, 50 * USD] {
            for first in [0, 1, 7, 1_000_003, 10 * USD] {
                for second in [0, 1, 13, 999_983, 7 * USD] {
                    let (one, other, at_once) = (
                        buys_with_incentive(&f, price, first),
                        buys_with_incentive(&f, price, second),
                        buys_with_incentive(&f, price, first + second),
                    );
                    assert!(one + other <= at_once, "{first} + {second} at {price}");
                    measured += (one > 0 && other > 0) as u32;
                }
            }
        }
    });
    assert!(measured > 0, "no split bought anything, so superadditivity was never measured");
}

#[test]
fn prop_splitting_a_repayment_never_converts_to_more_collateral_than_converting_it_at_once() {
    let f = TestMarketFixture::new();
    let mut measured = 0;
    f.e.as_contract(&f.contract_id, || {
        let converts = |price: i128, value: i128| {
            let mut prices = oracle::Prices::new(&f.e);
            prices.set(f.gold_pool_address.clone(), price);
            oracle::get_asset_amount_floor(&f.e, &mut prices, value, &f.gold_pool_address, 7)
                .unwrap()
        };
        for price in [1, 3 * USD / 7, USD, 50 * USD] {
            for first in [0, 1, 7, 1_000_003, 10 * USD] {
                for second in [0, 1, 13, 999_983, 7 * USD] {
                    let (one, other) = (converts(price, first), converts(price, second));
                    assert!(one + other <= converts(price, first + second), "{first} + {second}");
                    measured += (one > 0 && other > 0) as u32;
                }
            }
        }
    });
    assert!(measured > 0, "no split converted to anything, so superadditivity was never measured");
}

#[test]
fn prop_splitting_a_repayment_never_adds_more_incentive_than_adding_it_at_once() {
    let amounts = [0i128, 1, 7, 9_999, 1_000_003, 10 * USD, i64::MAX as i128, i128::MAX / 30_000];
    let mut measured = 0;
    for bps in [0, 1, 999, DEFAULT_MAX_LIQUIDATION_INCENTIVE_BPS, BPS_FACTOR] {
        let floor = |amount: i128| amount.fixed_mul_floor(BPS_FACTOR + bps, BPS_FACTOR);
        for &one in &amounts {
            for &other in &amounts {
                let Some(sum) = one.checked_add(other) else { continue };
                for at_once in [sum, sum.saturating_add(1), sum.saturating_add(9_999)] {
                    if let (Some(a), Some(b), Some(c)) = (floor(one), floor(other), floor(at_once))
                    {
                        assert!(a + b <= c, "{one} + {other} <= {at_once} at {bps}");
                        measured += (a > 0 && b > 0) as u32;
                    }
                }
            }
        }
    }
    assert!(measured > 0, "no split floored to anything, so superadditivity was never measured");
}

#[test]
fn prop_a_short_factor_multiplies_a_difference_to_the_difference_of_its_products() {
    let e = Env::default();
    let values = [0i128, 1, 7, 9_999, i64::MAX as i128, 1 << 100, i128::MAX - 1];
    let mut measured = 0;
    for k in [0i128, 1, BPS_FACTOR, 2 * BPS_FACTOR, u32::MAX as i128] {
        let k = I256::from_i128(&e, k);
        for &a in &values {
            for &b in &values {
                for &c in &values {
                    let (a, b, c) =
                        (I256::from_i128(&e, a), I256::from_i128(&e, b), I256::from_i128(&e, c));
                    let d = c.sub(&a).sub(&b);
                    assert_eq!(c.mul(&k).sub(&a.mul(&k)).sub(&b.mul(&k)), d.mul(&k));
                    measured += 1;
                }
            }
        }
    }
    assert!(measured > 0);
}

#[test]
fn prop_two_parts_never_floor_past_their_bound_by_the_bps_factor() {
    let parts = [0i128, 1, 9_999, BPS_FACTOR, 10_001, 123_456_789, i64::MAX as i128, i128::MAX / 3];
    let mut measured = 0;
    for &x in &parts {
        for &y in &parts {
            let Some(sum) = x.checked_add(y) else { continue };
            for z in [sum, sum.saturating_add(1), sum.saturating_add(9_999)] {
                let (p, q, r) = (x / BPS_FACTOR, y / BPS_FACTOR, z / BPS_FACTOR);
                assert!(p + q <= r, "{x} + {y} <= {z}");
                measured += (p > 0 && q > 0) as u32;
            }
        }
    }
    assert!(measured > 0, "no part floored to anything, so the bound was never measured");
}

#[test]
fn prop_a_short_factor_multiplies_two_parts_to_at_most_their_bound() {
    let parts = [0i128, 1, 7, 9_999, i64::MAX as i128, 1 << 100, i128::MAX / 40_000];
    let mut measured = 0;
    for k in [0i128, 1, BPS_FACTOR, 2 * BPS_FACTOR, u32::MAX as i128] {
        for &a in &parts {
            for &b in &parts {
                let Some(sum) = a.checked_add(b) else { continue };
                for c in [sum, sum.saturating_add(1), sum.saturating_add(1 << 90)] {
                    if let (Some(x), Some(y), Some(z)) =
                        (a.checked_mul(k), b.checked_mul(k), c.checked_mul(k))
                    {
                        assert!(x <= z.wrapping_sub(y), "{a}·{k} + {b}·{k} <= {c}·{k}");
                        measured += (x > 0 && y > 0) as u32;
                    }
                }
            }
        }
    }
    assert!(measured > 0, "no two parts multiplied to anything, so the bound was never measured");
}

/// `split_converts_within`'s predicate, written without the fold, agrees with its `checked_add` form on a grid
/// spanning both signs and both `i128` bounds.
#[test]
fn prop_splitting_a_repayment_never_converts_to_more_collateral_without_the_fold() {
    let folded = |one: i128, other: i128, at_once: i128| {
        one.checked_add(other).is_some_and(|sum| sum <= at_once)
    };
    let unfolded = |one: i128, other: i128, at_once: i128| {
        if other > 0 && one > i128::MAX.wrapping_sub(other) {
            return false;
        }
        if other < 0 && one < i128::MIN.wrapping_sub(other) {
            return false;
        }
        one.wrapping_add(other) <= at_once
    };
    let values =
        [i128::MIN, i128::MIN + 1, -7, -1, 0, 1, 7, i64::MAX as i128, i128::MAX - 1, i128::MAX];
    let mut seen = 0;
    for &one in &values {
        for &other in &values {
            for &at_once in &values {
                assert_eq!(
                    folded(one, other, at_once),
                    unfolded(one, other, at_once),
                    "{one} {other} {at_once}"
                );
                seen += folded(one, other, at_once) as u32;
            }
        }
    }
    assert!(seen > 0);
}

#[test]
fn prop_a_price_a_map_holds_reads_back_as_itself() {
    let f = TestMarketFixture::new();
    for price in
        [0, 1, -1, 1 << 55, (1 << 55) + 1, -(1 << 56), i64::MAX as i128, i128::MAX, i128::MIN]
    {
        let mut prices = oracle::Prices::new(&f.e);
        prices.set(f.gold_pool_address.clone(), price);
        assert_eq!(prices.get(f.gold_pool_address.clone()), Some(price), "{price}");
    }
}

#[test]
fn prop_a_narrowed_value_widens_back_to_itself() {
    let e = Env::default();
    let pieces = [0u64, 1, 7, 1 << 55, u64::MAX >> 1, u64::MAX];
    let mut narrowed = 0;
    for &hi_hi in &[0i64, -1, 1, i64::MIN] {
        for &hi_lo in &pieces {
            for &lo_hi in &pieces {
                for &lo_lo in &pieces {
                    let v = I256::from_parts(&e, hi_hi, hi_lo, lo_hi, lo_lo);
                    if let Some(x) = v.to_i128() {
                        narrowed += 1;
                        assert_eq!(I256::from_i128(&e, x), v, "{hi_hi} {hi_lo} {lo_hi} {lo_lo}");
                    }
                }
            }
        }
    }
    assert!(narrowed > 0);
}

#[test]
fn prop_splitting_a_repayment_never_converts_to_negative_collateral() {
    let f = TestMarketFixture::new();
    let mut measured = 0;
    f.e.as_contract(&f.contract_id, || {
        for price in [1, 3 * USD / 7, USD, 50 * USD, i64::MAX as i128] {
            for value in [0, 1, 7, 999_983, 10 * USD, i64::MAX as i128] {
                let mut prices = oracle::Prices::new(&f.e);
                prices.set(f.gold_pool_address.clone(), price);
                let amount = oracle::get_asset_amount_floor(
                    &f.e,
                    &mut prices,
                    value,
                    &f.gold_pool_address,
                    7,
                );
                assert!(amount.as_ref().is_ok_and(|&a| a >= 0), "{value} at {price}: {amount:?}");
                measured += amount.is_ok_and(|a| a > 0) as u32;
            }
        }
    });
    assert!(measured > 0, "no value converted to anything, so the sign was never measured");
}

#[test]
fn prop_a_product_of_a_non_negative_integer_and_a_short_factor_is_never_negative() {
    let factors = [0i128, 1, 7, BPS_FACTOR, 2 * BPS_FACTOR, u32::MAX as i128];
    let amounts = [0i128, 1, 3, i64::MAX as i128, 1 << 100, i128::MAX / 20_000, i128::MAX];
    let mut fits = 0;
    for &a in &amounts {
        for &b in &factors {
            if let Some(x) = a.checked_mul(b) {
                fits += 1;
                assert!(x >= 0, "{a} * {b}");
            }
        }
    }
    assert!(fits > 0);
}

#[test]
fn prop_a_cover_is_refused_while_the_seizable_collateral_covers_the_debt() {
    let f = TestMarketFixture::new();
    let key = borrower(&f, 500, 10 * ONE, ONE);
    // $4.50 of GOLD covers the $1 debt; $0.90 falls short.
    for gold in [45 * (USD / 100), 9 * (USD / 100)] {
        set_gold_price(&f, gold);
        f.e.as_contract(&f.contract_id, || {
            let obligation = storage::get_obligation(&f.e, &key).unwrap();
            let pool = Pool::try_get(&f.e, &f.gold_pool_address).unwrap();
            let deposit = obligation.deposits.get(f.gold_pool_address.clone()).unwrap();
            let collateral = deposit.collateral
                + pool.compute_tokens_from_j_tokens_floor(&f.e, deposit.j_tokens).unwrap();
            let mut prices = oracle::Prices::new(&f.e);
            let seizable = oracle::get_asset_value_floor(
                &f.e,
                &mut prices,
                collateral,
                &pool.token_address,
                pool.token_decimals,
            )
            .unwrap();
            let debt = obligation.compute_debt_value(&f.e, &mut prices).unwrap();
            let outcome = obligation.require_insolvent(&f.e, &mut prices);
            assert_eq!(
                outcome == Err(MCError::BadDebtCoverageCriterionIsNotMet),
                seizable > 0 && seizable >= debt,
                "seizable {seizable} against debt {debt}"
            );
        });
    }

    // Collateral no close LTV backs is not seizable, so it does not keep the position from the fund.
    let mut config = f.contract_client.get_pool(&f.gold_pool_address).config;
    config.health_config.open_ltv_bps = 0;
    config.health_config.close_ltv_bps = 0;
    f.contract_client.queue_in_pool_set(&f.gold_pool_address, &config);
    f.pass_time(f.contract_client.get_global_state().update_in_queue_period);
    f.contract_client.apply_pool_set(&f.gold_pool_address);
    set_gold_price(&f, 45 * (USD / 100));
    f.e.as_contract(&f.contract_id, || {
        let obligation = storage::get_obligation(&f.e, &key).unwrap();
        let mut prices = oracle::Prices::new(&f.e);
        assert_eq!(obligation.require_insolvent(&f.e, &mut prices), Ok(()));
    });
}

/// `require_insolvent` on the stored borrower, with the seizable value and the debt value it compares.
fn cover(f: &TestMarketFixture, key: &ObligationKey) -> (i128, i128, Result<(), MCError>) {
    f.e.as_contract(&f.contract_id, || {
        let obligation = storage::get_obligation(&f.e, key).unwrap();
        let pool = Pool::try_get(&f.e, &f.gold_pool_address).unwrap();
        let deposit = obligation.deposits.get(f.gold_pool_address.clone()).unwrap();
        let collateral = deposit.collateral
            + pool.compute_tokens_from_j_tokens_floor(&f.e, deposit.j_tokens).unwrap();
        let mut prices = oracle::Prices::new(&f.e);
        let value = oracle::get_asset_value_floor(
            &f.e,
            &mut prices,
            collateral,
            &pool.token_address,
            pool.token_decimals,
        )
        .unwrap();
        let seizable = if pool.require_collateral_is_seizable().is_ok() { value } else { 0 };
        let debt = obligation.compute_debt_value(&f.e, &mut prices).unwrap();
        (seizable, debt, obligation.require_insolvent(&f.e, &mut prices))
    })
}

#[test]
fn prop_a_cover_is_refused_when_the_seizable_collateral_covers_the_debt() {
    // $4.50 of GOLD covers a $1 debt.
    let f = TestMarketFixture::new();
    let key = borrower(&f, 500, 10 * ONE, ONE);
    set_gold_price(&f, 45 * (USD / 100));
    let (seizable, debt, outcome) = cover(&f, &key);
    assert!(seizable > 0 && seizable >= debt);
    assert_eq!(outcome, Err(MCError::BadDebtCoverageCriterionIsNotMet));
}

#[test]
fn prop_a_cover_is_admitted_when_the_seizable_collateral_falls_short_of_the_debt() {
    // $0.90 of GOLD falls short of a $1 debt.
    let f = TestMarketFixture::new();
    let key = borrower(&f, 500, 10 * ONE, ONE);
    set_gold_price(&f, 9 * (USD / 100));
    let (seizable, debt, outcome) = cover(&f, &key);
    assert!(seizable > 0 && seizable < debt);
    assert_ne!(outcome, Err(MCError::BadDebtCoverageCriterionIsNotMet));
}

#[test]
fn prop_a_cover_is_admitted_when_the_seizable_collateral_is_worth_nothing() {
    // $4.50 of GOLD would cover a $1 debt, but no close LTV backs it, so nothing seizable is left.
    let f = TestMarketFixture::new();
    let key = borrower(&f, 500, 10 * ONE, ONE);
    let mut config = f.contract_client.get_pool(&f.gold_pool_address).config;
    config.health_config.open_ltv_bps = 0;
    config.health_config.close_ltv_bps = 0;
    f.contract_client.queue_in_pool_set(&f.gold_pool_address, &config);
    f.pass_time(f.contract_client.get_global_state().update_in_queue_period);
    f.contract_client.apply_pool_set(&f.gold_pool_address);
    set_gold_price(&f, 45 * (USD / 100));
    let (seizable, _, outcome) = cover(&f, &key);
    assert_eq!(seizable, 0);
    assert_ne!(outcome, Err(MCError::BadDebtCoverageCriterionIsNotMet));
}

/// The stored borrower's GOLD deposit as the cover criterion values it: its term at `BPS_FACTOR`, the debt the
/// criterion compares it with, and the criterion's answer.
fn criterion(f: &TestMarketFixture, key: &ObligationKey) -> (i128, i128, Result<(), MCError>) {
    f.e.as_contract(&f.contract_id, || {
        let obligation = storage::get_obligation(&f.e, key).unwrap();
        let pool = Pool::try_get(&f.e, &f.gold_pool_address).unwrap();
        let deposit = obligation.deposits.get(f.gold_pool_address.clone()).unwrap();
        let mut prices = oracle::Prices::new(&f.e);
        let term =
            Obligation::collateral_term(&f.e, &mut prices, &pool, &deposit, BPS_FACTOR).unwrap();
        let debt = obligation.compute_debt_value(&f.e, &mut prices).unwrap();
        (term, debt, obligation.require_insolvent(&f.e, &mut prices))
    })
}

#[test]
fn prop_the_cover_criterion_refuses_exactly_while_its_seizable_terms_cover_its_debt() {
    let f = TestMarketFixture::new();
    let key = borrower(&f, 500, 10 * ONE, ONE);
    // $4.50 of GOLD covers the $1 debt; $0.90 falls short.
    let mut refused = 0;
    for gold in [45 * (USD / 100), 9 * (USD / 100)] {
        set_gold_price(&f, gold);
        let (term, debt, outcome) = criterion(&f, &key);
        let refuses = outcome == Err(MCError::BadDebtCoverageCriterionIsNotMet);
        assert_eq!(refuses, term > 0 && term >= debt, "term {term} against debt {debt}");
        refused += refuses as u32;
    }
    assert_eq!(refused, 1, "the criterion did not answer both ways");

    // A pool no close LTV backs is skipped, though its term covers the debt.
    let mut config = f.contract_client.get_pool(&f.gold_pool_address).config;
    config.health_config.open_ltv_bps = 0;
    config.health_config.close_ltv_bps = 0;
    f.contract_client.queue_in_pool_set(&f.gold_pool_address, &config);
    f.pass_time(f.contract_client.get_global_state().update_in_queue_period);
    f.contract_client.apply_pool_set(&f.gold_pool_address);
    set_gold_price(&f, 45 * (USD / 100));
    let (term, debt, outcome) = criterion(&f, &key);
    assert!(term > 0 && term >= debt);
    assert_eq!(outcome, Ok(()));
}

#[test]
fn prop_a_seizable_deposit_is_worth_its_floored_value_to_the_cover_criterion() {
    let f = TestMarketFixture::new();
    let key = borrower(&f, 500, 10 * ONE, ONE);
    for gold in [45 * (USD / 100), 9 * (USD / 100), 3 * USD] {
        set_gold_price(&f, gold);
        f.e.as_contract(&f.contract_id, || {
            let obligation = storage::get_obligation(&f.e, &key).unwrap();
            let pool = Pool::try_get(&f.e, &f.gold_pool_address).unwrap();
            let deposit = obligation.deposits.get(f.gold_pool_address.clone()).unwrap();
            let tokens = deposit.collateral
                + pool.compute_tokens_from_j_tokens_floor(&f.e, deposit.j_tokens).unwrap();
            let mut prices = oracle::Prices::new(&f.e);
            let value = oracle::get_asset_value_floor(
                &f.e,
                &mut prices,
                tokens,
                &pool.token_address,
                pool.token_decimals,
            );
            assert_eq!(obligation.compute_collateral_value(&f.e, &mut prices), value);
            assert_eq!(
                Obligation::collateral_term(&f.e, &mut prices, &pool, &deposit, BPS_FACTOR),
                value
            );
        });
    }
}

#[test]
fn prop_a_seizable_deposit_is_worth_little_enough_to_scale_by_the_bps_factor() {
    let f = TestMarketFixture::new();
    let key = borrower(&f, 500, 10 * ONE, ONE);
    for gold in [45 * (USD / 100), 9 * (USD / 100), 3 * USD] {
        set_gold_price(&f, gold);
        f.e.as_contract(&f.contract_id, || {
            let obligation = storage::get_obligation(&f.e, &key).unwrap();
            let pool = Pool::try_get(&f.e, &f.gold_pool_address).unwrap();
            let deposit = obligation.deposits.get(f.gold_pool_address.clone()).unwrap();
            let tokens = deposit.collateral
                + pool.compute_tokens_from_j_tokens_floor(&f.e, deposit.j_tokens).unwrap();
            let value = oracle::get_asset_value_floor(
                &f.e,
                &mut oracle::Prices::new(&f.e),
                tokens,
                &pool.token_address,
                pool.token_decimals,
            )
            .unwrap();
            assert!((0..=i128::MAX / BPS_FACTOR).contains(&value), "value {value}");
            assert!(value.checked_mul(BPS_FACTOR).is_some());
        });
    }
}

#[test]
fn prop_a_seeded_pool_reads_back_what_the_cover_criterion_reads() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let mut pool = Pool::try_get(&f.e, &f.gold_pool_address).unwrap();
        pool.total_available = i64::MAX as i128;
        pool.total_borrowed = 7;
        pool.take_rate_fees_sum = 3;
        pool.total_j_tokens = i64::MAX as i128;
        pool.total_d_tokens = 1;
        storage::set_pool(&f.e, &pool.pool_address, &pool);
        assert_eq!(Pool::try_get(&f.e, &pool.pool_address), Ok(pool));
    });
}

#[test]
fn prop_a_floored_valuation_at_a_banded_price_is_at_most_the_amount_times_the_band() {
    const BAND: i128 = 10_000_000;
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let token = f.gold_pool_address.clone();
        let mut answered = 0;
        for price in [1, 7_777, BAND] {
            for amount in [0, 1, 10 * ONE, i64::MAX as i128 * 3, i128::MAX / BAND] {
                for decimals in [0, 7, 18, 38] {
                    let mut prices = oracle::Prices::new(&f.e);
                    prices.set(token.clone(), price);
                    let value =
                        oracle::get_asset_value_floor(&f.e, &mut prices, amount, &token, decimals);
                    if let Ok(value) = value {
                        assert!(
                            0 <= value && value <= amount * BAND,
                            "{amount} at {price}: {value}"
                        );
                        answered += 1;
                    }
                }
            }
        }
        assert!(answered > 0, "no valuation answered");
    });
}

#[test]
fn prop_a_cover_answers_its_criterions_refusal_before_any_write_of_its_own() {
    // $4.50 of GOLD, under the $5 floor so no deposit is liquidatable, still covers a $1 debt.
    let f = TestMarketFixture::new();
    let key = borrower(&f, 500, 10 * ONE, ONE);
    set_gold_price(&f, 45 * (USD / 100));
    f.e.as_contract(&f.contract_id, || {
        let before = storage::get_obligation(&f.e, &key).unwrap();
        let mut prices = oracle::Prices::new(&f.e);
        assert_eq!(before.require_borrow_exists(), Ok(()));
        assert_eq!(before.require_no_liquidatable_collateral_exists(&f.e, &mut prices), Ok(()));
        assert_eq!(
            before.require_insolvent(&f.e, &mut prices),
            Err(MCError::BadDebtCoverageCriterionIsNotMet)
        );

        assert_eq!(
            process_issue_cover_bad_debt(&f.e, key.clone()),
            Err(MCError::BadDebtCoverageCriterionIsNotMet)
        );
        assert_eq!(storage::get_obligation(&f.e, &key).unwrap(), before);
    });
}
