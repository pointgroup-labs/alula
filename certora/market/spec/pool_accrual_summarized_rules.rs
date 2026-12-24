//! Five accrual rules of `pool_accrual_rules.rs` and its modifier witness, through the original `accrue_interest`
//! on the build that summarizes `bin_pow`, `compound_debt`, the take-rate share, the supply rate and the rate
//! controller, and two facts on any pool that the steps builds' accrual summary grants. Of the five, all but the
//! take-rate bucket hold whatever multiplier the summary returns.

use cvlr::asserts::*;
use cvlr_macros::rule;
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::Env;

use crate::{
    certora_spec::{
        pool_accrual_rules::accruable_pool,
        summaries::{
            BIN_POW_BASE, BIN_POW_DENOMINATOR, BIN_POW_EXP, BIN_POW_RESULT, SUPPLY_APR, any_pool,
        },
    },
    constants::{BPS_FACTOR, MAX_IR_INTEGRATION_SECONDS, MAX_IR_MODIFIER, MIN_IR_MODIFIER},
    interest_rate::{
        compound_debt_unsummarized, next_interest_rate_modifier_unsummarized,
        supply_apr_unsummarized, take_rate_share_unsummarized,
    },
    math_utils::bin_pow_unsummarized,
};

/// `an_accrual_stamps_the_pool_with_the_ledger_time` over this build's summaries.
#[rule]
pub fn an_accrual_stamps_the_pool_with_the_ledger_time_over_bin_pows_summary() {
    let e = Env::default();
    let mut pool = accruable_pool(&e);
    cvlr_assume!(pool.last_accrual_timestamp <= e.ledger().timestamp());

    cvlr_assume!(pool.accrue_interest_unsummarized(&e).is_ok());

    cvlr_assert!(pool.last_accrual_timestamp == e.ledger().timestamp());
}

/// `the_take_rate_bucket_grows_by_no_more_than_the_interest` over this build's summaries.
#[rule]
pub fn the_take_rate_bucket_grows_by_no_more_than_the_interest_over_bin_pows_summary() {
    let e = Env::default();
    let mut pool = accruable_pool(&e);
    cvlr_assume!(pool.last_accrual_timestamp <= e.ledger().timestamp());
    let (borrowed_before, fees_before) = (pool.total_borrowed, pool.take_rate_fees_sum);

    cvlr_assume!(pool.accrue_interest_unsummarized(&e).is_ok());

    cvlr_assert!(pool.total_borrowed >= borrowed_before);
    cvlr_assert!(pool.take_rate_fees_sum >= fees_before);
    cvlr_assert!(pool.take_rate_fees_sum - fees_before <= pool.total_borrowed - borrowed_before);
}

/// `the_supply_rate_never_exceeds_the_borrow_rate` over this build's summaries.
#[rule]
pub fn the_supply_rate_never_exceeds_the_borrow_rate_over_bin_pows_summary() {
    let e = Env::default();
    let mut pool = accruable_pool(&e);
    cvlr_assume!(pool.last_accrual_timestamp < e.ledger().timestamp());
    let utilization = pool.compute_utilization_ratio_bps().unwrap();

    cvlr_assume!(pool.accrue_interest_unsummarized(&e).is_ok());

    cvlr_assert!(pool.supply_apr_bps >= 0);
    cvlr_assert!(pool.supply_apr_bps <= pool.borrow_apr_bps);
    cvlr_assert!(
        pool.borrow_apr_bps
            .fixed_mul_floor(utilization, BPS_FACTOR)
            .is_some_and(|lent_share| pool.supply_apr_bps <= lent_share)
    );
}

/// `the_rate_modifier_never_leaves_its_band` over this build's summaries.
#[rule]
pub fn the_rate_modifier_never_leaves_its_band_over_bin_pows_summary() {
    let e = Env::default();
    let mut pool = accruable_pool(&e);
    cvlr_assume!(pool.last_accrual_timestamp <= e.ledger().timestamp());

    cvlr_assume!(pool.accrue_interest_unsummarized(&e).is_ok());

    cvlr_assert!(pool.interest_rate_modifier_bps >= MIN_IR_MODIFIER);
    cvlr_assert!(pool.interest_rate_modifier_bps <= MAX_IR_MODIFIER);
}

/// `the_rate_modifier_rises_above_target_and_falls_below_it` over this build's summaries.
#[rule]
pub fn the_rate_modifier_rises_above_target_and_falls_below_it_over_bin_pows_summary() {
    let e = Env::default();
    let mut pool = accruable_pool(&e);
    cvlr_assume!(pool.last_accrual_timestamp <= e.ledger().timestamp());
    let utilization = pool.compute_utilization_ratio_bps().unwrap();
    let target = pool.config.target_utilization_ratio_bps;
    let before = pool.interest_rate_modifier_bps;

    cvlr_assume!(pool.accrue_interest_unsummarized(&e).is_ok());

    cvlr_assert!(utilization < target || pool.interest_rate_modifier_bps >= before);
    cvlr_assert!(utilization >= target || pool.interest_rate_modifier_bps <= before);
}

/// Reachability: an accrual that moves the modifier, on the idle pool of
/// `an_accrual_that_moves_the_modifier_is_reachable`, over this build's summaries. Each summary on the path is pinned
/// to its original's answer on the same arguments, so a witness here is a run of the code, not of a summary's slack.
#[rule]
pub fn an_accrual_that_moves_the_modifier_is_reachable_over_bin_pows_summary() {
    let e = Env::default();
    let mut pool = accruable_pool(&e);
    cvlr_assume!(pool.last_accrual_timestamp < e.ledger().timestamp());
    cvlr_assume!(pool.config.ir_reactivity_constant > 0);
    cvlr_assume!(e.ledger().timestamp() - pool.last_accrual_timestamp == 1);
    cvlr_assume!(pool.total_borrowed == 0 && pool.interest_rate_modifier_bps == BPS_FACTOR);
    cvlr_assume!(pool.total_available == 1_000 && pool.take_rate_fees_sum == 0);
    cvlr_assume!(pool.config.ir_reactivity_constant == 100);
    cvlr_assume!(pool.config.target_utilization_ratio_bps == 6_500);
    cvlr_assume!(pool.config.fee_config.take_rate_bps == 1_000);
    let before = pool.clone();

    cvlr_assume!(pool.accrue_interest_unsummarized(&e).is_ok());

    let take_rate_bps = before.config.fee_config.take_rate_bps;
    let utilization = before.compute_utilization_ratio_bps().unwrap();
    let (base, exp, denominator, multiplier) =
        unsafe { (BIN_POW_BASE, BIN_POW_EXP, BIN_POW_DENOMINATOR, BIN_POW_RESULT) };
    cvlr_assume!(bin_pow_unsummarized(&e, base, exp, denominator) == Ok(multiplier));
    cvlr_assume!(
        compound_debt_unsummarized(&e, before.total_borrowed, multiplier)
            == Ok(pool.total_borrowed)
    );
    let accrued = pool.total_borrowed - before.total_borrowed;
    cvlr_assume!(
        take_rate_share_unsummarized(accrued, take_rate_bps)
            == Ok(pool.take_rate_fees_sum - before.take_rate_fees_sum)
    );
    cvlr_assume!(
        supply_apr_unsummarized(pool.borrow_apr_bps, utilization, take_rate_bps)
            == Ok(pool.supply_apr_bps)
    );
    let seconds =
        (e.ledger().timestamp() - before.last_accrual_timestamp).min(MAX_IR_INTEGRATION_SECONDS);
    cvlr_assume!(
        next_interest_rate_modifier_unsummarized(
            before.interest_rate_modifier_bps,
            utilization - before.config.target_utilization_ratio_bps,
            seconds,
            before.config.ir_reactivity_constant,
        ) == Ok(pool.interest_rate_modifier_bps)
    );

    cvlr_satisfy!(pool.interest_rate_modifier_bps != before.interest_rate_modifier_bps);
}

/// **A successful accrual over a positive interval moves an in-band modifier with the utilization error it
/// read**: never down at or above the target, never up below it, on any pool. The steps builds' accrual summary
/// grants this direction.
#[rule]
pub fn a_pool_accrual_moves_an_in_band_modifier_with_the_utilization_error() {
    let e = Env::default();
    let mut pool = any_pool(&e);
    let before = pool.clone();
    let was = before.interest_rate_modifier_bps;
    cvlr_assume!(MIN_IR_MODIFIER <= was && was <= MAX_IR_MODIFIER);
    cvlr_assume!(before.last_accrual_timestamp < e.ledger().timestamp());

    cvlr_assume!(pool.accrue_interest_unsummarized(&e).is_ok());

    let utilization = before.compute_utilization_ratio_bps().ok();
    let (target, now) =
        (before.config.target_utilization_ratio_bps, pool.interest_rate_modifier_bps);
    cvlr_assert!(utilization.is_some_and(|u| u < target || now >= was));
    cvlr_assert!(utilization.is_some_and(|u| u >= target || now <= was));
}

/// **A successful accrual over a positive interval stores a borrow rate of at least zero, and as the supply rate what
/// `supply_apr` answers for that borrow rate, the utilization it read and the pool's take rate**, on any pool. With
/// the step's own facts this is the supply bound the steps builds' accrual summary grants.
#[rule]
pub fn a_pool_accrual_stores_a_non_negative_borrow_rate_and_the_supply_rate_it_asks_for() {
    let e = Env::default();
    unsafe { SUPPLY_APR = None };
    let mut pool = any_pool(&e);
    let before = pool.clone();
    cvlr_assume!(before.last_accrual_timestamp < e.ledger().timestamp());

    cvlr_assume!(pool.accrue_interest_unsummarized(&e).is_ok());

    let asked = unsafe { *core::ptr::addr_of!(SUPPLY_APR) };
    let take_rate_bps = before.config.fee_config.take_rate_bps;
    cvlr_assert!(pool.borrow_apr_bps >= 0);
    cvlr_assert!(
        asked
            == before.compute_utilization_ratio_bps().ok().map(|utilization| {
                (pool.borrow_apr_bps, utilization, take_rate_bps, pool.supply_apr_bps)
            })
    );
}
