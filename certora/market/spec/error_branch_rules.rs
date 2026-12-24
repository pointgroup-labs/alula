//! Price reads, the liquidation pool gates, pool initialization and the market freeze gate. No rule
//! needs `certora-oracle-model`: the liquidation rules pass the input gate (two distinct pools, a positive
//! repayment, a liquidator other than the borrower) on an obligation holding no position, so `Obligation::liquidate`
//! refuses at its position lookups before `compute_min_collateral_threshold_scaled` reads the feed's `decimals()`.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Address, Env};

use crate::{
    certora_spec::external::plan_any_feed_answer,
    constants::{BPS_FACTOR, MAX_ORACLE_PRICE_AGE_SECONDS, MAX_TOKEN_DECIMALS},
    error::MCError,
    misc::require_market_not_frozen,
    obligation::{Obligation, ObligationKey},
    oracle,
    pool::{Pool, PoolConfig},
    processors::{process_initialize_pool, process_liquidate},
    spec_helpers::{nondet_address, nondet_pool},
    storage::{self, MarketStatus},
};

fn refused_with<T>(outcome: &Result<T, MCError>, want: MCError) -> bool {
    matches!(outcome, Err(error) if *error == want)
}

/// A pool in storage at the given address, seizable exactly when `close_ltv_bps` is non-zero.
fn seeded_pool_at(e: &Env, address: &Address, close_ltv_bps: i128) {
    let mut pool = nondet_pool(e);
    pool.pool_address = address.clone();
    pool.token_address = address.clone();
    pool.last_accrual_timestamp = e.ledger().timestamp();
    pool.config.health_config.open_ltv_bps = 0;
    pool.config.health_config.close_ltv_bps = close_ltv_bps;
    storage::set_pool(e, address, &pool);
}

/// An obligation holding nothing, which is what keeps these rules off every valuation path.
fn seeded_empty_obligation(e: &Env) -> ObligationKey {
    let key = ObligationKey::new(nondet_address(e));
    Obligation::new(e).set(e, &key);
    key
}

/// **The cached path validates nothing**: a price already in the invocation's map is handed back verbatim, zero
/// and negative ones included, so every rule that seeds the map must assume the price positive itself.
#[rule]
pub fn a_price_already_read_in_the_invocation_is_returned_with_no_further_checks() {
    let e = Env::default();
    let asset = nondet_address(&e);
    let price: i128 = nondet();
    let mut prices = oracle::Prices::new(&e);
    prices.set(asset.clone(), price);

    cvlr_assert!(oracle::get_asset_price(&e, &mut prices, &asset) == Ok(price));
}

/// Whether the feed's answer is one the market may accept: a price it knows, positive, stamped no
/// later than now and no more than `MAX_ORACLE_PRICE_AGE_SECONDS` before it.
fn acceptable(answer: Option<(i128, u64)>, now: u64) -> bool {
    matches!(answer, Some((price, stamped))
        if price > 0 && stamped <= now && now - stamped <= MAX_ORACLE_PRICE_AGE_SECONDS)
}

/// **What makes the map sound: nothing reaches it unvalidated.** Over an empty map and every response the feed
/// could give, an acceptance is exactly the feed's own fresh, positive price and fills the map; a refusal names
/// what was wrong with the answer and leaves the map empty.
#[rule]
pub fn a_price_from_the_feed_is_cached_only_after_it_is_validated() {
    let e = Env::default();
    let asset = nondet_address(&e);
    let now = e.ledger().timestamp();
    let mut prices = oracle::Prices::new(&e);
    let answer = plan_any_feed_answer(&e);

    match oracle::get_asset_price(&e, &mut prices, &asset) {
        Ok(price) => {
            cvlr_assert!(acceptable(answer, now));
            cvlr_assert!(answer.is_some_and(|(answered, _)| answered == price));
            cvlr_assert!(prices.get(asset.clone()) == Some(price));
        }
        Err(error) => {
            cvlr_assert!(!acceptable(answer, now));
            cvlr_assert!((error == MCError::OracleDoesNotKnowAssetPrice) == answer.is_none());
            cvlr_assert!(
                (error == MCError::NonPositiveOraclePrice)
                    == answer.is_some_and(|(price, _)| price <= 0)
            );
            cvlr_assert!(
                (error == MCError::OracleStalePrice) == answer.is_some_and(|(price, _)| price > 0)
            );
            cvlr_assert!(prices.get(asset.clone()).is_none());
        }
    }
}

/// Reachability: on the seeding of `a_price_from_the_feed_is_cached_only_after_it_is_validated`, a planned feed
/// answer can pass validation and fill the cache, so that rule's acceptance is not vacuous.
#[rule]
pub fn a_feed_price_reaching_the_cache_is_reachable() {
    let e = Env::default();
    let asset = nondet_address(&e);
    let mut prices = oracle::Prices::new(&e);
    plan_any_feed_answer(&e);

    cvlr_satisfy!(
        oracle::get_asset_price(&e, &mut prices, &asset).is_ok() && prices.get(asset).is_some()
    );
}

/// **On an empty obligation, a liquidation is refused with `AssetCannotBeUsedAsCollateral` exactly when the
/// collateral pool's close LTV is zero**, for a close LTV from 0 through `BPS_FACTOR`. The validator accepts zero,
/// the mark of a supply-only pool.
#[rule]
pub fn a_liquidation_is_refused_when_the_collateral_pool_cannot_be_seized() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let close_ltv_bps: i128 = nondet();
    cvlr_assume!(0 <= close_ltv_bps && close_ltv_bps <= BPS_FACTOR);

    let borrow_address = nondet_address(&e);
    let collateral_address = nondet_address(&e);
    cvlr_assume!(borrow_address != collateral_address);
    seeded_pool_at(&e, &borrow_address, BPS_FACTOR / 2);
    seeded_pool_at(&e, &collateral_address, close_ltv_bps);

    let key = seeded_empty_obligation(&e);
    let liquidator = nondet_address(&e);
    cvlr_assume!(liquidator != key.user);
    let repay_amount: i128 = nondet();
    cvlr_assume!(repay_amount > 0);

    let outcome = process_liquidate(
        &e,
        &mut prices,
        &ObligationKey::new(liquidator.clone()),
        &key,
        &borrow_address,
        &collateral_address,
        repay_amount,
        0,
    );

    cvlr_assert!(
        refused_with(&outcome, MCError::AssetCannotBeUsedAsCollateral) == (close_ltv_bps == 0)
    );
}

/// Reachability: a liquidation against a collateral pool of zero close LTV is refused with
/// `AssetCannotBeUsedAsCollateral`.
#[rule]
pub fn a_liquidation_refused_on_an_unseizable_collateral_pool_is_reachable() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let borrow_address = nondet_address(&e);
    let collateral_address = nondet_address(&e);
    cvlr_assume!(borrow_address != collateral_address);
    seeded_pool_at(&e, &borrow_address, BPS_FACTOR / 2);
    seeded_pool_at(&e, &collateral_address, 0);

    let key = seeded_empty_obligation(&e);
    let liquidator = nondet_address(&e);
    cvlr_assume!(liquidator != key.user);
    let repay_amount: i128 = nondet();
    cvlr_assume!(repay_amount > 0);

    let outcome = process_liquidate(
        &e,
        &mut prices,
        &ObligationKey::new(liquidator.clone()),
        &key,
        &borrow_address,
        &collateral_address,
        repay_amount,
        0,
    );

    cvlr_satisfy!(refused_with(&outcome, MCError::AssetCannotBeUsedAsCollateral));
}

/// **On an empty obligation, a liquidation names each missing pool by its own error, reading the borrow side
/// first**, so neither refusal can be reported for the other pool's absence.
#[rule]
pub fn a_liquidation_naming_an_unknown_pool_is_refused_for_that_pool() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let borrow_address = nondet_address(&e);
    let collateral_address = nondet_address(&e);
    cvlr_assume!(borrow_address != collateral_address);

    let (borrow_seeded, collateral_seeded): (u32, u32) = (nondet(), nondet());
    if borrow_seeded > 0 {
        seeded_pool_at(&e, &borrow_address, BPS_FACTOR / 2);
    }
    if collateral_seeded > 0 {
        seeded_pool_at(&e, &collateral_address, BPS_FACTOR / 2);
    }
    cvlr_assume!(Pool::exists(&e, &borrow_address) == (borrow_seeded > 0));
    cvlr_assume!(Pool::exists(&e, &collateral_address) == (collateral_seeded > 0));

    let key = seeded_empty_obligation(&e);
    let liquidator = nondet_address(&e);
    cvlr_assume!(liquidator != key.user);
    let repay_amount: i128 = nondet();
    cvlr_assume!(repay_amount > 0);

    let outcome = process_liquidate(
        &e,
        &mut prices,
        &ObligationKey::new(liquidator.clone()),
        &key,
        &borrow_address,
        &collateral_address,
        repay_amount,
        0,
    );

    cvlr_assert!(refused_with(&outcome, MCError::BorrowPoolDoesNotExist) == (borrow_seeded == 0));
    cvlr_assert!(
        refused_with(&outcome, MCError::CollateralPoolDoesNotExist)
            == (borrow_seeded > 0 && collateral_seeded == 0)
    );
}

/// **The initialization guard refuses with `InvalidInitialization` exactly when the pool exists.** Its one route,
/// `apply_pool_set` through `process_initialize_pool`, initializes only a missing pool, so no caller reaches the
/// refusal.
#[rule]
pub fn a_pool_that_already_exists_cannot_be_initialized_again() {
    let e = Env::default();
    let address = nondet_address(&e);
    let seeded: u32 = nondet();
    if seeded > 0 {
        seeded_pool_at(&e, &address, BPS_FACTOR / 2);
    }
    cvlr_assume!(Pool::exists(&e, &address) == (seeded > 0));

    let outcome = Pool::require_does_not_exist(&e, &address);

    cvlr_assert!(refused_with(&outcome, MCError::InvalidInitialization) == (seeded > 0));
}

/// Reachability: for a token with no pool, initialization can succeed and store 38 decimals. A contract refusing
/// every token, or the one at the bound, meets `creating_a_pool_refuses_a_token_past_38_decimals` but not this
/// witness.
#[rule]
pub fn a_pool_for_a_token_of_38_decimals_is_reachable() {
    let e = Env::default();
    let token = nondet_address(&e);
    cvlr_assume!(!Pool::exists(&e, &token));

    let outcome = process_initialize_pool(&e, &token, &PoolConfig::default());

    cvlr_satisfy!(
        outcome.is_ok()
            && Pool::try_get(&e, &token)
                .is_ok_and(|pool| pool.token_decimals == MAX_TOKEN_DECIMALS)
    );
}

/// **The freeze gate refuses with `MarketIsFrozen` exactly the two `Frozen` statuses.** No entry point calls it,
/// so that code is unreachable from the public API.
#[rule]
pub fn the_market_freeze_gate_refuses_exactly_the_two_frozen_statuses() {
    let e = Env::default();
    let which: u32 = nondet();
    cvlr_assume!(which <= 6);
    let status = match which {
        0 => MarketStatus::Active,
        1 => MarketStatus::BorrowFrozen,
        2 => MarketStatus::BorrowFrozenByAdmin,
        3 => MarketStatus::DepositFrozen,
        4 => MarketStatus::DepositFrozenByAdmin,
        5 => MarketStatus::Frozen,
        _ => MarketStatus::FrozenByAdmin,
    };
    storage::set_market_status(&e, &status);

    let outcome = require_market_not_frozen(&e);

    cvlr_assert!(refused_with(&outcome, MCError::MarketIsFrozen) == (which >= 5));
}

/// **After a successful read, a second read through the same map returns the first answer whatever the feed says
/// by then, and a fresh map judges the feed's new answer.** Each entry point opens an empty `oracle::Prices` map,
/// so nothing one invocation cached serves the next.
#[rule]
pub fn a_price_is_read_once_per_invocation_and_never_served_to_the_next() {
    let e = Env::default();
    let asset = nondet_address(&e);
    let now = e.ledger().timestamp();
    plan_any_feed_answer(&e);
    let mut prices = oracle::Prices::new(&e);
    let first = oracle::get_asset_price(&e, &mut prices, &asset);
    cvlr_assume!(first.is_ok());

    let moved = plan_any_feed_answer(&e);
    let again = oracle::get_asset_price(&e, &mut prices, &asset);
    let next = oracle::get_asset_price(&e, &mut oracle::Prices::new(&e), &asset);

    cvlr_assert!(again == first);
    cvlr_assert!(next.is_ok() == acceptable(moved, now));
    if let Ok(price) = next {
        cvlr_assert!(moved.is_some_and(|(answered, _)| answered == price));
    }
}

/// Reachability: the next invocation can read a price the feed moved to, not only a refusal, while the first
/// keeps its own.
#[rule]
pub fn a_price_moved_between_invocations_is_reachable() {
    let e = Env::default();
    let asset = nondet_address(&e);
    plan_any_feed_answer(&e);
    let mut prices = oracle::Prices::new(&e);
    let first = oracle::get_asset_price(&e, &mut prices, &asset);
    plan_any_feed_answer(&e);
    let again = oracle::get_asset_price(&e, &mut prices, &asset);
    let next = oracle::get_asset_price(&e, &mut oracle::Prices::new(&e), &asset);

    cvlr_satisfy!(first.is_ok() && again == first && next.is_ok() && next != first);
}
