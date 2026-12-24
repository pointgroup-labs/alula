//! The share-rate ladder: each piece of a money operation's arithmetic on its own, so the operation-level and
//! batch-level share-rate rules can stand on proved parts, and the utilization ratio and borrowing headroom the
//! borrow cap reads.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::Env;

use crate::{
    constants::BPS_FACTOR,
    error::MCError,
    obligation::{DepositPosition, Obligation},
    pool::Pool,
    spec_helpers::nondet_pool,
};

/// The bound, 2^60: it keeps the cross-multiplied comparisons inside i128, and bounds the spec, not the contract.
const LADDER_BOUND: i128 = 1 << 60;
/// The generic parts' bound: they apply to totals after a deposit or borrow, an operand added to a total.
const TOTAL_BOUND: i128 = 2 * LADDER_BOUND;

/// **A deposit issues no more shares than its net amount buys at the pool's price**, for positive totals and
/// amount within the bound, at the zero deposit fee `nondet_pool` keeps (`any_pool_rules.rs` has any fee). With
/// `a_deposit_moves_exactly_its_own_amounts`, a deposit cannot lower the share rate while the pool's cash covers
/// its fee bucket.
#[rule]
pub fn a_deposit_issues_no_more_shares_than_its_net_amount_buys() {
    let e = Env::default();
    let pool = nondet_pool(&e);
    let supply = pool.total_supply();
    cvlr_assume!(supply.is_ok());
    let (supply, shares) = (supply.unwrap(), pool.total_j_tokens);
    cvlr_assume!(0 < supply && supply <= LADDER_BOUND && 0 < shares && shares <= LADDER_BOUND);
    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= LADDER_BOUND);

    let result = Obligation::new(&e).deposit(&e, &pool, amount, &None);
    cvlr_assume!(result.is_ok());
    let result = result.unwrap();

    cvlr_assert!(result.j_tokens_to_issue * supply <= result.deposited * shares);
}

/// **A withdrawal burns no fewer shares than its decrease is worth at the pool's price**, on every branch:
/// the ceiling, the cap at the position's own shares (never below the ceiling, since the decrease is at
/// most the position's floor value), and the full exit. One deposit of 1 to all the pool's shares, counted as the
/// obligation's one position, and no borrow, so no price is read, in a pool with positive totals within the bound,
/// for an amount within it or `i128::MAX`.
#[rule]
pub fn a_withdrawal_burns_no_fewer_shares_than_its_decrease_costs() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = nondet_pool(&e);
    let supply = pool.total_supply();
    cvlr_assume!(supply.is_ok());
    let (supply, shares) = (supply.unwrap(), pool.total_j_tokens);
    cvlr_assume!(0 < supply && supply <= LADDER_BOUND && 0 < shares && shares <= LADDER_BOUND);
    let (held, amount): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 < held && held <= shares);
    cvlr_assume!(amount == i128::MAX || (0 < amount && amount <= LADDER_BOUND));

    let mut obligation = Obligation::new(&e);
    obligation
        .deposits
        .set(pool.pool_address.clone(), DepositPosition { j_tokens: held, ..Default::default() });
    obligation.positions_count = 1;
    let result = obligation.withdraw(&e, &mut prices, &pool, amount, &None);
    cvlr_assume!(result.is_ok());
    let result = result.unwrap();

    cvlr_assert!(result.j_tokens_to_burn * supply >= result.deposit_decrease * shares);
}

/// **A holding's floor value is at most its exact share of the pool**, for positive totals within the bound, so a
/// full exit, which burns the whole position for that value, cannot lower the share rate.
#[rule]
pub fn a_holdings_floor_value_is_at_most_its_exact_share() {
    let e = Env::default();
    let pool = nondet_pool(&e);
    let supply = pool.total_supply();
    cvlr_assume!(supply.is_ok());
    let (supply, shares) = (supply.unwrap(), pool.total_j_tokens);
    cvlr_assume!(0 < supply && supply <= LADDER_BOUND && 0 < shares && shares <= LADDER_BOUND);
    let held: i128 = nondet();
    cvlr_assume!(0 < held && held <= shares);

    let value = pool.compute_tokens_from_j_tokens_floor(&e, held);
    cvlr_assume!(value.is_ok());

    cvlr_assert!(value.unwrap() * shares <= held * supply);
}

/// **A quotient plus one, times its divisor, exceeds its dividend**: `a·b < (a·b / z + 1)·z` for positive
/// operands within the generic bound, the case of an inexact ceiling. With the exact case,
/// `the_pool_prices_a_ceiling_share_count_through_the_crate` and
/// `the_crates_ceiling_division_is_its_quotient_plus_one_when_inexact`, a ceiling share count within the bound is
/// worth at least its tokens: `count · supply ≥ tokens · shares`.
#[rule]
pub fn a_quotient_plus_one_exceeds_its_dividend() {
    let (a, b, z): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(
        0 < a && a <= TOTAL_BOUND && 0 < b && b <= TOTAL_BOUND && 0 < z && z <= TOTAL_BOUND
    );
    let q = (a * b) / z;
    cvlr_assert!(a * b < (q + 1) * z);
}

/// **An exact quotient times its divisor is its dividend**, for positive operands within the generic bound: the
/// case of a ceiling equal to the quotient.
#[rule]
pub fn an_exact_quotient_times_its_divisor_is_its_dividend() {
    let (a, b, z): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(
        0 < a && a <= TOTAL_BOUND && 0 < b && b <= TOTAL_BOUND && 0 < z && z <= TOTAL_BOUND
    );
    let r = a.checked_mul(b).unwrap();
    cvlr_assume!(r.checked_rem_euclid(z).unwrap() == 0);
    cvlr_assert!((r / z) * z == r);
}

/// **The pool prices a ceiling share count through the crate**: at positive totals and amount, the conversion is
/// `fixed_div_ceil(shares, supply, tokens)` with the crate's `None` read as `OverOrUnderflow`.
#[rule]
pub fn the_pool_prices_a_ceiling_share_count_through_the_crate() {
    let e = Env::default();
    let pool = nondet_pool(&e);
    let supply = pool.total_supply();
    cvlr_assume!(supply.is_ok());
    let (supply, shares) = (supply.unwrap(), pool.total_j_tokens);
    cvlr_assume!(0 < supply && 0 < shares);
    let tokens: i128 = nondet();
    cvlr_assume!(0 < tokens);

    let through_the_crate =
        FixedPoint::fixed_div_ceil(shares, supply, tokens).ok_or(MCError::OverOrUnderflow);
    cvlr_assert!(pool.compute_j_tokens_from_tokens_ceil(tokens) == through_the_crate);
}

/// **The crate's ceiling division is the quotient, plus one when the division is inexact**, for positive operands
/// within the bound, through the same `checked_mul` and `checked_rem_euclid` it calls.
#[rule]
pub fn the_crates_ceiling_division_is_its_quotient_plus_one_when_inexact() {
    let (shares, supply, tokens): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(0 < shares && shares <= LADDER_BOUND && 0 < supply && supply <= LADDER_BOUND);
    cvlr_assume!(0 < tokens && tokens <= LADDER_BOUND);

    let product = shares.checked_mul(tokens).unwrap();
    let inexact = if product.checked_rem_euclid(supply).unwrap() > 0 { 1 } else { 0 };
    cvlr_assert!(
        FixedPoint::fixed_div_ceil(shares, supply, tokens) == Some(product / supply + inexact)
    );
}

/// Operands of a conversion within the generic bound: `0 ≤ shares ≤ total_shares`, `0 < total_shares`,
/// `0 ≤ total_tokens`.
fn bounded_holding() -> (i128, i128, i128) {
    let (shares, total_shares, total_tokens): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(0 <= shares && shares <= total_shares && total_shares <= TOTAL_BOUND);
    cvlr_assume!(0 < total_shares && 0 <= total_tokens && total_tokens <= TOTAL_BOUND);
    (shares, total_shares, total_tokens)
}

/// **The pool values shares at the floor quotient** `shares · tokens / total` for a `bounded_holding`, through
/// the `checked_mul` the crate calls.
#[rule]
pub fn the_pool_values_shares_at_the_floor_quotient() {
    let e = Env::default();
    let (shares, total_shares, total_tokens) = bounded_holding();
    let product = shares.checked_mul(total_tokens).unwrap();
    cvlr_assert!(
        Pool::compute_tokens_from_shares_floor(&e, shares, total_shares, total_tokens)
            == Ok(product / total_shares)
    );
}

/// **The pool values shares at the ceiling quotient** for a `bounded_holding`: the floor quotient, plus one when
/// inexact.
#[rule]
pub fn the_pool_values_shares_at_the_ceiling_quotient() {
    let e = Env::default();
    let (shares, total_shares, total_tokens) = bounded_holding();
    let product = shares.checked_mul(total_tokens).unwrap();
    let inexact = if product.checked_rem_euclid(total_shares).unwrap() > 0 { 1 } else { 0 };
    cvlr_assert!(
        Pool::compute_tokens_from_shares_ceil(&e, shares, total_shares, total_tokens)
            == Ok(product / total_shares + inexact)
    );
}

/// **The pool prices a floor debt-share count at the floor quotient** `debt shares · tokens / debt`, for positive
/// debt totals and a non-negative amount within the bound.
#[rule]
pub fn the_pool_prices_a_floor_debt_share_count_at_the_floor_quotient() {
    let e = Env::default();
    let pool = nondet_pool(&e);
    let (shares, debt) = (pool.total_d_tokens, pool.total_borrowed);
    cvlr_assume!(0 < shares && shares <= LADDER_BOUND && 0 < debt && debt <= LADDER_BOUND);
    let tokens: i128 = nondet();
    cvlr_assume!(0 <= tokens && tokens <= LADDER_BOUND);
    let product = shares.checked_mul(tokens).unwrap();
    cvlr_assert!(pool.compute_d_tokens_from_tokens_floor(tokens) == Ok(product / debt));
}

/// **A quotient times its divisor is at most its dividend**: `(a·b / z)·z ≤ a·b`, a floor's bound, for
/// non-negative operands and a positive divisor within the generic bound.
#[rule]
pub fn a_quotient_times_its_divisor_is_at_most_its_dividend() {
    let (a, b, z): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(
        0 <= a && a <= TOTAL_BOUND && 0 <= b && b <= TOTAL_BOUND && 0 < z && z <= TOTAL_BOUND
    );
    let r = a.checked_mul(b).unwrap();
    cvlr_assert!((r / z) * z <= r);
}

/// **An inexact quotient times its divisor falls short of its dividend**, for the same operands.
#[rule]
pub fn an_inexact_quotient_times_its_divisor_falls_short_of_its_dividend() {
    let (a, b, z): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(
        0 <= a && a <= TOTAL_BOUND && 0 <= b && b <= TOTAL_BOUND && 0 < z && z <= TOTAL_BOUND
    );
    let r = a.checked_mul(b).unwrap();
    cvlr_assume!(r.checked_rem_euclid(z).unwrap() > 0);
    cvlr_assert!((r / z) * z < r);
}

/// **The pool values supply shares at the floor quotient** `shares · supply / supply shares`, for positive totals
/// within the bound.
#[rule]
pub fn the_pool_values_supply_shares_at_the_floor_quotient() {
    let e = Env::default();
    let pool = nondet_pool(&e);
    let supply = pool.total_supply();
    cvlr_assume!(supply.is_ok());
    let (supply, total) = (supply.unwrap(), pool.total_j_tokens);
    cvlr_assume!(0 < supply && supply <= LADDER_BOUND && 0 < total && total <= LADDER_BOUND);
    let shares: i128 = nondet();
    cvlr_assume!(0 <= shares && shares <= total);
    let product = shares.checked_mul(supply).unwrap();
    cvlr_assert!(pool.compute_tokens_from_j_tokens_floor(&e, shares) == Ok(product / total));
}

/// **The pool values debt shares at the ceiling quotient**: `shares · debt / debt shares`, plus one when
/// inexact, for positive debt shares and a non-negative debt within the bound.
#[rule]
pub fn the_pool_values_debt_shares_at_the_ceiling_quotient() {
    let e = Env::default();
    let pool = nondet_pool(&e);
    let (total, debt) = (pool.total_d_tokens, pool.total_borrowed);
    cvlr_assume!(0 < total && total <= LADDER_BOUND && 0 <= debt && debt <= LADDER_BOUND);
    let shares: i128 = nondet();
    cvlr_assume!(0 <= shares && shares <= total);
    let product = shares.checked_mul(debt).unwrap();
    let inexact = if product.checked_rem_euclid(total).unwrap() > 0 { 1 } else { 0 };
    cvlr_assert!(
        pool.compute_tokens_from_d_tokens_ceil(&e, shares) == Ok(product / total + inexact)
    );
}

/// A positive deposit `supplied` and the pool it is priced against, its totals positive, all within the bound.
fn priced_deposit(e: &Env) -> (Pool, i128, i128, i128) {
    let pool = nondet_pool(e);
    let supply = pool.total_supply();
    cvlr_assume!(supply.is_ok());
    let (supply, total) = (supply.unwrap(), pool.total_j_tokens);
    cvlr_assume!(0 < supply && supply <= LADDER_BOUND && 0 < total && total <= LADDER_BOUND);
    let supplied: i128 = nondet();
    cvlr_assume!(0 < supplied && supplied <= LADDER_BOUND);
    (pool, supply, total, supplied)
}

/// **A deposit issues the floor share count** `⌊J·s / S⌋` for a `priced_deposit`, when the conversion succeeds
/// with a count within the bound.
#[rule]
pub fn a_deposit_issues_the_floor_share_count() {
    let e = Env::default();
    let (pool, supply, total, supplied) = priced_deposit(&e);
    let credited = pool.compute_j_tokens_from_tokens_floor(&e, supplied);
    cvlr_assume!(credited.is_ok());
    let (issued, _) = credited.unwrap();
    cvlr_assume!(issued <= LADDER_BOUND);
    cvlr_assert!(issued == total.checked_mul(supplied).unwrap() / supply);
}

/// **A deposit credits the floor value of what it issues**, at the totals it leaves behind, for a
/// `priced_deposit` whose conversion succeeds with a count within the bound.
#[rule]
pub fn a_deposit_credits_the_floor_value_of_what_it_issues() {
    let e = Env::default();
    let (pool, supply, total, supplied) = priced_deposit(&e);
    let credited = pool.compute_j_tokens_from_tokens_floor(&e, supplied);
    cvlr_assume!(credited.is_ok());
    let (issued, recorded) = credited.unwrap();
    cvlr_assume!(issued <= LADDER_BOUND);
    let (total_after, supply_after) =
        (total.checked_add(issued).unwrap(), supply.checked_add(supplied).unwrap());
    cvlr_assert!(
        Ok(recorded)
            == Pool::compute_tokens_from_shares_floor(&e, issued, total_after, supply_after)
    );
}

/// **A borrow records the ceiling value of its ceiling share count**: it issues `⌈D·b / B⌉` debt shares and
/// records what those owe at the totals it leaves behind, rounded up. Positive debt totals, amount and count, all
/// within the bound.
#[rule]
pub fn a_borrow_records_the_ceiling_value_of_its_ceiling_share_count() {
    let e = Env::default();
    let pool = nondet_pool(&e);
    let (total, debt) = (pool.total_d_tokens, pool.total_borrowed);
    cvlr_assume!(0 < total && total <= LADDER_BOUND && 0 < debt && debt <= LADDER_BOUND);
    let borrowed: i128 = nondet();
    cvlr_assume!(0 < borrowed && borrowed <= LADDER_BOUND);
    let product = total.checked_mul(borrowed).unwrap();
    let inexact = if product.checked_rem_euclid(debt).unwrap() > 0 { 1 } else { 0 };
    let issued = product / debt + inexact;
    cvlr_assume!(issued <= LADDER_BOUND);
    let (total_after, debt_after) =
        (total.checked_add(issued).unwrap(), debt.checked_add(borrowed).unwrap());
    let recorded = Pool::compute_tokens_from_shares_ceil(&e, issued, total_after, debt_after);
    cvlr_assert!(
        pool.compute_d_tokens_from_tokens_ceil(&e, borrowed)
            == recorded.map(|recorded| (issued, recorded))
    );
}

/// **The pool measures utilization at the ceiling quotient** `debt · 10 000 / supply`, capped at full
/// utilization, which a debt past the net supply reads, at any positive supply.
#[rule]
pub fn the_pool_measures_utilization_at_the_ceiling_quotient() {
    let e = Env::default();
    let pool = nondet_pool(&e);
    let supply = pool.total_supply();
    cvlr_assume!(supply.is_ok());
    let (supply, debt) = (supply.unwrap(), pool.total_borrowed);
    cvlr_assume!(0 < supply && 0 <= debt);
    let product = debt.checked_mul(BPS_FACTOR).unwrap();
    let inexact = if product.checked_rem_euclid(supply).unwrap() > 0 { 1 } else { 0 };
    let quotient = product / supply + inexact;
    cvlr_assert!(
        pool.compute_utilization_ratio_bps()
            == Ok(if quotient < BPS_FACTOR { quotient } else { BPS_FACTOR })
    );
}

/// **The pool offers the floor quotient of its remaining utilization**, `supply · (limit − utilization) /
/// 10 000`, for a positive supply within the bound and a utilization at most the limit, at the default limit
/// `nondet_pool` keeps; `limit_parts_rules.rs` states it at any limit.
#[rule]
pub fn the_pool_offers_the_floor_quotient_of_its_remaining_utilization() {
    let e = Env::default();
    let pool = nondet_pool(&e);
    let supply = pool.total_supply();
    cvlr_assume!(supply.is_ok());
    let supply = supply.unwrap();
    cvlr_assume!(0 < supply && supply <= LADDER_BOUND);
    let limit = pool.config.health_config.utilization_ratio_limit_bps;
    cvlr_assume!(0 <= limit && limit <= BPS_FACTOR);
    let utilization = pool.compute_utilization_ratio_bps();
    cvlr_assume!(utilization.is_ok());
    let utilization = utilization.unwrap();
    cvlr_assume!(0 <= utilization && utilization <= limit);
    let product = supply.checked_mul(limit - utilization).unwrap();
    cvlr_assert!(
        pool.compute_available_utilization_ratio_capped_borrow(&e) == Ok(product / BPS_FACTOR)
    );
}
