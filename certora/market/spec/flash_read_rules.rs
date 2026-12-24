//! The gates of `flash_borrow_rules.rs` and `flash_loan_rules.rs`, and the flash borrow's reservation, stated
//! over the pool the step read instead of a pool encoded into storage and decoded back. On the summarized build
//! `Pool::try_get` answers any pool, which it records, or `PoolDoesNotExist`, so no pool is encoded or decoded; what
//! these rules leave out is the platform's round trip, that a pool written under its address reads back as written.
//! Every amount drawn is positive and within `i64::MAX`, except the non-positive-amount rule's.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Address, Env};

use crate::{
    certora_spec::{
        flash_borrow_rules::{freeze_the_market, refused_on_market_status},
        spec_helpers::nondet_address,
        summaries::LAST_POOL_READ,
    },
    constants::{BPS_FACTOR, POOL_STATUS_FLASH_LOAN_ENABLED},
    error::MCError,
    pool::Pool,
    processors::{process_flash_borrow, process_flash_loan},
    request::{RequestTransfers, StandardRequest},
    storage,
};

fn amount() -> i128 {
    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);
    amount
}

fn flash_borrow<'a>(
    e: &'a Env,
    pool_address: &Address,
    amount: i128,
) -> Result<RequestTransfers<'a>, MCError> {
    unsafe { LAST_POOL_READ = None };
    process_flash_borrow(
        e,
        &nondet_address(e),
        StandardRequest { amount, pool_address: pool_address.clone() },
    )
}

/// The pool the step read; a step that read none is no case of these rules.
fn read_pool() -> Pool {
    let pool = unsafe { (*core::ptr::addr_of_mut!(LAST_POOL_READ)).take() };
    cvlr_assume!(pool.is_some());
    pool.unwrap()
}

fn refused_with(outcome: &Result<RequestTransfers<'_>, MCError>, want: MCError) -> bool {
    matches!(outcome, Err(error) if *error == want)
}

/// **A flash borrow is refused with `OperationForbiddenOnPool` exactly when the pool it read has its flash bit
/// clear.**
#[rule]
pub fn a_flash_borrow_is_refused_when_the_pool_it_read_forbids_it() {
    let e = Env::default();
    let outcome = flash_borrow(&e, &nondet_address(&e), amount());
    let pool = read_pool();

    let forbidden = pool.config.status.flags & POOL_STATUS_FLASH_LOAN_ENABLED == 0;
    cvlr_assert!(refused_with(&outcome, MCError::OperationForbiddenOnPool) == forbidden);
}

/// **A flash borrow is refused as bad-debt locked exactly when the pool it read is**, given an open flash bit.
#[rule]
pub fn a_flash_borrow_is_refused_while_the_pool_it_read_is_bad_debt_locked() {
    let e = Env::default();
    let outcome = flash_borrow(&e, &nondet_address(&e), amount());
    let pool = read_pool();
    cvlr_assume!(pool.require_flash_loan_enabled().is_ok());

    let locked = pool.require_bad_debt_unlocked(&e).is_err();
    cvlr_assert!(refused_with(&outcome, MCError::PoolBadDebtLocked) == locked);
}

/// **A second flash borrow on one pool is refused**: past every earlier gate, on a read pool that carries the
/// address asked for, with a positive reservation already in storage the step refuses with
/// `FlashBorrowAlreadyRegistered` and leaves the reservation as it was; with none it never refuses so.
#[rule]
pub fn a_second_flash_borrow_on_the_pool_it_read_is_refused() {
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let reserved = storage::get_flash_reserved(&e, &pool_address);
    cvlr_assume!(reserved >= 0);

    let amount = amount();
    let outcome = flash_borrow(&e, &pool_address, amount);
    let reserved_after = storage::get_flash_reserved(&e, &pool_address);
    let pool = read_pool();
    cvlr_assume!(
        pool.require_flash_loan_enabled().is_ok() && pool.require_bad_debt_unlocked(&e).is_ok()
    );
    // Past the liquidity gate as the step saw it: a read pool carrying the address asked for had its gate read
    // this reservation, restored here.
    cvlr_assume!(pool.pool_address == pool_address);
    storage::set_flash_reserved(&e, &pool_address, reserved);
    cvlr_assume!(pool.require_total_available(&e, amount).is_ok());

    cvlr_assert!(refused_with(&outcome, MCError::FlashBorrowAlreadyRegistered) == (reserved != 0));
    cvlr_assert!(reserved == 0 || reserved_after == reserved);
}

/// **A flash borrow beyond what the pool it read may pay out is refused for liquidity**, and one within it
/// never is, given an open flash bit, no bad-debt lock, a non-negative reservation and a read pool that carries
/// the address asked for.
#[rule]
pub fn a_flash_borrow_beyond_what_the_pool_it_read_can_pay_is_refused() {
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let reserved = storage::get_flash_reserved(&e, &pool_address);
    cvlr_assume!(reserved >= 0);
    let amount = amount();
    let outcome = flash_borrow(&e, &pool_address, amount);
    let pool = read_pool();
    cvlr_assume!(
        pool.require_flash_loan_enabled().is_ok() && pool.require_bad_debt_unlocked(&e).is_ok()
    );
    // A pool is stored under its own address (`Pool::set` keys it by the field), so the gate read this
    // reservation; restoring it lets the rule evaluate what the gate saw.
    cvlr_assume!(pool.pool_address == pool_address);
    storage::set_flash_reserved(&e, &pool_address, reserved);
    let payable = pool.payable_available(&e);
    cvlr_assume!(payable.is_ok());

    cvlr_assert!(
        refused_with(&outcome, MCError::NotEnoughPoolFunds) == (amount > payable.unwrap())
    );
}

/// **A successful flash borrow reserves exactly its amount** under the address it was asked for: with
/// `a_flash_borrow_writes_no_pool` and `payable_reflects_the_reservation_exactly`, what the pool may still
/// pay out falls by exactly that amount.
#[rule]
pub fn a_flash_borrow_reserves_exactly_its_amount() {
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let amount = amount();

    cvlr_assume!(flash_borrow(&e, &pool_address, amount).is_ok());

    cvlr_assert!(storage::get_flash_reserved(&e, &pool_address) == amount);
}

/// **Under a market-wide freeze a flash borrow is never refused on the market's status**, whatever pool the
/// step read.
#[rule]
pub fn a_market_wide_freeze_does_not_stop_a_flash_borrow_on_any_pool() {
    let e = Env::default();
    freeze_the_market(&e);
    let outcome = flash_borrow(&e, &nondet_address(&e), amount());

    cvlr_assert!(!matches!(outcome, Err(ref error) if refused_on_market_status(error)));
}

fn flash_loan(e: &Env, amount: i128) -> Result<(), MCError> {
    unsafe { LAST_POOL_READ = None };
    process_flash_loan(e, &nondet_address(e), &nondet_address(e), &nondet_address(e), amount)
}

fn loan_refused_with(outcome: &Result<(), MCError>, want: MCError) -> bool {
    matches!(outcome, Err(error) if *error == want)
}

/// **A flash loan of a non-positive amount is refused for that reason**, and a positive one never is,
/// whatever pool it reads.
#[rule]
pub fn a_flash_loan_of_a_non_positive_amount_is_refused_on_any_pool() {
    let e = Env::default();
    let amount: i128 = nondet();
    let outcome = flash_loan(&e, amount);
    cvlr_assert!(loan_refused_with(&outcome, MCError::InvalidInputAmount) == (amount <= 0));
}

/// **A flash loan is refused as a missing pool exactly when its pool read fails.**
#[rule]
pub fn a_flash_loan_is_refused_as_a_missing_pool_exactly_when_its_read_fails() {
    let e = Env::default();
    let outcome = flash_loan(&e, amount());
    let read = unsafe { (*core::ptr::addr_of_mut!(LAST_POOL_READ)).take() };
    cvlr_assert!(loan_refused_with(&outcome, MCError::PoolDoesNotExist) == read.is_none());
}

/// **A flash loan is refused with `OperationForbiddenOnPool` exactly when the pool it read has its flash bit
/// clear.**
#[rule]
pub fn a_flash_loan_is_refused_when_the_pool_it_read_forbids_it() {
    let e = Env::default();
    let outcome = flash_loan(&e, amount());
    let pool = read_pool();

    let forbidden = pool.config.status.flags & POOL_STATUS_FLASH_LOAN_ENABLED == 0;
    cvlr_assert!(loan_refused_with(&outcome, MCError::OperationForbiddenOnPool) == forbidden);
}

/// **A flash loan is refused as bad-debt locked exactly when the pool it read is**, given an open flash bit.
#[rule]
pub fn a_flash_loan_is_refused_while_the_pool_it_read_is_bad_debt_locked() {
    let e = Env::default();
    let outcome = flash_loan(&e, amount());
    let pool = read_pool();
    cvlr_assume!(pool.require_flash_loan_enabled().is_ok());

    let locked = pool.require_bad_debt_unlocked(&e).is_err();
    cvlr_assert!(loan_refused_with(&outcome, MCError::PoolBadDebtLocked) == locked);
}

/// **A flash loan beyond what the pool it read may pay out is refused for liquidity**, and one within it
/// never is, given an open flash bit and no bad-debt lock, at any fee a config can hold. The path writes no
/// reservation, so the figure reads now as the gate read it.
#[rule]
pub fn a_flash_loan_beyond_what_the_pool_it_read_can_pay_is_refused() {
    let e = Env::default();
    let amount = amount();
    let outcome = flash_loan(&e, amount);
    let pool = read_pool();
    cvlr_assume!(
        pool.require_flash_loan_enabled().is_ok() && pool.require_bad_debt_unlocked(&e).is_ok()
    );
    // A fee the config validation admits (under 100 %); the fee is charged after the gate this states.
    cvlr_assume!((pool.config.fee_config.flash_loan_fee_bps as i128) < BPS_FACTOR);
    let payable = pool.payable_available(&e);
    cvlr_assume!(payable.is_ok());

    cvlr_assert!(
        loan_refused_with(&outcome, MCError::NotEnoughPoolFunds) == (amount > payable.unwrap())
    );
}

/// **Under a market-wide freeze a flash loan is never refused on the market's status**, whatever pool the step
/// read.
#[rule]
pub fn a_market_wide_freeze_does_not_stop_a_flash_loan_on_any_pool() {
    let e = Env::default();
    freeze_the_market(&e);
    let outcome = flash_loan(&e, amount());

    cvlr_assert!(!matches!(outcome, Err(ref error) if refused_on_market_status(error)));
}
