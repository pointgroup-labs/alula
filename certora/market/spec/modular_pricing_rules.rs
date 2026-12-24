//! Proved by composition on the `certora-modular` build, on the seeding of `borrower_pricing_rules.rs` (a borrower,
//! its pool open, the feed silent): a deposit and a batch's `Deposit` and `AddCollateral` legs each reach
//! `Obligation::require_priced_if_borrowing` once, handed a borrower and an empty price map, before any obligation
//! write, and answer whatever the gate refuses (`PRICE_GATE_REFUSES`, `modular_pricing.rs`). On that seeding the
//! gate's own answer is the price read's refusal: it reads only those inputs
//! (`the_pricing_gate_reads_only_its_borrow_flag_token_and_map_and_writes_nothing`), a borrower's gate answers its own
//! price read (`the_pricing_gate_returns_a_borrowers_price_read`), and a silent feed's read refuses as
//! `OracleDoesNotKnowAssetPrice` (`a_price_from_the_feed_is_cached_only_after_it_is_validated`). The last rule proves a
//! fact `modular_pricing.rs` grants: the gate leaves every market entry as it was.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Env, Error, Map, TryFromVal, Val};

use crate::{
    certora_spec::{
        borrower_pricing_rules::{amount, scene},
        modular_admin_rules::{any_entry, entry_at},
        modular_liquidation::{PRICE_GATE_REFUSES, arm},
        modular_pricing::{pricing_gate_calls, reset_pricing_gate},
        processor_steps::{self, ACCRUE_FRESH, ACCRUE_TWO},
        steps::{any_stored_obligation, count_writes, reset, writes},
        summaries::any_pool,
    },
    error::MCError,
    oracle::Prices,
    processors::{process_deposit, process_submit_requests_batch_of},
    request::{Request, StandardRequest},
};

fn armed_gate() -> Env {
    reset();
    arm(PRICE_GATE_REFUSES);
    reset_pricing_gate();
    Env::default()
}

/// Over every run where the gate, if reached, refused through the summary: it was reached exactly once, handed a
/// borrower and an empty price map, no obligation was written before or after it, and the run answers its code. A run
/// that answers before the gate notes no call, so it fails the first assert rather than escaping the rule.
fn answered_the_gates_refusal<T>(outcome: &Result<T, MCError>) {
    let gate = pricing_gate_calls();
    cvlr_assume!(gate.calls == 0 || gate.code.is_some());
    cvlr_assert!(gate.calls == 1);
    cvlr_assert!(gate.borrows && gate.map_empty);
    cvlr_assert!(gate.obligation_writes_before == 0);
    cvlr_assert!(writes().2 == 0);
    cvlr_assert!(outcome.as_ref().err().map(Error::from) == gate.code);
}

/// **A borrower's deposit answers its pricing gate's refusal, before any write of its own**: on
/// `a_borrowers_deposit_into_an_unpriced_pool_is_refused`'s seeding, `process_deposit` reaches the gate once,
/// having written no pool and no obligation, writes none after it, and answers its code.
#[rule]
pub fn a_borrowers_deposit_answers_its_pricing_gates_refusal_before_writing() {
    let e = armed_gate();
    let (key, pool_address) = scene(&e, true);
    count_writes();

    let outcome = process_deposit(&e, &mut Prices::new(&e), &key, &pool_address, amount(), &None);

    answered_the_gates_refusal(&outcome);
    cvlr_assert!(pricing_gate_calls().pool_writes_before == 0 && writes().0 == 0);
}

/// One leg on the batch rule's seeding: `AddCollateral` when `collateral`, else `Deposit`.
fn batch_leg_answers(collateral: bool) {
    let e = armed_gate();
    if collateral {
        // The accrual pass visits only the two pools `scene` stamps with this ledger, both asserted so.
        processor_steps::arm(ACCRUE_TWO | ACCRUE_FRESH);
    }
    let (key, pool_address) = scene(&e, true);
    let leg = StandardRequest { amount: amount(), pool_address };
    let request = if collateral { Request::AddCollateral(leg) } else { Request::Deposit(leg) };
    count_writes();

    let outcome = process_submit_requests_batch_of(&e, [request], &key, &None);

    answered_the_gates_refusal(&outcome);
    if !collateral {
        cvlr_assert!(pricing_gate_calls().pool_writes_before == 0 && writes().0 == 0);
    }
}

/// **A borrower's batch `Deposit` leg answers its pricing gate's refusal, before any write of its own**, on
/// `a_borrowers_batch_deposit_leg_into_an_unpriced_pool_is_refused`'s seeding: no pool and no obligation
/// written before the gate or after it.
#[rule]
pub fn a_borrowers_batch_deposit_leg_answers_its_pricing_gates_refusal_before_writing() {
    batch_leg_answers(false);
}

/// **A borrower's batch `AddCollateral` leg answers its pricing gate's refusal before writing an obligation**, on
/// `a_borrowers_batch_collateral_leg_into_an_unpriced_pool_is_refused`'s seeding: none written before the gate or after
/// it. Pool writes are not counted: the accrual pass's come first, as the code orders them.
#[rule]
pub fn a_borrowers_batch_collateral_leg_answers_its_pricing_gates_refusal_before_writing() {
    batch_leg_answers(true);
}

/// **The pricing gate leaves every market entry as it was**, on any obligation, pool and price map, one entry
/// `any_entry` draws per run. With `the_pricing_gate_reads_only_its_borrow_flag_token_and_map_and_writes_nothing`, the
/// original writes nothing.
#[rule]
pub fn the_pricing_gate_leaves_every_market_entry_as_it_was() {
    reset();
    let e = Env::default();
    let obligation = any_stored_obligation(&e);
    let pool = any_pool(&e);
    let handle: u64 = nondet();
    let mut prices: Prices =
        Map::try_from_val(&e, &Val::from_payload((handle << 8) | 76)).ok().unwrap();
    let entry = any_entry(&e);
    let held = entry_at(&e, &entry);

    let _ = obligation.require_priced_if_borrowing_unsummarized(&e, &mut prices, &pool);

    cvlr_assert!(entry_at(&e, &entry) == held);
}
