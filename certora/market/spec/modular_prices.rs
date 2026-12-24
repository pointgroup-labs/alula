//! `oracle::get_asset_price` on the `certora-modular` build. Unarmed, it runs the code. A rule that arms
//! `CACHED_PRICES` reads the cache verbatim and, on a miss, refuses with one of the feed path's three codes and the
//! cache as it was, or caches and answers any positive price. The path's refusals keep the cache, and its answers are
//! positive and add only their own entry (`a_refused_price_read_leaves_the_cache_as_it_was`,
//! `an_answered_price_read_caches_exactly_its_answer`), proved beside one other cached price of any value. Each miss
//! answers on its own, so a rule whose claim needs a planned or pinned feed to answer two reads alike must not arm it,
//! unless it reads both through one map in an order that keeps them one (the cover step rules,
//! `modular_cover_rules.rs::tested_step`).

use cvlr::{asserts::cvlr_assume, nondet::nondet};
use soroban_sdk::{Address, Env};

use crate::{
    certora_spec::modular_liquidation::{CACHED_PRICES, is_armed},
    error::MCError,
    oracle::{self, Prices},
};

/// `oracle::get_asset_price`, armed by `CACHED_PRICES` as described above. It omits the feed path's oracle lookup and
/// call, which write nothing, and its panics, which end a run.
pub fn price(e: &Env, prices: &mut Prices, token_address: &Address) -> Result<i128, MCError> {
    if !is_armed(CACHED_PRICES) {
        return oracle::get_asset_price_unsummarized(e, prices, token_address);
    }
    if let Some(price) = prices.get(token_address.clone()) {
        return Ok(price);
    }
    match nondet::<u8>() {
        0 => Err(MCError::OracleDoesNotKnowAssetPrice),
        1 => Err(MCError::NonPositiveOraclePrice),
        2 => Err(MCError::OracleStalePrice),
        _ => {
            let price: i128 = nondet();
            cvlr_assume!(price > 0);
            prices.set(token_address.clone(), price);
            Ok(price)
        }
    }
}
