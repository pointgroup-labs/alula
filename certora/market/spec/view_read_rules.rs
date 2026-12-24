//! Two oracle-price view rules of `view_rules.rs` restated with `Pool::try_get` summarized, as in
//! `flash_read_rules.rs`, so no pool is decoded from storage: one compares the raw entry, the other the pool the
//! view read.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{
    certora_spec::{
        external::plan_any_feed_answer, flash_borrow_rules::raw_pool_entry,
        spec_helpers::nondet_address, summaries::LAST_POOL_READ,
    },
    constants::MAX_ORACLE_PRICE_AGE_SECONDS,
    contract::{Market as _, MarketContract},
    error::MCError,
    pool::Pool,
    storage::DataKey,
};

/// An ask and the pool it read. The read is the getter's first step and the oracle never answers
/// `PoolDoesNotExist`, so the record is asserted present exactly when the answer is not that code: a ghost
/// lost after the entry point fails the rule instead of pruning the path.
fn ask_for_an_oracle_price(e: &Env) -> (Result<i128, MCError>, Option<Pool>) {
    unsafe { LAST_POOL_READ = None };
    let price = MarketContract::get_pool_asset_oracle_price(e.clone(), nondet_address(e));
    let pool = unsafe { (*core::ptr::addr_of_mut!(LAST_POOL_READ)).take() };
    cvlr_assert!(pool.is_some() == (price != Err(MCError::PoolDoesNotExist)));
    (price, pool)
}

/// **Reading a pool's oracle price leaves that pool's stored entry as it was**: the raw value is unchanged.
#[rule]
pub fn reading_a_pools_oracle_price_writes_no_pool() {
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let stored: u32 = nondet();
    e.storage().persistent().set(&DataKey::Pool(pool_address.clone()), &stored);
    let before = raw_pool_entry(&e, &pool_address);

    let _ = MarketContract::get_pool_asset_oracle_price(e.clone(), pool_address.clone());

    cvlr_assert!(raw_pool_entry(&e, &pool_address) == before);
}

/// **A pool's oracle price follows the feed from one call to the next**: once an ask is answered, a second ask
/// that reads a pool of the same token judges whatever the feed answers by then. No price outlives its invocation.
#[rule]
pub fn a_second_oracle_price_ask_reads_the_feed_again() {
    let e = Env::default();
    let now = e.ledger().timestamp();
    plan_any_feed_answer(&e);
    let (first, first_pool) = ask_for_an_oracle_price(&e);
    cvlr_assume!(first.is_ok());
    let moved = plan_any_feed_answer(&e);
    let (second, second_pool) = ask_for_an_oracle_price(&e);
    let first_token = first_pool.unwrap().token_address;
    cvlr_assume!(second_pool.is_some_and(|pool| pool.token_address == first_token));

    let accepted = matches!(moved, Some((price, stamped))
        if price > 0 && stamped <= now && now - stamped <= MAX_ORACLE_PRICE_AGE_SECONDS);
    cvlr_assert!(second.is_ok() == accepted);
    if let Ok(price) = second {
        cvlr_assert!(moved.is_some_and(|(answered, _)| answered == price));
    }
}
