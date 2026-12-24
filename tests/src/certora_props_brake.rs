//! Native twins of the pinned scarcity brake's facts (`modular_brake_rules.rs`), run on the original fee.
#![cfg(test)]

use market::{
    constants::BPS_FACTOR,
    error::MCError,
    obligation::{DepositPosition, original_operation_fees, original_withdraw_scarcity_fee_bps},
    pool::Pool,
};
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::{
    Address, Env, map,
    testutils::{Address as _, Ledger as _},
};

use crate::certora_props_modular_money::{
    NOW, brake_allowance, brake_headroom, scarcity_pools, stamped, tips_the_pool_over,
};

const SHARES_BOUND: i128 = i64::MAX as i128;

fn pinned_premise(pool: &Pool, decrease: i128) -> bool {
    let health = &pool.config.health_config;
    let sane = (0..=i64::MAX as i128).contains(&pool.total_borrowed)
        && (0..=i64::MAX as i128).contains(&pool.total_available)
        && 0 <= pool.take_rate_fees_sum
        && (0..=SHARES_BOUND).contains(&pool.total_j_tokens)
        && (0..=SHARES_BOUND).contains(&pool.total_d_tokens);
    0 < decrease
        && sane
        && pool.total_available().is_ok_and(|available| decrease <= available)
        && pool.total_supply().is_ok_and(|supply| supply > 0)
        && (0..=BPS_FACTOR).contains(&health.utilization_ratio_limit_bps)
        && (0..=BPS_FACTOR).contains(&health.withdraw_scarcity_limit_bps)
}

fn inside_the_window(e: &Env, pool: &Pool, position: &DepositPosition) -> bool {
    position
        .last_scarcity_withdraw_ts
        .checked_add(pool.config.health_config.withdraw_scarcity_cooldown_s)
        .is_some_and(|end| e.ledger().timestamp() < end)
}

fn at_threshold(pool: &Pool) -> i128 {
    pool.total_supply().unwrap() - brake_headroom(pool) - pool.total_borrowed
}

/// The pinned withdrawals of the brake grid: fixed amounts, the headroom, the allowance and one past each,
/// stamped long ago, ten seconds ago, now and at `u64::MAX`, which a cooldown overflows; returns the count.
fn pinned_grid(check: &mut dyn FnMut(&Env, &Pool, i128, &DepositPosition)) -> u32 {
    let e = Env::default();
    e.ledger().set_timestamp(NOW);
    let mut cases = 0;
    for pool in scarcity_pools(&e) {
        if pool.total_supply().unwrap() <= 0 {
            continue;
        }
        let (headroom, allowance) = (brake_headroom(&pool), brake_allowance(&pool));
        for decrease in
            [1, 500, 1_000, 4_000, 5_000, headroom, headroom + 1, allowance, allowance + 1]
        {
            if !pinned_premise(&pool, decrease) {
                continue;
            }
            for stamp in [0, NOW - 10, NOW, u64::MAX] {
                check(&e, &pool, decrease, &stamped(stamp));
                cases += 1;
            }
        }
    }
    cases
}

#[test]
fn prop_the_brake_terms_are_defined_on_a_pinned_withdrawal() {
    let cases = pinned_grid(&mut |_, pool, decrease, _| {
        let limit = pool.config.health_config.utilization_ratio_limit_bps;
        let supply = pool.total_supply().unwrap();
        let open = pool.compute_utilization_ratio_bps().unwrap() <= limit && limit > 0;
        let share = pool.total_borrowed.fixed_div_ceil(limit, BPS_FACTOR);
        assert!(!open || share.is_some());
        let headroom = if open { supply - share.unwrap() } else { 0 };
        assert!(
            (supply - headroom - pool.total_borrowed)
                .fixed_mul_floor(pool.config.health_config.withdraw_scarcity_limit_bps, BPS_FACTOR)
                .is_some()
        );
        let remaining = supply - decrease;
        assert!(remaining >= 0);
        assert!(
            remaining == 0 || pool.total_borrowed.fixed_div_ceil(remaining, BPS_FACTOR).is_some()
        );
    });
    assert!(cases > 0);
}

fn headroom_is_never_negative(at_a_whole_limit: bool) {
    let mut open = 0;
    pinned_grid(&mut |_, pool, _, _| {
        if (pool.config.health_config.utilization_ratio_limit_bps == BPS_FACTOR) == at_a_whole_limit
        {
            let headroom = brake_headroom(pool);
            assert!(headroom >= 0);
            open += (headroom > 0) as u32;
        }
    });
    assert!(open > 0, "no pool had an open headroom");
}

#[test]
fn prop_the_free_headroom_is_never_negative_at_a_whole_limit() {
    headroom_is_never_negative(true);
}

#[test]
fn prop_the_free_headroom_is_never_negative_below_a_whole_limit() {
    headroom_is_never_negative(false);
}

#[test]
fn prop_the_liquidity_at_the_threshold_is_never_negative_on_a_pinned_withdrawal() {
    let mut shut = 0;
    pinned_grid(&mut |_, pool, _, _| {
        assert!(at_threshold(pool) >= 0);
        shut += (brake_headroom(pool) == 0) as u32;
    });
    assert!(shut > 0, "no pool had its headroom shut");
}

#[test]
fn prop_a_withdrawal_inside_the_free_headroom_never_tips_the_pool() {
    let mut inside = 0;
    pinned_grid(&mut |_, pool, decrease, _| {
        if decrease <= brake_headroom(pool) {
            assert!(!tips_the_pool_over(pool, decrease));
            inside += 1;
        }
    });
    assert!(inside > 0);
}

#[test]
fn prop_a_pinned_withdrawal_that_does_not_tip_the_pool_pays_no_scarcity_fee() {
    let mut calm = 0;
    pinned_grid(&mut |e, pool, decrease, position| {
        if !tips_the_pool_over(pool, decrease) {
            assert_eq!(original_withdraw_scarcity_fee_bps(e, pool, decrease, position), Ok(0));
            calm += 1;
        }
    });
    assert!(calm > 0);
}

/// The pinned withdrawals that tip the pool over, split by whether they ask past the allowance and whether they
/// are a dip inside the window, each with the fee's answer.
fn tipping(check: &mut dyn FnMut(bool, bool, Result<u32, MCError>)) {
    pinned_grid(&mut |e, pool, decrease, position| {
        if tips_the_pool_over(pool, decrease) {
            let past = decrease > brake_allowance(pool);
            let dip = decrease > brake_headroom(pool) && inside_the_window(e, pool, position);
            check(past, dip, original_withdraw_scarcity_fee_bps(e, pool, decrease, position));
        }
    });
}

#[test]
fn prop_a_pinned_withdrawal_tipping_past_the_allowance_is_over_the_limit() {
    let mut cases = 0;
    tipping(&mut |past, _, outcome| {
        if past {
            assert_eq!(outcome, Err(MCError::WithdrawScarcityOverLimit));
            cases += 1;
        }
    });
    assert!(cases > 0);
}

#[test]
fn prop_a_pinned_withdrawal_tipping_within_the_allowance_is_not_over_the_limit() {
    let mut cases = 0;
    tipping(&mut |past, _, outcome| {
        if !past {
            assert_ne!(outcome, Err(MCError::WithdrawScarcityOverLimit));
            cases += 1;
        }
    });
    assert!(cases > 0);
}

#[test]
fn prop_a_pinned_dip_inside_the_window_is_held_back() {
    let mut cases = 0;
    tipping(&mut |past, dip, outcome| {
        if !past && dip {
            assert_eq!(outcome, Err(MCError::ScarcityCooldownPeriod));
            cases += 1;
        }
    });
    assert!(cases > 0);
}

#[test]
fn prop_a_pinned_withdrawal_that_is_no_dip_inside_the_window_is_not_held_back() {
    let (mut free, mut overflowed) = (0, 0);
    tipping(&mut |past, dip, outcome| {
        if !past && !dip {
            assert_ne!(outcome, Err(MCError::ScarcityCooldownPeriod));
            free += outcome.is_ok() as u32;
            overflowed += (outcome == Err(MCError::OverOrUnderflow)) as u32;
        }
    });
    assert!(free > 0 && overflowed > 0);
}

#[test]
fn prop_operation_fees_without_a_referrer_answer_an_equal_question_equally() {
    let e = Env::default();
    let pools = scarcity_pools(&e);
    let (mut one, other) = (pools[0].config.fee_config.clone(), &pools[1].config.fee_config);
    one.repay_fee_bps = 31;
    one.withdraw_fee_bps = 37;
    one.take_rate_bps = 2_000;
    one.referrers = Some(map![&e, (Address::generate(&e), 5_000u32)]);
    one.operation_fee_beneficiaries = Some(map![&e, (Address::generate(&e), BPS_FACTOR as u32)]);
    for amount in [0, 1, 999, 1_000_001, i128::MAX / 3, i128::MAX] {
        for fee_bps in [0, 1, 30, 10_000, u32::MAX] {
            let fees = |config| {
                original_operation_fees(amount, fee_bps, &None, config)
                    .map(|fees| (fees.fee_sum, fees.referrer_fee))
            };
            assert_eq!(fees(&one), fees(other));
        }
    }
}
