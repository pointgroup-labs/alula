//! The facts the `certora-shares` build's conversion steps grant, each proved on the kept original.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{certora_spec::steps::reset, error::MCError, pool::Pool};

fn tokens_case(shares: i128, total_shares: i128, value: Result<i128, MCError>) -> bool {
    if shares == 0 {
        value == Ok(0)
    } else if total_shares < shares {
        value == Err(MCError::InternalError)
    } else {
        value.is_ok()
    }
}

fn shares_case(tokens: i128, total_shares: i128, value: Result<i128, MCError>) -> bool {
    if tokens == 0 {
        value == Ok(0)
    } else if total_shares == 0 {
        value == Ok(tokens)
    } else {
        value.is_ok() || value == Err(MCError::OverOrUnderflow)
    }
}

/// **Shares convert to zero tokens when there are none, are refused with `InternalError` beyond the total,
/// and convert otherwise**, rounding either way.
#[rule]
pub fn shares_convert_to_zero_when_there_are_none_and_are_refused_beyond_the_total() {
    reset();
    let e = Env::default();
    let (shares, total_shares, total_tokens): (i128, i128, i128) = (nondet(), nondet(), nondet());
    let floor = Pool::original_tokens_from_shares_floor(&e, shares, total_shares, total_tokens);
    let ceil = Pool::original_tokens_from_shares_ceil(&e, shares, total_shares, total_tokens);
    cvlr_assert!(tokens_case(shares, total_shares, floor));
    cvlr_assert!(tokens_case(shares, total_shares, ceil));
}

/// **Tokens convert to zero shares when there are none, one to one while no share exists, and otherwise to
/// a count or an overflow**, rounding either way.
#[rule]
pub fn tokens_convert_to_zero_when_there_are_none_and_one_to_one_into_an_empty_pool() {
    reset();
    let (tokens, total_shares, total_tokens): (i128, i128, i128) = (nondet(), nondet(), nondet());
    let floor = Pool::original_shares_from_tokens_floor(tokens, total_shares, total_tokens);
    let ceil = Pool::original_shares_from_tokens_ceil(tokens, total_shares, total_tokens);
    cvlr_assert!(shares_case(tokens, total_shares, floor));
    cvlr_assert!(shares_case(tokens, total_shares, ceil));
}
