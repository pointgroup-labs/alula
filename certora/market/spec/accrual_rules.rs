use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{
    accrual::{Accrual, AccrualModel},
    constants::{BPS_FACTOR, MAX_APR_BPS, MAX_IR_MODIFIER, SCALED_FIXED_POINT_DENOMINATOR},
};

/// The highest APR an accrual is asked to charge: the curve's cap times the top of the controller's band,
/// 2 000 000 bps.
const ACCRUAL_APR_CEILING_BPS: i128 = MAX_APR_BPS * MAX_IR_MODIFIER / BPS_FACTOR;

/// Any APR an accrual can charge and an elapsed time up to 366 days, the window a keeper-refreshed pool sees.
/// A rule that unwraps the multiplier covers only the accruals that return one.
fn nondet_accrual() -> (i128, u64) {
    let apr_bps: i128 = nondet();
    let seconds: u64 = nondet();
    cvlr_assume!(0 <= apr_bps && apr_bps <= ACCRUAL_APR_CEILING_BPS);
    cvlr_assume!(seconds <= 366 * 24 * 60 * 60);
    (apr_bps, seconds)
}

/// No time, no interest: at any APR `nondet_accrual` draws, zero seconds give a multiplier of exactly one.
#[rule]
pub fn no_time_means_no_interest() {
    let e = Env::default();
    let (apr_bps, _) = nondet_accrual();

    let multiplier = AccrualModel::Compounded.compute_multiplier(&e, apr_bps, 0).unwrap();

    cvlr_assert!(multiplier == SCALED_FIXED_POINT_DENOMINATOR);
}

/// A zero rate accrues nothing however long it runs: for any `u64` of seconds, a returned multiplier is exactly one.
#[rule]
pub fn a_zero_rate_accrues_nothing() {
    let e = Env::default();
    let seconds: u64 = nondet();

    let multiplier = AccrualModel::Compounded.compute_multiplier(&e, 0, seconds).unwrap();

    cvlr_assert!(multiplier == SCALED_FIXED_POINT_DENOMINATOR);
}

/// **A longer wait never yields a smaller multiplier**, at one APR up to the ceiling, for waits up to 366 days that
/// both return one. On the summarized build of `accrual.conf`, the two `bin_pow` calls share a base and the summary
/// orders them by exponent (`bin_pow_order_rules.rs`).
#[rule]
pub fn accrual_is_monotone_in_time() {
    let e = Env::default();
    let (apr_bps, _) = nondet_accrual();
    let (shorter, longer): (u64, u64) = (nondet(), nondet());
    cvlr_assume!(shorter <= longer && longer <= 366 * 24 * 60 * 60);

    let model = AccrualModel::Compounded;
    let less = model.compute_multiplier(&e, apr_bps, shorter).unwrap();
    let more = model.compute_multiplier(&e, apr_bps, longer).unwrap();

    cvlr_assert!(less <= more);
}

/// A negative rate is refused rather than applied.
#[rule]
pub fn a_negative_rate_is_refused() {
    let e = Env::default();
    let apr_bps: i128 = nondet();
    let seconds: u64 = nondet();
    cvlr_assume!(apr_bps < 0);

    cvlr_assert!(AccrualModel::Compounded.compute_multiplier(&e, apr_bps, seconds).is_err());
}

/// Reachability: on the unsummarized build, a positive rate over a positive time of at most 366 days returns a
/// multiplier above one, so `accrual_is_monotone_in_time` does not describe a constant.
#[rule]
pub fn accrued_interest_is_reachable() {
    let e = Env::default();
    let (apr_bps, seconds) = nondet_accrual();
    cvlr_assume!(apr_bps > 0 && seconds > 0);

    let multiplier = AccrualModel::Compounded.compute_multiplier(&e, apr_bps, seconds).unwrap();

    cvlr_satisfy!(multiplier > SCALED_FIXED_POINT_DENOMINATOR);
}
