//! `the_segments_meet_at_each_kink` by parts: the same accepted configs, assumption and two steps, one
//! kink's assertion each. The two parts state the original.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;

use crate::interest_rate_model::{InterestRate, kinked::KinkedIRConfig};

/// A `u32` draw: accepted config fields lie in `0..=MAX_APR_BPS`, so the configs that pass `validate` are the
/// original's.
fn field() -> i128 {
    nondet::<u32>() as i128
}

/// Each segment's run and rise, and the step one bps short of its kink, as the original computes them.
fn segments() -> ((i128, i128, i128), (i128, i128, i128)) {
    let config = KinkedIRConfig {
        base_apr_bps: field(),
        kink1_ur_bps: field(),
        kink1_apr_bps: field(),
        kink2_ur_bps: field(),
        kink2_apr_bps: field(),
        max_apr_bps: field(),
    };
    cvlr_assume!(config.validate().is_ok());
    let (run1, rise1) = (config.kink1_ur_bps, config.kink1_apr_bps - config.base_apr_bps);
    let (run2, rise2) =
        (config.kink2_ur_bps - config.kink1_ur_bps, config.kink2_apr_bps - config.kink1_apr_bps);

    let step1 = config.kink1_apr_bps - config.compute_borrow_apr(config.kink1_ur_bps - 1).unwrap();
    let step2 = config.kink2_apr_bps - config.compute_borrow_apr(config.kink2_ur_bps - 1).unwrap();
    ((run1, rise1, step1), (run2, rise2, step2))
}

/// **The first segment meets its kink.** Part 1 of 2 of `the_segments_meet_at_each_kink`.
#[rule]
pub fn the_first_segment_meets_its_kink() {
    let ((run1, rise1, step1), _) = segments();
    cvlr_assert!(rise1 <= step1 * run1 && step1 * run1 < rise1 + run1);
}

/// **The second segment meets its kink.** Part 2 of 2.
#[rule]
pub fn the_second_segment_meets_its_kink() {
    let (_, (run2, rise2, step2)) = segments();
    cvlr_assert!(rise2 <= step2 * run2 && step2 * run2 < rise2 + run2);
}
