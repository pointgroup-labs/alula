//! `apr_is_monotone_in_utilization` by parts: the same accepted configs, ordered utilizations and assertion, one
//! pair of the code's segments each. The segment never falls as utilization rises, so every ordered pair lies in
//! exactly one of the six parts, which together state the original.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;

use crate::{
    constants::BPS_FACTOR,
    interest_rate_model::{InterestRate, kinked::KinkedIRConfig},
};

/// A `u32` draw: accepted config fields lie in `0..=MAX_APR_BPS` and utilizations in `0..=BPS_FACTOR`, so the
/// draws that pass the original's assumptions are the original's, with their zero high bits explicit.
fn field() -> i128 {
    nondet::<u32>() as i128
}

/// The segment `compute_borrow_apr` reads `ur` on: 0 before the first kink, 1 before the second, 2 from it on.
fn segment(config: &KinkedIRConfig, ur: i128) -> u8 {
    if ur < config.kink1_ur_bps {
        0
    } else if ur < config.kink2_ur_bps {
        1
    } else {
        2
    }
}

/// `apr_is_monotone_in_utilization`, the lower utilization on segment `low_on` and the higher on `high_on`.
fn monotone_on(low_on: u8, high_on: u8) {
    let config = KinkedIRConfig {
        base_apr_bps: field(),
        kink1_ur_bps: field(),
        kink1_apr_bps: field(),
        kink2_ur_bps: field(),
        kink2_apr_bps: field(),
        max_apr_bps: field(),
    };
    cvlr_assume!(config.validate().is_ok());

    let (low, high) = (field(), field());
    cvlr_assume!(0 <= low && low <= high && high <= BPS_FACTOR);
    cvlr_assume!(segment(&config, low) == low_on && segment(&config, high) == high_on);

    let apr_low = config.compute_borrow_apr(low).unwrap();
    let apr_high = config.compute_borrow_apr(high).unwrap();

    cvlr_assert!(apr_low <= apr_high);
}

/// **Borrowing more never lowers the rate**, both utilizations before the first kink. Part 1 of 6 of
/// `apr_is_monotone_in_utilization`.
#[rule]
pub fn apr_is_monotone_on_the_first_segment() {
    monotone_on(0, 0);
}

/// **Borrowing more never lowers the rate**, from before the first kink to before the second. Part 2 of 6.
#[rule]
pub fn apr_is_monotone_from_the_first_segment_to_the_second() {
    monotone_on(0, 1);
}

/// **Borrowing more never lowers the rate**, from before the first kink to the second kink or beyond. Part 3 of 6.
#[rule]
pub fn apr_is_monotone_from_the_first_segment_to_the_last() {
    monotone_on(0, 2);
}

/// **Borrowing more never lowers the rate**, both utilizations between the two kinks. Part 4 of 6.
#[rule]
pub fn apr_is_monotone_on_the_second_segment() {
    monotone_on(1, 1);
}

/// **Borrowing more never lowers the rate**, from between the kinks to the second kink or beyond. Part 5 of 6.
#[rule]
pub fn apr_is_monotone_from_the_second_segment_to_the_last() {
    monotone_on(1, 2);
}

/// **Borrowing more never lowers the rate**, both utilizations at or past the second kink. Part 6 of 6.
#[rule]
pub fn apr_is_monotone_on_the_last_segment() {
    monotone_on(2, 2);
}
