//! The accrual's debt growth by parts: what it hands `bin_pow`, what it charges for the multiplier it gets
//! back, and why that charge never shrinks a non-negative debt. The first rule reads the `bin_pow` summary's
//! record, so the file exists only on the summarized build.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::{Env, I256};

use crate::{
    accrual::{Accrual, AccrualModel},
    certora_spec::{
        i256_model::{cmp, sign},
        summaries::{BIN_POW_BASE, BIN_POW_EXP, BIN_POW_RESULT},
        summary_rules::nondet_i256,
    },
    constants::{BPS_FACTOR, SCALED_FIXED_POINT_DENOMINATOR, SECONDS_IN_YEAR},
    interest_rate::compound_debt_unsummarized,
    math_utils,
};

/// The new debt's two candidates, computed call for call as `compound_debt` does: `debt · multiplier / one`
/// truncated toward zero, and one more. Which one the code takes turns on an `I256` equality the prover may decide
/// either way, so the rules carry both.
fn rounded_debt_candidates(e: &Env, debt: i128, multiplier: i128) -> (Option<i128>, Option<i128>) {
    let a = math_utils::i256(e, debt);
    let b = math_utils::i256(e, multiplier);
    let denom = math_utils::i256(e, SCALED_FIXED_POINT_DENOMINATOR);
    let floor = a.mul(&b).div(&denom);
    let up = floor.add(&I256::from_i32(e, 1));
    (math_utils::narrow(e, &floor), math_utils::narrow(e, &up))
}

/// **A non-negative rate compounds from a growth factor of at least one**: over a positive time, a successful
/// `compute_multiplier` hands `bin_pow` exactly `1e18 + apr·1e14 / SECONDS_IN_YEAR` and the elapsed seconds, and
/// returns what it gets back.
#[rule]
pub fn compounding_starts_from_a_growth_of_at_least_one() {
    let e = Env::default();
    let (apr_bps, seconds): (i128, u64) = (nondet(), nondet());
    cvlr_assume!(apr_bps >= 0 && seconds > 0);

    let multiplier = AccrualModel::Compounded.compute_multiplier(&e, apr_bps, seconds);
    cvlr_assume!(multiplier.is_ok());

    let (base, exp, result) = unsafe { (BIN_POW_BASE, BIN_POW_EXP, BIN_POW_RESULT) };
    let scaled_apr = apr_bps.fixed_mul_ceil(SCALED_FIXED_POINT_DENOMINATOR, BPS_FACTOR);
    cvlr_assert!(base >= SCALED_FIXED_POINT_DENOMINATOR);
    cvlr_assert!(scaled_apr.is_some_and(|scaled| {
        base == SCALED_FIXED_POINT_DENOMINATOR + scaled / SECONDS_IN_YEAR as i128
    }));
    cvlr_assert!(exp == seconds);
    cvlr_assert!(multiplier.unwrap() == result);
}

/// **`compound_debt` charges the rounded product of debt and multiplier**: for any two `i128`s it fails or
/// returns one of the two candidates. The native twin pins which: up whenever the division is inexact.
#[rule]
pub fn an_accrual_charges_the_rounded_product_of_debt_and_multiplier() {
    let e = Env::default();
    let (debt, multiplier): (i128, i128) = (nondet(), nondet());

    let charged = compound_debt_unsummarized(&e, debt, multiplier).ok();

    let (floor, up) = rounded_debt_candidates(&e, debt, multiplier);
    cvlr_assert!(charged.is_none() || charged == floor || charged == up);
}

/// **Neither candidate shrinks a non-negative debt by a multiplier of at least one.** With the two rules above
/// and the `bin_pow` summary, an accrual never shrinks a non-negative debt.
#[rule]
pub fn a_rounded_debt_times_at_least_one_is_at_least_the_debt() {
    let e = Env::default();
    let (debt, multiplier): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(debt >= 0 && multiplier >= SCALED_FIXED_POINT_DENOMINATOR);

    let (floor, up) = rounded_debt_candidates(&e, debt, multiplier);

    cvlr_assert!(floor.is_none() || floor.unwrap() >= debt);
    cvlr_assert!(up.is_none() || up.unwrap() >= debt);
}

/// **Widening keeps the order of two values**, and the sign of one: the rounding's operands are ordered
/// as the `i128`s they came from.
#[rule]
pub fn widening_keeps_the_order_of_two_values() {
    let e = Env::default();
    let (a, b): (i128, i128) = (nondet(), nondet());

    cvlr_assert!(cmp(&e, &math_utils::i256(&e, a), &math_utils::i256(&e, b)) == a.cmp(&b));
    cvlr_assert!(sign(&e, &math_utils::i256(&e, a)) == a.cmp(&0));
}

/// **Narrowing keeps a widened lower bound**: a value no smaller than a widened `d` narrows to nothing or
/// to no less than `d`.
#[rule]
pub fn narrowing_keeps_a_widened_lower_bound() {
    let e = Env::default();
    let (x, d) = (nondet_i256(&e), nondet::<i128>());
    cvlr_assume!(cmp(&e, &x, &math_utils::i256(&e, d)).is_ge());

    let narrowed = math_utils::narrow(&e, &x);

    cvlr_assert!(narrowed.is_none() || narrowed.unwrap() >= d);
}

/// **Adding one raises a value**, the rounded-up candidate's step.
#[rule]
pub fn adding_one_raises_a_value() {
    let e = Env::default();
    let x = nondet_i256(&e);

    let up = x.add(&I256::from_i32(&e, 1));

    cvlr_assert!(cmp(&e, &up, &x).is_gt());
}
