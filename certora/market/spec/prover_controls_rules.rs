//! Controls on the prover's own arithmetic and the spec's I256 model: each pins a result on negative operands that a
//! wrong model, such as a `__muloti4` summary wrong on a negative 128-bit product, breaks. Built only on the
//! summarized artifact, leaving the others unchanged; the arithmetic is the same on every build.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{
    certora_spec::i256_model::{from_i128, mul_div_floor, to_i128},
    constants::{BPS_FACTOR, MAX_IR_INTEGRATION_SECONDS},
};

/// **A negative product divides back to its factor**: `(a·b) / b == a` for `a` in `-1000..=-1` and `b` in `1..=7`.
/// With `overflow-checks` every `i128` multiplication lowers to `__muloti4`, so this is the plain `*` the contract
/// writes.
#[rule]
pub fn a_negative_product_divides_back_to_its_factor() {
    let (a, b): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(-1_000 <= a && a <= -1 && 1 <= b && b <= 7);
    cvlr_assert!((a * b) / b == a);
}

/// **The rate controller's error below target is its exact product**: the interval times a negative
/// utilization difference, as `accrue_interest` computes it, equals the negated product of their sizes.
#[rule]
pub fn the_controllers_error_below_target_is_its_exact_product() {
    let (seconds, difference): (u64, i128) = (nondet(), nondet());
    cvlr_assume!(1 <= seconds && seconds <= MAX_IR_INTEGRATION_SECONDS);
    cvlr_assume!(-BPS_FACTOR <= difference && difference <= -1);
    cvlr_assert!(
        (seconds as i128).checked_mul(difference) == Some(-((seconds as i128) * -difference))
    );
}

/// **The I256 model floors the negative quotients -7/2, -6/2 and -1/3 down**, inexact and exact. The prover's I256
/// `rem_euclid` reads -7 rem 2 as -1, so the model tests that remainder for zero, which the error leaves intact, not
/// for a positive sign. The three cases take both sides of that test.
#[rule]
pub fn the_i256_models_floor_of_a_negative_product_rounds_down() {
    let e = Env::default();
    let case: u32 = nondet();
    let (a, z, floor) = match case {
        0 => (-7, 2, -4),
        1 => (-6, 2, -3),
        _ => (-1, 3, -1),
    };
    let modeled = mul_div_floor(&e, &from_i128(&e, a), &from_i128(&e, 1), &from_i128(&e, z));
    cvlr_assert!(to_i128(&e, &modeled) == Some(floor));
}

/// **An `i128` Euclidean remainder of a negative is non-negative**, below the divisor and consistent with
/// the Euclidean quotient, for the same operand ranges: the crate's 128-bit floor and ceiling branch on it.
#[rule]
pub fn an_i128_euclidean_remainder_of_a_negative_is_non_negative() {
    let (a, b): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(-1_000 <= a && a <= -1 && 1 <= b && b <= 7);
    let remainder = a.rem_euclid(b);
    cvlr_assert!(0 <= remainder && remainder < b);
    cvlr_assert!(a.div_euclid(b) * b + remainder == a);
}
