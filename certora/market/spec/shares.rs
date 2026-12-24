//! The `certora-shares` build: the steps build with the four share conversions as steps of their own, sparing the
//! withdrawal, borrow and repayment rules their 256-bit products and quotients. Each keeps its exact zero and refusal
//! cases and otherwise answers any amount, a share count also an overflow (`shares_fact_rules.rs`), so a rule that
//! needs a conversion's rounding does not run here. On the `certora-modular` build, held shares and positive amounts at
//! positive totals convert to their exact quotient where the product fits an `i128`, an amount overflowing where it
//! does not, and a nonzero amount priced against shares backed by no tokens overflows (`modular_money_rules.rs`);
//! arming `BASIS` frees the floor valuation, and `QUOTIENT_MEMO` with `QUOTIENT_FREE` frees the share count.

use cvlr::nondet::*;
use soroban_sdk::Env;

use crate::error::MCError;

fn tokens_from_shares(shares: i128, total_shares: i128) -> Result<i128, MCError> {
    if shares == 0 {
        return Ok(0);
    }
    if total_shares < shares {
        return Err(MCError::InternalError);
    }
    Ok(nondet())
}

fn shares_from_tokens(tokens: i128, total_shares: i128) -> Result<i128, MCError> {
    if tokens == 0 {
        return Ok(0);
    }
    if total_shares == 0 {
        return Ok(tokens);
    }
    if nondet::<bool>() {
        return Err(MCError::OverOrUnderflow);
    }
    Ok(nondet())
}

/// `Pool::compute_tokens_from_shares_floor`: zero for no shares, `InternalError` for more than the total, any
/// amount otherwise; on the modular build, the module doc's cases too unless a rule arms `BASIS`.
pub fn tokens_from_shares_floor(
    _e: &Env,
    shares: i128,
    total_shares: i128,
    _total_tokens: i128,
) -> Result<i128, MCError> {
    // A rule arming the withdrawal's basis step (`processor_steps.rs`) takes the shares build's answer instead.
    #[cfg(feature = "certora-modular")]
    if !crate::certora_spec::processor_steps::armed(crate::certora_spec::processor_steps::BASIS)
        && let Some(exact) = exact_tokens(shares, total_shares, _total_tokens, false)
    {
        return Ok(exact);
    }
    tokens_from_shares(shares, total_shares)
}

/// `Pool::compute_tokens_from_shares_ceil`: as the floor's, whatever `BASIS` holds; on the modular build, for a
/// rule arming `CEIL_WITHIN_THE_POOL`, shares a pool has issued past the product bound are worth between nothing
/// and its tokens (`a_held_share_count_past_the_product_bound_is_worth_at_most_the_pool`).
pub fn tokens_from_shares_ceil(
    _e: &Env,
    shares: i128,
    total_shares: i128,
    _total_tokens: i128,
) -> Result<i128, MCError> {
    #[cfg(feature = "certora-modular")]
    {
        use crate::certora_spec::processor_steps::{CEIL_WITHIN_THE_POOL, armed};
        if let Some(exact) = exact_tokens(shares, total_shares, _total_tokens, true) {
            return Ok(exact);
        }
        // `exact_tokens` answers every held count whose product fits, so this count's product overflows.
        if armed(CEIL_WITHIN_THE_POOL) && 0 < shares && shares <= total_shares && 0 <= _total_tokens
        {
            let worth: i128 = nondet();
            cvlr::asserts::cvlr_assume!(0 <= worth && worth <= _total_tokens);
            return Ok(worth);
        }
    }
    tokens_from_shares(shares, total_shares)
}

/// `Pool::compute_shares_from_tokens_floor`: zero for no tokens, the tokens themselves while no share exists,
/// an overflow or any count otherwise; on the modular build, the module doc's cases too and, for a rule arming
/// `NEGATIVE_FLOOR`, a negative count or an overflow for a negative amount at positive totals
/// (`a_negative_amount_buys_a_negative_floor_count_of_shares_or_overflows`).
pub fn shares_from_tokens_floor(
    tokens: i128,
    total_shares: i128,
    _total_tokens: i128,
) -> Result<i128, MCError> {
    #[cfg(feature = "certora-modular")]
    {
        use crate::certora_spec::processor_steps::{NEGATIVE_FLOOR, armed};
        if tokens != 0 && total_shares != 0 && _total_tokens == 0 {
            return Err(MCError::OverOrUnderflow);
        }
        if 0 < tokens && 0 < total_shares && 0 < _total_tokens {
            return crate::certora_spec::processor_steps::memo_quotient(
                total_shares,
                tokens,
                _total_tokens,
                false,
            )
            .ok_or(MCError::OverOrUnderflow);
        }
        if armed(NEGATIVE_FLOOR) && tokens < 0 && 0 < total_shares && 0 < _total_tokens {
            if nondet::<bool>() {
                return Err(MCError::OverOrUnderflow);
            }
            let shares: i128 = nondet();
            cvlr::asserts::cvlr_assume!(shares < 0);
            return Ok(shares);
        }
    }
    shares_from_tokens(tokens, total_shares)
}

/// `Pool::compute_shares_from_tokens_ceil`: as the floor's, without `NEGATIVE_FLOOR`.
pub fn shares_from_tokens_ceil(
    tokens: i128,
    total_shares: i128,
    _total_tokens: i128,
) -> Result<i128, MCError> {
    #[cfg(feature = "certora-modular")]
    {
        if tokens != 0 && total_shares != 0 && _total_tokens == 0 {
            return Err(MCError::OverOrUnderflow);
        }
        if 0 < tokens && 0 < total_shares && 0 < _total_tokens {
            return crate::certora_spec::processor_steps::memo_quotient(
                total_shares,
                tokens,
                _total_tokens,
                true,
            )
            .ok_or(MCError::OverOrUnderflow);
        }
    }
    shares_from_tokens(tokens, total_shares)
}

/// The share totals `modular_money::sane` assumes, and a bound on a supply of two `i64::MAX` totals.
#[cfg(feature = "certora-modular")]
pub const SHARES_BOUND: i128 = i64::MAX as i128;
#[cfg(feature = "certora-modular")]
pub const TOKENS_BOUND: i128 = u64::MAX as i128;

/// `a·b / z`, rounded up when `ceil` and inexact, when the product fits an `i128`; for a non-negative product and a
/// positive `z`.
#[cfg(feature = "certora-modular")]
pub fn quotient(a: i128, b: i128, z: i128, ceil: bool) -> Option<i128> {
    let product = a.checked_mul(b)?;
    let q = product / z;
    Some(if ceil && product % z != 0 { q + 1 } else { q })
}

/// Shares a pool has issued, priced at their exact quotient where their product with the tokens fits an
/// `i128` (`modular_money_rules.rs`). A plain `Option`: the prover reads the error code inside an
/// `Option<Result>` as arbitrary.
#[cfg(feature = "certora-modular")]
fn exact_tokens(shares: i128, total_shares: i128, total_tokens: i128, ceil: bool) -> Option<i128> {
    if 0 < shares && shares <= total_shares && 0 <= total_tokens {
        quotient(shares, total_tokens, total_shares, ceil)
    } else {
        None
    }
}
