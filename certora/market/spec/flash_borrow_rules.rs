//! Flash borrowing: reserve, never subtract. The gates run before the token transfer; the post-state rules cross it
//! and assert only the contract's own state. Every amount drawn is positive and within `i64::MAX`, and every pool
//! seeded is a `nondet_pool` with its token at its own address, but for `a_flash_borrow_writes_no_pool`'s bare entry.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Address, Env, Map, Val};

use crate::{
    constants::POOL_STATUS_FLASH_LOAN_ENABLED,
    error::MCError,
    pool::Pool,
    processors::process_flash_borrow,
    request::{RequestTransfers, StandardRequest},
    spec_helpers::{nondet_address, nondet_pool, nondet_pool_with_flags},
    storage::{self, DataKey, MarketStatus},
};

/// A pool in storage whose token address is its own, with the status bits the caller chooses.
fn seeded_pool_with_flags(e: &Env, flags: u32) -> Pool {
    let mut pool = nondet_pool_with_flags(e, flags);
    pool.token_address = pool.pool_address.clone();
    storage::set_pool(e, &pool.pool_address, &pool);
    pool
}

/// The same pool with every operation bit set.
fn seeded_pool(e: &Env) -> Pool {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    storage::set_pool(e, &pool.pool_address, &pool);
    pool
}

fn nondet_amount() -> i128 {
    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);
    amount
}

/// The native witnesses' state (`certora_witnesses.rs`): 1 000 available and every other total and fee claim
/// nothing, nothing reserved, an amount of 100. A witness under these pins is one under the seeding.
pub(crate) fn pin_to_the_native_witness(e: &Env, pool: &Pool, amount: i128) {
    cvlr_assume!(pool.total_available == 1_000 && pool.total_borrowed == 0);
    cvlr_assume!(pool.take_rate_fees_sum == 0 && pool.operation_fees_sum == 0);
    cvlr_assume!(
        pool.total_j_tokens == 0 && pool.total_d_tokens == 0 && pool.total_collateral == 0
    );
    cvlr_assume!(storage::get_flash_reserved(e, &pool.pool_address) == 0);
    cvlr_assume!(amount == 100);
}

/// A market-wide freeze: `Frozen`, or the admin's `FrozenByAdmin`.
pub(crate) fn freeze_the_market(e: &Env) {
    let status = if nondet() { MarketStatus::Frozen } else { MarketStatus::FrozenByAdmin };
    storage::set_market_status(e, &status);
}

/// Whether this is a refusal on the market's status; the freeze gate itself returns `MarketIsFrozen`.
pub(crate) fn refused_on_market_status(error: &MCError) -> bool {
    *error == MCError::BorrowForbiddenOnMarket
        || *error == MCError::DepositForbiddenOnMarket
        || *error == MCError::MarketIsFrozen
}

/// Whether the operation refused with exactly this error.
fn refused_with(
    outcome: Result<crate::request::RequestTransfers<'_>, MCError>,
    want: MCError,
) -> bool {
    match outcome {
        Err(error) => error == want,
        Ok(_) => false,
    }
}

/// **A flash borrow is refused with `OperationForbiddenOnPool` exactly when the pool's own flash-loan bit is
/// clear**, over any flag word: one status bit may not stand in for another.
#[rule]
pub fn a_flash_borrow_is_refused_when_the_pool_forbids_it() {
    let e = Env::default();
    let flags: u32 = nondet();
    let pool = seeded_pool_with_flags(&e, flags);
    let amount = nondet_amount();

    let outcome = process_flash_borrow(
        &e,
        &nondet_address(&e),
        StandardRequest { amount, pool_address: pool.pool_address.clone() },
    );

    cvlr_assert!(
        refused_with(outcome, MCError::OperationForbiddenOnPool)
            == (flags & POOL_STATUS_FLASH_LOAN_ENABLED == 0)
    );
}

/// **A flash borrow is refused with `PoolBadDebtLocked` exactly when the pool's own `require_bad_debt_unlocked`
/// would refuse**: the bad-debt lock is neither forgotten nor invented.
#[rule]
pub fn a_flash_borrow_is_refused_while_the_pool_is_bad_debt_locked() {
    let e = Env::default();
    let mut pool = nondet_pool(&e);
    pool.token_address = pool.pool_address.clone();
    pool.bad_debt_request_count = nondet();
    pool.bad_debt_lock_d = nondet();
    storage::set_pool(&e, &pool.pool_address, &pool);

    let locked = pool.require_bad_debt_unlocked(&e).is_err();
    let amount = nondet_amount();

    let outcome = process_flash_borrow(
        &e,
        &nondet_address(&e),
        StandardRequest { amount, pool_address: pool.pool_address.clone() },
    );

    cvlr_assert!(refused_with(outcome, MCError::PoolBadDebtLocked) == locked);
}

/// **The liquidity gate reads the figure the reservation is already subtracted from.** A flash
/// borrow is refused with `NotEnoughPoolFunds` exactly when it asks for more than
/// `payable_available`, for any non-negative reservation in storage.
#[rule]
pub fn a_flash_borrow_beyond_what_is_payable_is_refused() {
    let e = Env::default();
    let pool = seeded_pool(&e);
    cvlr_assume!(storage::get_flash_reserved(&e, &pool.pool_address) >= 0);

    let payable = pool.payable_available(&e).unwrap();
    let amount = nondet_amount();

    let outcome = process_flash_borrow(
        &e,
        &nondet_address(&e),
        StandardRequest { amount, pool_address: pool.pool_address.clone() },
    );

    cvlr_assert!(refused_with(outcome, MCError::NotEnoughPoolFunds) == (amount > payable));
}

/// **One pool carries at most one outstanding flash borrow**: a payable flash borrow is refused with
/// `FlashBorrowAlreadyRegistered` exactly when a reservation stands, and that refusal keeps the reservation, for
/// any non-negative reservation in storage.
#[rule]
pub fn a_second_flash_borrow_on_the_same_pool_is_refused() {
    let e = Env::default();
    let pool = seeded_pool(&e);
    let reserved = storage::get_flash_reserved(&e, &pool.pool_address);
    cvlr_assume!(reserved >= 0);

    let amount = nondet_amount();
    cvlr_assume!(amount <= pool.payable_available(&e).unwrap());

    let outcome = process_flash_borrow(
        &e,
        &nondet_address(&e),
        StandardRequest { amount, pool_address: pool.pool_address.clone() },
    );

    cvlr_assert!(refused_with(outcome, MCError::FlashBorrowAlreadyRegistered) == (reserved != 0));
    cvlr_assert!(reserved == 0 || storage::get_flash_reserved(&e, &pool.pool_address) == reserved);
}

/// **A successful flash borrow reserves exactly its amount and leaves the pool's supply, both share totals,
/// cash, borrowed total and both fee sums as they were.**
#[rule]
pub fn a_flash_borrow_reserves_without_repricing_shares() {
    let e = Env::default();
    let pool = seeded_pool(&e);
    let pool_address = pool.pool_address.clone();

    let before = Pool::try_get(&e, &pool_address).unwrap();
    let supply_before = before.total_supply().unwrap();
    let amount = nondet_amount();

    cvlr_assume!(
        process_flash_borrow(
            &e,
            &nondet_address(&e),
            StandardRequest { amount, pool_address: pool_address.clone() }
        )
        .is_ok()
    );

    let after = Pool::try_get(&e, &pool_address).unwrap();

    cvlr_assert!(after.total_supply().unwrap() == supply_before);
    cvlr_assert!(after.total_j_tokens == before.total_j_tokens);
    cvlr_assert!(after.total_available == before.total_available);
    cvlr_assert!(after.total_borrowed == before.total_borrowed);
    cvlr_assert!(after.total_d_tokens == before.total_d_tokens);
    cvlr_assert!(after.operation_fees_sum == before.operation_fees_sum);
    cvlr_assert!(after.take_rate_fees_sum == before.take_rate_fees_sum);
    cvlr_assert!(storage::get_flash_reserved(&e, &pool_address) == amount);
}

/// The pool's stored entry, undecoded: a rule asking only whether it moved need not decode it.
pub(crate) fn raw_pool_entry(e: &Env, pool_address: &Address) -> Option<u64> {
    e.storage()
        .persistent()
        .get::<DataKey, Val>(&DataKey::Pool(pool_address.clone()))
        .map(|entry| entry.get_payload())
}

/// **A successful flash borrow leaves its pool's stored entry as it was.** With
/// `supply_is_blind_to_the_flash_reservation`, the flash step reprices no share. It runs on the build where
/// `Pool::try_get` reads any pool, so the entry's content is irrelevant and a bare value seeds it.
#[rule]
pub fn a_flash_borrow_writes_no_pool() {
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let stored: u32 = nondet();
    e.storage().persistent().set(&DataKey::Pool(pool_address.clone()), &stored);
    let before = raw_pool_entry(&e, &pool_address);

    let amount = nondet_amount();
    cvlr_assume!(
        process_flash_borrow(
            &e,
            &nondet_address(&e),
            StandardRequest { amount, pool_address: pool_address.clone() }
        )
        .is_ok()
    );

    cvlr_assert!(raw_pool_entry(&e, &pool_address) == before);
}

/// **Settling a flash borrow releases its reservation**, whatever pool the settlement reads, from transfers that
/// owe nothing else. With `a_flash_borrow_writes_no_pool` and `booking_an_operation_fee_moves_only_the_fee_bucket`,
/// the flash leaves the supply base and the share count as it found them.
#[rule]
pub fn settling_a_flash_borrow_releases_its_reservation() {
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let amount = nondet_amount();
    storage::set_flash_reserved(&e, &pool_address, amount);

    let transfers = RequestTransfers::new(
        &e,
        nondet_address(&e),
        None,
        Map::new(&e),
        Map::new(&e),
        Map::new(&e),
        Some(StandardRequest { amount, pool_address: pool_address.clone() }),
    );
    cvlr_assume!(transfers.execute_transfers(&e).is_ok());

    cvlr_assert!(storage::get_flash_reserved(&e, &pool_address) == 0);
}

/// **A successful flash borrow lowers what the pool may still pay out by exactly its amount**, and what its cash
/// may still be reduced by: no more, so it cannot strand liquidity, and no less, so it cannot be handed out twice.
#[rule]
pub fn a_flash_borrow_removes_exactly_its_amount_from_what_is_payable() {
    let e = Env::default();
    let pool = seeded_pool(&e);
    let pool_address = pool.pool_address.clone();

    let payable_before = pool.payable_available(&e).unwrap();
    let reducible_before = pool.reducible_available(&e).unwrap();
    let amount = nondet_amount();

    cvlr_assume!(
        process_flash_borrow(
            &e,
            &nondet_address(&e),
            StandardRequest { amount, pool_address: pool_address.clone() }
        )
        .is_ok()
    );

    let after = Pool::try_get(&e, &pool_address).unwrap();

    cvlr_assert!(after.payable_available(&e).unwrap() == payable_before - amount);
    cvlr_assert!(after.reducible_available(&e).unwrap() == reducible_before - amount);
}

/// Reachability: a flash borrow of 100 from a pool holding 1 000 goes through and leaves a reservation, so
/// `a_flash_borrow_reserves_without_repricing_shares` and
/// `a_flash_borrow_removes_exactly_its_amount_from_what_is_payable` are not vacuous.
#[rule]
pub fn a_flash_borrow_that_reserves_is_reachable() {
    let e = Env::default();
    let pool = seeded_pool(&e);
    let pool_address = pool.pool_address.clone();
    let amount = nondet_amount();
    pin_to_the_native_witness(&e, &pool, amount);

    let completed = process_flash_borrow(
        &e,
        &nondet_address(&e),
        StandardRequest { amount, pool_address: pool_address.clone() },
    )
    .is_ok();

    cvlr_satisfy!(completed && storage::get_flash_reserved(&e, &pool_address) > 0);
}

/// **A market-wide freeze is not a flash-loan kill switch**: under `Frozen` or `FrozenByAdmin` a flash borrow is
/// never refused on the market's status. The pool's own flash bit is the switch.
#[rule]
pub fn a_market_wide_freeze_does_not_stop_a_flash_borrow() {
    let e = Env::default();
    freeze_the_market(&e);
    let pool = seeded_pool(&e);
    let amount = nondet_amount();

    let outcome = process_flash_borrow(
        &e,
        &nondet_address(&e),
        StandardRequest { amount, pool_address: pool.pool_address.clone() },
    );

    cvlr_assert!(!matches!(outcome, Err(ref error) if refused_on_market_status(error)));
}

/// Reachability: under a market-wide freeze, a flash borrow of 100 from a pool holding 1 000 goes through, so
/// `a_market_wide_freeze_does_not_stop_a_flash_borrow` is not vacuous.
#[rule]
pub fn a_flash_borrow_under_a_market_wide_freeze_is_reachable() {
    let e = Env::default();
    freeze_the_market(&e);
    let pool = seeded_pool(&e);
    let amount = nondet_amount();
    pin_to_the_native_witness(&e, &pool, amount);

    cvlr_satisfy!(
        process_flash_borrow(
            &e,
            &nondet_address(&e),
            StandardRequest { amount, pool_address: pool.pool_address.clone() }
        )
        .is_ok()
    );
}
