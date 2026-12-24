//! What the cache-first price read of `modular_prices.rs` takes from `oracle::get_asset_price` past a cache
//! miss, over any feed answer, with any price cached for another token beside the one read.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Address, Env};

use crate::{
    error::MCError,
    oracle::{self, Prices},
    spec_helpers::nondet_address,
};

/// A read of `token` missing a cache that holds `held` for `other`; `third` is a token neither names, so its
/// absence afterwards says the read cached nothing else.
struct Miss {
    token: Address,
    other: Address,
    third: Address,
    held: i128,
    prices: Prices,
    outcome: Result<i128, MCError>,
}

fn a_miss(e: &Env) -> Miss {
    let (token, other, third) = (nondet_address(e), nondet_address(e), nondet_address(e));
    cvlr_assume!(token != other && token != third && other != third);
    let held: i128 = nondet();
    let mut prices = Prices::new(e);
    prices.set(other.clone(), held);
    let outcome = oracle::get_asset_price_unsummarized(e, &mut prices, &token);
    Miss { token, other, third, held, prices, outcome }
}

/// **A refused price read leaves the cache as it was.** Past a miss the feed path refuses only with its
/// three codes, and caches nothing.
#[rule]
pub fn a_refused_price_read_leaves_the_cache_as_it_was() {
    let e = Env::default();
    let miss = a_miss(&e);
    cvlr_assume!(miss.outcome.is_err());

    cvlr_assert!(matches!(
        miss.outcome,
        Err(MCError::OracleDoesNotKnowAssetPrice
            | MCError::NonPositiveOraclePrice
            | MCError::OracleStalePrice)
    ));
    cvlr_assert!(miss.prices.get(miss.token).is_none());
    cvlr_assert!(miss.prices.get(miss.other) == Some(miss.held));
    cvlr_assert!(miss.prices.get(miss.third).is_none());
}

/// **An answered price read caches exactly its answer, a positive price.** Past a miss the feed path's price is
/// cached under the token read, beside what the cache held, and nothing else is.
#[rule]
pub fn an_answered_price_read_caches_exactly_its_answer() {
    let e = Env::default();
    let miss = a_miss(&e);
    cvlr_assume!(miss.outcome.is_ok());
    let price = miss.outcome.unwrap_or_default();

    cvlr_assert!(price > 0);
    cvlr_assert!(miss.prices.get(miss.token) == Some(price));
    cvlr_assert!(miss.prices.get(miss.other) == Some(miss.held));
    cvlr_assert!(miss.prices.get(miss.third).is_none());
}
