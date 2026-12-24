//! A pool's liquidity and supply accounting, including the flash reservation, each rule on a
//! `spec_helpers::nondet_pool`.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{spec_helpers::nondet_pool, storage};

/// **The lendable figure never goes negative**, even when the accrued fees exceed the balance.
#[rule]
pub fn available_is_never_negative() {
    let e = Env::default();
    let pool = nondet_pool(&e);

    cvlr_assert!(pool.total_available().unwrap() >= 0);
}

/// **The supply base covers the lendable figure, and the debt less the fee claim the idle cash cannot meet**,
/// which lenders bear.
#[rule]
pub fn supply_covers_available_and_debt() {
    let e = Env::default();
    let pool = nondet_pool(&e);

    let supply = pool.total_supply().unwrap();
    let unmet = pool.take_rate_fees_sum - pool.total_available;
    cvlr_assert!(supply >= pool.total_available().unwrap());
    cvlr_assert!(supply >= pool.total_borrowed - if unmet > 0 { unmet } else { 0 });
}

/// **The supply base is blind to the flash reservation**: it is exactly idle plus lent out less the fee claim,
/// floored at zero, for any reservation in storage.
#[rule]
pub fn supply_is_blind_to_the_flash_reservation() {
    let e = Env::default();
    let pool = nondet_pool(&e);

    let supply = pool.total_supply().unwrap();
    let net = pool.total_available + pool.total_borrowed - pool.take_rate_fees_sum;
    let expected = if net > 0 { net } else { 0 };

    cvlr_assert!(supply == expected);
}

/// **Cash of up to `i64::MAX` lifts a backed supply by exactly its amount, whatever the fee claim**: the claim nets
/// against cash and debt together, so a deposit cannot fill a hidden deficit while the supply, and its share rate,
/// stands still.
#[rule]
pub fn cash_lifts_a_backed_supply_by_exactly_its_amount_whatever_the_fee_claim() {
    let e = Env::default();
    let mut pool = nondet_pool(&e);
    let supply = pool.total_supply().unwrap();
    cvlr_assume!(supply > 0);
    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);

    pool.total_available += amount;

    cvlr_assert!(pool.total_supply() == Ok(supply + amount));
}

/// **At a non-negative reservation, what the pool may pay out is the lendable figure less what a flash borrow
/// still holds**, floored at zero, and never more than is lendable.
#[rule]
pub fn payable_reflects_the_reservation_exactly() {
    let e = Env::default();
    let pool = nondet_pool(&e);
    let reserved = storage::get_flash_reserved(&e, &pool.pool_address);
    cvlr_assume!(reserved >= 0);

    let available = pool.total_available().unwrap();
    let payable = pool.payable_available(&e).unwrap();

    cvlr_assert!(payable <= available);
    cvlr_assert!(payable == if available - reserved > 0 { available - reserved } else { 0 });
}

/// **At a non-negative reservation, the headroom `reducible_available` allows is exactly the stored cash less the
/// reservation**, floored at zero.
#[rule]
pub fn reducible_headroom_excludes_the_reservation() {
    let e = Env::default();
    let pool = nondet_pool(&e);
    let reserved = storage::get_flash_reserved(&e, &pool.pool_address);
    cvlr_assume!(reserved >= 0);

    let reducible = pool.reducible_available(&e).unwrap();

    let headroom = pool.total_available - reserved;
    cvlr_assert!(reducible == if headroom > 0 { headroom } else { 0 });
}

/// **A pool with debt whose take-rate fees swallow its idle cash has nothing to lend and is fully utilized**:
/// the lendable figure is zero and the supply base is the debt less the fees the cash cannot meet, floored at zero.
#[rule]
pub fn a_clamped_pool_is_fully_utilized() {
    let e = Env::default();
    let pool = nondet_pool(&e);
    cvlr_assume!(pool.take_rate_fees_sum >= pool.total_available);
    cvlr_assume!(pool.total_borrowed > 0);
    let net = pool.total_borrowed - (pool.take_rate_fees_sum - pool.total_available);

    cvlr_assert!(pool.total_available().unwrap() == 0);
    cvlr_assert!(pool.total_supply().unwrap() == if net > 0 { net } else { 0 });
    cvlr_assert!(pool.compute_utilization_ratio_bps().unwrap() == crate::constants::BPS_FACTOR);
}

/// Reachability: a `nondet_pool` with a positive reservation and a positive payout figure.
#[rule]
pub fn a_reserved_pool_is_reachable() {
    let e = Env::default();
    let pool = nondet_pool(&e);
    let reserved = storage::get_flash_reserved(&e, &pool.pool_address);
    cvlr_assume!(reserved > 0);

    cvlr_satisfy!(pool.payable_available(&e).unwrap() > 0);
}
