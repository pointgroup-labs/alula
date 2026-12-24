//! Borrowing from `seeded_borrow_pool` against one deposit (`nondet_deposit_position`), by default in a supply-only
//! pool (`seeded_supply_only_pool`) and, where the borrow must be able to pass the health limit, in a value-bearing
//! one (`seeded_value_bearing_pool`). On zero-open-LTV collateral, a borrow past the gates reads that collateral's
//! pinned price and is refused for zero headroom before the oracle `decimals()` read; the rules on value-bearing
//! collateral can cross that uncached read.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{
    certora_spec::flash_borrow_rules::raw_pool_entry,
    constants::POOL_STATUS_BORROW_ENABLED,
    error::MCError,
    obligation::{DepositPosition, Obligation, ObligationKey},
    pool::Pool,
    processors::process_borrow,
    request::RequestTransfers,
    spec_helpers::{nondet_address, nondet_pool, nondet_pool_with_flags},
    storage::{self, MarketStatus},
};

/// An active market at a zero dust floor allowing 10 positions per obligation, with a borrow pool accrued to now
/// whose status bits the caller chooses, its token address its own, its share totals in `0..=i64::MAX` and its
/// take-rate claim within its cash or past it.
fn seeded_borrow_pool(e: &Env, flags: u32) -> soroban_sdk::Address {
    storage::set_market_status(e, &MarketStatus::Active);
    storage::set_max_positions(e, 10);
    storage::set_min_collateral_value_cents(e, 0);

    let mut pool = nondet_pool_with_flags(e, flags);
    pool.token_address = pool.pool_address.clone();
    pool.last_accrual_timestamp = e.ledger().timestamp();
    // Share and debt totals stay non-negative on chain: `generate_adjust_method!` refuses a negative result.
    // Without this the prover could answer from a pool no sequence of operations builds.
    cvlr_assume!(pool.total_j_tokens >= 0 && pool.total_j_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.total_d_tokens >= 0 && pool.total_d_tokens <= i64::MAX as i128);
    storage::set_pool(e, &pool.pool_address, &pool);
    pool.pool_address
}

/// A collateral pool scaled out of the health computation by a zero open LTV, with a share total in
/// `0..=i64::MAX` and a price pinned in `1..=i64::MAX`.
fn seeded_supply_only_pool(e: &Env) -> soroban_sdk::Address {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.token_decimals = 7;
    pool.config.health_config.open_ltv_bps = 0;
    pool.last_accrual_timestamp = e.ledger().timestamp();
    cvlr_assume!(pool.total_j_tokens >= 0 && pool.total_j_tokens <= i64::MAX as i128);

    let price: i128 = nondet();
    cvlr_assume!(0 < price && price <= i64::MAX as i128);
    crate::certora_spec::external::pin_price(e, &pool.token_address, price);
    storage::set_pool(e, &pool.pool_address, &pool);
    pool.pool_address
}

/// A collateral pool with borrowing power: 80 % open and 85 % close LTV, 10^9 shares and cash, no debt or
/// take-rate claim, and a price pinned in `1..=10_000_000`.
fn seeded_value_bearing_pool(e: &Env) -> soroban_sdk::Address {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.token_decimals = 7;
    pool.config.health_config.open_ltv_bps = 8000;
    pool.config.health_config.close_ltv_bps = 8500;
    pool.total_j_tokens = 1_000_000_000;
    pool.total_available = 1_000_000_000;
    pool.total_borrowed = 0;
    pool.take_rate_fees_sum = 0;
    pool.last_accrual_timestamp = e.ledger().timestamp();

    let price: i128 = nondet();
    cvlr_assume!(0 < price && price <= 10_000_000);
    crate::certora_spec::external::pin_price(e, &pool.token_address, price);
    storage::set_pool(e, &pool.pool_address, &pool);
    pool.pool_address
}

/// A position in the pool at `pool_address`, holding collateral in `0..=i64::MAX` and shares in `0..=` that pool's
/// share total: the pool's share total is the sum of its positions', and past it the health check's share
/// conversion refuses with `InternalError`.
fn nondet_deposit_position(e: &Env, pool_address: &soroban_sdk::Address) -> DepositPosition {
    let total_j_tokens = Pool::try_get(e, pool_address).unwrap().total_j_tokens;
    let (j_tokens, collateral): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 <= j_tokens && j_tokens <= total_j_tokens);
    cvlr_assume!(0 <= collateral && collateral <= i64::MAX as i128);
    DepositPosition { j_tokens, collateral, originally_deposited: 0, last_scarcity_withdraw_ts: 0 }
}

fn nondet_amount() -> i128 {
    let amount: i128 = nondet();
    cvlr_assume!(0 < amount);
    amount
}

fn refused_with(outcome: Result<RequestTransfers<'_>, MCError>, want: MCError) -> bool {
    match outcome {
        Err(error) => error == want,
        Ok(_) => false,
    }
}

/// Borrowing is refused with `BorrowForbiddenOnMarket` while the market is `BorrowFrozen`, and never with it
/// while `Active`.
#[rule]
pub fn borrowing_is_refused_on_a_market_that_is_not_active() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool_address = seeded_borrow_pool(&e, crate::constants::POOL_STATUS_ALL_ENABLED);
    let collateral = seeded_supply_only_pool(&e);
    cvlr_assume!(pool_address != collateral);

    let key = ObligationKey::new(nondet_address(&e));
    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(collateral.clone(), nondet_deposit_position(&e, &collateral));
    obligation.positions_count = 1;
    obligation.set(&e, &key);

    // One call per branch, so each status is written as a literal.
    let frozen: u32 = nondet();
    if frozen > 0 {
        storage::set_market_status(&e, &MarketStatus::BorrowFrozen);
    } else {
        storage::set_market_status(&e, &MarketStatus::Active);
    }

    let outcome = process_borrow(&e, &mut prices, &key, &pool_address, nondet_amount(), &None);

    cvlr_assert!(refused_with(outcome, MCError::BorrowForbiddenOnMarket) == (frozen > 0));
}

/// **A borrower with no obligation cannot borrow**: with none stored the borrow is refused with
/// `ObligationDoesNotExist`, and with one holding a deposit it never is.
#[rule]
pub fn borrowing_against_no_obligation_is_refused() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool_address = seeded_borrow_pool(&e, crate::constants::POOL_STATUS_ALL_ENABLED);
    let collateral = seeded_supply_only_pool(&e);
    cvlr_assume!(pool_address != collateral);

    let key = ObligationKey::new(nondet_address(&e));
    let exists: u32 = nondet();
    if exists > 0 {
        let mut obligation = Obligation::new(&e);
        obligation.deposits.set(collateral.clone(), nondet_deposit_position(&e, &collateral));
        obligation.positions_count = 1;
        obligation.set(&e, &key);
    } else {
        // The prover's initial storage is arbitrary, so the absent obligation has to be said.
        cvlr_assume!(storage::get_obligation(&e, &key).is_none());
    }

    let outcome = process_borrow(&e, &mut prices, &key, &pool_address, nondet_amount(), &None);

    cvlr_assert!(refused_with(outcome, MCError::ObligationDoesNotExist) == (exists == 0));
}

/// Borrowing in the pool of the obligation's one deposit is refused with `DepositPositionForAssetExists`, and
/// borrowing elsewhere never is: a pool may be supplied or borrowed by one obligation, never both.
#[rule]
pub fn borrowing_in_a_pool_the_obligation_supplied_is_refused() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool_address = seeded_borrow_pool(&e, crate::constants::POOL_STATUS_ALL_ENABLED);
    let collateral = seeded_supply_only_pool(&e);
    cvlr_assume!(pool_address != collateral);

    // The single position sits either in the pool about to be borrowed or in the other one, so both
    // sides of the gate are reachable states rather than an obligation the contract would not keep.
    let supplied: u32 = nondet();
    let position_pool = if supplied > 0 { pool_address.clone() } else { collateral };

    let key = ObligationKey::new(nondet_address(&e));
    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(position_pool.clone(), nondet_deposit_position(&e, &position_pool));
    obligation.positions_count = 1;
    obligation.set(&e, &key);

    let outcome = process_borrow(&e, &mut prices, &key, &pool_address, nondet_amount(), &None);

    cvlr_assert!(refused_with(outcome, MCError::DepositPositionForAssetExists) == (supplied > 0));
}

/// Borrowing is refused with `OperationForbiddenOnPool` exactly when the pool's own borrow bit is clear, over
/// any flag word, so one status bit cannot stand in for another.
#[rule]
pub fn borrowing_is_refused_when_the_pool_forbids_borrowing() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let flags: u32 = nondet();
    let pool_address = seeded_borrow_pool(&e, flags);
    let collateral = seeded_supply_only_pool(&e);
    cvlr_assume!(pool_address != collateral);

    let key = ObligationKey::new(nondet_address(&e));
    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(collateral.clone(), nondet_deposit_position(&e, &collateral));
    obligation.positions_count = 1;
    obligation.set(&e, &key);

    let outcome = process_borrow(&e, &mut prices, &key, &pool_address, nondet_amount(), &None);

    cvlr_assert!(
        refused_with(outcome, MCError::OperationForbiddenOnPool)
            == (flags & POOL_STATUS_BORROW_ENABLED == 0)
    );
}

/// **Collateral scaled out of the health computation grants no borrowing power**: a supply-only position, a
/// zero open LTV the configuration validator accepts, is worth nothing towards a borrow, so every amount is
/// refused as unhealthy.
#[rule]
pub fn borrowing_against_a_supply_only_position_is_refused() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool_address = seeded_borrow_pool(&e, crate::constants::POOL_STATUS_ALL_ENABLED);
    let collateral = seeded_supply_only_pool(&e);
    cvlr_assume!(pool_address != collateral);

    let key = ObligationKey::new(nondet_address(&e));
    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(collateral.clone(), nondet_deposit_position(&e, &collateral));
    obligation.positions_count = 1;
    obligation.set(&e, &key);

    match process_borrow(&e, &mut prices, &key, &pool_address, nondet_amount(), &None) {
        Err(error) => cvlr_assert!(error == MCError::UnhealthyOperation),
        Ok(_) => cvlr_assert!(false),
    }
}

/// **A borrow can never reach past an outstanding flash reservation**: a successful borrow, capped or exact,
/// moves liquidity from idle to lent one for one, leaves cash at or above the reservation, takes no more than
/// either the reservation-free or the utilization headroom, leaves the reservation alone, and keeps the supply
/// unless it leaves cash under the take-rate claim, which only the `_over_modular` rerun's free headroom reaches.
/// A pool already past that claim refuses every borrow (`a_borrow_from_an_over_cash_pool_is_refused`).
#[rule]
pub fn a_borrow_never_dips_into_the_flash_reservation() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool_address = seeded_borrow_pool(&e, crate::constants::POOL_STATUS_ALL_ENABLED);
    let collateral = seeded_value_bearing_pool(&e);
    cvlr_assume!(pool_address != collateral);

    let key = ObligationKey::new(nondet_address(&e));
    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(collateral.clone(), nondet_deposit_position(&e, &collateral));
    obligation.positions_count = 1;
    obligation.set(&e, &key);

    let reserved = storage::get_flash_reserved(&e, &pool_address);
    cvlr_assume!(reserved >= 0);

    let before = Pool::try_get(&e, &pool_address).unwrap();
    let reducible_before = before.reducible_available(&e).unwrap();
    let headroom_before = before.compute_available_utilization_ratio_capped_borrow(&e).unwrap();
    let supply_before = before.total_supply().unwrap();

    cvlr_assume!(
        process_borrow(&e, &mut prices, &key, &pool_address, nondet_amount(), &None).is_ok()
    );

    let after = Pool::try_get(&e, &pool_address).unwrap();
    let borrowed = after.total_borrowed - before.total_borrowed;

    cvlr_assert!(borrowed == before.total_available - after.total_available);
    cvlr_assert!(after.total_available >= reserved);
    cvlr_assert!(borrowed <= reducible_before);
    cvlr_assert!(borrowed <= headroom_before);
    cvlr_assert!(storage::get_flash_reserved(&e, &pool_address) == reserved);
    cvlr_assert!(
        after.total_available < after.take_rate_fees_sum
            || after.total_supply().unwrap() == supply_before
    );
}

/// **A borrow from a pool whose take-rate claim exceeds its cash is refused and leaves the pool's stored entry as it
/// was**, capped or exact, with debt or without, on the seeding of `a_borrow_never_dips_into_the_flash_reservation`
/// at any reservation. At the default utilization limit such a pool has no headroom
/// (`a_pool_whose_fee_claim_exceeds_its_cash_offers_no_headroom`), read first so that the `_over_modular` rerun's
/// memoized headroom answers the borrow alike.
#[rule]
pub fn a_borrow_from_an_over_cash_pool_is_refused() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool_address = seeded_borrow_pool(&e, crate::constants::POOL_STATUS_ALL_ENABLED);
    let collateral = seeded_value_bearing_pool(&e);
    cvlr_assume!(pool_address != collateral);

    let key = ObligationKey::new(nondet_address(&e));
    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(collateral.clone(), nondet_deposit_position(&e, &collateral));
    obligation.positions_count = 1;
    obligation.set(&e, &key);

    let before = Pool::try_get(&e, &pool_address).unwrap();
    cvlr_assume!(before.take_rate_fees_sum > before.total_available);
    let headroom = before.compute_available_utilization_ratio_capped_borrow(&e);
    cvlr_assume!(headroom == Ok(0) || headroom == Err(MCError::OverOrUnderflow));
    let stored = raw_pool_entry(&e, &pool_address);

    let outcome = process_borrow(&e, &mut prices, &key, &pool_address, nondet_amount(), &None);

    cvlr_assert!(outcome.is_err());
    cvlr_assert!(raw_pool_entry(&e, &pool_address) == stored);
}

/// **The capped form (`amount == i128::MAX`) is clamped by `reducible_available`**, the raw field less the
/// reservation, not by `payable_available`, which also nets out the take-rate fees. It never reaches past the
/// reservation; where `reducible_available` is positive, neither the health limit nor the utilization headroom
/// is below it, and any debt shares are backed by debt, it succeeds and leaves exactly the reservation, unless its
/// own floor read, independent of the one predicting its limit, refuses with `OracleDecimalsUnsupported`.
#[rule]
pub fn a_capped_borrow_is_clamped_by_the_reservation_free_field() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool_address = seeded_borrow_pool(&e, crate::constants::POOL_STATUS_ALL_ENABLED);
    let collateral = seeded_value_bearing_pool(&e);
    cvlr_assume!(pool_address != collateral);

    let key = ObligationKey::new(nondet_address(&e));
    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(collateral.clone(), nondet_deposit_position(&e, &collateral));
    obligation.positions_count = 1;
    obligation.set(&e, &key);

    let reserved = storage::get_flash_reserved(&e, &pool_address);
    cvlr_assume!(reserved >= 0);

    let before = Pool::try_get(&e, &pool_address).unwrap();
    let reducible_before = before.reducible_available(&e).unwrap();

    let only_the_reservation_binds = reducible_before > 0
        && (before.total_d_tokens == 0 || before.total_borrowed > 0)
        && obligation
            .compute_max_healthy_debt_added_amount(&e, &mut prices, &before)
            .is_ok_and(|limit| limit >= reducible_before)
        && before
            .compute_available_utilization_ratio_capped_borrow(&e)
            .is_ok_and(|headroom| headroom >= reducible_before);

    let outcome = process_borrow(&e, &mut prices, &key, &pool_address, i128::MAX, &None);
    cvlr_assert!(
        !only_the_reservation_binds
            || outcome.is_ok()
            || matches!(outcome, Err(MCError::OracleDecimalsUnsupported))
    );
    cvlr_assume!(outcome.is_ok());

    let after = Pool::try_get(&e, &pool_address).unwrap();

    cvlr_assert!(after.total_borrowed - before.total_borrowed <= reducible_before);
    cvlr_assert!(after.total_available >= reserved);
    cvlr_assert!(!only_the_reservation_binds || after.total_available == reserved);
}

/// Reachability: on the seeding of `a_borrow_never_dips_into_the_flash_reservation` with no reservation, a borrow of
/// 10 moves liquidity out of a pool holding 1 000 000 idle against 1 000 000 shares and no debt, for an obligation
/// holding 1 000 000 000 of plain collateral in a `seeded_value_bearing_pool`, so that rule is not vacuous.
#[rule]
pub fn a_borrow_that_moves_liquidity_is_reachable() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool_address = seeded_borrow_pool(&e, crate::constants::POOL_STATUS_ALL_ENABLED);
    let collateral = seeded_value_bearing_pool(&e);
    cvlr_assume!(pool_address != collateral);
    cvlr_assume!(storage::get_flash_reserved(&e, &pool_address) == 0);
    // Pinned to the values of `witness_a_borrow_that_moves_liquidity_is_reachable`; a witness needs one model.
    let seeded = Pool::try_get(&e, &pool_address).unwrap();
    cvlr_assume!(seeded.total_available == 1_000_000 && seeded.total_j_tokens == 1_000_000);
    cvlr_assume!(seeded.total_borrowed == 0 && seeded.total_d_tokens == 0);
    cvlr_assume!(seeded.total_collateral == 0);
    cvlr_assume!(seeded.take_rate_fees_sum == 0 && seeded.operation_fees_sum == 0);
    crate::certora_spec::external::pin_price(&e, &seeded.token_address, 10_000_000);

    let key = ObligationKey::new(nondet_address(&e));
    let mut obligation = Obligation::new(&e);
    let position = nondet_deposit_position(&e, &collateral);
    cvlr_assume!(position.j_tokens == 0 && position.collateral == 1_000_000_000);
    obligation.deposits.set(collateral.clone(), position);
    obligation.positions_count = 1;
    obligation.set(&e, &key);

    let before = seeded.total_available;
    let amount = nondet_amount();
    cvlr_assume!(amount == 10);
    let completed = process_borrow(&e, &mut prices, &key, &pool_address, amount, &None).is_ok();
    let after = Pool::try_get(&e, &pool_address).unwrap().total_available;

    cvlr_satisfy!(completed && after < before);
}

/// The body of `borrowing_is_refused_on_a_market_that_is_not_active` at the status `frozen` names, for the
/// modular build's two per-status rules (`modular_steps_rules.rs`): whether the borrow was refused for the market.
#[cfg(feature = "certora-modular")]
#[inline(always)]
pub(crate) fn a_borrow_refused_for_the_market(frozen: bool) -> bool {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool_address = seeded_borrow_pool(&e, crate::constants::POOL_STATUS_ALL_ENABLED);
    let collateral = seeded_supply_only_pool(&e);
    cvlr_assume!(pool_address != collateral);

    let key = ObligationKey::new(nondet_address(&e));
    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(collateral.clone(), nondet_deposit_position(&e, &collateral));
    obligation.positions_count = 1;
    obligation.set(&e, &key);

    if frozen {
        storage::set_market_status(&e, &MarketStatus::BorrowFrozen);
    } else {
        storage::set_market_status(&e, &MarketStatus::Active);
    }

    let outcome = process_borrow(&e, &mut prices, &key, &pool_address, nondet_amount(), &None);
    refused_with(outcome, MCError::BorrowForbiddenOnMarket)
}
