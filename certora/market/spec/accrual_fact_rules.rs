//! The supply rate's bound by the borrow rate, which the `supply_apr` summary grants beside its lent share,
//! proved on the original.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;

use crate::{constants::BPS_FACTOR, interest_rate::supply_apr_unsummarized};

/// **The supply rate never exceeds the borrow rate it is given**, from a borrow rate of at least zero, a
/// utilization within 100 % and a take rate within 100 %: the bound the `supply_apr` summary grants beside its
/// lent share.
#[rule]
pub fn the_supply_rate_never_exceeds_the_borrow_rate_it_is_given() {
    // The shift draws every non-negative `i128` and the `u16`s every rate in `0..=BPS_FACTOR`, high bits zero.
    let borrow = (nondet::<u128>() >> 1) as i128;
    let (utilization, take_rate) = (nondet::<u16>() as i128, nondet::<u16>() as u32);
    cvlr_assume!(utilization <= BPS_FACTOR);
    cvlr_assume!(take_rate as i128 <= BPS_FACTOR);

    let rate = supply_apr_unsummarized(borrow, utilization, take_rate);

    cvlr_assert!(rate.is_err() || rate.unwrap() <= borrow);
}
