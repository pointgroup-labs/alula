//! `apr_meets_the_configured_rate_at_each_kink` by parts. At zero and at each kink the curve's own term is a
//! product by zero; at full utilization it is a product by its own denominator, which a lemma closes. Built on
//! the summarized artifact; nothing here is summarized.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_fixed_point_math::FixedPoint;

use crate::{
    constants::{BPS_FACTOR, MAX_APR_BPS},
    interest_rate_model::{InterestRate, kinked::KinkedIRConfig},
};

fn accepted_config() -> KinkedIRConfig {
    let config = KinkedIRConfig {
        base_apr_bps: nondet(),
        kink1_ur_bps: nondet(),
        kink1_apr_bps: nondet(),
        kink2_ur_bps: nondet(),
        kink2_apr_bps: nondet(),
        max_apr_bps: nondet(),
    };
    cvlr_assume!(config.validate().is_ok());
    config
}

/// **At zero utilization the curve gives the base rate.** Part 1 of 4 of `apr_meets_the_configured_rate_at_each_kink`.
#[rule]
pub fn the_apr_at_zero_utilization_is_the_base_rate() {
    let config = accepted_config();
    cvlr_assert!(config.compute_borrow_apr(0) == Ok(config.base_apr_bps));
}

/// **At the first kink the curve gives the first kink's rate.** Part 2 of 4.
#[rule]
pub fn the_apr_at_the_first_kink_is_its_rate() {
    let config = accepted_config();
    cvlr_assert!(config.compute_borrow_apr(config.kink1_ur_bps) == Ok(config.kink1_apr_bps));
}

/// **At the second kink the curve gives the second kink's rate.** Part 3 of 4.
#[rule]
pub fn the_apr_at_the_second_kink_is_its_rate() {
    let config = accepted_config();
    cvlr_assert!(config.compute_borrow_apr(config.kink2_ur_bps) == Ok(config.kink2_apr_bps));
}

/// **At full utilization the curve gives the second kink's rate plus the remaining rate scaled by the
/// remaining utilization over itself**, through the very call the curve makes. Part 4 of 4, which
/// `a_rate_scaled_by_a_utilization_over_itself_is_the_rate` closes.
#[rule]
pub fn the_apr_at_full_utilization_scales_the_last_segment_by_itself() {
    let config = accepted_config();
    let rest = BPS_FACTOR - config.kink2_ur_bps;
    let scaled = (config.max_apr_bps - config.kink2_apr_bps).fixed_mul_floor(rest, rest);
    cvlr_assert!(
        config.compute_borrow_apr(BPS_FACTOR).ok() == scaled.map(|t| config.kink2_apr_bps + t)
    );
}

/// **A rate scaled by a positive utilization over itself is the rate**, for any rate a config can hold.
#[rule]
pub fn a_rate_scaled_by_a_utilization_over_itself_is_the_rate() {
    let (rate, utilization): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 <= rate && rate <= MAX_APR_BPS && 0 < utilization && utilization <= BPS_FACTOR);
    cvlr_assert!(rate.fixed_mul_floor(utilization, utilization) == Some(rate));
}
