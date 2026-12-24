//! Native twins of the `certora-modular` build's money rules (`modular_money_rules.rs`). Natively the
//! summarized functions are the originals, so these run the code each fact is about.
#![cfg(test)]

use market::{
    constants::BPS_FACTOR,
    error::MCError,
    obligation::{
        DepositPosition, Obligation, original_operation_fees, original_withdraw_scarcity_fee_bps,
    },
    pool::{Pool, PoolConfig},
};
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::{
    Address, Env, String as SorobanString,
    testutils::{Address as _, Ledger as _},
};

use crate::TestMarketFixture;

const SHARES_BOUND: i128 = i64::MAX as i128;
const TOKENS_BOUND: i128 = u64::MAX as i128;

fn quotient(a: i128, b: i128, z: i128, ceil: bool) -> Option<i128> {
    let product = a.checked_mul(b)?;
    let q = product / z;
    Some(if ceil && product % z != 0 { q + 1 } else { q })
}

fn shares() -> [i128; 8] {
    [1, 2, 3, 7, 1_000, 10_000_001, SHARES_BOUND, i128::MAX / 3]
}

fn tokens() -> [i128; 9] {
    [1, 2, 3, 7, 1_000, 10_000_001, SHARES_BOUND, TOKENS_BOUND, i128::MAX / 5]
}

/// Each held share count and the pool it is priced in, with the product's fit.
fn holdings(check: impl Fn(i128, i128, i128, Option<i128>, Option<i128>)) {
    for shares in shares() {
        for total_shares in self::shares().into_iter().filter(|t| *t >= shares) {
            for total_tokens in [0].into_iter().chain(tokens()) {
                let (floor, ceil) = (
                    quotient(shares, total_tokens, total_shares, false),
                    quotient(shares, total_tokens, total_shares, true),
                );
                check(shares, total_shares, total_tokens, floor, ceil);
            }
        }
    }
}

#[test]
fn prop_a_held_share_count_is_worth_its_floor_quotient_where_the_product_fits() {
    let e = Env::default();
    holdings(|shares, total_shares, total_tokens, floor, _| {
        if let Some(floor) = floor {
            assert_eq!(
                Pool::original_tokens_from_shares_floor(&e, shares, total_shares, total_tokens),
                Ok(floor)
            );
        }
    });
}

#[test]
fn prop_a_held_share_count_is_worth_its_ceiling_quotient_where_the_product_fits() {
    let e = Env::default();
    holdings(|shares, total_shares, total_tokens, _, ceil| {
        if let Some(ceil) = ceil {
            assert_eq!(
                Pool::original_tokens_from_shares_ceil(&e, shares, total_shares, total_tokens),
                Ok(ceil)
            );
        }
    });
}

#[test]
fn prop_a_held_share_count_past_the_product_bound_is_worth_at_most_the_pool() {
    let overflowed = std::cell::Cell::new(0);
    holdings(|shares, total_shares, total_tokens, floor, _| {
        if floor.is_none() {
            let e = Env::default();
            for value in [
                Pool::original_tokens_from_shares_floor(&e, shares, total_shares, total_tokens),
                Pool::original_tokens_from_shares_ceil(&e, shares, total_shares, total_tokens),
            ] {
                assert!(value.is_ok_and(|value| 0 <= value && value <= total_tokens));
            }
            overflowed.set(overflowed.get() + 1);
        }
    });
    assert!(overflowed.get() > 0, "no product overflowed, so the fallback never ran");
}

fn past_the_product_bound(
    convert: fn(&Env, i128, i128, i128) -> Result<i128, MCError>,
) -> std::cell::Cell<u32> {
    let overflowed = std::cell::Cell::new(0);
    holdings(|shares, total_shares, total_tokens, floor, _| {
        if floor.is_none() {
            let value = convert(&Env::default(), shares, total_shares, total_tokens);
            assert!(value.is_ok_and(|value| 0 <= value && value <= total_tokens));
            overflowed.set(overflowed.get() + 1);
        }
    });
    overflowed
}

#[test]
fn prop_a_held_share_count_past_the_product_bound_is_worth_at_most_the_pool_rounding_down() {
    let overflowed = past_the_product_bound(Pool::original_tokens_from_shares_floor);
    assert!(overflowed.get() > 0, "no product overflowed, so the fallback never ran");
}

#[test]
fn prop_a_held_share_count_past_the_product_bound_is_worth_at_most_the_pool_rounding_up() {
    let overflowed = past_the_product_bound(Pool::original_tokens_from_shares_ceil);
    assert!(overflowed.get() > 0, "no product overflowed, so the fallback never ran");
}

#[test]
fn prop_an_amount_buys_its_floor_quotient_of_shares_or_overflows() {
    for tokens in tokens() {
        for total_shares in shares() {
            for total_tokens in self::tokens() {
                assert_eq!(
                    Pool::original_shares_from_tokens_floor(tokens, total_shares, total_tokens),
                    quotient(total_shares, tokens, total_tokens, false)
                        .ok_or(MCError::OverOrUnderflow),
                    "{tokens} against {total_shares}/{total_tokens}"
                );
            }
        }
    }
}

#[test]
fn prop_an_amount_costs_its_ceiling_quotient_of_shares_or_overflows() {
    for tokens in tokens() {
        for total_shares in shares() {
            for total_tokens in self::tokens() {
                assert_eq!(
                    Pool::original_shares_from_tokens_ceil(tokens, total_shares, total_tokens),
                    quotient(total_shares, tokens, total_tokens, true)
                        .ok_or(MCError::OverOrUnderflow),
                    "{tokens} against {total_shares}/{total_tokens}"
                );
            }
        }
    }
}

#[test]
fn prop_a_negative_amount_buys_a_negative_floor_count_of_shares_or_overflows() {
    for tokens in [i128::MIN, -i128::MAX / 3, -10_000_001, -7, -1] {
        for total_shares in shares() {
            for total_tokens in self::tokens() {
                let floor =
                    Pool::original_shares_from_tokens_floor(tokens, total_shares, total_tokens);
                assert!(
                    matches!(floor, Ok(shares) if shares < 0)
                        || floor == Err(MCError::OverOrUnderflow),
                    "{tokens} against {total_shares}/{total_tokens}: {floor:?}"
                );
            }
        }
    }
}

#[test]
fn prop_pricing_against_shares_backed_by_nothing_is_an_overflow() {
    for tokens in [-7, -1, 1, 1_000, i128::MAX] {
        for total_shares in [i128::MIN, -3, 1, 1_000, i128::MAX] {
            assert_eq!(
                Pool::original_shares_from_tokens_floor(tokens, total_shares, 0),
                Err(MCError::OverOrUnderflow)
            );
            assert_eq!(
                Pool::original_shares_from_tokens_ceil(tokens, total_shares, 0),
                Err(MCError::OverOrUnderflow)
            );
        }
    }
}

pub(crate) const NOW: u64 = 1_000_000;

fn pool_shape(e: &Env, address: &Address) -> Pool {
    Pool {
        pool_address: address.clone(),
        token_address: address.clone(),
        token_symbol: SorobanString::from_str(e, "S"),
        token_decimals: 7,
        total_borrowed: 0,
        total_d_tokens: 0,
        total_j_tokens: 0,
        total_available: 0,
        total_collateral: 0,
        name: SorobanString::from_str(e, "N"),
        config: PoolConfig::default(),
        last_accrual_timestamp: NOW,
        borrow_apr_bps: 0,
        supply_apr_bps: 0,
        operation_fees_sum: 0,
        take_rate_fees_sum: 0,
        interest_rate_modifier_bps: 0,
        farm_supply: None,
        farm_debt: None,
        bad_debt_lock_d: 0,
        bad_debt_request_count: 0,
    }
}

/// Pools across the brake's settings, and cash, debt and fee buckets around its limits.
pub(crate) fn scarcity_pools(e: &Env) -> Vec<Pool> {
    let address = Address::generate(e);
    let mut out = Vec::new();
    for (available, borrowed, take) in
        [(0, 0, 0), (1_000, 9_000, 0), (5_000, 5_000, 100), (10, 0, 20), (100, 1_000, 200)]
    {
        for limit in [0, 5_000, 9_000, BPS_FACTOR] {
            for scarcity_limit in [0, 5_000, BPS_FACTOR] {
                for (cooldown, max_fee) in [(0, 0), (0, 500), (3_600, 500)] {
                    let mut pool = Pool {
                        total_available: available,
                        total_borrowed: borrowed,
                        take_rate_fees_sum: take,
                        total_j_tokens: available + borrowed,
                        ..pool_shape(e, &address)
                    };
                    let health = &mut pool.config.health_config;
                    health.utilization_ratio_limit_bps = limit;
                    health.withdraw_scarcity_limit_bps = scarcity_limit;
                    health.withdraw_scarcity_cooldown_s = cooldown;
                    pool.config.fee_config.withdraw_max_scarcity_fee_bps = max_fee;
                    out.push(pool);
                }
            }
        }
    }
    out
}

pub(crate) fn stamped(last_scarcity_withdraw_ts: u64) -> DepositPosition {
    DepositPosition {
        j_tokens: 10,
        collateral: 0,
        originally_deposited: 0,
        last_scarcity_withdraw_ts,
    }
}

fn scarcity_grid(check: impl Fn(&Env, &Pool, i128, &DepositPosition, Result<u32, MCError>)) {
    let e = Env::default();
    e.ledger().set_timestamp(NOW);
    for pool in scarcity_pools(&e) {
        for decrease in [0, 1, 500, 1_000, 5_000, 10_000] {
            for stamp in [0, NOW - 10, NOW + 10] {
                let position = stamped(stamp);
                let outcome = original_withdraw_scarcity_fee_bps(&e, &pool, decrease, &position);
                check(&e, &pool, decrease, &position, outcome);
            }
        }
    }
}

#[test]
fn prop_the_scarcity_fee_refuses_only_with_its_codes() {
    let refused = std::cell::Cell::new(0);
    scarcity_grid(|_, _, _, _, outcome| {
        if let Err(code) = outcome {
            assert!(matches!(
                code,
                MCError::WithdrawScarcityOverLimit
                    | MCError::ScarcityCooldownPeriod
                    | MCError::OverOrUnderflow
            ));
            refused.set(refused.get() + 1);
        }
    });
    assert!(refused.get() > 0, "the brake never refused, so its codes were never at stake");
}

#[test]
fn prop_an_empty_pool_or_a_zero_maximum_charges_no_scarcity_fee() {
    let charged = std::cell::Cell::new(0);
    scarcity_grid(|_, pool, _, _, outcome| {
        if pool.total_supply() == Ok(0) {
            assert_eq!(outcome, Ok(0));
        }
        if pool.config.fee_config.withdraw_max_scarcity_fee_bps == 0 {
            assert_eq!(outcome.unwrap_or(0), 0);
        } else if outcome.is_ok_and(|fee| fee > 0) {
            charged.set(charged.get() + 1);
        }
    });
    assert!(charged.get() > 0, "no fee was ever charged, so the zero maximum decided nothing");
}

fn covered(pool: &Pool, decrease: i128) -> bool {
    0 <= decrease && pool.total_available().is_ok_and(|available| decrease <= available)
}

#[test]
fn prop_a_whole_liquidity_allowance_is_never_over_the_limit_for_a_covered_withdrawal() {
    let (cases, unmet) = (std::cell::Cell::new(0), std::cell::Cell::new(0));
    scarcity_grid(|_, pool, decrease, _, outcome| {
        let whole = pool.config.health_config.withdraw_scarcity_limit_bps == BPS_FACTOR;
        if !(whole && covered(pool, decrease)) {
            return;
        }
        assert!(outcome != Err(MCError::WithdrawScarcityOverLimit));
        cases.set(cases.get() + 1);
        if pool.take_rate_fees_sum > pool.total_available && pool.total_supply() != Ok(0) {
            unmet.set(unmet.get() + 1);
        }
    });
    assert!(cases.get() > 0 && unmet.get() > 0);
}

#[test]
fn prop_a_cooldown_of_zero_never_holds_a_withdrawal_back() {
    let cases = std::cell::Cell::new(0);
    scarcity_grid(|e, pool, _, position, outcome| {
        let zero = pool.config.health_config.withdraw_scarcity_cooldown_s == 0;
        if zero && position.last_scarcity_withdraw_ts <= e.ledger().timestamp() {
            assert!(outcome != Err(MCError::ScarcityCooldownPeriod));
            cases.set(cases.get() + 1);
        }
    });
    assert!(cases.get() > 0);
}

#[test]
fn prop_the_scarcity_fee_never_overflows_on_a_covered_withdrawal() {
    let cases = std::cell::Cell::new(0);
    scarcity_grid(|_, pool, decrease, _, outcome| {
        let health = &pool.config.health_config;
        let limits = (0..=BPS_FACTOR).contains(&health.utilization_ratio_limit_bps)
            && (0..=BPS_FACTOR).contains(&health.withdraw_scarcity_limit_bps);
        if limits && covered(pool, decrease) {
            assert!(outcome != Err(MCError::OverOrUnderflow));
            cases.set(cases.get() + 1);
        }
    });
    assert!(cases.get() > 0);
}

fn lender(e: &Env, pool: &Pool, j_tokens: i128, collateral: i128) -> Obligation {
    let mut obligation = Obligation::new(e);
    obligation.deposits.set(
        pool.pool_address.clone(),
        DepositPosition {
            j_tokens,
            collateral,
            originally_deposited: 3,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation.positions_count = 1;
    obligation
}

fn in_contract(test: impl FnOnce(&Env)) {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.ledger().set_timestamp(NOW);
    e.as_contract(&contract_id, || test(&e));
}

pub(crate) fn brake_headroom(pool: &Pool) -> i128 {
    let limit = pool.config.health_config.utilization_ratio_limit_bps;
    let supply = pool.total_supply().unwrap();
    if pool.compute_utilization_ratio_bps().unwrap() <= limit && limit > 0 {
        supply - pool.total_borrowed.fixed_div_ceil(limit, BPS_FACTOR).unwrap()
    } else {
        0
    }
}

pub(crate) fn brake_allowance(pool: &Pool) -> i128 {
    let supply = pool.total_supply().unwrap();
    let at_threshold = supply - brake_headroom(pool) - pool.total_borrowed;
    brake_headroom(pool)
        + at_threshold
            .fixed_mul_floor(pool.config.health_config.withdraw_scarcity_limit_bps, BPS_FACTOR)
            .unwrap()
}

pub(crate) fn tips_the_pool_over(pool: &Pool, amount: i128) -> bool {
    let remaining = pool.total_supply().unwrap() - amount;
    let utilization = if remaining == 0 {
        0
    } else {
        pool.total_borrowed.fixed_div_ceil(remaining, BPS_FACTOR).unwrap()
    };
    utilization > pool.config.health_config.utilization_ratio_limit_bps
}

/// The brake rules' pools with a positive supply, each with the grid's withdrawals its cash covers.
fn braked_grid(check: impl Fn(&Env, &Pool, i128, u64, Result<u32, MCError>)) {
    let e = Env::default();
    e.ledger().set_timestamp(NOW);
    let mut cases = 0;
    for pool in scarcity_pools(&e) {
        if pool.total_supply().unwrap() <= 0 {
            continue;
        }
        for amount in [1, 500, 1_000, 4_000, 5_000] {
            if amount > pool.total_available().unwrap() {
                continue;
            }
            for stamp in [0, NOW - 10, NOW] {
                let outcome =
                    original_withdraw_scarcity_fee_bps(&e, &pool, amount, &stamped(stamp));
                check(&e, &pool, amount, stamp, outcome);
                cases += 1;
            }
        }
    }
    assert!(cases > 0);
}

#[test]
fn prop_the_brake_refuses_over_the_limit_exactly_beyond_its_allowance() {
    let refused = std::cell::Cell::new(0);
    braked_grid(|_, pool, amount, _, outcome| {
        let over = outcome == Err(MCError::WithdrawScarcityOverLimit);
        assert_eq!(over, tips_the_pool_over(pool, amount) && amount > brake_allowance(pool));
        refused.set(refused.get() + over as u32);
    });
    assert!(refused.get() > 0);
}

/// The braked grid's pools at a whole utilization limit (`whole`) or below it, once per withdrawal and stamp.
fn braked_pools_at(whole: bool, check: impl Fn(&Pool)) {
    let seen = std::cell::Cell::new(0);
    braked_grid(|_, pool, _, _, _| {
        if (pool.config.health_config.utilization_ratio_limit_bps == BPS_FACTOR) == whole {
            check(pool);
            seen.set(seen.get() + 1);
        }
    });
    assert!(seen.get() > 0);
}

#[test]
fn prop_a_braked_pools_free_headroom_is_never_negative_at_a_whole_limit() {
    braked_pools_at(true, |pool| assert!(brake_headroom(pool) >= 0));
}

#[test]
fn prop_a_braked_pools_free_headroom_is_never_negative_below_a_whole_limit() {
    braked_pools_at(false, |pool| assert!(brake_headroom(pool) >= 0));
}

#[test]
fn prop_a_braked_pools_liquidity_at_the_threshold_is_never_negative() {
    for whole in [true, false] {
        braked_pools_at(whole, |pool| {
            assert!(pool.total_supply().unwrap() - brake_headroom(pool) - pool.total_borrowed >= 0);
        });
    }
}

#[test]
fn prop_the_brake_holds_back_exactly_a_dip_inside_the_cooldown() {
    let held = std::cell::Cell::new(0);
    let overflowed = std::cell::Cell::new(0);
    let check = |e: &Env, pool: &Pool, amount: i128, stamp: u64, outcome: Result<u32, MCError>| {
        if amount > brake_allowance(pool) {
            return;
        }
        let cooldown = pool.config.health_config.withdraw_scarcity_cooldown_s;
        let end = stamp.checked_add(cooldown);
        let inside = end.is_some_and(|end| e.ledger().timestamp() < end);
        let back = outcome == Err(MCError::ScarcityCooldownPeriod);
        let dip = tips_the_pool_over(pool, amount) && amount > brake_headroom(pool);
        assert_eq!(back, dip && inside);
        held.set(held.get() + back as u32);
        if dip && end.is_none() {
            assert_eq!(outcome, Err(MCError::OverOrUnderflow));
            overflowed.set(overflowed.get() + 1);
        }
    };
    braked_grid(check);
    assert!(held.get() > 0);

    let e = Env::default();
    e.ledger().set_timestamp(u64::MAX);
    for pool in scarcity_pools(&e) {
        if pool.total_supply().unwrap() <= 0 {
            continue;
        }
        for amount in [1, 500, 1_000, 4_000, 5_000] {
            if amount <= pool.total_available().unwrap() {
                let outcome =
                    original_withdraw_scarcity_fee_bps(&e, &pool, amount, &stamped(u64::MAX));
                check(&e, &pool, amount, u64::MAX, outcome);
            }
        }
    }
    assert!(overflowed.get() > 0, "no dip had a stamp the cooldown overflows");
}

#[test]
fn prop_a_withdrawal_inside_the_free_headroom_pays_no_scarcity_fee() {
    let inside = std::cell::Cell::new(0);
    braked_grid(|_, pool, amount, _, outcome| {
        if amount <= brake_headroom(pool) {
            assert_eq!(outcome, Ok(0));
            inside.set(inside.get() + 1);
        }
    });
    assert!(inside.get() > 0);
}

#[test]
fn prop_a_braked_withdrawal_inside_the_free_headroom_never_tips_the_pool() {
    let inside = std::cell::Cell::new(0);
    braked_grid(|_, pool, amount, _, _| {
        if amount <= brake_headroom(pool) {
            assert!(!tips_the_pool_over(pool, amount));
            inside.set(inside.get() + 1);
        }
    });
    assert!(inside.get() > 0);
}

#[test]
fn prop_a_braked_withdrawal_that_does_not_tip_the_pool_pays_no_scarcity_fee() {
    let within = std::cell::Cell::new(0);
    braked_grid(|_, pool, amount, _, outcome| {
        if !tips_the_pool_over(pool, amount) {
            assert_eq!(outcome, Ok(0));
            within.set(within.get() + 1);
        }
    });
    assert!(within.get() > 0);
}

/// **A lender's withdrawal passes the scarcity fee through:** across the limits, cooldowns and maximum fees of
/// `scarcity_pools`, it is refused over the limit or in the cooldown exactly when the fee on its own pool and
/// position is, charges exactly that fee when it succeeds, at least once the pool's own maximum, and stamps the
/// position it leaves exactly when that fee is positive.
#[test]
fn prop_a_lenders_withdrawal_passes_the_scarcity_fee_through() {
    in_contract(|e| {
        let (mut cases, mut at_the_maximum) = (0, 0);
        let mut prices = market::oracle::Prices::new(e);
        for pool in scarcity_pools(e) {
            if pool.total_supply().unwrap() <= 0 {
                continue;
            }
            for stamp in [0, NOW - 10, NOW] {
                for amount in [1, 500, 1_000, 4_000] {
                    let mut lender = lender(e, &pool, pool.total_j_tokens, 0);
                    let mut position = lender.deposits.get(pool.pool_address.clone()).unwrap();
                    position.last_scarcity_withdraw_ts = stamp;
                    lender.deposits.set(pool.pool_address.clone(), position);
                    let worth =
                        pool.compute_tokens_from_j_tokens_floor(e, position.j_tokens).unwrap();
                    if amount > worth || amount > pool.payable_available(e).unwrap() {
                        continue;
                    }
                    let answer = original_withdraw_scarcity_fee_bps(e, &pool, amount, &position);
                    let outcome = lender.withdraw(e, &mut prices, &pool, amount, &None);
                    for code in
                        [MCError::WithdrawScarcityOverLimit, MCError::ScarcityCooldownPeriod]
                    {
                        assert_eq!(outcome.as_ref().err() == Some(&code), answer == Err(code));
                    }
                    if let Ok(result) = &outcome {
                        let fee_config = &pool.config.fee_config;
                        let fee_bps = fee_config.withdraw_fee_bps + *answer.as_ref().unwrap();
                        let fees =
                            original_operation_fees(amount, fee_bps, &None, fee_config).unwrap();
                        assert_eq!(result.operation_fees.fee_sum, fees.fee_sum);
                        assert_eq!(result.withdrawer_to_receive, amount - fees.fee_sum);
                        let maximum = fee_config.withdraw_max_scarcity_fee_bps;
                        at_the_maximum += u32::from(maximum > 0 && answer == Ok(maximum));
                    }
                    if outcome.is_ok()
                        && let Some(left) = lender.deposits.get(pool.pool_address.clone())
                    {
                        let want = if answer.unwrap_or(0) > 0 { NOW } else { stamp };
                        assert_eq!(left.last_scarcity_withdraw_ts, want);
                    }
                    cases += 1;
                }
            }
        }
        assert!(cases > 0);
        assert!(
            at_the_maximum > 0,
            "no withdrawal charged the maximum, so the pool's own was never read"
        );
    });
}

#[test]
fn prop_operation_fees_refuse_only_by_overflow() {
    let config = PoolConfig::default().fee_config;
    for amount in [i128::MIN, -1, 0, 1, 1_000, i128::MAX] {
        for bps in [0, 1, 10_000, u32::MAX] {
            let outcome = original_operation_fees(amount, bps, &None, &config);
            assert!(outcome.is_ok() || outcome.err() == Some(MCError::OverOrUnderflow));
        }
    }
}

fn fee_grid(
    check: impl Fn(i128, u32, &Option<Address>, Result<market::obligation::OperationFees, MCError>),
) {
    let e = Env::default();
    let config = PoolConfig::default().fee_config;
    for amount in [-1_000, -1, 0, 1, 3, 1_000, 10_000_001, i64::MAX as i128, i128::MAX] {
        for bps in [0, 1, 30, 9_999, 10_000, 10_001, u32::MAX] {
            for referrer in [None, Some(Address::generate(&e))] {
                check(
                    amount,
                    bps,
                    &referrer,
                    original_operation_fees(amount, bps, &referrer, &config),
                );
            }
        }
    }
}

#[test]
fn prop_operation_fees_are_nothing_at_a_zero_rate_or_amount() {
    fee_grid(|amount, bps, _, outcome| {
        if bps == 0 || amount == 0 {
            let fees = outcome.unwrap();
            assert_eq!((fees.fee_sum, fees.referrer_fee), (0, 0));
        }
    });
}

#[test]
fn prop_operation_fees_within_the_whole_rate_are_at_most_the_amount() {
    fee_grid(|amount, bps, _, outcome| {
        if 0 <= amount
            && bps as i128 <= BPS_FACTOR
            && let Ok(fees) = outcome
        {
            assert!(0 <= fees.fee_sum && fees.fee_sum <= amount);
        }
    });
}

#[test]
fn prop_operation_fees_pay_no_referrer_without_one() {
    fee_grid(|_, _, referrer, outcome| {
        if referrer.is_none()
            && let Ok(fees) = outcome
        {
            assert_eq!(fees.referrer_fee, 0);
        }
    });
}

/// **A deposit past the modular conversion's bounds books at most its amount and credits the shares it
/// issues**, at share totals of 2^62 over 1 or 3 units of cash and `i64::MAX` over 1 000.
#[test]
fn a_deposit_past_the_modular_conversion_bounds_books_at_most_its_amount() {
    in_contract(|e| {
        market::storage::set_max_positions(e, 10);
        let mut cases = 0;
        for (shares, available) in [(1_i128 << 62, 1), (i64::MAX as i128, 1_000), (1_i128 << 62, 3)]
        {
            for amount in [1, 1_000_003, 1_i128 << 61, i64::MAX as i128] {
                let pool = Pool {
                    total_j_tokens: shares,
                    total_available: available,
                    ..pool_shape(e, &Address::generate(e))
                };
                let mut obligation = Obligation::new(e);
                if let Ok(result) = obligation.deposit(e, &pool, amount, &None) {
                    let position = obligation.deposits.get(pool.pool_address.clone()).unwrap();
                    assert_eq!(position.j_tokens, result.j_tokens_to_issue);
                    assert!(0 <= position.originally_deposited);
                    assert!(
                        position.originally_deposited <= amount,
                        "{amount} into {shares}/{available}"
                    );
                    cases += 1;
                }
            }
        }
        assert!(cases > 0);
    });
}

#[test]
fn a_dust_close_survives_fees_past_cash() {
    in_contract(|e| {
        let mut prices = market::oracle::Prices::new(e);
        let address = Address::generate(e);
        for (take, want_braked) in [(100, false), (200, false)] {
            let mut pool = Pool {
                total_available: 100,
                total_borrowed: 1_000,
                take_rate_fees_sum: take,
                total_j_tokens: 10_000_000,
                ..pool_shape(e, &address)
            };
            pool.config.health_config.withdraw_scarcity_limit_bps = BPS_FACTOR;
            let mut dust = lender(e, &pool, 1, 0);
            assert_eq!(pool.compute_tokens_from_j_tokens_floor(e, 1).unwrap(), 0);
            assert_eq!(pool.payable_available(e).unwrap(), 0);
            let outcome = dust.withdraw(e, &mut prices, &pool, 1, &None);
            println!(
                "fees {take}: supply {:?} -> {:?}",
                pool.total_supply(),
                outcome.as_ref().map(|r| r.withdrawer_to_receive)
            );
            assert_eq!(
                outcome.as_ref().err() == Some(&MCError::WithdrawScarcityOverLimit),
                want_braked
            );
            if !want_braked {
                assert!(outcome.is_ok());
                assert!(dust.deposits.get(address.clone()).is_none());
            }
        }
    });
}
