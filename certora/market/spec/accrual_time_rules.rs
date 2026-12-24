//! The accrual against the clock, on the `certora-summaries` build through the original `accrue_interest`:
//! `bin_pow` and `compound_debt` are summaries there that record their calls, so a rule reads what the accrual
//! asked them.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::Env;

use crate::{
    certora_spec::{
        pool_accrual_rules::accruable_pool,
        summaries::{BIN_POW_BASE, BIN_POW_EXP, BIN_POW_RESULT, COMPOUND_DEBT},
    },
    constants::{BPS_FACTOR, SCALED_FIXED_POINT_DENOMINATOR, SECONDS_IN_YEAR},
    interest_rate::compound_debt_unsummarized,
    interest_rate_model::InterestRate,
};

/// **A successful accrual past its stamp compounds the debt over exactly the elapsed time, at the curve's rate**:
/// on an `accruable_pool`, it asks `bin_pow` for the growth of the borrow APR it computes and stores (the curve at
/// the pool's utilization times its rate modifier) over `now - stamp` seconds, unclamped, and charges
/// `compound_debt` of the old debt and that multiplier.
#[rule]
pub fn an_accrual_compounds_the_debt_over_exactly_the_elapsed_time() {
    let e = Env::default();
    let mut pool = accruable_pool(&e);
    let now = e.ledger().timestamp();
    cvlr_assume!(pool.last_accrual_timestamp < now);
    let before = pool.clone();
    let utilization = before.compute_utilization_ratio_bps().unwrap();
    let apr = before
        .config
        .interest_rate_model
        .compute_borrow_apr(utilization)
        .unwrap()
        .fixed_mul_ceil(before.interest_rate_modifier_bps, BPS_FACTOR)
        .unwrap();
    unsafe { COMPOUND_DEBT = None };

    cvlr_assume!(pool.accrue_interest_unsummarized(&e).is_ok());

    let (base, exp, multiplier) = unsafe { (BIN_POW_BASE, BIN_POW_EXP, BIN_POW_RESULT) };
    let growth = apr
        .fixed_mul_ceil(SCALED_FIXED_POINT_DENOMINATOR, BPS_FACTOR)
        .map(|scaled| SCALED_FIXED_POINT_DENOMINATOR + scaled / SECONDS_IN_YEAR as i128);
    cvlr_assert!(exp == now - before.last_accrual_timestamp);
    cvlr_assert!(pool.borrow_apr_bps == apr);
    cvlr_assert!(growth == Some(base));
    cvlr_assert!(
        unsafe { COMPOUND_DEBT } == Some((before.total_borrowed, multiplier, pool.total_borrowed))
    );
}

/// **Compounding one debt by a larger multiplier never charges less**: for a non-negative debt and multipliers
/// of at least one, two rounded products that both fit follow the multipliers' order. This justifies
/// `summaries::compound_debt`'s order across two calls.
#[rule]
pub fn compounding_by_a_larger_multiplier_never_charges_less() {
    let e = Env::default();
    let (debt, smaller, larger): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(debt >= 0);
    cvlr_assume!(SCALED_FIXED_POINT_DENOMINATOR <= smaller && smaller <= larger);

    let less = compound_debt_unsummarized(&e, debt, smaller);
    let more = compound_debt_unsummarized(&e, debt, larger);

    if let (Ok(less), Ok(more)) = (less, more) {
        cvlr_assert!(less <= more);
    }
}

/// **A longer wait never accrues less debt**: of two copies of one `accruable_pool` with a non-negative debt, both
/// accrued successfully to now, the earlier-stamped one owes at least as much. With
/// `a_zero_length_accrual_moves_no_field`, the accrual is zero at zero elapsed time and monotone in it.
#[rule]
pub fn a_longer_wait_never_accrues_less_debt() {
    let e = Env::default();
    let now = e.ledger().timestamp();
    let mut shorter = accruable_pool(&e);
    cvlr_assume!(shorter.total_borrowed >= 0);
    let mut longer = shorter.clone();
    longer.last_accrual_timestamp = nondet();
    cvlr_assume!(longer.last_accrual_timestamp <= shorter.last_accrual_timestamp);
    cvlr_assume!(shorter.last_accrual_timestamp <= now);

    cvlr_assume!(shorter.accrue_interest_unsummarized(&e).is_ok());
    cvlr_assume!(longer.accrue_interest_unsummarized(&e).is_ok());

    cvlr_assert!(longer.total_borrowed >= shorter.total_borrowed);
}
