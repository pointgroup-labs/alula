//! The facts the modular build's share-issue step (`processor_steps::J_ISSUE`) grants a deposit, each on
//! `compute_j_tokens_from_tokens_floor` as the `certora` build compiles it: no summary replaces it or its share
//! conversions, and its credit takes `i256_model::fixed_mul_floor`'s 256-bit path where the product exceeds `i128`.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{
    certora_spec::{
        conversion_rules::{
            a_product_of_a_sum_is_at_least_its_parts, a_product_of_a_sum_is_at_most_its_parts,
            an_issue_records_at_most_its_amount_past_the_product_bound,
        },
        processor_steps::{bought_within_the_amount, issue_premise, recorded_within_the_amount},
    },
    error::MCError,
    pool::Pool,
    spec_helpers::nondet_pool,
};

/// A pool whose share total and supply-side totals are free, and an amount: the share issue reads nothing else.
fn issue_question(e: &Env) -> (Pool, i128) {
    let mut pool = nondet_pool(e);
    pool.total_available = nondet();
    pool.total_borrowed = nondet();
    pool.take_rate_fees_sum = nondet();
    pool.total_j_tokens = nondet();
    (pool, nondet())
}

/// A share issue where `issue_premise` holds: its amount, share total and supply, and its answer.
fn premised_issue(e: &Env) -> (i128, i128, i128, Result<(i128, i128), MCError>) {
    let (pool, tokens) = issue_question(e);
    let supply = pool.total_supply().unwrap_or(-1);
    cvlr_assume!(issue_premise(tokens, pool.total_j_tokens, supply));
    (tokens, pool.total_j_tokens, supply, pool.compute_j_tokens_from_tokens_floor(e, tokens))
}

/// **A deposit's share issue refuses only by an overflow or an internal error**, on any pool and amount.
#[rule]
pub fn a_share_issue_refuses_only_by_overflow_or_an_internal_error() {
    let e = Env::default();
    let (pool, tokens) = issue_question(&e);
    let outcome = pool.compute_j_tokens_from_tokens_floor(&e, tokens);
    cvlr_assert!(matches!(
        outcome,
        Ok(_) | Err(MCError::OverOrUnderflow) | Err(MCError::InternalError)
    ));
}

/// **A deposit's share issue buys no more shares than its amount pays for**, where `issue_premise` holds:
/// `shares · supply ≤ tokens · total_shares`, the product fitting an `i128`.
#[rule]
pub fn a_share_issue_buys_no_more_shares_than_its_amount_pays_for() {
    let e = Env::default();
    let (tokens, total_shares, supply, issued) = premised_issue(&e);
    if let Ok((shares, _)) = issued {
        cvlr_assert!(bought_within_the_amount(shares, tokens, total_shares, supply));
    }
}

/// `shares · (supply + tokens) ≤ tokens · (total_shares + shares)`, the left side fitting an `i128`: the shares at
/// the totals the issue leaves, before its rounding. An overflowing right side exceeds the left and satisfies it.
fn worth_within_the_amount_after(
    shares: i128,
    tokens: i128,
    total_shares: i128,
    supply: i128,
) -> bool {
    match shares.checked_mul(supply + tokens) {
        Some(credited) => {
            tokens.checked_mul(total_shares + shares).is_none_or(|paid| credited <= paid)
        }
        None => false,
    }
}

/// **A deposit's share issue's shares are worth at most its amount at the totals it leaves, where the product
/// fits**: `shares·(S + t) ≤ t·(J + shares)` under `issue_premise`, that is `shares·S ≤ t·J` plus `shares·t` on
/// both sides. Assumes `a_share_issue_buys_no_more_shares_than_its_amount_pays_for` over the same draw and, of
/// `a_product_with_a_sum_is_the_sum_of_the_products`, the first assertion on the left and the first two on the
/// right, whose upper bound rules out wrapping; an overflowing right side meets the bound outright.
#[rule]
pub fn a_share_issues_shares_are_worth_at_most_its_amount_at_the_totals_it_leaves_where_the_product_fits()
 {
    let e = Env::default();
    let (tokens, total_shares, supply, issued) = premised_issue(&e);
    if let Ok((shares, _)) = issued {
        cvlr_assume!(shares.checked_mul(supply + tokens).is_some());
        cvlr_assume!(bought_within_the_amount(shares, tokens, total_shares, supply));
        cvlr_assume!(a_product_of_a_sum_is_at_most_its_parts(shares, supply, tokens));
        cvlr_assume!(a_product_of_a_sum_is_at_least_its_parts(tokens, total_shares, shares));
        cvlr_assume!(a_product_of_a_sum_is_at_most_its_parts(tokens, total_shares, shares));
        cvlr_assert!(worth_within_the_amount_after(shares, tokens, total_shares, supply));
    }
}

/// **A deposit's share issue records at most its amount where its credit's product fits an `i128`**: between
/// nothing and the amount, where `issue_premise` holds; with the rule past the bound it covers every issue. Assumes
/// the bound at the totals the issue leaves, which
/// `a_share_issues_shares_are_worth_at_most_its_amount_at_the_totals_it_leaves_where_the_product_fits` proves.
#[rule]
pub fn a_share_issue_records_at_most_its_amount_where_the_product_fits() {
    let e = Env::default();
    let (tokens, total_shares, supply, issued) = premised_issue(&e);
    if let Ok((shares, recorded)) = issued {
        cvlr_assume!(shares.checked_mul(supply + tokens).is_some());
        cvlr_assume!(worth_within_the_amount_after(shares, tokens, total_shares, supply));
        cvlr_assert!(recorded_within_the_amount(recorded, tokens));
    }
}

/// **A deposit's share issue records at most its amount past the product bound**: between nothing and the amount,
/// where `issue_premise` holds and the credit takes the 256-bit path. Assumes
/// `a_share_issue_buys_no_more_shares_than_its_amount_pays_for` over the same draw and
/// `an_issue_records_at_most_its_amount_past_the_product_bound` at the issue's totals
/// (`an_issue_records_at_most_its_amount_past_the_product_bound_on_any_totals`).
#[rule]
pub fn a_share_issue_records_at_most_its_amount_past_the_product_bound() {
    let e = Env::default();
    let (tokens, total_shares, supply, issued) = premised_issue(&e);
    if let Ok((shares, recorded)) = issued {
        cvlr_assume!(shares.checked_mul(supply + tokens).is_none());
        cvlr_assume!(bought_within_the_amount(shares, tokens, total_shares, supply));
        cvlr_assume!(an_issue_records_at_most_its_amount_past_the_product_bound(
            &e,
            (supply, tokens),
            (total_shares, shares)
        ));
        cvlr_assert!(recorded_within_the_amount(recorded, tokens));
    }
}
