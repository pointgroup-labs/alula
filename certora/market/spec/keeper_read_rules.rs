//! The two pool-refresh refusals of `keeper_rules.rs`, stated over the pool the refresh read (`Pool::try_get`
//! summarized to any pool, as in `flash_read_rules.rs`) instead of a pool encoded into storage. Accrual runs as
//! its summary, which keeps the original's clock check.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Address, Env};

use crate::{
    certora_spec::{
        flash_borrow_rules::raw_pool_entry, spec_helpers::nondet_address, summaries::LAST_POOL_READ,
    },
    contract::{Market as _, MarketContract},
    error::MCError,
    pool::Pool,
    storage::DataKey,
};

fn refresh(e: &Env, pool_address: &Address) -> (Result<(), MCError>, Option<Pool>) {
    unsafe { LAST_POOL_READ = None };
    let outcome = MarketContract::refresh_pool(e.clone(), pool_address.clone());
    (outcome, unsafe { (*core::ptr::addr_of_mut!(LAST_POOL_READ)).take() })
}

/// **A refresh is refused as a missing pool exactly when its read finds none.**
#[rule]
pub fn a_refresh_is_refused_as_a_missing_pool_exactly_when_its_read_fails() {
    let e = Env::default();
    let (outcome, read) = refresh(&e, &nondet_address(&e));
    cvlr_assert!((outcome == Err(MCError::PoolDoesNotExist)) == read.is_none());
}

/// **A refresh behind the pool it read is refused with `InternalError` and leaves the stored entry at its
/// address as it was.**
#[rule]
pub fn a_refresh_behind_the_pool_it_read_is_refused_and_writes_no_pool() {
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let stored: u32 = nondet();
    e.storage().persistent().set(&DataKey::Pool(pool_address.clone()), &stored);
    let before = raw_pool_entry(&e, &pool_address);

    let (outcome, read) = refresh(&e, &pool_address);
    // Repeats the rule above, so a read record lost after the entry point fails here instead of being pruned
    // by the assumption below.
    cvlr_assert!((outcome == Err(MCError::PoolDoesNotExist)) == read.is_none());
    cvlr_assume!(read.is_some_and(|pool| e.ledger().timestamp() < pool.last_accrual_timestamp));

    cvlr_assert!(outcome == Err(MCError::InternalError));
    cvlr_assert!(raw_pool_entry(&e, &pool_address) == before);
}
