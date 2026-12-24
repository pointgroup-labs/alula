//! The pool's share/token conversions and borrowing headroom, and the arithmetic facts the conversion rules
//! assume.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::{Env, I256, unwrap::UnwrapOptimized};

use crate::{certora_spec::i256_model, pool::Pool};

/// A holding of `0..=S` shares in a pool of `S > 0` shares and `T ≥ 0` tokens.
fn nondet_holding() -> (i128, i128, i128) {
    let (shares, total_shares, total_tokens): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(0 <= shares && shares <= total_shares);
    cvlr_assume!(0 < total_shares && 0 <= total_tokens);
    (shares, total_shares, total_tokens)
}

/// **Holding nothing is worth nothing** in both directions of rounding, at `nondet_holding`'s totals.
#[rule]
pub fn no_shares_are_worth_no_tokens() {
    let e = Env::default();
    let (_, total_shares, total_tokens) = nondet_holding();

    cvlr_assert!(
        Pool::compute_tokens_from_shares_floor(&e, 0, total_shares, total_tokens) == Ok(0)
    );
    cvlr_assert!(Pool::compute_tokens_from_shares_ceil(&e, 0, total_shares, total_tokens) == Ok(0));
}

/// **A claim to more shares than exist is refused rather than priced**, in both roundings, at non-negative totals.
#[rule]
pub fn claiming_more_shares_than_exist_is_refused() {
    let e = Env::default();
    let (shares, total_shares, total_tokens): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(0 <= total_shares && total_shares < shares);
    cvlr_assume!(0 <= total_tokens);

    cvlr_assert!(
        Pool::compute_tokens_from_shares_floor(&e, shares, total_shares, total_tokens).is_err()
    );
    cvlr_assert!(
        Pool::compute_tokens_from_shares_ceil(&e, shares, total_shares, total_tokens).is_err()
    );
}

/// **No holding is worth more than the pool holds** at the floor, over `nondet_holding`.
#[rule]
pub fn no_holding_is_worth_more_than_the_pool() {
    let e = Env::default();
    let (shares, total_shares, total_tokens) = nondet_holding();

    let floor = Pool::compute_tokens_from_shares_floor(&e, shares, total_shares, total_tokens);
    cvlr_assert!(floor.unwrap() <= total_tokens);
}

/// **Rounding up is worth at least as much as rounding down, and at most one unit more**, over `nondet_holding`.
#[rule]
pub fn rounding_direction_costs_at_most_one_unit() {
    let e = Env::default();
    let (shares, total_shares, total_tokens) = nondet_holding();

    let floor =
        Pool::compute_tokens_from_shares_floor(&e, shares, total_shares, total_tokens).unwrap();
    let ceil =
        Pool::compute_tokens_from_shares_ceil(&e, shares, total_shares, total_tokens).unwrap();

    cvlr_assert!(ceil >= floor);
    cvlr_assert!(ceil - floor <= 1);
}

/// **More shares are never worth fewer tokens** at the floor, for holdings `0 ≤ f ≤ m ≤ S` at `S > 0` shares and
/// `T ≥ 0` tokens.
#[rule]
pub fn more_shares_are_worth_no_less() {
    let e = Env::default();
    let (total_shares, total_tokens): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 < total_shares && 0 <= total_tokens);

    let (fewer, more): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 <= fewer && fewer <= more && more <= total_shares);

    let value_fewer = Pool::compute_tokens_from_shares_floor(&e, fewer, total_shares, total_tokens);
    let value_more = Pool::compute_tokens_from_shares_floor(&e, more, total_shares, total_tokens);

    cvlr_assert!(value_fewer.unwrap() <= value_more.unwrap());
}

/// Holdings `0 ≤ f ≤ m ≤ S` at `S > 0` shares and `T ≥ 0` tokens, as `more_shares_are_worth_no_less` draws them.
fn nondet_two_holdings() -> (i128, i128, i128, i128) {
    let (total_shares, total_tokens): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 < total_shares && 0 <= total_tokens);
    let (fewer, more): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 <= fewer && fewer <= more && more <= total_shares);
    (total_shares, total_tokens, fewer, more)
}

/// `more_shares_are_worth_no_less`'s conversions and assertion.
fn more_is_worth_no_less(e: &Env, total_shares: i128, total_tokens: i128, fewer: i128, more: i128) {
    let value_fewer = Pool::compute_tokens_from_shares_floor(e, fewer, total_shares, total_tokens);
    let value_more = Pool::compute_tokens_from_shares_floor(e, more, total_shares, total_tokens);

    cvlr_assert!(value_fewer.unwrap() <= value_more.unwrap());
}

/// Part 1 of 3 of `more_shares_are_worth_no_less`, split by which holding's product with the tokens fits an
/// `i128`: the larger's fits, and so the smaller's.
#[rule]
pub fn more_shares_are_worth_no_less_where_both_products_fit() {
    let e = Env::default();
    let (total_shares, total_tokens, fewer, more) = nondet_two_holdings();
    cvlr_assume!(more.checked_mul(total_tokens).is_some());

    more_is_worth_no_less(&e, total_shares, total_tokens, fewer, more);
}

/// Part 2 of 3: only the larger holding's product overflows.
#[rule]
pub fn more_shares_are_worth_no_less_where_only_the_larger_product_overflows() {
    let e = Env::default();
    let (total_shares, total_tokens, fewer, more) = nondet_two_holdings();
    cvlr_assume!(more.checked_mul(total_tokens).is_none());
    cvlr_assume!(fewer.checked_mul(total_tokens).is_some());

    more_is_worth_no_less(&e, total_shares, total_tokens, fewer, more);
}

/// Part 3 of 3: both products overflow. Assumes `⌊f·T / S⌋·S ≤ m·T` and that the larger's floor reaches any count
/// its product covers, which `a_wide_floors_cover_is_at_most_a_larger_product_as_host_math` and
/// `a_wide_floor_reaches_any_count_its_product_covers_as_host_math` prove, so no step here is nonlinear.
#[rule]
pub fn more_shares_are_worth_no_less_where_both_products_overflow() {
    let e = Env::default();
    let (total_shares, total_tokens, fewer, more) = nondet_two_holdings();
    cvlr_assume!(more.checked_mul(total_tokens).is_none());
    cvlr_assume!(fewer.checked_mul(total_tokens).is_none());
    let value_fewer =
        Pool::compute_tokens_from_shares_floor(&e, fewer, total_shares, total_tokens).unwrap();
    cvlr_assume!(a_wide_floors_cover_is_at_most_a_larger_product(
        &e,
        (fewer, more),
        total_tokens,
        total_shares
    ));
    cvlr_assume!(a_wide_floor_reaches_any_count_its_product_covers(
        &e,
        (more, total_tokens, total_shares),
        value_fewer
    ));
    let value_more = Pool::compute_tokens_from_shares_floor(&e, more, total_shares, total_tokens);

    cvlr_assert!(value_fewer <= value_more.unwrap());
}

/// Reachability: a `nondet_holding` whose ceiling valuation is its floor plus one.
#[rule]
pub fn a_rounded_holding_is_reachable() {
    let e = Env::default();
    let (shares, total_shares, total_tokens) = nondet_holding();

    let floor =
        Pool::compute_tokens_from_shares_floor(&e, shares, total_shares, total_tokens).unwrap();
    let ceil =
        Pool::compute_tokens_from_shares_ceil(&e, shares, total_shares, total_tokens).unwrap();

    cvlr_satisfy!(ceil == floor + 1);
}

/// `spec_helpers::nondet_pool` with both share totals in `0..=i64::MAX`: a first rounding of an amount within
/// `i64::MAX` then fits an `i128`; the valuation at the totals it leaves need not.
fn nondet_priced_pool(e: &Env) -> Pool {
    let pool = crate::spec_helpers::nondet_pool(e);
    cvlr_assume!(0 <= pool.total_d_tokens && pool.total_d_tokens <= i64::MAX as i128);
    cvlr_assume!(0 <= pool.total_j_tokens && pool.total_j_tokens <= i64::MAX as i128);
    pool
}

/// **A successful borrow records at least the amount it borrows**: its debt shares, valued at the totals it
/// leaves, stand for at least `b`, for `0 ≤ b ≤ i64::MAX` on `nondet_priced_pool`.
#[rule]
pub fn a_borrow_records_a_debt_no_smaller_than_the_amount_borrowed() {
    let e = Env::default();
    let pool = nondet_priced_pool(&e);
    let borrowed: i128 = nondet();
    cvlr_assume!(0 <= borrowed && borrowed <= i64::MAX as i128);

    let issued = pool.compute_d_tokens_from_tokens_ceil(&e, borrowed);
    cvlr_assume!(issued.is_ok());
    let (_, debt_recorded) = issued.unwrap();

    cvlr_assert!(debt_recorded >= borrowed);
}

/// A successful debt issue for a borrow of `0..=i64::MAX` on `nondet_priced_pool`: the pool, the amount and the
/// issue.
fn nondet_borrow(e: &Env) -> (Pool, i128, (i128, i128)) {
    let pool = nondet_priced_pool(e);
    let borrowed: i128 = nondet();
    cvlr_assume!(0 <= borrowed && borrowed <= i64::MAX as i128);

    let issued = pool.compute_d_tokens_from_tokens_ceil(e, borrowed);
    cvlr_assume!(issued.is_ok());
    (pool, borrowed, issued.unwrap())
}

/// `d·B ≥ D·b`: the debt shares `d` a borrow of `b` issues buy at least `b` at the pool's debt `B` over
/// its shares `D`. Both products fit an `i128` within `nondet_priced_pool`'s bounds.
fn issued_covers_the_borrow(pool: &Pool, borrowed: i128, issued: i128) -> bool {
    match (issued.checked_mul(pool.total_borrowed), pool.total_d_tokens.checked_mul(borrowed)) {
        (Some(covered), Some(bought)) => covered >= bought,
        _ => false,
    }
}

/// `b·(D + d) ≤ d·(B + b)`, both products fitting an `i128`: the same shares, at the totals the borrow leaves,
/// before its rounding.
fn issued_covers_the_borrow_after_it(pool: &Pool, borrowed: i128, issued: i128) -> bool {
    match (
        borrowed.checked_mul(pool.total_d_tokens + issued),
        issued.checked_mul(pool.total_borrowed + borrowed),
    ) {
        (Some(owed), Some(recorded)) => owed <= recorded,
        _ => false,
    }
}

/// `a·(b + c) ≤ a·b + a·c` for non-negative `b` and `c` whose sum fits an `i128`, and an `a·(b + c)` that
/// fits with no negative value (so `a ≥ 0` unless `b + c = 0`): both products then fit; true elsewhere.
/// The domain is not tested as `b < 0 || c < 0` or by `a`'s sign beside `b`'s: the build folds such tests into
/// the sign of a bitwise or, which the integer encoding leaves loose.
pub(crate) fn a_product_of_a_sum_is_at_most_its_parts(a: i128, b: i128, c: i128) -> bool {
    let sum = b.wrapping_add(c);
    if b < 0 || sum < b {
        return true;
    }
    match a.checked_mul(sum) {
        None => true,
        Some(whole) if whole < 0 => true,
        Some(whole) => match (a.checked_mul(b), a.checked_mul(c)) {
            (Some(x), Some(y)) => whole <= x.wrapping_add(y),
            _ => false,
        },
    }
}

/// `a·(b + c) ≥ a·b + a·c`, over the domain of `a_product_of_a_sum_is_at_most_its_parts`.
pub(crate) fn a_product_of_a_sum_is_at_least_its_parts(a: i128, b: i128, c: i128) -> bool {
    let sum = b.wrapping_add(c);
    if b < 0 || sum < b {
        return true;
    }
    match a.checked_mul(sum) {
        None => true,
        Some(whole) if whole < 0 => true,
        Some(whole) => match (a.checked_mul(b), a.checked_mul(c)) {
            (Some(x), Some(y)) => whole >= x.wrapping_add(y),
            _ => false,
        },
    }
}

/// For non-negative `b` and `c` whose sum fits: where `a·b` and `a·c ≥ 0` fit and so does their sum,
/// `a·(b + c)` fits. With `a·c ≥ 0` the sum fits exactly when it wraps to no less than `a·b`.
fn a_product_of_a_sum_fits_where_its_parts_do(a: i128, b: i128, c: i128) -> bool {
    let sum = b.wrapping_add(c);
    if b < 0 || sum < b {
        return true;
    }
    match (a.checked_mul(b), a.checked_mul(c)) {
        (Some(x), Some(y)) => {
            let parts = x.wrapping_add(y);
            y < 0 || parts < x || a.checked_mul(sum).is_some()
        }
        _ => true,
    }
}

/// **A product with a sum is the sum of the products**, `a·(b + c) = a·b + a·c`, for non-negative `b`, `c`
/// whose sum fits an `i128` and a factor that keeps the product non-negative, wherever either side fits: the
/// one nonlinear step the two "at the totals it leaves" facts below assume at their own values. Proved by the
/// three parts below, one assertion each, which together state exactly it.
#[rule]
pub fn a_product_with_a_sum_is_the_sum_of_the_products() {
    let (a, b, c): (i128, i128, i128) = (nondet(), nondet(), nondet());

    cvlr_assert!(a_product_of_a_sum_is_at_most_its_parts(a, b, c));
    cvlr_assert!(a_product_of_a_sum_is_at_least_its_parts(a, b, c));
    cvlr_assert!(a_product_of_a_sum_fits_where_its_parts_do(a, b, c));
}

/// Part 1 of 3 of `a_product_with_a_sum_is_the_sum_of_the_products`, its first assertion: `a·(b + c) ≤ a·b + a·c`.
/// Proved by the four parts below, split by `a`'s magnitude and, for an `a` within a word, by
/// `the_low_words_carry`: their cases cover every input.
#[rule]
pub fn a_product_with_a_sum_is_at_most_the_sum_of_the_products() {
    let (a, b, c): (i128, i128, i128) = (nondet(), nondet(), nondet());

    cvlr_assert!(a_product_of_a_sum_is_at_most_its_parts(a, b, c));
}

/// Whether adding `b` and `c` carries out of their low 64 bits: the solver sees the product's operand as `b + c`
/// only with this carry decided.
fn the_low_words_carry(b: i128, c: i128) -> bool {
    (b as u64).overflowing_add(c as u64).1
}

/// Part 1 of 4 of `a_product_with_a_sum_is_at_most_the_sum_of_the_products`: a negative `a`.
#[rule]
pub fn a_product_with_a_sum_is_at_most_the_sum_of_the_products_for_a_negative_factor() {
    let (a, b, c): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(a < 0);

    cvlr_assert!(a_product_of_a_sum_is_at_most_its_parts(a, b, c));
}

/// Part 2 of 4: an `a` past `i64::MAX`.
#[rule]
pub fn a_product_with_a_sum_is_at_most_the_sum_of_the_products_for_a_factor_past_a_word() {
    let (a, b, c): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(a > i64::MAX as i128);

    cvlr_assert!(a_product_of_a_sum_is_at_most_its_parts(a, b, c));
}

/// Part 3 of 4: an `a` in `0..=i64::MAX`, where the low words of `b + c` carry. Proved by its two parts below,
/// split by whether `a·b + a·c` wraps.
#[rule]
pub fn a_product_with_a_sum_is_at_most_the_sum_of_the_products_for_a_factor_within_a_word_with_a_carry()
 {
    let (a, b, c): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(a >= 0);
    cvlr_assume!(a <= i64::MAX as i128);
    cvlr_assume!(the_low_words_carry(b, c));

    cvlr_assert!(a_product_of_a_sum_is_at_most_its_parts(a, b, c));
}

/// Part 4 of 4: an `a` in `0..=i64::MAX`, where the low words of `b + c` do not carry. Proved by its two parts
/// below, as Part 3 is.
#[rule]
pub fn a_product_with_a_sum_is_at_most_the_sum_of_the_products_for_a_factor_within_a_word_without_a_carry()
 {
    let (a, b, c): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(a >= 0);
    cvlr_assume!(a <= i64::MAX as i128);
    cvlr_assume!(!the_low_words_carry(b, c));

    cvlr_assert!(a_product_of_a_sum_is_at_most_its_parts(a, b, c));
}

/// `a·b` as host math: for `a ≥ 0` whose `checked_mul` fits non-negative, the product's `I256` is the host
/// product of theirs; true elsewhere. On `i128` operands the host operations cannot trap, so assuming it drops no
/// run. `a < 0` is tested alone: beside `b < 0`, the build folds the two into the sign of a bitwise or.
pub(crate) fn a_product_is_its_host_product(e: &Env, a: i128, b: i128) -> bool {
    if a < 0 {
        return true;
    }
    match a.checked_mul(b) {
        Some(x) if x >= 0 => {
            I256::from_i128(e, x) == I256::from_i128(e, a).mul(&I256::from_i128(e, b))
        }
        _ => true,
    }
}

/// `b + c` as host math: for `b, c ≥ 0` whose sum fits, the sum's `I256` is the host sum of theirs.
pub(crate) fn a_sum_is_its_host_sum(e: &Env, b: i128, c: i128) -> bool {
    let sum = b.wrapping_add(c);
    if b < 0 || sum < b {
        return true;
    }
    I256::from_i128(e, sum) == I256::from_i128(e, b).add(&I256::from_i128(e, c))
}

/// `a·b` as the crate's 256-bit fallback builds it does not wrap: for `a > 0` and `b ≥ 0` the host product of their
/// `I256`s divides by `a` back to `b`; true elsewhere. The model keeps that product `mod 2^256`, so the solvers
/// need this fact to rule out a wrap.
pub(crate) fn a_wide_product_divides_back(e: &Env, a: i128, b: i128) -> bool {
    if a <= 0 {
        return true;
    }
    if b < 0 {
        return true;
    }
    let (wide_a, wide_b) = (i256_model::from_i128(e, a), i256_model::from_i128(e, b));
    wide_a.mul(&wide_b).div(&wide_a) == wide_b
}

/// Two `i128`s whose `I256`s are equal are equal: the way back from host math, by equality alone.
pub(crate) fn equal_host_values_are_equal(e: &Env, w: i128, z: i128) -> bool {
    I256::from_i128(e, w) != I256::from_i128(e, z) || w == z
}

/// `r / d` as host math: wherever `checked_div` answers, the quotient's `I256` is the host quotient of theirs; both
/// truncate toward zero. No sign test, so the division keeps the signed form the crate's own call takes.
pub(crate) fn a_quotient_is_its_host_quotient(e: &Env, r: i128, d: i128) -> bool {
    match r.checked_div(d) {
        Some(q) => I256::from_i128(e, q) == I256::from_i128(e, r).div(&I256::from_i128(e, d)),
        None => true,
    }
}

/// `r mod d` as host math: for `r ≥ 0` wherever `checked_rem_euclid` answers, the remainder's `I256` is the host
/// remainder of theirs. The prover models the host's `rem_euclid` as the dividend-signed remainder, which a
/// negative `r` would tell apart from the host.
pub(crate) fn a_remainder_is_its_host_remainder(e: &Env, r: i128, d: i128) -> bool {
    if r < 0 {
        return true;
    }
    match r.checked_rem_euclid(d) {
        Some(m) => {
            I256::from_i128(e, m) == I256::from_i128(e, r).rem_euclid(&I256::from_i128(e, d))
        }
        None => true,
    }
}

/// **A product `a·b` that fits non-negative with `a ≥ 0` is its host product**, `a_product_is_its_host_product` on
/// any operands.
#[rule]
pub fn a_product_that_fits_is_its_host_product() {
    let e = Env::default();
    let (a, b): (i128, i128) = (nondet(), nondet());

    cvlr_assert!(a_product_is_its_host_product(&e, a, b));
}

/// **A wide product `a·b` with `a > 0` and `b ≥ 0` divides back to `b`**, `a_wide_product_divides_back` on any
/// operands.
#[rule]
pub fn a_wide_product_divides_back_to_its_other_factor() {
    let e = Env::default();
    let (a, b): (i128, i128) = (nondet(), nondet());

    cvlr_assert!(a_wide_product_divides_back(&e, a, b));
}

/// `a ≤ b` as host math, by the pieces: `obj_cmp` orders two objects arbitrarily.
fn host_at_most(e: &Env, a: &I256, b: &I256) -> bool {
    i256_model::cmp(e, a, b).is_le()
}

/// `⌊f·T / S⌋·S ≤ m·T` as host math, with the crate's 256-bit floor of `f` on its own handles: for `0 < f ≤ m`,
/// `T ≥ 0` and `S > 0`; true elsewhere.
pub(crate) fn a_wide_floors_cover_is_at_most_a_larger_product(
    e: &Env,
    (fewer, more): (i128, i128),
    tokens: i128,
    shares: i128,
) -> bool {
    if fewer <= 0 || more < fewer || shares <= 0 {
        return true;
    }
    let (fi, ti, si) = the_valuation_handles(e, fewer, tokens, shares);
    if tokens < 0 {
        return true;
    }
    let q = i256_model::to_i128(e, &i256_model::mul_div_floor(e, &fi, &ti, &si)).unwrap_optimized();
    host_at_most(e, &i256_model::from_i128(e, q).mul(&si), &i256_model::from_i128(e, more).mul(&ti))
}

/// **A wide floor's cover is at most a larger product**, `a_wide_floors_cover_is_at_most_a_larger_product` on any
/// operands whose floor fits an `i128`: `q·S ≤ f·T ≤ m·T`, the floor's bound and the products' order. Assumes
/// both products divide back.
#[rule]
pub fn a_wide_floors_cover_is_at_most_a_larger_product_as_host_math() {
    let e = Env::default();
    let (fewer, more, tokens, shares): (i128, i128, i128, i128) =
        (nondet(), nondet(), nondet(), nondet());
    cvlr_assume!(a_wide_product_divides_back(&e, fewer, tokens));
    cvlr_assume!(a_wide_product_divides_back(&e, more, tokens));

    cvlr_assert!(a_wide_floors_cover_is_at_most_a_larger_product(
        &e,
        (fewer, more),
        tokens,
        shares
    ));
}

/// `c·z ≤ x·y ⇒ ⌊x·y / z⌋ ≥ c` as host math, with the crate's 256-bit floor on the cover's handles: for `x, z > 0`
/// and `y ≥ 0`; true elsewhere. A rule holding it orders two floors without canceling `z` itself.
pub(crate) fn a_wide_floor_reaches_any_count_its_product_covers(
    e: &Env,
    (x, y, z): (i128, i128, i128),
    count: i128,
) -> bool {
    if x <= 0 || z <= 0 {
        return true;
    }
    let (xi, yi, zi) = the_valuation_handles(e, x, y, z);
    if y < 0 {
        return true;
    }
    let covered = host_at_most(e, &i256_model::from_i128(e, count).mul(&zi), &xi.mul(&yi));
    let q = i256_model::to_i128(e, &i256_model::mul_div_floor(e, &xi, &yi, &zi)).unwrap_optimized();
    !covered || q >= count
}

/// **A wide floor reaches any count its product covers**, `a_wide_floor_reaches_any_count_its_product_covers` on any
/// count and any operands whose floor fits an `i128`: the step `c·z ≤ x·y < (q + 1)·z ⇒ c ≤ q` alone. Assumes the
/// product and the count's cover divide back.
#[rule]
pub fn a_wide_floor_reaches_any_count_its_product_covers_as_host_math() {
    let e = Env::default();
    let (x, y, z, count): (i128, i128, i128, i128) = (nondet(), nondet(), nondet(), nondet());
    cvlr_assume!(a_wide_product_divides_back(&e, x, y));
    cvlr_assume!(a_wide_product_divides_back(&e, count, z));

    cvlr_assert!(a_wide_floor_reaches_any_count_its_product_covers(&e, (x, y, z), count));
}

/// **A fitting sum of non-negative addends is its host sum**, `a_sum_is_its_host_sum` on any addends.
#[rule]
pub fn a_sum_that_fits_is_its_host_sum() {
    let e = Env::default();
    let (b, c): (i128, i128) = (nondet(), nondet());

    cvlr_assert!(a_sum_is_its_host_sum(&e, b, c));
}

/// **Equal host values come from equal integers**, `equal_host_values_are_equal` on any pair.
#[rule]
pub fn equal_host_values_come_from_equal_integers() {
    let e = Env::default();
    let (w, z): (i128, i128) = (nondet(), nondet());

    cvlr_assert!(equal_host_values_are_equal(&e, w, z));
}

/// **A quotient that is defined is its host quotient**, `a_quotient_is_its_host_quotient` on any pair.
#[rule]
pub fn a_quotient_that_is_defined_is_its_host_quotient() {
    let e = Env::default();
    let (r, d): (i128, i128) = (nondet(), nondet());

    cvlr_assert!(a_quotient_is_its_host_quotient(&e, r, d));
}

/// **A non-negative integer's remainder is its host remainder**, `a_remainder_is_its_host_remainder` on any pair.
#[rule]
pub fn a_non_negative_integers_remainder_is_its_host_remainder() {
    let e = Env::default();
    let (r, d): (i128, i128) = (nondet(), nondet());

    cvlr_assert!(a_remainder_is_its_host_remainder(&e, r, d));
}

/// The three products and the sum of `a_product_of_a_sum_is_at_most_its_parts` as host math and, where all three
/// products fit, the products' sum and the way back. With these every product is a polynomial in the limbs, so
/// `a·(b + c) = a·b + a·c` is ring equality.
fn assume_the_host_links(e: &Env, a: i128, b: i128, c: i128) {
    let sum = b.wrapping_add(c);
    cvlr_assume!(a_product_is_its_host_product(e, a, sum));
    cvlr_assume!(a_product_is_its_host_product(e, a, b));
    cvlr_assume!(a_product_is_its_host_product(e, a, c));
    cvlr_assume!(a_sum_is_its_host_sum(e, b, c));
    if let (Some(whole), Some(x), Some(y)) =
        (a.checked_mul(sum), a.checked_mul(b), a.checked_mul(c))
    {
        cvlr_assume!(a_sum_is_its_host_sum(e, x, y));
        cvlr_assume!(equal_host_values_are_equal(e, whole, x.wrapping_add(y)));
    }
}

/// Whether `a·b + a·c` wraps past `i128::MAX`: both products fit and their wrapped sum falls below `a·b`. The
/// comparison needs `a·(b + c) ≥ a·b + a·c` to rule out a sum that wraps and `≤` where it does not, so the rules
/// below case on it.
fn the_products_sum_wraps(a: i128, b: i128, c: i128) -> bool {
    match (a.checked_mul(b), a.checked_mul(c)) {
        (Some(x), Some(y)) => x.wrapping_add(y) < x,
        _ => false,
    }
}

/// Part 1 of 2 of `a_product_with_a_sum_is_at_most_the_sum_of_the_products_for_a_factor_within_a_word_with_a_carry`,
/// split by `the_products_sum_wraps`: `a·b + a·c` wraps. Assumes `assume_the_host_links`, as do the three parts
/// below; `a_product_that_fits_is_its_host_product`, `a_sum_that_fits_is_its_host_sum` and
/// `equal_host_values_come_from_equal_integers` prove the links.
#[rule]
pub fn a_product_with_a_sum_is_at_most_the_sum_of_the_products_for_a_factor_within_a_word_with_a_carry_where_that_sum_wraps()
 {
    let e = Env::default();
    let (a, b, c): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(a >= 0);
    cvlr_assume!(a <= i64::MAX as i128);
    cvlr_assume!(the_low_words_carry(b, c));
    cvlr_assume!(the_products_sum_wraps(a, b, c));
    assume_the_host_links(&e, a, b, c);

    cvlr_assert!(a_product_of_a_sum_is_at_most_its_parts(a, b, c));
}

/// Part 2 of 2: `a·b + a·c` does not wrap.
#[rule]
pub fn a_product_with_a_sum_is_at_most_the_sum_of_the_products_for_a_factor_within_a_word_with_a_carry_where_that_sum_fits()
 {
    let e = Env::default();
    let (a, b, c): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(a >= 0);
    cvlr_assume!(a <= i64::MAX as i128);
    cvlr_assume!(the_low_words_carry(b, c));
    cvlr_assume!(!the_products_sum_wraps(a, b, c));
    assume_the_host_links(&e, a, b, c);

    cvlr_assert!(a_product_of_a_sum_is_at_most_its_parts(a, b, c));
}

/// Part 1 of 2 of
/// `a_product_with_a_sum_is_at_most_the_sum_of_the_products_for_a_factor_within_a_word_without_a_carry`, split by
/// `the_products_sum_wraps`: `a·b + a·c` wraps.
#[rule]
pub fn a_product_with_a_sum_is_at_most_the_sum_of_the_products_for_a_factor_within_a_word_without_a_carry_where_that_sum_wraps()
 {
    let e = Env::default();
    let (a, b, c): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(a >= 0);
    cvlr_assume!(a <= i64::MAX as i128);
    cvlr_assume!(!the_low_words_carry(b, c));
    cvlr_assume!(the_products_sum_wraps(a, b, c));
    assume_the_host_links(&e, a, b, c);

    cvlr_assert!(a_product_of_a_sum_is_at_most_its_parts(a, b, c));
}

/// Part 2 of 2: `a·b + a·c` does not wrap.
#[rule]
pub fn a_product_with_a_sum_is_at_most_the_sum_of_the_products_for_a_factor_within_a_word_without_a_carry_where_that_sum_fits()
 {
    let e = Env::default();
    let (a, b, c): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(a >= 0);
    cvlr_assume!(a <= i64::MAX as i128);
    cvlr_assume!(!the_low_words_carry(b, c));
    cvlr_assume!(!the_products_sum_wraps(a, b, c));
    assume_the_host_links(&e, a, b, c);

    cvlr_assert!(a_product_of_a_sum_is_at_most_its_parts(a, b, c));
}

/// Part 2 of 3 of `a_product_with_a_sum_is_the_sum_of_the_products`, its second assertion: `a·(b + c) ≥ a·b + a·c`.
#[rule]
pub fn a_product_with_a_sum_is_at_least_the_sum_of_the_products() {
    let (a, b, c): (i128, i128, i128) = (nondet(), nondet(), nondet());

    cvlr_assert!(a_product_of_a_sum_is_at_least_its_parts(a, b, c));
}

/// Part 3 of 3: its third assertion, `a_product_of_a_sum_fits_where_its_parts_do`. Proved by the three parts below,
/// split by `a`'s magnitude.
#[rule]
pub fn a_product_with_a_sum_fits_where_the_products_and_their_sum_do() {
    let (a, b, c): (i128, i128, i128) = (nondet(), nondet(), nondet());

    cvlr_assert!(a_product_of_a_sum_fits_where_its_parts_do(a, b, c));
}

/// Part 1 of 3 of `a_product_with_a_sum_fits_where_the_products_and_their_sum_do`: a negative `a`.
#[rule]
pub fn a_product_with_a_sum_fits_where_the_products_and_their_sum_do_for_a_negative_factor() {
    let (a, b, c): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(a < 0);

    cvlr_assert!(a_product_of_a_sum_fits_where_its_parts_do(a, b, c));
}

/// Part 2 of 3: an `a` past `i64::MAX`. Proved by its two parts below, split by `the_low_words_carry`.
#[rule]
pub fn a_product_with_a_sum_fits_where_the_products_and_their_sum_do_for_a_factor_past_a_word() {
    let (a, b, c): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(a > i64::MAX as i128);

    cvlr_assert!(a_product_of_a_sum_fits_where_its_parts_do(a, b, c));
}

/// Part 1 of 2 of `a_product_with_a_sum_fits_where_the_products_and_their_sum_do_for_a_factor_past_a_word`: the low
/// words of `b + c` carry. Where both products fit, `b + c ≥ 2^64`, so `a·(b + c)` cannot fit and
/// `a·b + a·c ≥ 2^127` wraps.
#[rule]
pub fn a_product_with_a_sum_fits_where_the_products_and_their_sum_do_for_a_factor_past_a_word_with_a_carry()
 {
    let (a, b, c): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(a > i64::MAX as i128);
    cvlr_assume!(the_low_words_carry(b, c));

    cvlr_assert!(a_product_of_a_sum_fits_where_its_parts_do(a, b, c));
}

/// Part 2 of 2: they do not carry. Where both products fit, `a > i64::MAX` keeps `b` and `c` below `2^64`, so
/// `b + c` is one word.
#[rule]
pub fn a_product_with_a_sum_fits_where_the_products_and_their_sum_do_for_a_factor_past_a_word_without_a_carry()
 {
    let (a, b, c): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(a > i64::MAX as i128);
    cvlr_assume!(!the_low_words_carry(b, c));

    cvlr_assert!(a_product_of_a_sum_fits_where_its_parts_do(a, b, c));
}

/// Part 3 of 3 of `a_product_with_a_sum_fits_where_the_products_and_their_sum_do`: an `a` in `0..=i64::MAX`.
#[rule]
pub fn a_product_with_a_sum_fits_where_the_products_and_their_sum_do_for_a_factor_within_a_word() {
    let (a, b, c): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(a >= 0);
    cvlr_assume!(a <= i64::MAX as i128);

    cvlr_assert!(a_product_of_a_sum_fits_where_its_parts_do(a, b, c));
}

/// `⌈s·t / T⌉·T ≥ s·t`, both products fitting: the crate's ceiling share count for an amount `t` at shares `s`
/// over a total `T` buys at least `t`, for `s` and `t` in `0..=i64::MAX` and `T` in `1..=i64::MAX`; true
/// elsewhere.
pub(crate) fn a_ceiling_count_covers_its_amount(shares: i128, total: i128, amount: i128) -> bool {
    if !(0..=i64::MAX as i128).contains(&shares) {
        return true;
    }
    if !(0..=i64::MAX as i128).contains(&amount) {
        return true;
    }
    if !(1..=i64::MAX as i128).contains(&total) {
        return true;
    }
    match FixedPoint::fixed_div_ceil(shares, total, amount) {
        Some(count) => match (count.checked_mul(total), shares.checked_mul(amount)) {
            (Some(covered), Some(bought)) => covered >= bought,
            _ => false,
        },
        None => false,
    }
}

/// The crate's `mul_div_ceil(x, y, z)` as host math: `x·y`, its quotient and remainder by `z`, and the count
/// `q + [m > 0]`, which it returns where that sum fits.
fn assume_the_ceiling_quotient_links(e: &Env, x: i128, y: i128, z: i128) -> Option<i128> {
    cvlr_assume!(a_product_is_its_host_product(e, x, y));
    let r = x.checked_mul(y)?;
    cvlr_assume!(a_quotient_is_its_host_quotient(e, r, z));
    cvlr_assume!(a_remainder_is_its_host_remainder(e, r, z));
    let (q, m) = (r.checked_div(z)?, r.checked_rem_euclid(z)?);
    let up = if m > 0 { 1 } else { 0 };
    cvlr_assume!(a_sum_is_its_host_sum(e, q, up));
    q.checked_add(up)
}

/// The steps of `a_ceiling_count_covers_its_amount` as host math, `⌈s·t / T⌉` and `count·T`, as equalities over
/// the limbs, so the host's quotient and remainder meet in `div`/`mod`.
fn assume_the_ceiling_links(e: &Env, shares: i128, total: i128, amount: i128) {
    if let Some(count) = assume_the_ceiling_quotient_links(e, shares, amount, total) {
        cvlr_assume!(a_product_is_its_host_product(e, count, total));
    }
}

/// **A ceiling share count buys at least its amount**, `⌈s·t / T⌉·T ≥ s·t` through the crate's `fixed_div_ceil`
/// (`a_ceiling_count_covers_its_amount` on any operands): the one nonlinear step of
/// `a_borrow_issues_at_least_the_debt_shares_its_amount_buys`. Assumes
/// `assume_the_ceiling_links`, which `a_product_that_fits_is_its_host_product`, `a_sum_that_fits_is_its_host_sum`,
/// `a_quotient_that_is_defined_is_its_host_quotient` and `a_non_negative_integers_remainder_is_its_host_remainder`
/// prove.
#[rule]
pub fn a_ceiling_share_count_buys_at_least_its_amount() {
    let e = Env::default();
    let (shares, total, amount): (i128, i128, i128) = (nondet(), nondet(), nondet());
    assume_the_ceiling_links(&e, shares, total, amount);

    cvlr_assert!(a_ceiling_count_covers_its_amount(shares, total, amount));
}

/// **A borrow issues at least the debt shares its amount buys at the pool's price**, `d·B ≥ D·b` on `nondet_borrow`:
/// the first of the borrow rule's two roundings, which both of its parts below assume. Assumes
/// `a_ceiling_share_count_buys_at_least_its_amount` at the pool's values: for `D, b > 0` the borrow's `d` is that
/// `fixed_div_ceil(D, B, b)`.
#[rule]
pub fn a_borrow_issues_at_least_the_debt_shares_its_amount_buys() {
    let e = Env::default();
    let (pool, borrowed, (issued, _)) = nondet_borrow(&e);
    cvlr_assume!(a_ceiling_count_covers_its_amount(
        pool.total_d_tokens,
        pool.total_borrowed,
        borrowed
    ));

    cvlr_assert!(issued_covers_the_borrow(&pool, borrowed, issued));
}

/// **Where the product fits, a borrow's debt shares cover its amount at the totals it leaves**,
/// `b·(D + d) ≤ d·(B + b)` on `nondet_borrow`: `d·B ≥ D·b` with `d·b` added to both sides. Assumes
/// `a_borrow_issues_at_least_the_debt_shares_its_amount_buys` and, of
/// `a_product_with_a_sum_is_the_sum_of_the_products`, the first and third assertions on `b·(D + d)` and the first
/// two on `d·(B + b)`; the upper bound on `d·(B + b)` rules out `d·B + d·b` wrapping.
#[rule]
pub fn a_borrows_debt_shares_cover_its_amount_at_the_totals_it_leaves_where_the_product_fits() {
    let e = Env::default();
    let (pool, borrowed, (issued, _)) = nondet_borrow(&e);
    cvlr_assume!(issued.checked_mul(pool.total_borrowed + borrowed).is_some());
    cvlr_assume!(issued_covers_the_borrow(&pool, borrowed, issued));
    cvlr_assume!(a_product_of_a_sum_is_at_most_its_parts(borrowed, pool.total_d_tokens, issued));
    cvlr_assume!(a_product_of_a_sum_fits_where_its_parts_do(borrowed, pool.total_d_tokens, issued));
    cvlr_assume!(a_product_of_a_sum_is_at_least_its_parts(issued, pool.total_borrowed, borrowed));
    cvlr_assume!(a_product_of_a_sum_is_at_most_its_parts(issued, pool.total_borrowed, borrowed));

    cvlr_assert!(issued_covers_the_borrow_after_it(&pool, borrowed, issued));
}

/// Part 1 of 2 of `a_borrow_records_a_debt_no_smaller_than_the_amount_borrowed`, split by the path the recorded
/// debt's valuation takes: `d·(B + b)` fits an `i128`. Assumes `d·B ≥ D·b`
/// (`a_borrow_issues_at_least_the_debt_shares_its_amount_buys`) and `an_issue_records_at_least_its_amount` on this
/// path at the borrow's totals (`an_issue_records_at_least_its_amount_where_the_product_fits`).
#[rule]
pub fn a_borrow_records_a_debt_no_smaller_than_the_amount_borrowed_where_the_product_fits() {
    let e = Env::default();
    let (pool, borrowed, (issued, debt_recorded)) = nondet_borrow(&e);
    cvlr_assume!(issued.checked_mul(pool.total_borrowed + borrowed).is_some());
    cvlr_assume!(issued_covers_the_borrow(&pool, borrowed, issued));
    let (debt, shares) = ((pool.total_borrowed, borrowed), (pool.total_d_tokens, issued));
    cvlr_assume!(an_issue_records_at_least_its_amount(&e, true, debt, shares));

    cvlr_assert!(debt_recorded >= borrowed);
}

/// Part 2 of 2: `d·(B + b)` overflows, so the valuation takes the 256-bit path. Assumes `d·B ≥ D·b` as Part 1
/// does, and `an_issue_records_at_least_its_amount` on this path at the borrow's totals
/// (`an_issue_records_at_least_its_amount_past_the_product_bound`).
#[rule]
pub fn a_borrow_records_a_debt_no_smaller_than_the_amount_borrowed_where_the_product_overflows() {
    let e = Env::default();
    let (pool, borrowed, (issued, debt_recorded)) = nondet_borrow(&e);
    cvlr_assume!(issued.checked_mul(pool.total_borrowed + borrowed).is_none());
    cvlr_assume!(issued_covers_the_borrow(&pool, borrowed, issued));
    let (debt, shares) = ((pool.total_borrowed, borrowed), (pool.total_d_tokens, issued));
    cvlr_assume!(an_issue_records_at_least_its_amount(&e, false, debt, shares));

    cvlr_assert!(debt_recorded >= borrowed);
}

/// The totals an issue of `n` shares for `t` tokens leaves, `T + t` and `N + n`, and its first rounding's products
/// `n·T` and `N·t` as host math. The 256-bit path builds its operands' `I256`s from the sums' halves, so with these
/// `n·(T + t)` against `t·(N + n)` is ring equality over the limbs.
pub(crate) fn assume_the_issues_host_links(
    e: &Env,
    (tokens, amount): (i128, i128),
    (shares, issued): (i128, i128),
) {
    cvlr_assume!(a_sum_is_its_host_sum(e, tokens, amount));
    cvlr_assume!(a_sum_is_its_host_sum(e, shares, issued));
    cvlr_assume!(a_product_is_its_host_product(e, issued, tokens));
    cvlr_assume!(a_product_is_its_host_product(e, shares, amount));
}

/// The 256-bit path of `fixed_mul_floor` / `fixed_mul_ceil` on `x`, `y`, `z` with its operands' handles in hand, so
/// that a cover built from the same handles shares the path's own product.
fn the_valuation_handles(e: &Env, x: i128, y: i128, z: i128) -> (I256, I256, I256) {
    (i256_model::from_i128(e, x), i256_model::from_i128(e, y), i256_model::from_i128(e, z))
}

/// **`n` shares issued for `t` tokens with `n·T ≤ N·t` are credited at most `t` past the product bound**: the
/// crate's 256-bit floor of `n·(T + t) / (N + n)` lies in `0..=t`, and `n·(T + t) + (N·t − n·T) = t·(N + n)` on the
/// path's handles; for `0 ≤ t ≤ i64::MAX`, `n, T, N ≥ 0`, `n·T`, `N·t` and positive sums fitting an `i128`, and an
/// overflowing `n·(T + t)`, true elsewhere. The sign tests of `T` and `N` follow host calls, so the build cannot
/// fold them into the sign of a bitwise or.
pub(crate) fn an_issue_records_at_most_its_amount_past_the_product_bound(
    e: &Env,
    (tokens, amount): (i128, i128),
    (shares, issued): (i128, i128),
) -> bool {
    if !(0..=i64::MAX as i128).contains(&amount) {
        return true;
    }
    let (Some(credited), Some(paid)) = (issued.checked_mul(tokens), shares.checked_mul(amount))
    else {
        return true;
    };
    let (Some(y), Some(z)) = (tokens.checked_add(amount), shares.checked_add(issued)) else {
        return true;
    };
    if paid < credited || issued < 0 || y <= 0 || z <= 0 || issued.checked_mul(y).is_some() {
        return true;
    }
    let (xi, yi, zi) = the_valuation_handles(e, issued, y, z);
    if tokens < 0 {
        return true;
    }
    let slack = i256_model::from_i128(e, paid - credited);
    if shares < 0 {
        return true;
    }
    let exact = xi.mul(&yi).add(&slack) == i256_model::from_i128(e, amount).mul(&zi);
    let q = i256_model::to_i128(e, &i256_model::mul_div_floor(e, &xi, &yi, &zi)).unwrap_optimized();
    exact && 0 <= q && q <= amount
}

/// **`n > 0` shares issued for `t` tokens with `n·T ≥ N·t` record at least `t`**: the crate's ceiling of
/// `n·(T + t) / (N + n)` passes `t − 1`, and `n·(T + t) = (t − 1)·(N + n) + (N + n) + (n·T − N·t)` as host math; for
/// `1 ≤ t ≤ i64::MAX`, `T, N ≥ 0`, `n·T`, `N·t` and positive sums fitting an `i128`, and an `n·(T + t)` that fits
/// exactly when `fits`, true elsewhere. The `(t − 1)` form leaves `q·z > u·z ⇒ q > u` as the one step.
pub(crate) fn an_issue_records_at_least_its_amount(
    e: &Env,
    fits: bool,
    (tokens, amount): (i128, i128),
    (shares, issued): (i128, i128),
) -> bool {
    if !(1..=i64::MAX as i128).contains(&amount) {
        return true;
    }
    let (Some(covered), Some(bought)) = (issued.checked_mul(tokens), shares.checked_mul(amount))
    else {
        return true;
    };
    let (Some(y), Some(z)) = (tokens.checked_add(amount), shares.checked_add(issued)) else {
        return true;
    };
    if covered < bought
        || issued <= 0
        || y <= 0
        || z <= 0
        || issued.checked_mul(y).is_some() != fits
    {
        return true;
    }
    let (xi, yi, zi) = the_valuation_handles(e, issued, y, z);
    if tokens < 0 {
        return true;
    }
    let below = i256_model::from_i128(e, amount - 1).mul(&zi).add(&zi);
    if shares < 0 {
        return true;
    }
    let exact = xi.mul(&yi) == below.add(&i256_model::from_i128(e, covered - bought));
    let c = if fits {
        crate::math_utils::scaled_mul_ceil(e, issued, y, z)
    } else {
        i256_model::to_i128(e, &i256_model::mul_div_ceil(e, &xi, &yi, &zi)).unwrap_optimized()
    };
    exact && c > amount - 1
}

/// The issue's first rounding's slack as host math, `n·T + s = N·t` (or `N·t + s = n·T`), which with
/// `assume_the_issues_host_links` makes an issue lemma's identity ring equality.
fn assume_the_issues_slack_link(
    e: &Env,
    (tokens, amount): (i128, i128),
    (shares, issued): (i128, i128),
) {
    if let (Some(by_issue), Some(by_amount)) =
        (issued.checked_mul(tokens), shares.checked_mul(amount))
    {
        let (low, high) =
            if by_issue <= by_amount { (by_issue, by_amount) } else { (by_amount, by_issue) };
        cvlr_assume!(a_sum_is_its_host_sum(e, low, high.wrapping_sub(low)));
    }
}

/// **An issue records at most its amount past the product bound**,
/// `an_issue_records_at_most_its_amount_past_the_product_bound` on any totals and amount, which the deposit's and
/// the share issue's 256-bit credit rules assume at theirs. Assumes its identity, `an_issues_floor_cover_holds`,
/// which `an_issues_floor_cover_holds_as_host_math` proves, and its quotient's bound,
/// `an_issues_floor_quotient_is_at_most_its_amount`, which
/// `an_issues_floor_quotient_is_at_most_its_amount_past_the_product_bound` proves.
#[rule]
pub fn an_issue_records_at_most_its_amount_past_the_product_bound_on_any_totals() {
    let e = Env::default();
    let (tokens, amount, shares, issued): (i128, i128, i128, i128) =
        (nondet(), nondet(), nondet(), nondet());
    cvlr_assume!(an_issues_floor_cover_holds(&e, (tokens, amount), (shares, issued)));
    cvlr_assume!(an_issues_floor_quotient_is_at_most_its_amount(
        &e,
        (tokens, amount),
        (shares, issued)
    ));
    cvlr_assert!(an_issue_records_at_most_its_amount_past_the_product_bound(
        &e,
        (tokens, amount),
        (shares, issued)
    ));
}

/// **An issue records at least its amount past the product bound**, `an_issue_records_at_least_its_amount` on the
/// 256-bit path, on any totals and amount. Assumes its identity, `an_issues_ceiling_cover_holds`, which
/// `an_issues_ceiling_cover_holds_as_host_math` proves, and its ceiling's quotient bound under its own guards,
/// `an_issues_ceiling_quotient_is_at_least_its_amount`, which
/// `an_issues_ceiling_quotient_is_at_least_its_amount_past_the_product_bound` proves.
#[rule]
pub fn an_issue_records_at_least_its_amount_past_the_product_bound() {
    let e = Env::default();
    let (tokens, amount, shares, issued): (i128, i128, i128, i128) =
        (nondet(), nondet(), nondet(), nondet());
    cvlr_assume!(an_issues_ceiling_cover_holds(&e, (tokens, amount), (shares, issued)));
    cvlr_assume!(an_issues_ceiling_quotient_is_at_least_its_amount(
        &e,
        (tokens, amount),
        (shares, issued)
    ));

    cvlr_assert!(an_issue_records_at_least_its_amount(
        &e,
        false,
        (tokens, amount),
        (shares, issued)
    ));
}

/// **An issue records at least its amount where the product fits**, `an_issue_records_at_least_its_amount` on the
/// `i128` path, on any totals and amount. Assumes its identity, `an_issues_ceiling_cover_holds`, which
/// `an_issues_ceiling_cover_holds_as_host_math` proves, and its ceiling's bound at the issue's operands,
/// `a_covered_ceiling_passes_its_amount_short`, which
/// `a_covered_ceiling_passes_its_amount_short_where_the_product_fits` proves.
#[rule]
pub fn an_issue_records_at_least_its_amount_where_the_product_fits() {
    let e = Env::default();
    let (tokens, amount, shares, issued): (i128, i128, i128, i128) =
        (nondet(), nondet(), nondet(), nondet());
    cvlr_assume!(an_issues_ceiling_cover_holds(&e, (tokens, amount), (shares, issued)));
    if let (Some(y), Some(z), Some(covered), Some(bought)) = (
        tokens.checked_add(amount),
        shares.checked_add(issued),
        issued.checked_mul(tokens),
        shares.checked_mul(amount),
    ) {
        cvlr_assume!(a_covered_ceiling_passes_its_amount_short(
            &e,
            (issued, y, z),
            (amount, covered.wrapping_sub(bought))
        ));
    }

    cvlr_assert!(an_issue_records_at_least_its_amount(
        &e,
        true,
        (tokens, amount),
        (shares, issued)
    ));
}

/// A successful share issue for a deposit of `0..=i64::MAX` on a `nondet_priced_pool` with `J > 0` shares: the
/// pool, the amount and the issue.
fn nondet_deposit(e: &Env) -> (Pool, i128, (i128, i128)) {
    let pool = nondet_priced_pool(e);
    let supplied: i128 = nondet();
    cvlr_assume!(0 <= supplied && supplied <= i64::MAX as i128);
    cvlr_assume!(pool.total_j_tokens > 0);

    let issued = pool.compute_j_tokens_from_tokens_floor(e, supplied);
    cvlr_assume!(issued.is_ok());
    (pool, supplied, issued.unwrap())
}

/// `j·S ≤ J·s`: the shares `j` a deposit of `s` issues buy at most `s` at the pool's supply `S` over its
/// shares `J`. Both products fit an `i128` within `nondet_priced_pool`'s bounds.
fn issued_within_the_deposit(pool: &Pool, supplied: i128, issued: i128) -> bool {
    match (
        issued.checked_mul(pool.total_supply().unwrap()),
        pool.total_j_tokens.checked_mul(supplied),
    ) {
        (Some(credited), Some(bought)) => credited <= bought,
        _ => false,
    }
}

/// `j·(S + s) ≤ s·(J + j)`, the left side fitting an `i128`: the same shares, at the totals the deposit leaves,
/// before its rounding. An overflowing right side exceeds the left and satisfies it.
fn issued_within_the_deposit_after_it(pool: &Pool, supplied: i128, issued: i128) -> bool {
    match issued.checked_mul(pool.total_supply().unwrap() + supplied) {
        Some(credited) => {
            supplied.checked_mul(pool.total_j_tokens + issued).is_none_or(|paid| credited <= paid)
        }
        None => false,
    }
}

/// **A deposit issues at most the shares its amount buys at the pool's price**, `j·S ≤ J·s` on `nondet_deposit`:
/// the first of the deposit rule's two roundings. Its Part 2 assumes it; its Part 1 assumes the bound the rule
/// below derives from it.
#[rule]
pub fn a_deposit_issues_at_most_the_shares_its_amount_buys() {
    let e = Env::default();
    let (pool, supplied, (issued, _)) = nondet_deposit(&e);

    cvlr_assert!(issued_within_the_deposit(&pool, supplied, issued));
}

/// **Where the product fits, a deposit's shares are worth at most its amount at the totals it leaves**,
/// `j·(S + s) ≤ s·(J + j)` on `nondet_deposit`: `j·S ≤ J·s` with `j·s` added to both sides. Assumes
/// `a_deposit_issues_at_most_the_shares_its_amount_buys` and, of `a_product_with_a_sum_is_the_sum_of_the_products`,
/// the first assertion on `j·(S + s)` and the first two on `s·(J + j)`, whose upper bound rules out wrapping; an
/// overflowing `s·(J + j)` meets the bound outright.
#[rule]
pub fn a_deposits_shares_are_worth_at_most_its_amount_at_the_totals_it_leaves_where_the_product_fits()
 {
    let e = Env::default();
    let (pool, supplied, (issued, _)) = nondet_deposit(&e);
    cvlr_assume!(issued.checked_mul(pool.total_supply().unwrap() + supplied).is_some());
    cvlr_assume!(issued_within_the_deposit(&pool, supplied, issued));
    let supply = pool.total_supply().unwrap();
    cvlr_assume!(a_product_of_a_sum_is_at_most_its_parts(issued, supply, supplied));
    cvlr_assume!(a_product_of_a_sum_is_at_least_its_parts(supplied, pool.total_j_tokens, issued));
    cvlr_assume!(a_product_of_a_sum_is_at_most_its_parts(supplied, pool.total_j_tokens, issued));

    cvlr_assert!(issued_within_the_deposit_after_it(&pool, supplied, issued));
}

/// Part 1 of 2 of `a_deposit_is_credited_no_more_than_the_amount_supplied`, split by the path the credit's
/// valuation takes: `j·(S + s)` fits an `i128`. Assumes `j·(S + s) ≤ s·(J + j)`, which
/// `a_deposits_shares_are_worth_at_most_its_amount_at_the_totals_it_leaves_where_the_product_fits` proves for
/// every run here.
#[rule]
pub fn a_deposit_is_credited_no_more_than_the_amount_supplied_where_the_product_fits() {
    let e = Env::default();
    let (pool, supplied, (issued, supply_recorded)) = nondet_deposit(&e);
    cvlr_assume!(issued.checked_mul(pool.total_supply().unwrap() + supplied).is_some());
    cvlr_assume!(issued_within_the_deposit_after_it(&pool, supplied, issued));

    cvlr_assert!(supply_recorded <= supplied);
}

/// Part 2 of 2: `j·(S + s)` overflows, so the valuation takes the 256-bit path. Assumes `j·S ≤ J·s`
/// (`a_deposit_issues_at_most_the_shares_its_amount_buys`) and
/// `an_issue_records_at_most_its_amount_past_the_product_bound` at the deposit's totals
/// (`an_issue_records_at_most_its_amount_past_the_product_bound_on_any_totals`).
#[rule]
pub fn a_deposit_is_credited_no_more_than_the_amount_supplied_where_the_product_overflows() {
    let e = Env::default();
    let (pool, supplied, (issued, supply_recorded)) = nondet_deposit(&e);
    let supply = pool.total_supply().unwrap();
    cvlr_assume!(issued.checked_mul(supply + supplied).is_none());
    cvlr_assume!(issued_within_the_deposit(&pool, supplied, issued));
    cvlr_assume!(an_issue_records_at_most_its_amount_past_the_product_bound(
        &e,
        (supply, supplied),
        (pool.total_j_tokens, issued)
    ));

    cvlr_assert!(supply_recorded <= supplied);
}

/// **A successful deposit is credited at most its amount**, for `0 ≤ s ≤ i64::MAX` on `nondet_priced_pool` with
/// shares outstanding.
#[rule]
pub fn a_deposit_is_credited_no_more_than_the_amount_supplied() {
    let e = Env::default();
    let pool = nondet_priced_pool(&e);
    let supplied: i128 = nondet();
    cvlr_assume!(0 <= supplied && supplied <= i64::MAX as i128);
    // With no shares outstanding, the first depositor is credited the pool's stranded supply on top of its own,
    // so the bound below holds only once shares exist.
    cvlr_assume!(pool.total_j_tokens > 0);

    let issued = pool.compute_j_tokens_from_tokens_floor(&e, supplied);
    cvlr_assume!(issued.is_ok());
    let (_, supply_recorded) = issued.unwrap();

    cvlr_assert!(supply_recorded <= supplied);
}

/// **A withdrawal burns shares worth at least what leaves the pool**: the ceiling share count for `0 ≤ w ≤ S`, the
/// pool's supply, valued at the floor at the same totals on `nondet_priced_pool`, is at least `w` where both
/// conversions succeed.
#[rule]
pub fn the_shares_burned_for_a_withdrawal_are_worth_at_least_the_withdrawal() {
    let e = Env::default();
    let pool = nondet_priced_pool(&e);
    let total_supply = pool.total_supply();
    cvlr_assume!(total_supply.is_ok());
    let total_supply = total_supply.unwrap();
    let withdrawn: i128 = nondet();
    cvlr_assume!(0 <= withdrawn && withdrawn <= total_supply);

    let burned = pool.compute_j_tokens_from_tokens_ceil(withdrawn);
    cvlr_assume!(burned.is_ok());
    let worth = pool.compute_tokens_from_j_tokens_floor(&e, burned.unwrap());
    cvlr_assume!(worth.is_ok());

    cvlr_assert!(worth.unwrap() >= withdrawn);
}

/// **A repayment clears no more debt than it hands over**: the floor debt-share count for `0 ≤ r ≤ B`, the pool's
/// debt, valued at the ceiling at the same totals on `nondet_priced_pool`, is at most `r` where both conversions
/// succeed.
#[rule]
pub fn the_shares_burned_for_a_repayment_are_worth_at_most_the_repayment() {
    let e = Env::default();
    let pool = nondet_priced_pool(&e);
    let repaid: i128 = nondet();
    cvlr_assume!(0 <= repaid && repaid <= pool.total_borrowed);

    let burned = pool.compute_d_tokens_from_tokens_floor(repaid);
    cvlr_assume!(burned.is_ok());
    let cleared = pool.compute_tokens_from_d_tokens_ceil(&e, burned.unwrap());
    cvlr_assume!(cleared.is_ok());

    cvlr_assert!(cleared.unwrap() <= repaid);
}

/// Reachability: a successful borrow of `0..=i64::MAX` on `nondet_priced_pool` that records more debt
/// than it borrows.
#[rule]
pub fn a_borrow_recording_more_debt_than_it_paid_out_is_reachable() {
    let e = Env::default();
    let pool = nondet_priced_pool(&e);
    let borrowed: i128 = nondet();
    cvlr_assume!(0 <= borrowed && borrowed <= i64::MAX as i128);

    let issued = pool.compute_d_tokens_from_tokens_ceil(&e, borrowed);
    cvlr_assume!(issued.is_ok());
    let (_, debt_recorded) = issued.unwrap();

    cvlr_satisfy!(debt_recorded > borrowed);
}

/// **Moving the reported headroom from available to borrowed keeps utilization within its limit**, from a
/// `nondet_priced_pool` already within a limit in `0..=BPS_FACTOR`, for headroom within the available tokens and
/// reads that succeed.
#[rule]
pub fn the_borrowing_headroom_never_takes_utilization_past_its_limit() {
    let e = Env::default();
    let mut pool = nondet_priced_pool(&e);
    let limit: i128 = nondet();
    cvlr_assume!(0 <= limit && limit <= crate::constants::BPS_FACTOR);
    pool.config.health_config.utilization_ratio_limit_bps = limit;

    let before = pool.compute_utilization_ratio_bps();
    cvlr_assume!(before.is_ok());
    let before = before.unwrap();
    cvlr_assume!(before <= limit);

    let available = pool.total_available();
    cvlr_assume!(available.is_ok());
    let available = available.unwrap();
    let headroom = pool.compute_available_utilization_ratio_capped_borrow(&e);
    cvlr_assume!(headroom.is_ok());
    let headroom = headroom.unwrap();
    // The real path gates the borrow on payable liquidity.
    cvlr_assume!(0 <= headroom && headroom <= available);

    let mut after = pool.clone();
    after.total_borrowed += headroom;
    after.total_available -= headroom;
    let utilization = after.compute_utilization_ratio_bps();
    cvlr_assume!(utilization.is_ok());

    cvlr_assert!(utilization.unwrap() <= limit);
}

/// The identity `an_issue_records_at_most_its_amount_past_the_product_bound` states beside its floor,
/// `n·(T + t) + (N·t − n·T) = t·(N + n)` on the path's own handles, under its guards less the product bound; true
/// elsewhere. `an_issues_floor_cover_holds_as_host_math` proves it.
pub(crate) fn an_issues_floor_cover_holds(
    e: &Env,
    (tokens, amount): (i128, i128),
    (shares, issued): (i128, i128),
) -> bool {
    if !(0..=i64::MAX as i128).contains(&amount) {
        return true;
    }
    let (Some(credited), Some(paid)) = (issued.checked_mul(tokens), shares.checked_mul(amount))
    else {
        return true;
    };
    let (Some(y), Some(z)) = (tokens.checked_add(amount), shares.checked_add(issued)) else {
        return true;
    };
    if paid < credited || issued < 0 || y <= 0 || z <= 0 {
        return true;
    }
    let (xi, yi, zi) = the_valuation_handles(e, issued, y, z);
    if tokens < 0 {
        return true;
    }
    let slack = i256_model::from_i128(e, paid - credited);
    if shares < 0 {
        return true;
    }
    xi.mul(&yi).add(&slack) == i256_model::from_i128(e, amount).mul(&zi)
}

/// The identity `an_issue_records_at_least_its_amount` states beside its ceiling,
/// `n·(T + t) = (t − 1)·(N + n) + (N + n) + (n·T − N·t)` on the path's own handles, under its guards on either path;
/// true elsewhere. `an_issues_ceiling_cover_holds_as_host_math` proves it.
pub(crate) fn an_issues_ceiling_cover_holds(
    e: &Env,
    (tokens, amount): (i128, i128),
    (shares, issued): (i128, i128),
) -> bool {
    if !(1..=i64::MAX as i128).contains(&amount) {
        return true;
    }
    let (Some(covered), Some(bought)) = (issued.checked_mul(tokens), shares.checked_mul(amount))
    else {
        return true;
    };
    let (Some(y), Some(z)) = (tokens.checked_add(amount), shares.checked_add(issued)) else {
        return true;
    };
    if covered < bought || issued <= 0 || y <= 0 || z <= 0 {
        return true;
    }
    let (xi, yi, zi) = the_valuation_handles(e, issued, y, z);
    if tokens < 0 {
        return true;
    }
    let below = i256_model::from_i128(e, amount - 1).mul(&zi).add(&zi);
    if shares < 0 {
        return true;
    }
    xi.mul(&yi) == below.add(&i256_model::from_i128(e, covered - bought))
}

/// **An issue's floor cover holds as host math**, `an_issues_floor_cover_holds` on any totals and amount: the floor
/// lemma's identity alone, without its quotient. Assumes `assume_the_issues_host_links` and
/// `assume_the_issues_slack_link`, which `a_sum_that_fits_is_its_host_sum` and
/// `a_product_that_fits_is_its_host_product` prove.
#[rule]
pub fn an_issues_floor_cover_holds_as_host_math() {
    let e = Env::default();
    let (tokens, amount, shares, issued): (i128, i128, i128, i128) =
        (nondet(), nondet(), nondet(), nondet());
    assume_the_issues_host_links(&e, (tokens, amount), (shares, issued));
    assume_the_issues_slack_link(&e, (tokens, amount), (shares, issued));

    cvlr_assert!(an_issues_floor_cover_holds(&e, (tokens, amount), (shares, issued)));
}

/// **An issue's ceiling cover holds as host math**, `an_issues_ceiling_cover_holds` on any totals and amount: the
/// ceiling lemmas' identity alone, on either path, without their quotient. Assumes `an_issues_full_cover_holds`
/// and `a_cover_one_amount_short_adds_up` at the issue's values, which `an_issues_full_cover_holds_as_host_math`
/// and `a_cover_one_amount_short_adds_up_to_the_full_cover` prove.
#[rule]
pub fn an_issues_ceiling_cover_holds_as_host_math() {
    let e = Env::default();
    let (tokens, amount, shares, issued): (i128, i128, i128, i128) =
        (nondet(), nondet(), nondet(), nondet());
    cvlr_assume!(an_issues_full_cover_holds(&e, (tokens, amount), (shares, issued)));
    cvlr_assume!(a_cover_one_amount_short_adds_up(&e, amount, shares.wrapping_add(issued)));

    cvlr_assert!(an_issues_ceiling_cover_holds(&e, (tokens, amount), (shares, issued)));
}

/// `n·(T + t) = t·(N + n) + (n·T − N·t)` on the ceiling's handles, written as the floor's identity is, a product and
/// the slack against a product, under the ceiling's guards; true elsewhere.
pub(crate) fn an_issues_full_cover_holds(
    e: &Env,
    (tokens, amount): (i128, i128),
    (shares, issued): (i128, i128),
) -> bool {
    if !(1..=i64::MAX as i128).contains(&amount) {
        return true;
    }
    let (Some(covered), Some(bought)) = (issued.checked_mul(tokens), shares.checked_mul(amount))
    else {
        return true;
    };
    let (Some(y), Some(z)) = (tokens.checked_add(amount), shares.checked_add(issued)) else {
        return true;
    };
    if covered < bought || issued <= 0 || y <= 0 || z <= 0 {
        return true;
    }
    let (xi, yi, zi) = the_valuation_handles(e, issued, y, z);
    if tokens < 0 {
        return true;
    }
    let slack = i256_model::from_i128(e, covered - bought);
    if shares < 0 {
        return true;
    }
    i256_model::from_i128(e, amount).mul(&zi).add(&slack) == xi.mul(&yi)
}

/// `(t − 1)·z + z = t·z` as host math, for `1 ≤ t ≤ i64::MAX` and `z > 0`; true elsewhere.
pub(crate) fn a_cover_one_amount_short_adds_up(e: &Env, amount: i128, total: i128) -> bool {
    if !(1..=i64::MAX as i128).contains(&amount) || total <= 0 {
        return true;
    }
    let zi = i256_model::from_i128(e, total);
    i256_model::from_i128(e, amount - 1).mul(&zi).add(&zi)
        == i256_model::from_i128(e, amount).mul(&zi)
}

/// **An issue's full cover holds as host math**, `an_issues_full_cover_holds` on any totals and amount. Assumes the
/// issue's host links and its slack link, as `an_issues_floor_cover_holds_as_host_math` does.
#[rule]
pub fn an_issues_full_cover_holds_as_host_math() {
    let e = Env::default();
    let (tokens, amount, shares, issued): (i128, i128, i128, i128) =
        (nondet(), nondet(), nondet(), nondet());
    assume_the_issues_host_links(&e, (tokens, amount), (shares, issued));
    assume_the_issues_slack_link(&e, (tokens, amount), (shares, issued));

    cvlr_assert!(an_issues_full_cover_holds(&e, (tokens, amount), (shares, issued)));
}

/// **A cover one amount short adds up to the full cover**, `a_cover_one_amount_short_adds_up` on any amount and total.
#[rule]
pub fn a_cover_one_amount_short_adds_up_to_the_full_cover() {
    let e = Env::default();
    let (amount, total): (i128, i128) = (nondet(), nondet());

    cvlr_assert!(a_cover_one_amount_short_adds_up(&e, amount, total));
}

/// The floor lemma's quotient bound alone: under `an_issue_records_at_most_its_amount_past_the_product_bound`'s
/// guards, its 256-bit floor valuation of `n` at the totals it leaves is at most `t`; true elsewhere.
pub(crate) fn an_issues_floor_quotient_is_at_most_its_amount(
    e: &Env,
    (tokens, amount): (i128, i128),
    (shares, issued): (i128, i128),
) -> bool {
    if !(0..=i64::MAX as i128).contains(&amount) {
        return true;
    }
    let (Some(credited), Some(paid)) = (issued.checked_mul(tokens), shares.checked_mul(amount))
    else {
        return true;
    };
    let (Some(y), Some(z)) = (tokens.checked_add(amount), shares.checked_add(issued)) else {
        return true;
    };
    if paid < credited || issued < 0 || y <= 0 || z <= 0 || issued.checked_mul(y).is_some() {
        return true;
    }
    let (xi, yi, zi) = the_valuation_handles(e, issued, y, z);
    if tokens < 0 {
        return true;
    }
    // A host call between the two sign tests, as in the lemma, keeps the build from folding them into one.
    let _ = i256_model::from_i128(e, paid - credited);
    if shares < 0 {
        return true;
    }
    i256_model::to_i128(e, &i256_model::mul_div_floor(e, &xi, &yi, &zi)).unwrap_optimized()
        <= amount
}

/// **An issue's floor quotient is at most its amount past the product bound**,
/// `an_issues_floor_quotient_is_at_most_its_amount` on any totals and amount. Assumes the floor's identity,
/// `an_issues_floor_cover_holds`.
#[rule]
pub fn an_issues_floor_quotient_is_at_most_its_amount_past_the_product_bound() {
    let e = Env::default();
    let (tokens, amount, shares, issued): (i128, i128, i128, i128) =
        (nondet(), nondet(), nondet(), nondet());
    cvlr_assume!(an_issues_floor_cover_holds(&e, (tokens, amount), (shares, issued)));

    cvlr_assert!(an_issues_floor_quotient_is_at_most_its_amount(
        &e,
        (tokens, amount),
        (shares, issued)
    ));
}

/// `⌈x·y / z⌉ ≥ 0` through the crate's `i128` path, for `x ≥ 0` whose product with `y` fits non-negative and `z > 0`;
/// true elsewhere. The count adds the remainder's unit with a `checked_add` whose overflow test the integer build
/// leaves uninterpreted, so a rule reading the count takes its sign from here.
pub(crate) fn a_fitting_ceiling_is_not_negative(e: &Env, x: i128, y: i128, z: i128) -> bool {
    if x < 0 || z <= 0 {
        return true;
    }
    match x.checked_mul(y) {
        Some(r) if r >= 0 => crate::math_utils::scaled_mul_ceil(e, x, y, z) >= 0,
        _ => true,
    }
}

/// **A ceiling `⌈x·y / z⌉` with `x ≥ 0`, `z > 0` and `x·y` fitting non-negative is never negative**,
/// `a_fitting_ceiling_is_not_negative` on any operands.
#[rule]
pub fn a_fitting_ceiling_is_never_negative() {
    let e = Env::default();
    let (x, y, z): (i128, i128, i128) = (nondet(), nondet(), nondet());

    cvlr_assert!(a_fitting_ceiling_is_not_negative(&e, x, y, z));
}

/// The handles' product and divisor where `x·y = (t − 1)·z + z + s` holds as host math on handles of `x`, `y`, `z`,
/// written as the issue's ceiling identity is, for `1 ≤ t ≤ i64::MAX`, `x, z > 0` and `y, s ≥ 0`; `None` elsewhere.
fn a_cover_of_its_amount(
    e: &Env,
    (x, y, z): (i128, i128, i128),
    (amount, slack): (i128, i128),
) -> Option<(I256, I256)> {
    if !(1..=i64::MAX as i128).contains(&amount) || x <= 0 || z <= 0 {
        return None;
    }
    let (xi, yi, zi) = the_valuation_handles(e, x, y, z);
    if y < 0 {
        return None;
    }
    let below = i256_model::from_i128(e, amount - 1).mul(&zi).add(&zi);
    if slack < 0 {
        return None;
    }
    let product = xi.mul(&yi);
    (product == below.add(&i256_model::from_i128(e, slack))).then_some((product, zi))
}

/// The ceiling's quotient where its product covers its amount: under `a_cover_of_its_amount`, `⌊x·y / z⌋ ≥ t` as
/// host math; true elsewhere.
pub(crate) fn a_covered_quotient_is_at_least_its_amount(
    e: &Env,
    (x, y, z): (i128, i128, i128),
    (amount, slack): (i128, i128),
) -> bool {
    match a_cover_of_its_amount(e, (x, y, z), (amount, slack)) {
        Some((product, zi)) => {
            i256_model::to_i128(e, &product.div(&zi)).unwrap_optimized() >= amount
        }
        None => true,
    }
}

/// **A covered quotient is at least its amount as host math**, `a_covered_quotient_is_at_least_its_amount` on any
/// operands whose quotient fits an `i128`: the step `q·z > (t − 1)·z ⇒ q > t − 1` alone, on one set of handles.
#[rule]
pub fn a_covered_quotient_is_at_least_its_amount_as_host_math() {
    let e = Env::default();
    let (x, y, z, amount, slack): (i128, i128, i128, i128, i128) =
        (nondet(), nondet(), nondet(), nondet(), nondet());

    cvlr_assert!(a_covered_quotient_is_at_least_its_amount(&e, (x, y, z), (amount, slack)));
}

/// The fitting ceiling lemma on its own operands: under `a_cover_of_its_amount` and an `x·y` that fits, the crate's
/// `⌈x·y / z⌉` passes `t − 1`; true elsewhere. `an_issue_records_at_least_its_amount_where_the_product_fits` assumes
/// it at `n`, `T + t`, `N + n`, `t` and `n·T − N·t`, so the links below meet the crate's operands rather than sums of
/// their own.
pub(crate) fn a_covered_ceiling_passes_its_amount_short(
    e: &Env,
    (x, y, z): (i128, i128, i128),
    (amount, slack): (i128, i128),
) -> bool {
    if x.checked_mul(y).is_none() || a_cover_of_its_amount(e, (x, y, z), (amount, slack)).is_none()
    {
        return true;
    }
    crate::math_utils::scaled_mul_ceil(e, x, y, z) > amount - 1
}

/// **A covered ceiling passes its amount short where the product fits**, `a_covered_ceiling_passes_its_amount_short`
/// on any operands. Assumes the ceiling's steps as host math, `assume_the_ceiling_quotient_links`, its sign,
/// `a_fitting_ceiling_is_not_negative`, and its quotient's bound, `a_covered_quotient_is_at_least_its_amount`.
#[rule]
pub fn a_covered_ceiling_passes_its_amount_short_where_the_product_fits() {
    let e = Env::default();
    let (x, y, z, amount, slack): (i128, i128, i128, i128, i128) =
        (nondet(), nondet(), nondet(), nondet(), nondet());
    assume_the_ceiling_quotient_links(&e, x, y, z);
    cvlr_assume!(a_fitting_ceiling_is_not_negative(&e, x, y, z));
    cvlr_assume!(a_covered_quotient_is_at_least_its_amount(&e, (x, y, z), (amount, slack)));

    cvlr_assert!(a_covered_ceiling_passes_its_amount_short(&e, (x, y, z), (amount, slack)));
}

/// The past-bound ceiling lemma's quotient bound alone: under `an_issue_records_at_least_its_amount`'s guards on the
/// 256-bit path, `⌊n·(T + t) / (N + n)⌋ ≥ t` as host math on the handles its ceiling divides, where the quotient fits
/// an `i128`; true elsewhere.
pub(crate) fn an_issues_ceiling_quotient_is_at_least_its_amount(
    e: &Env,
    (tokens, amount): (i128, i128),
    (shares, issued): (i128, i128),
) -> bool {
    if !(1..=i64::MAX as i128).contains(&amount) {
        return true;
    }
    let (Some(covered), Some(bought)) = (issued.checked_mul(tokens), shares.checked_mul(amount))
    else {
        return true;
    };
    let (Some(y), Some(z)) = (tokens.checked_add(amount), shares.checked_add(issued)) else {
        return true;
    };
    if covered < bought || issued <= 0 || y <= 0 || z <= 0 || issued.checked_mul(y).is_some() {
        return true;
    }
    let (xi, yi, zi) = the_valuation_handles(e, issued, y, z);
    if tokens < 0 {
        return true;
    }
    // A host call between the two sign tests, as in the lemma, keeps the build from folding them into one.
    let _ = i256_model::from_i128(e, amount - 1);
    if shares < 0 {
        return true;
    }
    i256_model::to_i128(e, &xi.mul(&yi).div(&zi)).unwrap_optimized() >= amount
}

/// **An issue's ceiling quotient is at least its amount past the product bound**,
/// `an_issues_ceiling_quotient_is_at_least_its_amount` on any totals and amount. Assumes the ceiling's identity,
/// `an_issues_ceiling_cover_holds`.
#[rule]
pub fn an_issues_ceiling_quotient_is_at_least_its_amount_past_the_product_bound() {
    let e = Env::default();
    let (tokens, amount, shares, issued): (i128, i128, i128, i128) =
        (nondet(), nondet(), nondet(), nondet());
    cvlr_assume!(an_issues_ceiling_cover_holds(&e, (tokens, amount), (shares, issued)));

    cvlr_assert!(an_issues_ceiling_quotient_is_at_least_its_amount(
        &e,
        (tokens, amount),
        (shares, issued)
    ));
}
