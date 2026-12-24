//! Liquidation prices every deposit of a borrower, so an obligation holding a borrow position cannot add to a pool
//! the feed will not price (`Obligation::require_priced_if_borrowing`, called by `process_deposit` and
//! `process_add_collateral`, alone or as a batch leg). The processor rules run on `scene`, whose feed is silent all
//! run, so their refusal is the price read's.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Address, Env};

use crate::{
    certora_spec::{
        external::plan_any_feed_answer,
        spec_helpers::{nondet_address, nondet_pool},
    },
    error::MCError,
    obligation::{BorrowPosition, Obligation, ObligationKey},
    oracle::{self, Prices},
    pool::Pool,
    processors::{process_add_collateral, process_deposit, process_submit_requests_batch_of},
    request::{Request, StandardRequest},
    storage::{self, MarketStatus},
};

pub(crate) fn amount() -> i128 {
    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);
    amount
}

fn refused_as_unpriced<T>(outcome: &Result<T, MCError>) -> bool {
    matches!(outcome, Err(error) if *error == MCError::OracleDoesNotKnowAssetPrice)
}

/// A `nondet_pool` whose token address is its own, stored past every gate of the supply-side processors: free of
/// deposit and collateral fees, stamped with this ledger so its accrual moves nothing, and uncapped so the supply
/// limit never answers first. Its supply-share and collateral totals lie in `0..=i64::MAX`, its take-rate claim within
/// its cash.
fn open_pool(e: &Env) -> Pool {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.config.health_config.supply_limit = 0;
    pool.config.fee_config.deposit_fee_bps = 0;
    pool.config.fee_config.add_collateral_fee_bps = 0;
    pool.last_accrual_timestamp = e.ledger().timestamp();
    cvlr_assume!(pool.total_j_tokens >= 0 && pool.total_j_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.total_collateral >= 0 && pool.total_collateral <= i64::MAX as i128);
    cvlr_assume!(pool.take_rate_fees_sum <= pool.total_available);
    storage::set_pool(e, &pool.pool_address, &pool);
    pool
}

/// A market whose feed answers nothing, one pool open for deposits and collateral, and an obligation that
/// owes `1..=i64::MAX` debt shares into a second pool exactly when `borrows` is set. The debt pool is stored and
/// stamped too, because `process_add_collateral` accrues every pool the obligation touches before it reaches the
/// price gate.
pub(crate) fn scene(e: &Env, borrows: bool) -> (ObligationKey, Address) {
    storage::set_market_status(e, &MarketStatus::Active);
    storage::set_max_positions(e, 10);
    cvlr_assume!(plan_any_feed_answer(e).is_none());

    let pool = open_pool(e);
    let mut obligation = Obligation::new(e);
    if borrows {
        let debt_pool = open_pool(e);
        cvlr_assume!(debt_pool.pool_address != pool.pool_address);
        let d_tokens: i128 = nondet();
        cvlr_assume!(0 < d_tokens && d_tokens <= i64::MAX as i128);
        obligation
            .borrows
            .set(debt_pool.pool_address, BorrowPosition { d_tokens, ..Default::default() });
        obligation.positions_count = 1;
    }
    let key = ObligationKey::new(nondet_address(e));
    obligation.set(e, &key);

    (key, pool.pool_address)
}

/// **The pricing gate hands back the pool's price read when the obligation holds a borrow position, and passes when
/// it holds nothing**, on an `open_pool` and for any feed answer, which the feed gives every asset alike.
#[rule]
pub fn the_pricing_gate_reads_a_price_exactly_when_the_obligation_borrows() {
    pricing_gate(nondet());
}

/// The gate rule's body, at one value of `borrows`: its two halves are parts of their own on the steps build.
pub(crate) fn pricing_gate(borrows: bool) {
    let e = Env::default();
    let pool = open_pool(&e);
    plan_any_feed_answer(&e);

    let mut obligation = Obligation::new(&e);
    if borrows {
        obligation.borrows.set(nondet_address(&e), BorrowPosition::default());
    }

    let read = oracle::get_asset_price(&e, &mut Prices::new(&e), &pool.token_address);
    let outcome = obligation.require_priced_if_borrowing(&e, &mut Prices::new(&e), &pool);

    cvlr_assert!(outcome == if borrows { read.map(|_| ()) } else { Ok(()) });
}

/// **On `scene`, a borrower's deposit is refused for its pool's missing price, and a debt-free one never is.**
/// Everything the processor could answer first is seeded open, so the refusal is the price gate's.
#[rule]
pub fn a_borrowers_deposit_is_refused_while_its_pool_has_no_price() {
    deposit_gate(nondet());
}

/// The deposit rule's body, at one value of `borrows`.
pub(crate) fn deposit_gate(borrows: bool) {
    let e = Env::default();
    let (key, pool_address) = scene(&e, borrows);

    let outcome = process_deposit(&e, &mut Prices::new(&e), &key, &pool_address, amount(), &None);

    cvlr_assert!(refused_as_unpriced(&outcome) == borrows);
}

/// **On `scene`, a borrower's added collateral is refused for its pool's missing price, and a debt-free one never
/// is.** The same gate on the other supply-side processor, which reaches it after the obligation's accrual.
#[rule]
pub fn a_borrowers_added_collateral_is_refused_while_its_pool_has_no_price() {
    collateral_gate(nondet());
}

/// The added-collateral rule's body, at one value of `borrows`.
pub(crate) fn collateral_gate(borrows: bool) {
    let e = Env::default();
    let (key, pool_address) = scene(&e, borrows);

    let outcome =
        process_add_collateral(&e, &mut Prices::new(&e), &key, &pool_address, amount(), &None);

    cvlr_assert!(refused_as_unpriced(&outcome) == borrows);
}

/// **A batch cannot get round the price gate**: on `scene`, a one-leg batch of a borrower's `Deposit` or
/// `AddCollateral` (`process_submit_requests_batch_of`, the batch's body over an array) is refused for the
/// unreadable price as the processor's own call is. A batch leg calls its processor unchanged, so the two rules
/// above cover a debt-free leg.
#[rule]
pub fn a_borrowers_batch_leg_is_refused_while_its_pool_has_no_price() {
    batch_leg(nondet());
}

/// The batch rule's body, at one request kind: `AddCollateral` when `collateral`, else `Deposit`.
pub(crate) fn batch_leg(collateral: bool) {
    let e = Env::default();
    let (key, pool_address) = scene(&e, true);

    let leg = StandardRequest { amount: amount(), pool_address };
    let request = if collateral { Request::AddCollateral(leg) } else { Request::Deposit(leg) };

    let outcome = process_submit_requests_batch_of(&e, [request], &key, &None);

    cvlr_assert!(refused_as_unpriced(&outcome));
}
