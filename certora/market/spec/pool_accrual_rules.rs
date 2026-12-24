//! Accrual on a pool: `accrue_interest` and the utilization ratio it reads, each rule on an `accruable_pool`.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::Env;

use crate::{
    constants::{BPS_FACTOR, MAX_IR_MODIFIER, MAX_REACTIVITY_CONSTANT, MIN_IR_MODIFIER},
    pool::Pool,
    spec_helpers::nondet_pool,
};

/// A `nondet_pool` whose modifier lies in the controller's band, whose reactivity, target and take rate are
/// arbitrary within what `PoolConfig::validate` accepts, whose stored rates are free and whose take-rate bucket is
/// within `i64::MAX`; the curve, the other fees and the limits are the defaults. The stamp is left free: each rule
/// states its own relation to the ledger clock.
pub(crate) fn accruable_pool(e: &Env) -> Pool {
    let mut pool = nondet_pool(e);
    pool.last_accrual_timestamp = nondet();
    pool.interest_rate_modifier_bps = nondet();
    pool.borrow_apr_bps = nondet();
    pool.supply_apr_bps = nondet();
    pool.config.ir_reactivity_constant = nondet();
    pool.config.target_utilization_ratio_bps = nondet();
    pool.config.fee_config.take_rate_bps = nondet();
    cvlr_assume!((MIN_IR_MODIFIER..=MAX_IR_MODIFIER).contains(&pool.interest_rate_modifier_bps));
    cvlr_assume!(pool.config.ir_reactivity_constant <= MAX_REACTIVITY_CONSTANT);
    cvlr_assume!((0..=BPS_FACTOR).contains(&pool.config.target_utilization_ratio_bps));
    cvlr_assume!((pool.config.fee_config.take_rate_bps as i128) < BPS_FACTOR);
    cvlr_assume!(pool.take_rate_fees_sum <= i64::MAX as i128);
    pool
}

/// **A clock that has gone backwards is refused**, and the debt, the take-rate bucket, the stamp, both rates and
/// the modifier stay as they were.
#[rule]
pub fn an_accrual_behind_the_last_one_is_refused_and_moves_nothing() {
    let e = Env::default();
    let mut pool = accruable_pool(&e);
    cvlr_assume!(pool.last_accrual_timestamp > e.ledger().timestamp());
    let (borrowed, fees, stamp) =
        (pool.total_borrowed, pool.take_rate_fees_sum, pool.last_accrual_timestamp);
    let (borrow_apr, supply_apr, modifier) =
        (pool.borrow_apr_bps, pool.supply_apr_bps, pool.interest_rate_modifier_bps);

    cvlr_assert!(pool.accrue_interest(&e).is_err());

    cvlr_assert!(pool.total_borrowed == borrowed);
    cvlr_assert!(pool.take_rate_fees_sum == fees);
    cvlr_assert!(pool.last_accrual_timestamp == stamp);
    cvlr_assert!(pool.borrow_apr_bps == borrow_apr);
    cvlr_assert!(pool.supply_apr_bps == supply_apr);
    cvlr_assert!(pool.interest_rate_modifier_bps == modifier);
}

/// **Accruing twice in one ledger is free**: at a stamp of now, a successful accrual moves neither the debt, the
/// take-rate bucket, a rate nor the modifier, so a batch cannot charge its own steps.
#[rule]
pub fn a_zero_length_accrual_moves_no_field() {
    let e = Env::default();
    let mut pool = accruable_pool(&e);
    cvlr_assume!(pool.last_accrual_timestamp == e.ledger().timestamp());
    let (borrowed, fees) = (pool.total_borrowed, pool.take_rate_fees_sum);
    let (borrow_apr, supply_apr, modifier) =
        (pool.borrow_apr_bps, pool.supply_apr_bps, pool.interest_rate_modifier_bps);

    cvlr_assume!(pool.accrue_interest(&e).is_ok());

    cvlr_assert!(pool.total_borrowed == borrowed);
    cvlr_assert!(pool.take_rate_fees_sum == fees);
    cvlr_assert!(pool.borrow_apr_bps == borrow_apr);
    cvlr_assert!(pool.supply_apr_bps == supply_apr);
    cvlr_assert!(pool.interest_rate_modifier_bps == modifier);
}

/// **A pool that returns from accrual is stamped with now**, so no interval is charged twice.
#[rule]
pub fn an_accrual_stamps_the_pool_with_the_ledger_time() {
    let e = Env::default();
    let mut pool = accruable_pool(&e);
    cvlr_assume!(pool.last_accrual_timestamp <= e.ledger().timestamp());

    cvlr_assume!(pool.accrue_interest(&e).is_ok());

    cvlr_assert!(pool.last_accrual_timestamp == e.ledger().timestamp());
}

/// **The protocol's cut is taken out of the interest, never out of the principal**: the bucket grows by at
/// most what the borrowers were just charged.
#[rule]
pub fn the_take_rate_bucket_grows_by_no_more_than_the_interest() {
    let e = Env::default();
    let mut pool = accruable_pool(&e);
    cvlr_assume!(pool.last_accrual_timestamp <= e.ledger().timestamp());
    let (borrowed_before, fees_before) = (pool.total_borrowed, pool.take_rate_fees_sum);

    cvlr_assume!(pool.accrue_interest(&e).is_ok());

    cvlr_assert!(pool.total_borrowed >= borrowed_before);
    cvlr_assert!(pool.take_rate_fees_sum >= fees_before);
    cvlr_assert!(pool.take_rate_fees_sum - fees_before <= pool.total_borrowed - borrowed_before);
}

/// **Lenders are never promised more than borrowers pay**: after an accrual over a positive interval, the supply rate
/// lies between zero and both the borrow rate and its floored share at the utilization read before.
/// `the_supply_rate_never_exceeds_the_borrow_rate_over_bin_pows_summary` restates it on the summarized build.
#[rule]
pub fn the_supply_rate_never_exceeds_the_borrow_rate() {
    let e = Env::default();
    #[cfg(feature = "certora-steps")]
    crate::certora_spec::summaries::arm_accrual_rates(true);
    let mut pool = accruable_pool(&e);
    cvlr_assume!(pool.last_accrual_timestamp < e.ledger().timestamp());
    let utilization = pool.compute_utilization_ratio_bps().unwrap();

    cvlr_assume!(pool.accrue_interest(&e).is_ok());

    cvlr_assert!(pool.supply_apr_bps >= 0);
    cvlr_assert!(pool.supply_apr_bps <= pool.borrow_apr_bps);
    cvlr_assert!(
        pool.borrow_apr_bps
            .fixed_mul_floor(utilization, BPS_FACTOR)
            .is_some_and(|lent_share| pool.supply_apr_bps <= lent_share)
    );
}

/// **One accrual from inside the controller's band stays inside it**, so no run of accruals can scale the curve
/// past x10 or below x0.1.
#[rule]
pub fn the_rate_modifier_never_leaves_its_band() {
    let e = Env::default();
    let mut pool = accruable_pool(&e);
    cvlr_assume!(pool.last_accrual_timestamp <= e.ledger().timestamp());

    cvlr_assume!(pool.accrue_interest(&e).is_ok());

    cvlr_assert!(pool.interest_rate_modifier_bps >= MIN_IR_MODIFIER);
    cvlr_assert!(pool.interest_rate_modifier_bps <= MAX_IR_MODIFIER);
}

/// **At or above the target utilization the rate modifier never falls, and below it never rises**, pulling
/// utilization back; a flipped sign would still move the rate and stay in band.
/// `the_rate_modifier_rises_above_target_and_falls_below_it_over_bin_pows_summary` restates it on the summarized build.
#[rule]
pub fn the_rate_modifier_rises_above_target_and_falls_below_it() {
    let e = Env::default();
    #[cfg(feature = "certora-steps")]
    crate::certora_spec::summaries::arm_accrual_rates(true);
    let mut pool = accruable_pool(&e);
    cvlr_assume!(pool.last_accrual_timestamp <= e.ledger().timestamp());
    let utilization = pool.compute_utilization_ratio_bps().unwrap();
    let target = pool.config.target_utilization_ratio_bps;
    let before = pool.interest_rate_modifier_bps;

    cvlr_assume!(pool.accrue_interest(&e).is_ok());

    cvlr_assert!(utilization < target || pool.interest_rate_modifier_bps >= before);
    cvlr_assert!(utilization >= target || pool.interest_rate_modifier_bps <= before);
}

/// **Utilization reads between unlent and fully lent, where the rate curve ends.** With no net supply left, which
/// a fee claim outgrowing the cash allows, it reads fully lent while debt remains and unlent once none does.
#[rule]
pub fn utilization_never_exceeds_a_fully_lent_pool() {
    let e = Env::default();
    let pool = accruable_pool(&e);

    let utilization = pool.compute_utilization_ratio_bps().unwrap();

    cvlr_assert!(utilization >= 0);
    cvlr_assert!(utilization <= BPS_FACTOR);
    cvlr_assert!(
        pool.total_supply().unwrap() != 0
            || utilization == if pool.total_borrowed > 0 { BPS_FACTOR } else { 0 }
    );
}

/// **Accrual leaves idle liquidity and collateral as they were.**
#[rule]
pub fn an_accrual_moves_no_liquidity_and_no_collateral() {
    let e = Env::default();
    let mut pool = accruable_pool(&e);
    cvlr_assume!(pool.last_accrual_timestamp <= e.ledger().timestamp());
    let (available_before, collateral_before) = (pool.total_available, pool.total_collateral);

    cvlr_assume!(pool.accrue_interest(&e).is_ok());

    cvlr_assert!(pool.total_available == available_before);
    cvlr_assert!(pool.total_collateral == collateral_before);
}

/// Reachability: an accrual that moves the modifier, on the native witness's idle `accruable_pool` one second past
/// its stamp, so `the_rate_modifier_rises_above_target_and_falls_below_it` is not only about a modifier that never
/// moves.
#[rule]
pub fn an_accrual_that_moves_the_modifier_is_reachable() {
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
    let before = pool.interest_rate_modifier_bps;

    cvlr_assume!(pool.accrue_interest(&e).is_ok());

    cvlr_satisfy!(pool.interest_rate_modifier_bps != before);
}
