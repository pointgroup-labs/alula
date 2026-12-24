//! Soundness of `summaries.rs`: each rule runs a kept original and asserts a fact its summary grants; the
//! summaries' docs name the facts proved elsewhere. I256 values are ordered through `i256_model`, since the
//! prover orders objects arbitrarily.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::{Env, I256};

use crate::{
    certora_spec::{
        i256_model::{cmp, from_i128, sign},
        summaries::{STEP_WITHOUT_FACTS, TAKE_RATE_SHARE, any_pool},
    },
    constants::{BPS_FACTOR, MAX_IR_MODIFIER, MIN_IR_MODIFIER, SCALED_FIXED_POINT_DENOMINATOR},
    error::MCError,
    interest_rate::{
        compound_debt_unsummarized, next_interest_rate_modifier_unsummarized,
        supply_apr_unsummarized, take_rate_share_unsummarized,
    },
    math_utils::{
        bin_pow_step_unsummarized, bin_pow_unsummarized, i256_fixed_mul_floor_unsummarized,
    },
    pool::Pool,
    spec_helpers::nondet_address,
};

/// Any pool and the clock it is accrued at: the controller's reactivity, target and curve arbitrary too,
/// or the modifier never moves and its band is not tested.
fn accrued_pool(e: &Env) -> (Pool, Pool, Result<(), MCError>, u64) {
    let mut pool = any_pool(e);
    let before = pool.clone();
    let outcome = pool.accrue_interest_unsummarized(e);
    (before, pool, outcome, e.ledger().timestamp())
}

/// **An accrual fails only with a code its summary can return.**
#[rule]
pub fn a_pool_accrual_fails_only_with_its_summarys_codes() {
    let e = Env::default();
    let (_, _, outcome, _) = accrued_pool(&e);
    if let Err(code) = outcome {
        cvlr_assert!(
            code == MCError::InternalError
                || code == MCError::InvalidInputAmount
                || code == MCError::InvalidLoanPoolConfig
                || code == MCError::OverOrUnderflow
        );
    }
}

/// **A successful accrual moves only the fields its summary moves, and stamps the clock.**
#[rule]
pub fn a_pool_accrual_moves_only_its_summarys_fields() {
    let e = Env::default();
    let (before, after, outcome, now) = accrued_pool(&e);
    cvlr_assume!(outcome.is_ok());
    if now == before.last_accrual_timestamp {
        cvlr_assert!(after == before);
    } else {
        cvlr_assert!(after.last_accrual_timestamp == now);
        cvlr_assert!(untouched(&before, &after));
    }
}

/// **Behind its stamp an accrual fails with `InternalError`**, the answer its summary gives there.
#[rule]
pub fn a_pool_accrual_behind_its_stamp_fails_with_internal_error() {
    let e = Env::default();
    let mut pool = any_pool(&e);
    cvlr_assume!(e.ledger().timestamp() < pool.last_accrual_timestamp);
    cvlr_assert!(pool.accrue_interest_unsummarized(&e) == Err(MCError::InternalError));
}

/// **At its stamp an accrual succeeds and moves nothing**, the answer its summary gives there.
#[rule]
pub fn a_pool_accrual_at_its_stamp_succeeds_and_moves_nothing() {
    let e = Env::default();
    let mut pool = any_pool(&e);
    cvlr_assume!(e.ledger().timestamp() == pool.last_accrual_timestamp);
    let before = pool.clone();
    cvlr_assert!(pool.accrue_interest_unsummarized(&e) == Ok(()));
    cvlr_assert!(pool == before);
}

/// **At or past its stamp an accrual never fails with `InternalError`**: the clock check is that code's one
/// source, so the summary answers it only behind the stamp.
#[rule]
pub fn a_pool_accrual_at_or_past_its_stamp_never_fails_with_internal_error() {
    let e = Env::default();
    let mut pool = any_pool(&e);
    cvlr_assume!(e.ledger().timestamp() >= pool.last_accrual_timestamp);
    cvlr_assert!(pool.accrue_interest_unsummarized(&e) != Err(MCError::InternalError));
}

/// **A modifier inside its band stays there through a successful accrual.**
#[rule]
pub fn a_pool_accrual_keeps_the_modifier_in_its_band() {
    let e = Env::default();
    let (before, after, outcome, _) = accrued_pool(&e);
    cvlr_assume!(outcome.is_ok());
    let in_band = |m: i128| MIN_IR_MODIFIER <= m && m <= MAX_IR_MODIFIER;
    cvlr_assert!(
        !in_band(before.interest_rate_modifier_bps) || in_band(after.interest_rate_modifier_bps)
    );
}

/// **A successful accrual never shrinks a non-negative debt.** Over the `bin_pow` and `compound_debt` summaries,
/// whose facts `raising_at_least_one_keeps_at_least_one` and
/// `compounding_a_non_negative_debt_by_at_least_one_never_shrinks_it` prove.
#[rule]
pub fn a_pool_accrual_never_shrinks_a_non_negative_debt() {
    let e = Env::default();
    let (before, after, outcome, _) = accrued_pool(&e);
    cvlr_assume!(outcome.is_ok());
    cvlr_assert!(before.total_borrowed < 0 || after.total_borrowed >= before.total_borrowed);
}

/// **A successful accrual past its stamp grows the take-rate bucket by exactly its share of the debt growth**: it
/// asks `take_rate_share` for the share of exactly that growth at its rate and adds what it gets to the bucket,
/// and `the_take_rate_share_is_the_floor_of_the_growth_at_its_rate` proves that share is the floor.
#[rule]
pub fn a_pool_accrual_books_exactly_the_take_rate_share() {
    let e = Env::default();
    unsafe { TAKE_RATE_SHARE = None };
    let (before, after, outcome, now) = accrued_pool(&e);
    cvlr_assume!(outcome.is_ok() && now != before.last_accrual_timestamp);
    let asked = unsafe { *core::ptr::addr_of!(TAKE_RATE_SHARE) };
    cvlr_assert!(asked.is_some());
    let (growth, rate, share) = asked.unwrap();
    cvlr_assert!(after.total_borrowed.checked_sub(before.total_borrowed) == Some(growth));
    cvlr_assert!(rate == before.config.fee_config.take_rate_bps);
    cvlr_assert!(before.take_rate_fees_sum.checked_add(share) == Some(after.take_rate_fees_sum));
}

/// Everything the summary leaves alone, compared as a whole.
fn untouched(before: &Pool, after: &Pool) -> bool {
    *after
        == Pool {
            total_borrowed: after.total_borrowed,
            take_rate_fees_sum: after.take_rate_fees_sum,
            borrow_apr_bps: after.borrow_apr_bps,
            supply_apr_bps: after.supply_apr_bps,
            last_accrual_timestamp: after.last_accrual_timestamp,
            interest_rate_modifier_bps: after.interest_rate_modifier_bps,
            ..before.clone()
        }
}

pub(crate) fn nondet_i256(e: &Env) -> I256 {
    I256::from_parts(e, nondet(), nondet(), nondet(), nondet())
}

/// **At `bin_pow`'s scale, its floor step never shrinks a non-negative value it scales by at least
/// one,** on unbounded 256-bit operands.
#[rule]
pub fn the_floor_step_never_shrinks_what_it_scales_up() {
    let e = Env::default();
    let (x, y) = (nondet_i256(&e), nondet_i256(&e));
    let scale = from_i128(&e, SCALED_FIXED_POINT_DENOMINATOR);
    cvlr_assume!(cmp(&e, &y, &scale).is_ge() && sign(&e, &x).is_ge());

    let scaled = i256_fixed_mul_floor_unsummarized(&e, &x, &y, &scale);

    cvlr_assert!(cmp(&e, &scaled, &x).is_ge());
}

/// **At `bin_pow`'s scale, its floor step keeps a value of at least one at least one** when it scales
/// by at least one, on unbounded 256-bit operands.
#[rule]
pub fn the_floor_step_keeps_at_least_one_at_least_one() {
    let e = Env::default();
    let (x, y) = (nondet_i256(&e), nondet_i256(&e));
    let scale = from_i128(&e, SCALED_FIXED_POINT_DENOMINATOR);
    cvlr_assume!(cmp(&e, &x, &scale).is_ge() && cmp(&e, &y, &scale).is_ge());

    let scaled = i256_fixed_mul_floor_unsummarized(&e, &x, &y, &scale);

    cvlr_assert!(cmp(&e, &scaled, &scale).is_ge());
}

/// **At `bin_pow`'s scale, its floor step by exactly one is exact.**
#[rule]
pub fn the_floor_step_by_its_own_denominator_is_exact() {
    let e = Env::default();
    let x = nondet_i256(&e);
    let scale = from_i128(&e, SCALED_FIXED_POINT_DENOMINATOR);

    let scaled = i256_fixed_mul_floor_unsummarized(&e, &x, &scale, &scale);

    cvlr_assert!(cmp(&e, &scaled, &x).is_eq());
}

/// **A pass of `bin_pow`'s loop halves the exponent and is the last exactly when that reaches zero.**
#[rule]
pub fn a_bin_pow_pass_halves_the_exponent_and_ends_at_zero() {
    let e = Env::default();
    unsafe { STEP_WITHOUT_FACTS = true };
    let (mut result, mut base) = (nondet_i256(&e), nondet_i256(&e));
    let exp: u64 = nondet();
    let mut halved = exp;
    let scale = from_i128(&e, SCALED_FIXED_POINT_DENOMINATOR);

    let last = bin_pow_step_unsummarized(&e, &mut result, &mut base, &mut halved, &scale);

    cvlr_assert!(halved == exp / 2 && last == (halved == 0));
}

/// **At `bin_pow`'s scale, a pass keeps two operands of at least one at least one**, over the floor
/// step's proved summary: the induction step behind `raising_at_least_one_keeps_at_least_one`.
#[rule]
pub fn a_bin_pow_pass_keeps_operands_of_at_least_one_at_least_one() {
    let e = Env::default();
    unsafe { STEP_WITHOUT_FACTS = false };
    let (mut result, mut base) = (nondet_i256(&e), nondet_i256(&e));
    let mut exp: u64 = nondet();
    let scale = from_i128(&e, SCALED_FIXED_POINT_DENOMINATOR);
    cvlr_assume!(cmp(&e, &result, &scale).is_ge() && cmp(&e, &base, &scale).is_ge());

    bin_pow_step_unsummarized(&e, &mut result, &mut base, &mut exp, &scale);

    cvlr_assert!(cmp(&e, &result, &scale).is_ge() && cmp(&e, &base, &scale).is_ge());
}

/// **At `bin_pow`'s scale, a pass keeps two operands of exactly one at one**, over the floor step's
/// proved summary: the induction step behind `raising_exactly_one_gives_exactly_one`.
#[rule]
pub fn a_bin_pow_pass_keeps_operands_of_exactly_one_at_one() {
    let e = Env::default();
    unsafe { STEP_WITHOUT_FACTS = false };
    let (mut result, mut base) = (nondet_i256(&e), nondet_i256(&e));
    let mut exp: u64 = nondet();
    let scale = from_i128(&e, SCALED_FIXED_POINT_DENOMINATOR);
    cvlr_assume!(cmp(&e, &result, &scale).is_eq() && cmp(&e, &base, &scale).is_eq());

    bin_pow_step_unsummarized(&e, &mut result, &mut base, &mut exp, &scale);

    cvlr_assert!(cmp(&e, &result, &scale).is_eq() && cmp(&e, &base, &scale).is_eq());
}

/// **Compounding a debt fails only with an overflow**, the one code its summary returns.
#[rule]
pub fn compounding_a_debt_fails_only_with_an_overflow() {
    let e = Env::default();
    let (debt, multiplier): (i128, i128) = (nondet(), nondet());
    let charged = compound_debt_unsummarized(&e, debt, multiplier);
    cvlr_assert!(charged.is_ok() || charged == Err(MCError::OverOrUnderflow));
}

/// **A non-negative debt compounded by a multiplier of at least one never shrinks**, the fact the
/// `compound_debt` summary grants.
#[rule]
pub fn compounding_a_non_negative_debt_by_at_least_one_never_shrinks_it() {
    let e = Env::default();
    let (debt, multiplier): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(debt >= 0 && multiplier >= SCALED_FIXED_POINT_DENOMINATOR);
    let charged = compound_debt_unsummarized(&e, debt, multiplier);
    cvlr_assert!(charged.is_err() || charged.unwrap() >= debt);
}

/// **The take-rate share is the floor of the growth at its rate**, and fails only with an overflow: the
/// crate's own floor product, call for call.
#[rule]
pub fn the_take_rate_share_is_the_floor_of_the_growth_at_its_rate() {
    let (accrued, rate): (i128, u32) = (nondet(), nondet());
    cvlr_assert!(
        take_rate_share_unsummarized(accrued, rate)
            == accrued.fixed_mul_floor(rate as i128, BPS_FACTOR).ok_or(MCError::OverOrUnderflow)
    );
}

/// **The take-rate share of a growth lies between nothing and the growth** at a rate within 100 %, the fact
/// the `take_rate_share` summary grants.
#[rule]
pub fn the_take_rate_share_of_a_growth_is_between_nothing_and_the_growth() {
    let (accrued, rate): (i128, u32) = (nondet(), nondet());
    cvlr_assume!(accrued >= 0 && rate as i128 <= BPS_FACTOR);
    let share = take_rate_share_unsummarized(accrued, rate).ok();
    cvlr_assert!(share.is_none_or(|share| 0 <= share && share <= accrued));
}

/// **The supply rate fails only with an overflow**, the one code its summary returns.
#[rule]
pub fn the_supply_rate_fails_only_with_an_overflow() {
    let (borrow, utilization, take_rate): (i128, i128, u32) = (nondet(), nondet(), nondet());
    let rate = supply_apr_unsummarized(borrow, utilization, take_rate);
    cvlr_assert!(rate.is_ok() || rate == Err(MCError::OverOrUnderflow));
}

/// **The supply rate lies between nothing and its lent share** `⌊borrow · utilization / 10⁴⌋`, and overflows where
/// that share does, from a borrow rate of at least zero, a utilization within 100 % and a take rate within 100 %:
/// the `supply_apr` summary's facts except its bound by the borrow rate (`accrual_fact_rules.rs`).
#[rule]
pub fn the_supply_rate_is_between_nothing_and_the_borrow_rate() {
    let (borrow, utilization, take_rate): (i128, i128, u32) = (nondet(), nondet(), nondet());
    cvlr_assume!(borrow >= 0 && (0..=BPS_FACTOR).contains(&utilization));
    cvlr_assume!(take_rate as i128 <= BPS_FACTOR);
    let rate = supply_apr_unsummarized(borrow, utilization, take_rate);
    match borrow.fixed_mul_floor(utilization, BPS_FACTOR) {
        None => cvlr_assert!(rate.is_err()),
        Some(lent_share) => {
            cvlr_assert!(rate.is_err() || rate.is_ok_and(|rate| 0 <= rate && rate <= lent_share))
        }
    }
}

/// **The rate controller fails only with an overflow**, the one code its summary returns.
#[rule]
pub fn the_rate_controller_fails_only_with_an_overflow() {
    let (modifier, diff, seconds, reactivity): (i128, i128, u64, u32) =
        (nondet(), nondet(), nondet(), nondet());
    let next = next_interest_rate_modifier_unsummarized(modifier, diff, seconds, reactivity);
    cvlr_assert!(next.is_ok() || next == Err(MCError::OverOrUnderflow));
}

/// **The rate controller keeps a modifier inside its band there, and moves it with the error**: up at or
/// above the target utilization, down below it, for any interval and reactivity.
#[rule]
pub fn the_rate_controller_keeps_the_band_and_moves_with_the_error() {
    let (modifier, diff, seconds, reactivity): (i128, i128, u64, u32) =
        (nondet(), nondet(), nondet(), nondet());
    let in_band = |m: i128| MIN_IR_MODIFIER <= m && m <= MAX_IR_MODIFIER;
    cvlr_assume!(in_band(modifier));
    let next = next_interest_rate_modifier_unsummarized(modifier, diff, seconds, reactivity);
    cvlr_assume!(next.is_ok());
    let next = next.unwrap();
    cvlr_assert!(in_band(next));
    cvlr_assert!(diff < 0 || next >= modifier);
    cvlr_assert!(diff >= 0 || next <= modifier);
}

/// **A pool read fails only with its summary's code**, the one fact `pool_try_get` grants.
#[rule]
pub fn a_pool_read_fails_only_with_its_summarys_code() {
    let e = Env::default();
    let address = nondet_address(&e);
    let refused_otherwise = match Pool::try_get_unsummarized(&e, &address) {
        Ok(_) => false,
        Err(code) => code != MCError::PoolDoesNotExist,
    };
    cvlr_assert!(!refused_otherwise);
}

/// **Raising to the zeroth power gives exactly one**, the branch the `bin_pow` summary copies.
#[rule]
pub fn raising_to_the_zeroth_power_gives_exactly_one() {
    let e = Env::default();
    let base: i128 = nondet();
    let raised = bin_pow_unsummarized(&e, base, 0, SCALED_FIXED_POINT_DENOMINATOR);
    cvlr_assert!(raised == Ok(SCALED_FIXED_POINT_DENOMINATOR));
}

/// **A base of at least one never raises to less than one**, for every `u64` exponent, through the real
/// loop over the proved pass summary. The accrual's multiplier stands on this.
#[rule]
pub fn raising_at_least_one_keeps_at_least_one() {
    let e = Env::default();
    unsafe { STEP_WITHOUT_FACTS = false };
    let (base, exp): (i128, u64) = (nondet(), nondet());
    cvlr_assume!(base >= SCALED_FIXED_POINT_DENOMINATOR);
    let raised = bin_pow_unsummarized(&e, base, exp, SCALED_FIXED_POINT_DENOMINATOR);
    cvlr_assert!(raised.is_err() || raised.unwrap() >= SCALED_FIXED_POINT_DENOMINATOR);
}

/// **Exactly one raises to exactly one**: every pass multiplies by one, which the pass summary keeps exact.
#[rule]
pub fn raising_exactly_one_gives_exactly_one() {
    let e = Env::default();
    unsafe { STEP_WITHOUT_FACTS = false };
    let exp: u64 = nondet();
    let raised = bin_pow_unsummarized(
        &e,
        SCALED_FIXED_POINT_DENOMINATOR,
        exp,
        SCALED_FIXED_POINT_DENOMINATOR,
    );
    cvlr_assert!(raised.is_err() || raised.unwrap() == SCALED_FIXED_POINT_DENOMINATOR);
}

/// **At `bin_pow`'s scale, `bin_pow` fails only with an overflow**, the one code its summary returns.
#[rule]
pub fn raising_fails_only_with_its_summarys_code() {
    let e = Env::default();
    unsafe { STEP_WITHOUT_FACTS = true };
    let (base, exp): (i128, u64) = (nondet(), nondet());
    let raised = bin_pow_unsummarized(&e, base, exp, SCALED_FIXED_POINT_DENOMINATOR);
    cvlr_assert!(raised.is_ok() || raised == Err(MCError::OverOrUnderflow));
}
