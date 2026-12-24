//! At its scale and one base of at least one, `bin_pow` is monotone in its exponent: the fact its summary grants a
//! call against the last successful call at that base, which `accrual_is_monotone_in_time` reads.
//!
//! Proved by induction over an `m`-run and an `n`-run side by side at one base, `m ≤ n`, each pass the code's own
//! (`bin_pow_step_body!`) over `floor_step`, which grants only facts proved here and in `summary_rules.rs`. The
//! `invariant` holds at the start (`one ≤ b`, or for `m = 1` the base already paid:
//! `raising_to_the_first_power_gives_the_base_back`), each pass keeps it
//! (`a_side_by_side_bin_pow_pass_keeps_the_order_invariant`), and once both runs leave, `e_m = e_n = 0` gives
//! `r_m ≤ r_n`, which narrowing keeps (`narrowing_keeps_the_order_of_two_values`). At `m = 0` the answer is one,
//! which every answer at such a base reaches (`raising_at_least_one_keeps_at_least_one`).

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{
    certora_spec::{
        i256_model::{cmp, from_i128, sign},
        summary_rules::nondet_i256,
    },
    constants::SCALED_FIXED_POINT_DENOMINATOR,
    math_utils::{
        bin_pow_step_body, bin_pow_unsummarized, i256_fixed_mul_floor_unsummarized, narrow,
    },
};

// An `I256`'s value, high half signed: what the floor step reads of its objects (`i256_model::pieces`), so a
// pass here carries values and makes no host call. Ordered as a tuple, it is ordered as the value.
type Value = (i128, u128);

const ONE: Value = (0, SCALED_FIXED_POINT_DENOMINATOR as u128);
const ZERO: Value = (0, 0);

// The floor steps since `forget_steps`, at `bin_pow`'s scale: the two operands and the answer. A static the rule
// writes starts arbitrary in the prover, so each pass rule empties the record first.
type Step = (Value, Value, Value);
static mut STEPS: u32 = 0;
static mut STEP_0: Step = (ZERO, ZERO, ZERO);
static mut STEP_1: Step = (ZERO, ZERO, ZERO);
static mut STEP_2: Step = (ZERO, ZERO, ZERO);
static mut STEP_3: Step = (ZERO, ZERO, ZERO);

fn forget_steps() {
    unsafe { core::ptr::write_volatile(core::ptr::addr_of_mut!(STEPS), 0) };
}

// `a <= b` without a branch: a branch per comparison multiplies a pass rule's paths.
fn at_most(a: Value, b: Value) -> bool {
    (a.0 < b.0) | ((a.0 == b.0) & (a.1 <= b.1))
}

fn same(a: Value, b: Value) -> bool {
    (a.0 == b.0) & (a.1 == b.1)
}

// Two floor steps by one scale are ordered as what they scale: by one scale object
// (`the_floor_step_keeps_the_order_of_what_it_scales`), and so by one scale value, which a step reads only by
// value (`the_floor_step_reads_its_scale_by_value`).
fn ordered_as_scaled(earlier: Step, x: Value, y: Value, scaled: Value) {
    let (x0, y0, scaled0) = earlier;
    let by_one_scale = same(y0, y) & at_most(ZERO, y);
    cvlr_assume!(!(by_one_scale & at_most(ZERO, x0) & at_most(x0, x)) | at_most(scaled0, scaled));
    cvlr_assume!(!(by_one_scale & at_most(ZERO, x) & at_most(x, x0)) | at_most(scaled, scaled0));
}

/// `math_utils::i256_fixed_mul_floor` at `bin_pow`'s scale, on values: any value, except that a non-negative
/// operand scaled by at least one comes back no smaller, a non-negative scale by an operand of at least one
/// comes back no smaller, by exactly one the operand comes back, and two steps by one non-negative scale are
/// ordered as the non-negative values they scale (`summary_rules.rs` and the facts below). It records up to four
/// steps since `forget_steps`, two passes' worth, and assumes no fifth.
fn floor_step(_e: &Env, x: &Value, y: &Value, denominator: &Value) -> Value {
    let scaled: Value = (nondet(), nondet());
    let (x, y) = (*x, *y);
    if same(*denominator, ONE) {
        cvlr_assume!(!(at_most(ONE, y) & at_most(ZERO, x)) | at_most(x, scaled));
        cvlr_assume!(!(at_most(ONE, x) & at_most(ZERO, y)) | at_most(y, scaled));
        cvlr_assume!(!same(y, ONE) | same(scaled, x));
        let step = (x, y, scaled);
        unsafe {
            let steps = core::ptr::read_volatile(core::ptr::addr_of!(STEPS));
            if steps > 0 {
                ordered_as_scaled(STEP_0, x, y, scaled);
            }
            if steps > 1 {
                ordered_as_scaled(STEP_1, x, y, scaled);
            }
            if steps > 2 {
                ordered_as_scaled(STEP_2, x, y, scaled);
            }
            match steps {
                0 => STEP_0 = step,
                1 => STEP_1 = step,
                2 => STEP_2 = step,
                3 => STEP_3 = step,
                _ => cvlr_assume!(false),
            }
            core::ptr::write_volatile(core::ptr::addr_of_mut!(STEPS), steps + 1);
        }
    }
    scaled
}

/// One pass of `bin_pow`'s loop, the code's own body over `floor_step`; whether it was the last.
fn pass(e: &Env, result_w: &mut Value, base_w: &mut Value, exp: &mut u64, denom: &Value) -> bool {
    use floor_step as i256_fixed_mul_floor;
    bin_pow_step_body!(e, *result_w, *base_w, *exp, *denom, return true);
    false
}

/// A base of at least one, and a run's result between one and it.
fn base_and_result() -> (Value, Value) {
    let (base, result): (Value, Value) = ((nondet(), nondet()), (nondet(), nondet()));
    cvlr_assume!(at_most(ONE, base) & at_most(ONE, result) & at_most(result, base));
    (base, result)
}

/// **At `bin_pow`'s scale, a floor step by an operand of at least one never shrinks a non-negative scale.**
#[rule]
pub fn the_floor_step_by_at_least_one_never_shrinks_its_scale() {
    let e = Env::default();
    let (x, y) = (nondet_i256(&e), nondet_i256(&e));
    let one = from_i128(&e, SCALED_FIXED_POINT_DENOMINATOR);
    cvlr_assume!(cmp(&e, &x, &one).is_ge() && sign(&e, &y).is_ge());

    let scaled = i256_fixed_mul_floor_unsummarized(&e, &x, &y, &one);

    cvlr_assert!(cmp(&e, &scaled, &y).is_ge());
}

/// **At `bin_pow`'s scale, two floor steps by one non-negative scale are ordered as the non-negative values
/// they scale.**
#[rule]
pub fn the_floor_step_keeps_the_order_of_what_it_scales() {
    let e = Env::default();
    let (x0, x1, y) = (nondet_i256(&e), nondet_i256(&e), nondet_i256(&e));
    let one = from_i128(&e, SCALED_FIXED_POINT_DENOMINATOR);
    cvlr_assume!(sign(&e, &x0).is_ge() && cmp(&e, &x0, &x1).is_le() && sign(&e, &y).is_ge());

    let scaled0 = i256_fixed_mul_floor_unsummarized(&e, &x0, &y, &one);
    let scaled1 = i256_fixed_mul_floor_unsummarized(&e, &x1, &y, &one);

    cvlr_assert!(cmp(&e, &scaled0, &scaled1).is_le());
}

/// **At `bin_pow`'s scale, a floor step reads its scale by value**: two scale objects of one value give one
/// answer.
#[rule]
pub fn the_floor_step_reads_its_scale_by_value() {
    let e = Env::default();
    let (x, y0, y1) = (nondet_i256(&e), nondet_i256(&e), nondet_i256(&e));
    let one = from_i128(&e, SCALED_FIXED_POINT_DENOMINATOR);
    cvlr_assume!(cmp(&e, &y0, &y1).is_eq());

    let scaled0 = i256_fixed_mul_floor_unsummarized(&e, &x, &y0, &one);
    let scaled1 = i256_fixed_mul_floor_unsummarized(&e, &x, &y1, &one);

    cvlr_assert!(cmp(&e, &scaled0, &scaled1).is_eq());
}

/// **A pass keeps a run's result at least one and, if the run goes on, at most its base**, itself at least one.
#[rule]
pub fn a_bin_pow_pass_keeps_a_runs_result_at_most_its_base() {
    let e = Env::default();
    forget_steps();
    let (mut base, mut result) = base_and_result();
    let mut exp: u64 = nondet();
    cvlr_assume!(exp >= 1);

    let last = pass(&e, &mut result, &mut base, &mut exp, &ONE);

    cvlr_assert!(at_most(ONE, result));
    if !last {
        cvlr_assert!(at_most(ONE, base) & at_most(result, base));
    }
}

/// **Two ordered runs at one base and exponent stay ordered through a pass**, leave together and square their base
/// alike.
#[rule]
pub fn a_bin_pow_pass_at_one_exponent_keeps_two_runs_ordered() {
    let e = Env::default();
    forget_steps();
    let (base, mut result_m) = base_and_result();
    let mut result_n: Value = (nondet(), nondet());
    cvlr_assume!(at_most(ONE, result_n) & at_most(result_n, base) & at_most(result_m, result_n));
    let exp: u64 = nondet();
    cvlr_assume!(exp >= 1);
    let (mut exp_m, mut exp_n, mut base_m, mut base_n) = (exp, exp, base, base);

    let last_m = pass(&e, &mut result_m, &mut base_m, &mut exp_m, &ONE);
    let last_n = pass(&e, &mut result_n, &mut base_n, &mut exp_n, &ONE);

    cvlr_assert!((last_m == last_n) & (exp_m == exp_n));
    cvlr_assert!(at_most(result_m, result_n));
    if !last_m {
        cvlr_assert!(same(base_m, base_n));
    }
}

/// **A run behind another stays behind through a pass**: its exponent no larger, its result no higher than the
/// other's once their exponents meet and than their base while they differ, which it squares alike if it goes on.
#[rule]
pub fn a_bin_pow_pass_keeps_a_run_behind_another_below_it_or_their_base() {
    let e = Env::default();
    forget_steps();
    let (base, mut result_m) = base_and_result();
    let mut result_n: Value = (nondet(), nondet());
    cvlr_assume!(at_most(ONE, result_n) & at_most(result_n, base));
    let (mut exp_m, mut exp_n): (u64, u64) = (nondet(), nondet());
    cvlr_assume!((1 <= exp_m) & (exp_m < exp_n));
    let (mut base_m, mut base_n) = (base, base);

    let last_m = pass(&e, &mut result_m, &mut base_m, &mut exp_m, &ONE);
    let last_n = pass(&e, &mut result_n, &mut base_n, &mut exp_n, &ONE);

    cvlr_assert!(exp_m <= exp_n);
    if exp_m == exp_n {
        cvlr_assert!(at_most(result_m, result_n));
    } else {
        cvlr_assert!(!last_n & at_most(result_m, base_n));
    }
    if !last_m {
        cvlr_assert!(same(base_m, base_n));
    }
}

/// **A run that has left stays no higher than one still running**: than its result once that one leaves too, else
/// than its base.
#[rule]
pub fn a_bin_pow_pass_keeps_a_finished_run_below_one_still_running() {
    let e = Env::default();
    forget_steps();
    let (mut base, mut result) = base_and_result();
    let finished: Value = (nondet(), nondet());
    cvlr_assume!(at_most(finished, base));
    let mut exp: u64 = nondet();
    cvlr_assume!(exp >= 1);

    let last = pass(&e, &mut result, &mut base, &mut exp, &ONE);

    if last {
        cvlr_assert!(at_most(finished, result));
    } else {
        cvlr_assert!(at_most(finished, base));
    }
}

/// **One side-by-side pass keeps the order `invariant`**, whichever of the two runs still go: the step the per-run
/// and three side-by-side `a_bin_pow_pass_*` rules above take by case.
#[rule]
pub fn a_side_by_side_bin_pow_pass_keeps_the_order_invariant() {
    let e = Env::default();
    forget_steps();
    let (going_m, going_n): (bool, bool) = (nondet(), nondet());
    let (mut base_m, mut result_m): (Value, Value) = ((nondet(), nondet()), (nondet(), nondet()));
    let (mut base_n, mut result_n): (Value, Value) = ((nondet(), nondet()), (nondet(), nondet()));
    let (mut exp_m, mut exp_n): (u64, u64) = (nondet(), nondet());
    cvlr_assume!(invariant(going_m, going_n, (base_m, result_m, exp_m), (base_n, result_n, exp_n)));

    let left_m = going_m && pass(&e, &mut result_m, &mut base_m, &mut exp_m, &ONE);
    let left_n = going_n && pass(&e, &mut result_n, &mut base_n, &mut exp_n, &ONE);

    let (going_m, going_n) = (going_m && !left_m, going_n && !left_n);
    cvlr_assert!(invariant(going_m, going_n, (base_m, result_m, exp_m), (base_n, result_n, exp_n)));
}

/// The invariant between the passes of an `m`-run and an `n`-run at one base, `m ≤ n`: each run's base, result
/// and exponent left, and whether it is still going.
fn invariant(going_m: bool, going_n: bool, m: (Value, Value, u64), n: (Value, Value, u64)) -> bool {
    let ((base_m, result_m, exp_m), (base_n, result_n, exp_n)) = (m, n);
    let running = |base: Value, result: Value, exp: u64| {
        at_most(ONE, result) & at_most(result, base) & (exp >= 1)
    };
    match (going_m, going_n) {
        (true, true) => {
            running(base_m, result_m, exp_m)
                & running(base_n, result_n, exp_n)
                & same(base_m, base_n)
                & (exp_m <= exp_n)
                & ((exp_m != exp_n) | at_most(result_m, result_n))
                & ((exp_m == exp_n) | at_most(result_m, base_m))
        }
        (false, true) => running(base_n, result_n, exp_n) & at_most(result_m, base_n),
        (false, false) => at_most(result_m, result_n),
        (true, false) => false,
    }
}

/// **Raising to the first power gives the base back**, or refuses: the `m = 1` run starts as one that has left
/// with the base paid.
#[rule]
pub fn raising_to_the_first_power_gives_the_base_back() {
    let e = Env::default();
    let base: i128 = nondet();
    let raised = bin_pow_unsummarized(&e, base, 1, SCALED_FIXED_POINT_DENOMINATOR);
    cvlr_assert!(raised.is_err() || raised == Ok(base));
}

/// **Narrowing keeps the order of two values** that both narrow.
#[rule]
pub fn narrowing_keeps_the_order_of_two_values() {
    let e = Env::default();
    let (x, y) = (nondet_i256(&e), nondet_i256(&e));
    cvlr_assume!(cmp(&e, &x, &y).is_le());

    let (narrow_x, narrow_y) = (narrow(&e, &x), narrow(&e, &y));

    cvlr_assert!(
        narrow_x.is_none() || narrow_y.is_none() || narrow_x.unwrap() <= narrow_y.unwrap()
    );
}
