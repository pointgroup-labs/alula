//! The Chainlink adapter: what `lastprice` answers for a proxy round or failure, what the history reads
//! answer, and what a deploy refuses. There is no admin and no setter, so the constructor is the only writer.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use sep_40_oracle::{Asset, PriceData, PriceFeedTrait};
use soroban_sdk::{Address, BytesN, Env, Map, TryFromVal, Val, contracttype, symbol_short};

use crate::{
    certora_spec::external::{plan_failure, plan_round},
    contract::ChainlinkSep40AdapterContract,
};

/// The contract's private `DataKey`: a unit variant encodes as a one-element vector of its name, whatever
/// the enum is called, so these keys address the contract's entries.
#[contracttype]
enum AdapterKey {
    Proxy,
    Decimals,
    Feeds,
}

fn any_address(e: &Env) -> Address {
    let handle: u64 = nondet();
    Address::try_from_val(e, &Val::from_payload((handle << 8) | 77)).unwrap()
}

/// The entries a deploy writes, listing `token` alone, at any proxy and any `u32` decimals; returns the decimals.
fn deployed_with(e: &Env, token: &Address) -> u32 {
    let decimals: u32 = nondet();
    let mut feeds = Map::new(e);
    feeds.set(token.clone(), BytesN::from_array(e, &[0; 32]));
    let storage = e.storage().instance();
    storage.set(&AdapterKey::Proxy, &any_address(e));
    storage.set(&AdapterKey::Decimals, &decimals);
    storage.set(&AdapterKey::Feeds, &feeds);
    decimals
}

/// **A listed token's positive round that fits an `i128` is its price, unchanged, with the round's timestamp,
/// read at the adapter's decimals.** The proxy rescales; the adapter must ask it for its own scale.
#[rule]
pub fn a_chainlink_price_is_the_proxys_round_at_the_adapters_decimals() {
    let e = Env::default();
    let token = any_address(&e);
    let decimals = deployed_with(&e, &token);
    let (lo_hi, lo_lo, timestamp): (u64, u64, u64) = (nondet(), nondet(), nondet());
    cvlr_assume!(lo_hi < 1 << 63);
    let price = ((lo_hi as i128) << 64) | lo_lo as i128;
    cvlr_assume!(price > 0);
    plan_round(&e, decimals, (0, 0, lo_hi, lo_lo), timestamp);

    let answer = ChainlinkSep40AdapterContract::lastprice(e.clone(), Asset::Stellar(token));

    cvlr_assert!(
        matches!(answer, Some(PriceData { price: p, timestamp: t }) if p == price && t == timestamp)
    );
}

/// **A round of zero, below zero, or beyond `i128` answers no price: it is refused, not wrapped.**
#[rule]
pub fn a_chainlink_round_outside_the_positive_i128_range_is_none() {
    let e = Env::default();
    let token = any_address(&e);
    let decimals = deployed_with(&e, &token);
    let (hi_hi, hi_lo, lo_hi, lo_lo): (i64, u64, u64, u64) =
        (nondet(), nondet(), nondet(), nondet());
    let positive_i128 = hi_hi == 0 && hi_lo == 0 && lo_hi < 1 << 63 && (lo_hi != 0 || lo_lo != 0);
    cvlr_assume!(!positive_i128);
    plan_round(&e, decimals, (hi_hi, hi_lo, lo_hi, lo_lo), nondet());

    cvlr_assert!(
        ChainlinkSep40AdapterContract::lastprice(e.clone(), Asset::Stellar(token)).is_none()
    );
}

/// **A read that fails as `plan_failure` draws it answers no price**: a conversion error, a proxy error, an
/// abort, or a contract error of code 5 or more.
#[rule]
pub fn a_failed_chainlink_read_is_none() {
    let e = Env::default();
    let token = any_address(&e);
    deployed_with(&e, &token);
    plan_failure(&e);

    cvlr_assert!(
        ChainlinkSep40AdapterContract::lastprice(e.clone(), Asset::Stellar(token)).is_none()
    );
}

/// **A token other than the one listed, or the `Other` asset `USD`, answers no price, whatever the proxy
/// would say.**
#[rule]
pub fn a_chainlink_unlisted_asset_is_none() {
    let e = Env::default();
    let (token, listed) = (any_address(&e), any_address(&e));
    cvlr_assume!(token != listed);
    deployed_with(&e, &listed);
    let asset =
        if nondet::<bool>() { Asset::Stellar(token) } else { Asset::Other(symbol_short!("USD")) };

    cvlr_assert!(ChainlinkSep40AdapterContract::lastprice(e.clone(), asset).is_none());
}

/// **Both history reads answer `None` for the listed token, at any timestamp or record count.**
#[rule]
pub fn chainlink_history_reads_are_none() {
    let e = Env::default();
    let token = any_address(&e);
    deployed_with(&e, &token);
    let asset = Asset::Stellar(token);

    cvlr_assert!(
        ChainlinkSep40AdapterContract::price(e.clone(), asset.clone(), nondet()).is_none()
    );
    cvlr_assert!(ChainlinkSep40AdapterContract::prices(e.clone(), asset, nondet()).is_none());
}

/// **A deploy completes only at 18 decimals or fewer, with a feed listed, and with the proxy answering at
/// those decimals.** The map holds zero or one feed.
#[rule]
pub fn a_chainlink_deploy_needs_usable_decimals_and_answering_feeds() {
    let e = Env::default();
    let decimals: u32 = nondet();
    let listed: bool = nondet();
    let mut feeds = Map::new(&e);
    if listed {
        feeds.set(any_address(&e), BytesN::from_array(&e, &[0; 32]));
    }
    let answers: bool = nondet();
    if answers {
        plan_round(&e, decimals, (0, 0, 0, 1), nondet());
    } else {
        plan_failure(&e);
    }

    ChainlinkSep40AdapterContract::__constructor(e.clone(), any_address(&e), decimals, feeds);

    cvlr_assert!(decimals <= 18 && listed && answers);
}
