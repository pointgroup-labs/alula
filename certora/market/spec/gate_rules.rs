//! Per-pool gates, each stated in both directions so an always-open and an always-shut gate both fail.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{error::MCError, pool::Pool, spec_helpers::nondet_pool_with_flags};

/// **Each of the four per-pool operation gates refuses exactly when its own bit is clear**, and with no other
/// code. The bits are the stored layout written as literals: read through the contract's constants, a collision
/// between two of them would pass.
#[rule]
pub fn each_operation_gate_reads_its_own_bit() {
    let e = Env::default();
    let flags: u32 = nondet();
    let pool = nondet_pool_with_flags(&e, flags);
    let gate = |outcome: Result<(), MCError>, bit: u32| {
        outcome == if flags & bit > 0 { Ok(()) } else { Err(MCError::OperationForbiddenOnPool) }
    };

    cvlr_assert!(gate(pool.require_deposit_enabled(), 1));
    cvlr_assert!(gate(pool.require_borrow_enabled(), 2));
    cvlr_assert!(gate(pool.require_add_collateral_enabled(), 4));
    cvlr_assert!(gate(pool.require_flash_loan_enabled(), 8));
}

/// **A pool with every bit clear fails all four operation gates.**
#[rule]
pub fn a_fully_disabled_pool_refuses_everything() {
    let e = Env::default();
    let pool = nondet_pool_with_flags(&e, 0);

    cvlr_assert!(pool.require_deposit_enabled().is_err());
    cvlr_assert!(pool.require_borrow_enabled().is_err());
    cvlr_assert!(pool.require_flash_loan_enabled().is_err());
    cvlr_assert!(pool.require_add_collateral_enabled().is_err());
}

/// **The liquidity gate refuses exactly the non-negative amounts above `payable_available`**: the cash less the
/// take-rate fees and the flash reservation.
#[rule]
pub fn the_liquidity_gate_matches_what_is_payable() {
    let e = Env::default();
    let flags: u32 = nondet();
    let pool = nondet_pool_with_flags(&e, flags);

    let required: i128 = nondet();
    cvlr_assume!(required >= 0);

    let payable = pool.payable_available(&e).unwrap();
    cvlr_assert!(pool.require_total_available(&e, required).is_ok() == (required <= payable));
}

/// Reachability: a `nondet_pool_with_flags` pool that admits deposits and borrows, so
/// `each_operation_gate_reads_its_own_bit` is not vacuous.
#[rule]
pub fn an_enabled_pool_is_reachable() {
    let e = Env::default();
    let flags: u32 = nondet();
    let pool: Pool = nondet_pool_with_flags(&e, flags);

    cvlr_satisfy!(pool.require_deposit_enabled().is_ok() && pool.require_borrow_enabled().is_ok());
}
