//! The four price-gate rules of `borrower_pricing_rules.rs` in parts (`certora-steps` build): each part is the
//! original's body at one value of its drawn case, whether the obligation borrows or the batch leg's kind, so
//! each pair is its original exactly. A rule on what the gate reads links the processors' gate to the parts.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Env, Map, TryFromVal, Val};

use crate::{
    certora_spec::{
        borrower_pricing_rules::{batch_leg, collateral_gate, deposit_gate, pricing_gate},
        external::plan_any_feed_answer,
        steps::{any_stored_obligation, count_writes, reset, writes},
        summaries::any_pool,
    },
    oracle::Prices,
};

/// Part 1 of 2 of `the_pricing_gate_reads_a_price_exactly_when_the_obligation_borrows`: an obligation holding a
/// borrow position, whose gate hands back its own price read's answer.
#[rule]
pub fn the_pricing_gate_returns_a_borrowers_price_read() {
    reset();
    pricing_gate(true);
}

/// Part 2 of 2: an empty obligation, which the gate admits.
#[rule]
pub fn the_pricing_gate_admits_a_debt_free_obligation() {
    reset();
    pricing_gate(false);
}

/// Part 1 of 2 of `a_borrowers_deposit_is_refused_while_its_pool_has_no_price`: a borrower, refused for the price.
#[rule]
pub fn a_borrowers_deposit_into_an_unpriced_pool_is_refused() {
    reset();
    deposit_gate(true);
}

/// Part 2 of 2: a debt-free depositor, not refused for the price.
#[rule]
pub fn a_debt_free_deposit_into_an_unpriced_pool_is_not_refused_for_its_price() {
    reset();
    deposit_gate(false);
}

/// Part 1 of 2 of `a_borrowers_added_collateral_is_refused_while_its_pool_has_no_price`: a borrower, refused for
/// the price.
#[rule]
pub fn a_borrowers_collateral_into_an_unpriced_pool_is_refused() {
    reset();
    collateral_gate(true);
}

/// Part 2 of 2: an obligation that owes nothing, not refused for the price.
#[rule]
pub fn debt_free_collateral_into_an_unpriced_pool_is_not_refused_for_its_price() {
    reset();
    collateral_gate(false);
}

/// Part 1 of 2 of `a_borrowers_batch_leg_is_refused_while_its_pool_has_no_price`: a `Deposit` leg.
#[rule]
pub fn a_borrowers_batch_deposit_leg_into_an_unpriced_pool_is_refused() {
    reset();
    batch_leg(false);
}

/// Part 2 of 2: an `AddCollateral` leg.
#[rule]
pub fn a_borrowers_batch_collateral_leg_into_an_unpriced_pool_is_refused() {
    reset();
    batch_leg(true);
}

/// **The pricing gate reads only whether its obligation borrows, its pool's token and its price map, and writes no
/// pool or obligation**: with the feed fixed for the run, two calls alike in those three answer alike, on two
/// `any_pool`s, any config at any stamp. It carries `the_pricing_gate_returns_a_borrowers_price_read` to each
/// supply-side processor's gate (`modular_pricing_rules.rs`), whatever else its obligation and pool hold.
#[rule]
pub fn the_pricing_gate_reads_only_its_borrow_flag_token_and_map_and_writes_nothing() {
    reset();
    let e = Env::default();
    plan_any_feed_answer(&e);
    let (first, second) = (any_stored_obligation(&e), any_stored_obligation(&e));
    cvlr_assume!(first.borrow_exists() == second.borrow_exists());
    let (pool, other) = (any_pool(&e), any_pool(&e));
    cvlr_assume!(pool.token_address == other.token_address);
    let handle: u64 = nondet();
    let prices: Prices =
        Map::try_from_val(&e, &Val::from_payload((handle << 8) | 76)).ok().unwrap();
    count_writes();

    let answer = first.require_priced_if_borrowing(&e, &mut prices.clone(), &pool);
    let again = second.require_priced_if_borrowing(&e, &mut prices.clone(), &other);

    cvlr_assert!(answer == again);
    cvlr_assert!(writes() == (0, None, 0));
}
