//! The standalone ERC-3156 path. `process_flash_loan` is separate from the batch `process_flash_borrow`
//! and, unlike it, sets no reservation.
//!
//! Every assertion is about the gates, all of which run before the first `token::transfer`. Past them the path
//! calls `exec_op` on a caller-chosen contract and two token functions the prover does not resolve, so no rule
//! here asserts anything about the state it leaves behind. Every amount drawn is positive and within
//! `i64::MAX`, except the non-positive-amount rule's, and every pool seeded is a `nondet_pool` with its token at its
//! own address.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Address, Env};

use crate::{
    certora_spec::flash_borrow_rules::{
        freeze_the_market, pin_to_the_native_witness, refused_on_market_status,
    },
    constants::POOL_STATUS_FLASH_LOAN_ENABLED,
    error::MCError,
    pool::Pool,
    processors::{process_flash_borrow, process_flash_loan},
    request::StandardRequest,
    spec_helpers::{nondet_address, nondet_pool, nondet_pool_with_flags},
    storage,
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

/// Whether the operation refused with exactly this error.
fn refused_with(outcome: Result<(), MCError>, want: MCError) -> bool {
    match outcome {
        Err(error) => error == want,
        Ok(()) => false,
    }
}

/// The initiator and the receiver are opaque handles: no gate reads either.
fn flash_loan(e: &Env, pool_address: &Address, amount: i128) -> Result<(), MCError> {
    process_flash_loan(e, &nondet_address(e), &nondet_address(e), pool_address, amount)
}

/// **A flash loan on a pool with every operation bit set is refused with `InvalidInputAmount` exactly when its
/// amount, any `i128`, is not positive.**
#[rule]
pub fn a_flash_loan_of_a_non_positive_amount_is_refused() {
    let e = Env::default();
    let pool = seeded_pool(&e);
    let amount: i128 = nondet();

    let outcome = flash_loan(&e, &pool.pool_address, amount);

    cvlr_assert!(refused_with(outcome, MCError::InvalidInputAmount) == (amount <= 0));
}

/// **A flash loan on an address that names no pool is refused with `PoolDoesNotExist`, and one on a pool never
/// is**: the pool address is caller-supplied and unvalidated by the entry point.
#[rule]
pub fn a_flash_loan_on_a_pool_that_does_not_exist_is_refused() {
    let e = Env::default();
    let _seeded = seeded_pool(&e);
    let queried = nondet_address(&e);
    let missing = !Pool::exists(&e, &queried);
    let amount = nondet_amount();

    let outcome = flash_loan(&e, &queried, amount);

    cvlr_assert!(refused_with(outcome, MCError::PoolDoesNotExist) == missing);
}

/// **A standalone flash loan is refused with `OperationForbiddenOnPool` exactly when the pool's own flash-loan bit
/// is clear**, over any flag word: one status bit may not stand in for another.
#[rule]
pub fn a_flash_loan_is_refused_when_the_pool_forbids_it() {
    let e = Env::default();
    let flags: u32 = nondet();
    let pool = seeded_pool_with_flags(&e, flags);
    let amount = nondet_amount();

    let outcome = flash_loan(&e, &pool.pool_address, amount);

    cvlr_assert!(
        refused_with(outcome, MCError::OperationForbiddenOnPool)
            == (flags & POOL_STATUS_FLASH_LOAN_ENABLED == 0)
    );
}

/// **A flash loan is refused with `PoolBadDebtLocked` exactly when the pool's own `require_bad_debt_unlocked` would
/// refuse**: on this path too the bad-debt lock is neither forgotten nor invented.
#[rule]
pub fn a_flash_loan_is_refused_while_the_pool_is_bad_debt_locked() {
    let e = Env::default();
    let mut pool = nondet_pool(&e);
    pool.token_address = pool.pool_address.clone();
    pool.bad_debt_request_count = nondet();
    pool.bad_debt_lock_d = nondet();
    storage::set_pool(&e, &pool.pool_address, &pool);

    let locked = pool.require_bad_debt_unlocked(&e).is_err();
    let amount = nondet_amount();

    let outcome = flash_loan(&e, &pool.pool_address, amount);

    cvlr_assert!(refused_with(outcome, MCError::PoolBadDebtLocked) == locked);
}

/// **The standalone path reads the figure a batch reservation is already subtracted from.** It is
/// refused with `NotEnoughPoolFunds` exactly when it asks for more than `payable_available`, for any
/// non-negative reservation in storage, so an in-flight batch flash borrow cannot be lent out a second time.
#[rule]
pub fn a_flash_loan_beyond_what_is_payable_is_refused() {
    let e = Env::default();
    let pool = seeded_pool(&e);
    cvlr_assume!(storage::get_flash_reserved(&e, &pool.pool_address) >= 0);

    let payable = pool.payable_available(&e).unwrap();
    let amount = nondet_amount();

    let outcome = flash_loan(&e, &pool.pool_address, amount);

    cvlr_assert!(refused_with(outcome, MCError::NotEnoughPoolFunds) == (amount > payable));
}

/// **The two flash paths refuse for liquidity on exactly the same state**: on one pool and non-negative
/// reservation, `process_flash_loan` and `process_flash_borrow` refuse the same amounts with
/// `NotEnoughPoolFunds`. Both go through `pool.require_total_available`.
#[rule]
pub fn the_two_flash_paths_agree_on_the_liquidity_gate() {
    let e = Env::default();
    let pool = seeded_pool(&e);
    let pool_address = pool.pool_address.clone();
    let reserved = storage::get_flash_reserved(&e, &pool_address);
    cvlr_assume!(reserved >= 0);
    let amount = nondet_amount();

    let standalone =
        refused_with(flash_loan(&e, &pool_address, amount), MCError::NotEnoughPoolFunds);

    // The claim is about the gate, so the batch call is handed exactly the inputs the first one saw.
    storage::set_pool(&e, &pool_address, &pool);
    storage::set_flash_reserved(&e, &pool_address, reserved);

    let batch = match process_flash_borrow(
        &e,
        &nondet_address(&e),
        StandardRequest { amount, pool_address: pool_address.clone() },
    ) {
        Err(error) => error == MCError::NotEnoughPoolFunds,
        Ok(_) => false,
    };

    cvlr_assert!(standalone == batch);
}

/// **A market-wide freeze is not a flash-loan kill switch on this path either**: under `Frozen` or
/// `FrozenByAdmin` a standalone flash loan is never refused on the market's status.
#[rule]
pub fn a_market_wide_freeze_does_not_stop_a_flash_loan() {
    let e = Env::default();
    freeze_the_market(&e);
    let pool = seeded_pool(&e);
    let amount = nondet_amount();

    let outcome = flash_loan(&e, &pool.pool_address, amount);

    cvlr_assert!(!matches!(outcome, Err(ref error) if refused_on_market_status(error)));
}

/// Reachability: a standalone flash loan of 100 from a pool holding 1 000, nothing reserved, goes through, so each
/// biconditional above has a run on its non-refusing side. The freeze witness below also witnesses it: that one's
/// status write lands in a cell the arbitrary initial storage may already hold, so each of its paths is one of this
/// rule's.
#[rule]
pub fn a_flash_loan_past_every_gate_is_reachable() {
    let e = Env::default();
    // The native witness's numbers as literals, not assumes: a witness needs one model, so this narrows nothing.
    let mut pool = nondet_pool(&e);
    pool.token_address = pool.pool_address.clone();
    (pool.total_available, pool.total_borrowed, pool.total_collateral) = (1_000, 0, 0);
    (pool.total_j_tokens, pool.total_d_tokens) = (0, 0);
    (pool.take_rate_fees_sum, pool.operation_fees_sum) = (0, 0);
    storage::set_pool(&e, &pool.pool_address, &pool);
    cvlr_assume!(storage::get_flash_reserved(&e, &pool.pool_address) == 0);

    cvlr_satisfy!(flash_loan(&e, &pool.pool_address, 100).is_ok());
}

/// Reachability: under a market-wide freeze, a standalone flash loan of 100 from a pool holding 1 000 goes through,
/// so `a_market_wide_freeze_does_not_stop_a_flash_loan` is not vacuous.
#[rule]
pub fn a_flash_loan_under_a_market_wide_freeze_is_reachable() {
    let e = Env::default();
    freeze_the_market(&e);
    let pool = seeded_pool(&e);
    let amount = nondet_amount();
    pin_to_the_native_witness(&e, &pool, amount);

    cvlr_satisfy!(flash_loan(&e, &pool.pool_address, amount).is_ok());
}
