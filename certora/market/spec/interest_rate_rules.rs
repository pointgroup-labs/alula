//! The kinked rate curve. Each assertion over an arbitrary config assumes of it at most what `validate`, run by
//! `queue_in_pool_set`, enforces on chain.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;

use crate::{
    constants::BPS_FACTOR,
    interest_rate_model::{InterestRate, kinked::KinkedIRConfig},
};

fn nondet_config() -> KinkedIRConfig {
    KinkedIRConfig {
        base_apr_bps: nondet(),
        kink1_ur_bps: nondet(),
        kink1_apr_bps: nondet(),
        kink2_ur_bps: nondet(),
        kink2_apr_bps: nondet(),
        max_apr_bps: nondet(),
    }
}

/// **A config the contract accepts always yields an APR**, at every utilization from 0 to 10 000 bps.
#[rule]
pub fn apr_is_total_on_an_accepted_config() {
    let config = nondet_config();
    cvlr_assume!(config.validate().is_ok());

    let ur: i128 = nondet();
    cvlr_assume!((0..=BPS_FACTOR).contains(&ur));

    cvlr_assert!(config.compute_borrow_apr(ur).is_ok());
}

/// **On an accepted config, the APR lies between the base and max rates**, at every utilization from 0 to
/// 10 000 bps.
#[rule]
pub fn apr_stays_between_base_and_max() {
    let config = nondet_config();
    cvlr_assume!(config.validate().is_ok());

    let ur: i128 = nondet();
    cvlr_assume!((0..=BPS_FACTOR).contains(&ur));

    let apr = config.compute_borrow_apr(ur).unwrap();
    cvlr_assert!(apr >= config.base_apr_bps);
    cvlr_assert!(apr <= config.max_apr_bps);
}

/// **On an accepted config, a higher utilization within 10 000 bps never yields a lower APR.** Its six
/// segment-pair parts (`apr_monotone_parts_rules.rs`) prove it too.
#[rule]
pub fn apr_is_monotone_in_utilization() {
    let config = nondet_config();
    cvlr_assume!(config.validate().is_ok());

    let (low, high): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 <= low && low <= high && high <= BPS_FACTOR);

    let apr_low = config.compute_borrow_apr(low).unwrap();
    let apr_high = config.compute_borrow_apr(high).unwrap();

    cvlr_assert!(apr_low <= apr_high);
}

/// **On an accepted config, the curve takes exactly the configured rate at 0, at each kink and at 10 000 bps.**
/// Each kink is read through the segment to its right; `the_segments_meet_at_each_kink` is the left.
#[rule]
pub fn apr_meets_the_configured_rate_at_each_kink() {
    let config = nondet_config();
    cvlr_assume!(config.validate().is_ok());

    cvlr_assert!(config.compute_borrow_apr(0).unwrap() == config.base_apr_bps);
    cvlr_assert!(config.compute_borrow_apr(config.kink1_ur_bps).unwrap() == config.kink1_apr_bps);
    cvlr_assert!(config.compute_borrow_apr(config.kink2_ur_bps).unwrap() == config.kink2_apr_bps);
    cvlr_assert!(config.compute_borrow_apr(BPS_FACTOR).unwrap() == config.max_apr_bps);
}

/// **The segments meet at each kink**: one bps short of a kink the curve sits below the kink's rate by
/// its incoming segment's slope rounded up, so no segment stops short and jumps to its kink.
#[rule]
pub fn the_segments_meet_at_each_kink() {
    let config = nondet_config();
    cvlr_assume!(config.validate().is_ok());
    let (run1, rise1) = (config.kink1_ur_bps, config.kink1_apr_bps - config.base_apr_bps);
    let (run2, rise2) =
        (config.kink2_ur_bps - config.kink1_ur_bps, config.kink2_apr_bps - config.kink1_apr_bps);

    let step1 = config.kink1_apr_bps - config.compute_borrow_apr(config.kink1_ur_bps - 1).unwrap();
    let step2 = config.kink2_apr_bps - config.compute_borrow_apr(config.kink2_ur_bps - 1).unwrap();

    cvlr_assert!(rise1 <= step1 * run1 && step1 * run1 < rise1 + run1);
    cvlr_assert!(rise2 <= step2 * run2 && step2 * run2 < rise2 + run2);
}

/// Reachability: an accepted config with its base rate below its max, so the `validate` assumption of the five
/// rules above is satisfiable.
#[rule]
pub fn accepted_config_is_reachable() {
    let config = nondet_config();
    cvlr_assume!(config.validate().is_ok());
    cvlr_assume!(config.base_apr_bps < config.max_apr_bps);

    cvlr_satisfy!(config.compute_borrow_apr(BPS_FACTOR).is_ok());
}

/// **The kink gate: on a valid APR ladder, `validate` accepts exactly the kink layouts with
/// `0 < kink1_ur_bps < kink2_ur_bps < BPS_FACTOR`.**
#[rule]
pub fn the_kink_gate_reads_only_the_utilization_layout() {
    let config = nondet_config();
    cvlr_assume!(
        0 <= config.base_apr_bps
            && config.base_apr_bps <= config.kink1_apr_bps
            && config.kink1_apr_bps <= config.kink2_apr_bps
            && config.kink2_apr_bps <= config.max_apr_bps
            && config.max_apr_bps <= crate::constants::MAX_APR_BPS
    );

    cvlr_assert!(
        config.validate().is_ok()
            == (0 < config.kink1_ur_bps
                && config.kink1_ur_bps < config.kink2_ur_bps
                && config.kink2_ur_bps < BPS_FACTOR)
    );
}

/// **The ladder gate: on a valid kink layout, `validate` accepts exactly the non-negative, non-descending APR
/// ladders capped at `MAX_APR_BPS`.**
#[rule]
pub fn the_ladder_gate_refuses_a_negative_base_apr_and_every_descent() {
    let config = nondet_config();
    cvlr_assume!(
        0 < config.kink1_ur_bps
            && config.kink1_ur_bps < config.kink2_ur_bps
            && config.kink2_ur_bps < BPS_FACTOR
    );

    cvlr_assert!(
        config.validate().is_ok()
            == (0 <= config.base_apr_bps
                && config.base_apr_bps <= config.kink1_apr_bps
                && config.kink1_apr_bps <= config.kink2_apr_bps
                && config.kink2_apr_bps <= config.max_apr_bps
                && config.max_apr_bps <= crate::constants::MAX_APR_BPS)
    );
}

/// **At a non-negative utilization, the default curve refuses exactly the utilizations above 5.004e33 bps**, 5e29
/// times full utilization.
#[rule]
pub fn the_default_curve_refuses_an_apr_only_far_above_full_utilization() {
    let config = KinkedIRConfig::default();
    let ur: i128 = nondet();
    cvlr_assume!(ur >= 0);

    cvlr_assert!(
        config.compute_borrow_apr(ur).is_err()
            == (ur > 5_004_152_454_719_683_286_226_097_168_122_238)
    );
}
