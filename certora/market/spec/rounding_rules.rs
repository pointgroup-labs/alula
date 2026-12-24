//! Fixed-point rounding lemmas the money rules lean on, and where `fixed_mul_ceil` and `bin_pow`'s first two
//! powers refuse.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_fixed_point_math::FixedPoint;

use crate::math_utils::fixed_mul_ceil;

/// Two non-negative factors within `i64::MAX` and a positive denominator: wide enough to cover realistic amounts
/// and small enough that the product fits.
fn nondet_operands() -> (i128, i128, i128) {
    let (x, y, denominator): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(x >= 0 && y >= 0 && denominator > 0);
    cvlr_assume!(x <= i64::MAX as i128 && y <= i64::MAX as i128);
    (x, y, denominator)
}

/// **The two rounding modes agree on whether the result exists**, on `nondet_unclamped_operands`, wide enough for
/// the product to leave i128: under the clamp neither mode can refuse, so the agreement would be trivial.
#[rule]
pub fn rounding_modes_agree_on_definedness() {
    let (x, y, denominator) = nondet_unclamped_operands();

    let floor = x.fixed_mul_floor(y, denominator);
    let ceil = fixed_mul_ceil(x, y, denominator);

    cvlr_assert!(floor.is_some() == ceil.is_ok());
}

/// **On `nondet_operands`, rounding up never yields less than rounding down, and never more than one unit more.**
#[rule]
pub fn ceil_exceeds_floor_by_at_most_one() {
    let (x, y, denominator) = nondet_operands();

    let floor = x.fixed_mul_floor(y, denominator);
    cvlr_assume!(floor.is_some());
    let floor = floor.unwrap();
    let ceil = fixed_mul_ceil(x, y, denominator).unwrap();

    cvlr_assert!(ceil >= floor);
    cvlr_assert!(ceil - floor <= 1);
}

/// **On `nondet_operands`, when the division is exact the two modes coincide.**
#[rule]
pub fn exact_division_rounds_the_same_way() {
    let (x, y, denominator) = nondet_operands();

    let floor = x.fixed_mul_floor(y, denominator);
    cvlr_assume!(floor.is_some());
    let floor = floor.unwrap();
    let ceil = fixed_mul_ceil(x, y, denominator).unwrap();

    cvlr_assume!(floor.checked_mul(denominator) == x.checked_mul(y));

    cvlr_assert!(ceil == floor);
}

/// Reachability: on `nondet_operands`, a ceiling one above its floor, so `ceil_exceeds_floor_by_at_most_one` is
/// not vacuous.
#[rule]
pub fn rounding_difference_is_reachable() {
    let (x, y, denominator) = nondet_operands();

    let floor = x.fixed_mul_floor(y, denominator);
    cvlr_assume!(floor.is_some());
    let ceil = fixed_mul_ceil(x, y, denominator).unwrap();

    cvlr_satisfy!(ceil == floor.unwrap() + 1);
}

/// The same triple without the width clamp above, so the product can actually overflow.
fn nondet_unclamped_operands() -> (i128, i128, i128) {
    let (x, y, denominator): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(x >= 0 && y >= 0 && denominator > 0);
    (x, y, denominator)
}

/// **On `nondet_unclamped_operands`, `fixed_mul_ceil` refuses exactly when the numerator `x * y` overflows i128**,
/// even when the quotient would fit.
#[rule]
pub fn a_fixed_point_product_is_refused_exactly_when_the_numerator_overflows() {
    let (x, y, denominator) = nondet_unclamped_operands();

    cvlr_assert!(fixed_mul_ceil(x, y, denominator).is_err() == x.checked_mul(y).is_none());
}

/// **A zero denominator is refused for every pair of operands**, a zero numerator included.
#[rule]
pub fn a_zero_denominator_is_refused_rather_than_trapping() {
    let (x, y): (i128, i128) = (nondet(), nondet());

    cvlr_assert!(fixed_mul_ceil(x, y, 0).is_err());
}

/// **At any positive scale, the first power refuses exactly when the scale times the base overflows**, as it
/// multiplies before dividing back out: at the 1e18 scale, every base of magnitude above 170141183460469231731.
#[rule]
pub fn raising_to_the_first_power_is_refused_exactly_when_the_scale_times_the_base_overflows() {
    let e = soroban_sdk::Env::default();
    let (base, denominator): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(denominator > 0);

    cvlr_assert!(
        crate::math_utils::bin_pow(&e, base, 1, denominator).is_err()
            == denominator.checked_mul(base).is_none()
    );
}

/// **The zeroth power answers exactly the denominator in both roundings**, for every base and every denominator.
#[rule]
pub fn raising_to_the_zeroth_power_is_never_refused() {
    let e = soroban_sdk::Env::default();
    let (base, denominator): (i128, i128) = (nondet(), nondet());

    cvlr_assert!(crate::math_utils::bin_pow(&e, base, 0, denominator) == Ok(denominator));
    cvlr_assert!(crate::math_utils::bin_pow_ceil(&e, base, 0, denominator) == Ok(denominator));
}

/// Reachability: `nondet_unclamped_operands` that `fixed_mul_ceil` refuses, so `rounding_modes_agree_on_definedness`
/// and `a_fixed_point_product_is_refused_exactly_when_the_numerator_overflows` reach a refusal.
#[rule]
pub fn an_overflowing_fixed_point_product_is_reachable() {
    let (x, y, denominator) = nondet_unclamped_operands();

    cvlr_satisfy!(fixed_mul_ceil(x, y, denominator).is_err());
}
