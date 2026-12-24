//! Rules of the `certora-modular` build for liquidation, bad debt and batch steps, and proofs of facts
//! `modular_risk.rs` grants. A fact rule runs the kept original (`*_unsummarized`) or the code, whose callees here
//! are the steps build's steps and this build's other summaries, so a fact holding here holds on the code as far as
//! their facts do. A `*_over_modular` rule is an original rule's body after `steps::reset` and the arming its macro
//! names, run over the summaries.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use insurance_fund_interface::InsuranceFundClient;
use soroban_sdk::{Address, Env, Map, TryFromVal, Vec};

use crate::{
    certora_spec::{
        external::{FUND_APPROVES_NOTHING_NEGATIVE, plan_any_feed_answer},
        modular_admin_rules::{any_entry, entry_at},
        modular_ceilings::reset_ceilings,
        modular_liquidation::{
            CACHED_PRICES, CEILINGS, CRITERIA_UNREACHED, DEBT_WORTH, FLOOR_DRAWN, LIQUIDATE,
            NO_SHARES_SEIZED, PART_OF_POSITION_SEIZED, REPAYMENT_FREE, SHARES_SEIZED,
            WHOLE_POSITION_SEIZED, arm,
        },
        modular_risk::{handle, reset_settlements, settlements, shape},
        processor_steps::{self, ACCRUE_FRESH, ACCRUE_TWO, OBLIGATION_TWO, POOL_TWO},
        spec_helpers::nondet_address,
        steps::{any_stored_obligation, any_stored_pool, count_writes, reset, writes},
    },
    error::MCError,
    obligation::{BorrowPosition, DepositPosition, Obligation, ObligationKey},
    oracle,
    pool::Pool,
    processors::{claim_cover_request_unsummarized, process_flash_borrow},
    request::{RequestTransfers, StandardRequest},
    storage,
};

macro_rules! over_modular {
    ($($name:ident => $original:path),* $(,)?) => {
        $(
            #[rule]
            pub fn $name() {
                reset();
                $original();
            }
        )*
    };
}

over_modular! {
    liquidating_with_one_pool_twice_or_oneself_is_refused_over_modular => crate::certora_spec::input_gate_rules::liquidating_with_one_pool_twice_or_oneself_is_refused,
    a_liquidation_delivers_at_least_the_collateral_the_liquidator_demanded_over_modular => crate::certora_spec::liquidation_rules::a_liquidation_delivers_at_least_the_collateral_the_liquidator_demanded,
}

// The same, the cover's collateral criterion asserted unreached (`CRITERIA_UNREACHED`): each claims a refusal ahead
// of it.
macro_rules! over_modular_ahead_of_the_criteria {
    ($($name:ident => $original:path),* $(,)?) => {
        $(
            #[rule]
            pub fn $name() {
                reset();
                arm(CRITERIA_UNREACHED);
                $original();
            }
        )*
    };
}

over_modular_ahead_of_the_criteria! {
    a_cover_refused_for_a_missing_borrow_never_names_the_open_request_over_modular => crate::certora_spec::bad_debt_rules::a_cover_refused_for_a_missing_borrow_never_names_the_open_request,
    the_accrual_pass_answers_before_any_cover_criterion_over_modular => crate::certora_spec::bad_debt_rules::the_accrual_pass_answers_before_any_cover_criterion,
}

// The same, every price read cache-first (`CACHED_PRICES`).
macro_rules! over_modular_cached {
    ($($name:ident => $original:path),* $(,)?) => {
        $(
            #[rule]
            pub fn $name() {
                reset();
                arm(CACHED_PRICES);
                $original();
            }
        )*
    };
}

over_modular_cached! {
    a_liquidation_is_refused_when_the_collateral_pool_cannot_be_seized_over_modular => crate::certora_spec::error_branch_rules::a_liquidation_is_refused_when_the_collateral_pool_cannot_be_seized,
    a_liquidation_naming_an_unknown_pool_is_refused_for_that_pool_over_modular => crate::certora_spec::error_branch_rules::a_liquidation_naming_an_unknown_pool_is_refused_for_that_pool,
}

/// **The health gate of a liquidation writes no pool and no obligation**, over an empty price cache.
#[rule]
pub fn the_liquidation_gate_writes_no_pool_and_no_obligation() {
    reset();
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let obligation = any_stored_obligation(&e);
    let (borrow_pool, collateral_pool): (Pool, Pool) = (any_stored_pool(&e), any_stored_pool(&e));
    count_writes();
    let _ =
        obligation.liquidation_gate_unsummarized(&e, &mut prices, &borrow_pool, &collateral_pool);
    let (pool_writes, _, obligation_writes) = writes();
    cvlr_assert!(pool_writes == 0 && obligation_writes == 0);
}

/// **The health gate of a liquidation leaves every market entry as it was and an empty price cache empty**, on the
/// seeding of `the_liquidation_gate_writes_no_pool_and_no_obligation`, one entry `any_entry` draws per run. The cache
/// stays empty because this build's health sums read no price (`steps::HealthSum`).
#[rule]
pub fn the_liquidation_gate_leaves_every_entry_and_an_empty_price_cache() {
    reset();
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let obligation = any_stored_obligation(&e);
    let (borrow_pool, collateral_pool): (Pool, Pool) = (any_stored_pool(&e), any_stored_pool(&e));
    let entry = any_entry(&e);
    let held = entry_at(&e, &entry);
    let _ =
        obligation.liquidation_gate_unsummarized(&e, &mut prices, &borrow_pool, &collateral_pool);
    cvlr_assert!(entry_at(&e, &entry) == held);
    cvlr_assert!(prices.is_empty());
}

/// A liquidation's seizure priced from any figures over an empty price cache, which writes no pool and no
/// obligation: what the position holds, and the outcome.
fn seizure(e: &Env) -> (i128, Result<(i128, bool), MCError>) {
    let (borrow_pool, collateral_pool): (Pool, Pool) = (any_stored_pool(e), any_stored_pool(e));
    let held: i128 = nondet();
    count_writes();
    let outcome = Obligation::liquidation_seizure_unsummarized(
        e,
        &mut crate::oracle::Prices::new(e),
        &borrow_pool,
        &collateral_pool,
        nondet(),
        nondet(),
        nondet(),
        nondet(),
        nondet(),
        nondet(),
        &mut nondet(),
        nondet(),
        nondet(),
        held,
    );
    let (pool_writes, _, obligation_writes) = writes();
    cvlr_assert!(pool_writes == 0 && obligation_writes == 0);
    (held, outcome)
}

/// **A seizure the code does not mark drained takes at most what the position holds** (`seizure`).
#[rule]
pub fn the_liquidation_seizure_takes_no_more_than_the_position_holds() {
    reset();
    let e = Env::default();
    let (held, outcome) = seizure(&e);
    if let Ok((seized, false)) = outcome {
        cvlr_assert!(seized <= held);
    }
}

/// **A seizure the code marks drained takes exactly what the position holds** (`seizure`).
#[rule]
pub fn the_liquidation_seizure_takes_all_of_a_drained_position() {
    reset();
    let e = Env::default();
    let (held, outcome) = seizure(&e);
    if let Ok((seized, true)) = outcome {
        cvlr_assert!(seized == held);
    }
}

/// `seizure` at a given gate answer, with the ceilings armed (`CEILINGS`), since the drained claim reads none of their
/// answers. The value memo rests on `a_ceiling_valuation_answers_alike_for_one_price_amount_and_scale`; the amount
/// ceiling is asked once.
fn seizure_found(e: &Env, is_solvent: bool) -> (i128, Result<(i128, bool), MCError>) {
    reset_ceilings();
    arm(CEILINGS);
    let (borrow_pool, collateral_pool): (Pool, Pool) = (any_stored_pool(e), any_stored_pool(e));
    let held: i128 = nondet();
    count_writes();
    let outcome = Obligation::liquidation_seizure_unsummarized(
        e,
        &mut crate::oracle::Prices::new(e),
        &borrow_pool,
        &collateral_pool,
        is_solvent,
        nondet(),
        nondet(),
        nondet(),
        nondet(),
        nondet(),
        &mut nondet(),
        nondet(),
        nondet(),
        held,
    );
    let (pool_writes, _, obligation_writes) = writes();
    cvlr_assert!(pool_writes == 0 && obligation_writes == 0);
    (held, outcome)
}

/// Part 1 of 2 of `the_liquidation_seizure_takes_all_of_a_drained_position`: the gate found it solvent.
#[rule]
pub fn the_liquidation_seizure_takes_all_of_a_drained_solvent_position() {
    reset();
    let e = Env::default();
    let (held, outcome) = seizure_found(&e, true);
    if let Ok((seized, true)) = outcome {
        cvlr_assert!(seized == held);
    }
}

/// Part 2 of 2: the gate found it insolvent.
#[rule]
pub fn the_liquidation_seizure_takes_all_of_a_drained_insolvent_position() {
    reset();
    let e = Env::default();
    let (held, outcome) = seizure_found(&e, false);
    if let Ok((seized, true)) = outcome {
        cvlr_assert!(seized == held);
    }
}

over_modular! {
    a_liquidation_never_repays_more_than_it_was_offered_over_modular => crate::certora_spec::liquidation_rules::a_liquidation_never_repays_more_than_it_was_offered,
    a_liquidation_never_repays_more_than_it_was_offered_at_a_positive_floor_over_modular => crate::certora_spec::liquidation_rules::a_liquidation_never_repays_more_than_it_was_offered_at_a_positive_floor,
}

// Batch steps, each over a bounded domain: accumulated transfers of at most two tokens per map, a processor's of at
// most one, a settlement's of at most one. They are the steps of an induction for batches starting with nothing
// reserved (invariant: the only reservation is the one the transfers name, at its amount, and no `total_available` is
// below its reservation), but the links that would compose them are read from the code, not proved: the batch opens
// empty and settles at the end; the flash arm flushes, then runs its processor and `merge`; a swap arm flushes, then
// swaps; the liquidation arm flushes, then settles its own transfers; every other arm runs its processor then
// `merge`; only `process_flash_borrow` sets a reservation and only a settlement clears one; and the loops in `merge`,
// `flush_transfers` and the settlement run their body once per token. No dispatcher arm runs here, and a step that
// misbehaves only past these bounds escapes them: they establish no batch rule.

/// Transfers of at most two tokens per map, as a batch's own accumulate.
fn few_transfers(e: &Env) -> Map<Address, i128> {
    let mut transfers = one_transfer(e);
    if nondet::<bool>() {
        transfers.set(nondet_address(e), nondet());
    }
    transfers
}

/// Transfers of at most one token per map: no processor a batch merges names more.
fn one_transfer(e: &Env) -> Map<Address, i128> {
    let mut transfers = Map::new(e);
    if nondet::<bool>() {
        transfers.set(nondet_address(e), nondet());
    }
    transfers
}

fn any_flash_borrow(e: &Env) -> Option<StandardRequest> {
    nondet::<bool>().then(|| StandardRequest { amount: nondet(), pool_address: nondet_address(e) })
}

fn any_transfers(e: &Env) -> RequestTransfers<'_> {
    RequestTransfers::new(
        e,
        nondet_address(e),
        nondet::<bool>().then(|| nondet_address(e)),
        few_transfers(e),
        few_transfers(e),
        few_transfers(e),
        any_flash_borrow(e),
    )
}

/// What a processor hands a batch to merge.
fn processor_transfers(e: &Env) -> RequestTransfers<'_> {
    RequestTransfers::new(
        e,
        nondet_address(e),
        nondet::<bool>().then(|| nondet_address(e)),
        one_transfer(e),
        one_transfer(e),
        one_transfer(e),
        any_flash_borrow(e),
    )
}

fn same_flash_borrow(a: &Option<StandardRequest>, b: &Option<StandardRequest>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.amount == b.amount && a.pool_address == b.pool_address,
        _ => false,
    }
}

/// **`RequestTransfers::new` over empty maps and no flash borrow holds nothing**: the state the batch opens
/// with, as read from the code; the batch itself does not run here.
#[rule]
pub fn a_batch_opens_owing_nothing_and_holding_no_flash_borrow() {
    reset();
    let e = Env::default();
    let transfers = RequestTransfers::new(
        &e,
        nondet_address(&e),
        nondet::<bool>().then(|| nondet_address(&e)),
        Map::new(&e),
        Map::new(&e),
        Map::new(&e),
        None,
    );
    cvlr_assert!(transfers.market_transfers.is_empty());
    cvlr_assert!(transfers.user_transfers.is_empty());
    cvlr_assert!(transfers.referrer_fee_transfers.is_empty());
    cvlr_assert!(transfers.flash_borrow_request.is_none());
}

/// A merge's effect on one of the three maps at one token: on success, the amount the other transfers hold there is
/// added to this one's and a token the other does not name keeps its amount; an overflowing sum is refused with
/// `OverOrUnderflow`.
fn merged_into(
    before: i128,
    present: Option<i128>,
    added: Option<i128>,
    after: Option<i128>,
    outcome: &Result<(), MCError>,
) -> bool {
    match added {
        Some(amount) => match before.checked_add(amount) {
            Some(sum) => outcome.is_err() || after == Some(sum),
            None => *outcome == Err(MCError::OverOrUnderflow),
        },
        None => outcome.is_err() || after == present,
    }
}

/// **A merge that succeeds adds the amount a processor names into its token and moves no other token's amount; an
/// overflowing sum is refused with `OverOrUnderflow`**, in the market map, for transfers of at most two tokens per map
/// merging a processor's one token. The other two maps' loops touch only their own map and refuse only an overflow,
/// so they are left empty here.
#[rule]
pub fn merging_adds_each_market_amount_into_its_token_or_refuses_the_overflow() {
    reset();
    let e = Env::default();
    let mut transfers = any_transfers(&e);
    let mut other = processor_transfers(&e);
    let (token, amount, bystander) = (nondet_address(&e), nondet::<i128>(), nondet_address(&e));
    cvlr_assume!(bystander != token);
    other.market_transfers = Map::new(&e);
    other.market_transfers.set(token.clone(), amount);
    other.user_transfers = Map::new(&e);
    other.referrer_fee_transfers = Map::new(&e);
    let present = transfers.market_transfers.get(token.clone());
    let untouched = transfers.market_transfers.get(bystander.clone());
    let outcome = transfers.merge(other);
    cvlr_assert!(merged_into(
        present.unwrap_or(0),
        present,
        Some(amount),
        transfers.market_transfers.get(token),
        &outcome
    ));
    cvlr_assert!(outcome.is_err() || transfers.market_transfers.get(bystander) == untouched);
}

/// As `merging_adds_each_market_amount_into_its_token_or_refuses_the_overflow`, in the user map.
#[rule]
pub fn merging_adds_each_user_amount_into_its_token_or_refuses_the_overflow() {
    reset();
    let e = Env::default();
    let mut transfers = any_transfers(&e);
    let mut other = processor_transfers(&e);
    let (token, amount, bystander) = (nondet_address(&e), nondet::<i128>(), nondet_address(&e));
    cvlr_assume!(bystander != token);
    other.user_transfers = Map::new(&e);
    other.user_transfers.set(token.clone(), amount);
    other.market_transfers = Map::new(&e);
    other.referrer_fee_transfers = Map::new(&e);
    let present = transfers.user_transfers.get(token.clone());
    let untouched = transfers.user_transfers.get(bystander.clone());
    let outcome = transfers.merge(other);
    cvlr_assert!(merged_into(
        present.unwrap_or(0),
        present,
        Some(amount),
        transfers.user_transfers.get(token),
        &outcome
    ));
    cvlr_assert!(outcome.is_err() || transfers.user_transfers.get(bystander) == untouched);
}

/// As `merging_adds_each_market_amount_into_its_token_or_refuses_the_overflow`, in the referrer map.
#[rule]
pub fn merging_adds_each_referrer_fee_into_its_token_or_refuses_the_overflow() {
    reset();
    let e = Env::default();
    let mut transfers = any_transfers(&e);
    let mut other = processor_transfers(&e);
    let (token, amount, bystander) = (nondet_address(&e), nondet::<i128>(), nondet_address(&e));
    cvlr_assume!(bystander != token);
    other.referrer_fee_transfers = Map::new(&e);
    other.referrer_fee_transfers.set(token.clone(), amount);
    other.market_transfers = Map::new(&e);
    other.user_transfers = Map::new(&e);
    let present = transfers.referrer_fee_transfers.get(token.clone());
    let untouched = transfers.referrer_fee_transfers.get(bystander.clone());
    let outcome = transfers.merge(other);
    cvlr_assert!(merged_into(
        present.unwrap_or(0),
        present,
        Some(amount),
        transfers.referrer_fee_transfers.get(token),
        &outcome
    ));
    cvlr_assert!(outcome.is_err() || transfers.referrer_fee_transfers.get(bystander) == untouched);
}

/// **A merge registers at most one flash borrow**: a second is refused, and otherwise the transfers keep
/// theirs or take the other's. Its only other refusal is an overflow. Over transfers of at most two
/// tokens per map merging a processor's of at most one.
#[rule]
pub fn merging_registers_at_most_one_flash_borrow() {
    reset();
    let e = Env::default();
    let mut transfers = any_transfers(&e);
    let other = processor_transfers(&e);
    let mine = transfers.flash_borrow_request.as_ref().map(|r| (r.amount, r.pool_address.clone()));
    let theirs = other.flash_borrow_request.as_ref().map(|r| (r.amount, r.pool_address.clone()));

    let outcome = transfers.merge(other);

    let now = transfers.flash_borrow_request.as_ref().map(|r| (r.amount, r.pool_address.clone()));
    match outcome {
        Ok(()) => {
            cvlr_assert!(mine.is_none() || theirs.is_none());
            cvlr_assert!(now == if theirs.is_some() { theirs } else { mine });
        }
        Err(code) => cvlr_assert!(
            code == MCError::OverOrUnderflow
                || (code == MCError::FlashBorrowAlreadyRegistered
                    && mine.is_some()
                    && theirs.is_some())
        ),
    }
}

/// **A flush that succeeds empties the three maps and keeps the flash borrow; any flush writes no pool and no
/// obligation and keeps every reservation**, over transfers of at most two tokens per map.
#[rule]
pub fn flushing_empties_the_transfers_and_keeps_the_flash_borrow() {
    reset();
    let e = Env::default();
    let mut transfers = any_transfers(&e);
    let flash = transfers.flash_borrow_request.as_ref().map(|r| (r.amount, r.pool_address.clone()));
    let pool = nondet_address(&e);
    let reserved = storage::get_flash_reserved(&e, &pool);
    count_writes();

    let outcome = transfers.flush_transfers(&e);

    cvlr_assert!(storage::get_flash_reserved(&e, &pool) == reserved);
    let (pool_writes, _, obligation_writes) = writes();
    cvlr_assert!(pool_writes == 0 && obligation_writes == 0);
    if outcome.is_ok() {
        cvlr_assert!(transfers.market_transfers.is_empty());
        cvlr_assert!(transfers.user_transfers.is_empty());
        cvlr_assert!(transfers.referrer_fee_transfers.is_empty());
        let now =
            transfers.flash_borrow_request.as_ref().map(|r| (r.amount, r.pool_address.clone()));
        cvlr_assert!(now == flash);
    }
}

/// **A batch's flash borrow reserves exactly its amount on its pool and registers exactly itself**, with no
/// transfers. It succeeds only on a pool with nothing reserved and, while the pool's take-rate fees are not
/// negative, at least that amount available; a refusal leaves the reservation. It writes no pool and no obligation
/// and moves no other reservation. The processor alone, not the arm's flush and merge.
#[rule]
pub fn a_flash_borrow_reserves_its_amount_and_registers_itself() {
    reset();
    let e = Env::default();
    let (user, pool_address, other) = (nondet_address(&e), nondet_address(&e), nondet_address(&e));
    cvlr_assume!(other != pool_address);
    let amount: i128 = nondet();
    let (reserved, other_reserved) =
        (storage::get_flash_reserved(&e, &pool_address), storage::get_flash_reserved(&e, &other));
    count_writes();

    let outcome = process_flash_borrow(
        &e,
        &user,
        StandardRequest { amount, pool_address: pool_address.clone() },
    );

    cvlr_assert!(storage::get_flash_reserved(&e, &other) == other_reserved);
    let (pool_writes, _, obligation_writes) = writes();
    cvlr_assert!(pool_writes == 0 && obligation_writes == 0);
    match outcome {
        Ok(transfers) => {
            cvlr_assert!(reserved == 0);
            cvlr_assert!(storage::get_flash_reserved(&e, &pool_address) == amount);
            cvlr_assert!(same_flash_borrow(
                &transfers.flash_borrow_request,
                &Some(StandardRequest { amount, pool_address: pool_address.clone() })
            ));
            cvlr_assert!(transfers.market_transfers.is_empty());
            cvlr_assert!(transfers.user_transfers.is_empty());
            cvlr_assert!(transfers.referrer_fee_transfers.is_empty());
            let pool = Pool::try_get(&e, &pool_address).unwrap();
            cvlr_assert!(pool.take_rate_fees_sum < 0 || pool.total_available >= amount);
        }
        Err(_) => cvlr_assert!(storage::get_flash_reserved(&e, &pool_address) == reserved),
    }
}

/// **No adjustment takes a pool's available total below its reservation.**
#[rule]
pub fn no_adjustment_takes_the_available_total_below_the_reservation() {
    reset();
    let e = Env::default();
    let mut pool = any_stored_pool(&e);
    let reserved = storage::get_flash_reserved(&e, &pool.pool_address);
    if pool.adjust_total_available(&e, nondet()).is_ok() {
        cvlr_assert!(pool.total_available >= reserved);
    }
}

/// Transfers a settlement executes: at most one token per map, as the per-token loops only call the token and
/// write no market state.
fn settled_transfers(e: &Env, flash_borrow: Option<StandardRequest>) -> RequestTransfers<'_> {
    RequestTransfers::new(
        e,
        nondet_address(e),
        nondet::<bool>().then(|| nondet_address(e)),
        one_transfer(e),
        one_transfer(e),
        one_transfer(e),
        flash_borrow,
    )
}

/// **Settling without a flash borrow writes no pool and no obligation and keeps every reservation**, for transfers
/// of at most one token per map.
#[rule]
pub fn settling_without_a_flash_borrow_writes_nothing() {
    reset();
    let e = Env::default();
    let transfers = settled_transfers(&e, None);
    let pool = nondet_address(&e);
    let reserved = storage::get_flash_reserved(&e, &pool);
    count_writes();
    let _ = transfers.execute_transfers(&e);
    let (pool_writes, _, obligation_writes) = writes();
    cvlr_assert!(pool_writes == 0 && obligation_writes == 0);
    cvlr_assert!(storage::get_flash_reserved(&e, &pool) == reserved);
}

/// A flash borrow's settlement over transfers of at most one token per map: its pool, another pool, and the
/// outcome, with the pool and the other reservation read before.
fn settled_flash_borrow(
    e: &Env,
) -> (Address, Address, i128, Result<Pool, MCError>, Result<(), MCError>) {
    let (amount, pool_address, other) = (nondet::<i128>(), nondet_address(e), nondet_address(e));
    cvlr_assume!(other != pool_address);
    let transfers =
        settled_transfers(e, Some(StandardRequest { amount, pool_address: pool_address.clone() }));
    let other_reserved = storage::get_flash_reserved(e, &other);
    let before = Pool::try_get(e, &pool_address);
    count_writes();
    let outcome = transfers.execute_transfers(e);
    (pool_address, other, other_reserved, before, outcome)
}

/// **Settling a flash borrow keeps every other reservation and, when it succeeds, leaves its own at zero**, for
/// transfers of at most one token per map.
#[rule]
pub fn settling_a_flash_borrow_clears_its_reservation_and_no_other() {
    reset();
    let e = Env::default();
    let (pool_address, other, other_reserved, _, outcome) = settled_flash_borrow(&e);
    cvlr_assert!(storage::get_flash_reserved(&e, &other) == other_reserved);
    if outcome.is_ok() {
        cvlr_assert!(storage::get_flash_reserved(&e, &pool_address) == 0);
    }
}

/// **Settling a flash borrow writes no obligation, and one that succeeds writes its own pool once and moves no total
/// there but the operation-fee bucket**, for transfers of at most one token per map.
#[rule]
pub fn settling_a_flash_borrow_moves_no_pool_total_but_the_fee_bucket() {
    reset();
    let e = Env::default();
    let (pool_address, _, _, before, outcome) = settled_flash_borrow(&e);
    let (pool_writes, written, obligation_writes) = writes();
    cvlr_assert!(obligation_writes == 0);
    if outcome.is_err() {
        return;
    }
    cvlr_assert!(before.is_ok());
    let (before, after) = (before.unwrap(), Pool::try_get(&e, &pool_address).unwrap());
    cvlr_assert!(pool_writes == 1 && written == Some(pool_address));
    cvlr_assert!(after.total_available == before.total_available);
    cvlr_assert!(after.total_borrowed == before.total_borrowed);
    cvlr_assert!(after.total_j_tokens == before.total_j_tokens);
    cvlr_assert!(after.total_d_tokens == before.total_d_tokens);
    cvlr_assert!(after.total_collateral == before.total_collateral);
    cvlr_assert!(after.take_rate_fees_sum == before.take_rate_fees_sum);
}

/// **A valuation whose price read succeeds from an empty cache answers or overflows**, and otherwise refuses as the
/// read does: the two floor conversions, value from amount and amount from value. Past 38 token decimals, which pool
/// creation refuses, `pow10` traps, leaving nothing to assert.
#[rule]
pub fn a_valuation_past_its_price_read_answers_or_overflows() {
    reset();
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let token = nondet_address(&e);
    let (amount, decimals): (i128, u32) = (nondet(), nondet());
    // The feed answers once for the run: the rule's read and the valuation's must see the same answer.
    plan_any_feed_answer(&e);
    let price = oracle::get_asset_price(&e, &mut prices, &token);
    let valued = if nondet::<bool>() {
        oracle::get_asset_value_floor_unsummarized(&e, &mut prices, amount, &token, decimals)
    } else {
        oracle::get_asset_amount_floor_unsummarized(&e, &mut prices, amount, &token, decimals)
    };
    match price {
        Ok(_) => cvlr_assert!(valued.is_ok() || valued == Err(MCError::OverOrUnderflow)),
        Err(code) => cvlr_assert!(valued == Err(code)),
    }
}

/// **A ceiling conversion whose price read succeeds from an empty cache answers or overflows**, and otherwise refuses
/// as the read does: the two ceiling conversions, value from amount and amount from value, as
/// `a_valuation_past_its_price_read_answers_or_overflows` states for the floors, past 38 token decimals alike.
#[rule]
pub fn a_ceiling_conversion_past_its_price_read_answers_or_overflows() {
    reset();
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let token = nondet_address(&e);
    let (amount, decimals): (i128, u32) = (nondet(), nondet());
    plan_any_feed_answer(&e);
    let price = oracle::get_asset_price(&e, &mut prices, &token);
    let converted = if nondet::<bool>() {
        oracle::get_asset_value_ceil_unsummarized(&e, &mut prices, amount, &token, decimals)
    } else {
        oracle::get_asset_amount_ceil_unsummarized(&e, &mut prices, amount, &token, decimals)
    };
    match price {
        Ok(_) => cvlr_assert!(converted.is_ok() || converted == Err(MCError::OverOrUnderflow)),
        Err(code) => cvlr_assert!(converted == Err(code)),
    }
}

/// Any completion vector a claim pass may be handed: the requests the passes before it marked done.
fn any_completions(e: &Env) -> Vec<(Address, u64)> {
    let handle: u64 = nondet();
    Vec::try_from_val(e, &soroban_sdk::Val::from_payload((handle << 8) | 75)).ok().unwrap()
}

/// A claim pass over any obligation, any request and any completions before it: the obligation before and
/// after, the request, the outcome, and the completions before and after.
#[allow(clippy::type_complexity)]
fn claim_pass(
    e: &Env,
) -> (
    Obligation,
    Obligation,
    Address,
    u64,
    Result<(), MCError>,
    Vec<(Address, u64)>,
    Vec<(Address, u64)>,
) {
    let mut obligation = any_stored_obligation(e);
    let held = obligation.clone();
    let pool_address = nondet_address(e);
    let (request_id, deadline): (u64, u64) = (nondet(), nondet());
    let client = InsuranceFundClient::new(e, &nondet_address(e));
    let earlier = any_completions(e);
    let mut completed = earlier.clone();
    count_writes();
    let outcome = claim_cover_request_unsummarized(
        e,
        &ObligationKey::new(nondet_address(e)),
        &mut obligation,
        &client,
        pool_address.clone(),
        request_id,
        deadline,
        &mut completed,
    );
    (held, obligation, pool_address, request_id, outcome, earlier, completed)
}

/// **A claim pass that succeeds without settling writes no pool and keeps the very obligation and completions it was
/// handed.** Every pass writes no obligation and refuses only with `InternalError` or `OverOrUnderflow`.
#[rule]
pub fn a_claim_pass_that_settles_nothing_writes_nothing() {
    reset();
    reset_settlements();
    let e = Env::default();
    let (held, obligation, _, _, outcome, earlier, completed) = claim_pass(&e);
    let (settled, _, _) = settlements();
    let (pool_writes, _, obligation_writes) = writes();
    cvlr_assert!(obligation_writes == 0);
    if let Err(code) = outcome {
        cvlr_assert!(code == MCError::InternalError || code == MCError::OverOrUnderflow);
    } else if settled == 0 {
        cvlr_assert!(pool_writes == 0);
        cvlr_assert!(shape(&e, &obligation) == shape(&e, &held));
        cvlr_assert!(handle(&e, &completed) == handle(&e, &earlier));
    }
}

/// **A claim pass that succeeds after settling settles once, in its own pool, and leaves the obligation as the
/// settlement left it**: the same maps and count, one pool write, to that pool, none to an obligation, and the
/// request marked done after all earlier completions, which stay as they were. The settlement's amount is never
/// negative while the fund approves nothing negative.
#[rule]
pub fn a_claim_pass_settles_exactly_the_request_it_marks_done() {
    reset();
    reset_settlements();
    let e = Env::default();
    let flag: bool = nondet();
    unsafe { FUND_APPROVES_NOTHING_NEGATIVE = flag };
    let (_, obligation, pool_address, request_id, outcome, earlier, completed) = claim_pass(&e);
    let (settled, last, left) = settlements();
    if outcome.is_err() || settled == 0 {
        return;
    }
    let (pool_writes, written, obligation_writes) = writes();
    cvlr_assert!(settled == 1);
    cvlr_assert!(last.clone().is_some_and(|(pool, _)| pool == pool_address));
    cvlr_assert!(!flag || last.is_some_and(|(_, received)| received >= 0));
    cvlr_assert!(left == Some(shape(&e, &obligation)));
    cvlr_assert!(
        obligation_writes == 0 && pool_writes == 1 && written == Some(pool_address.clone())
    );
    cvlr_assert!(completed.len() == earlier.len() + 1);
    cvlr_assert!(completed.try_get(earlier.len()) == Ok(Some((pool_address, request_id))));
    let index: u32 = nondet();
    if index < earlier.len() {
        cvlr_assert!(completed.try_get(index) == earlier.try_get(index));
    }
}

// The three liquidation entry-point rules of `liquidation_rules.rs`, restated over the armed liquidation with the
// accrual and the pool and obligation records walking two slots (`Part::arm`). Same pools, same positions, same
// assertions.

fn unit_rate_pool(e: &Env, total_borrowed: i128) -> Address {
    let price: i128 = nondet();
    cvlr_assume!(0 < price && price <= 10_000_000);
    let mut pool = crate::spec_helpers::nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.config.health_config.open_ltv_bps = 0;
    pool.config.health_config.close_ltv_bps = 8500;
    pool.token_decimals = 7;
    pool.total_j_tokens = 1_000_000;
    pool.total_d_tokens = 1_000_000;
    pool.total_borrowed = total_borrowed;
    pool.total_available = 1_000_000;
    pool.take_rate_fees_sum = 0;
    pool.last_accrual_timestamp = e.ledger().timestamp();
    crate::certora_spec::external::pin_price(e, &pool.token_address, price);
    storage::set_pool(e, &pool.pool_address, &pool);
    pool.pool_address
}

/// `liquidation_rules::seeded_share_only_liquidation` (`plain` false) and
/// `seeded_mixed_collateral_liquidation` (`plain` true).
fn seeded_liquidation(e: &Env, plain: bool) -> (ObligationKey, Address, Address, Address) {
    storage::set_min_collateral_value_cents(e, 0);
    storage::set_max_positions(e, 4);
    storage::set_insolvency_ltv_bps(e, 9_500);
    // Debt shares at 1.3 tokens in the share-only scene, as there.
    let borrow_address = unit_rate_pool(e, if plain { 1_000_000 } else { 1_300_000 });
    let collateral_address = unit_rate_pool(e, 1_000_000);
    cvlr_assume!(borrow_address != collateral_address);

    let key = ObligationKey::new(nondet_address(e));
    let (j_tokens, collateral, d_tokens): (i128, i128, i128) = (nondet(), nondet(), nondet());
    if plain {
        cvlr_assume!(0 <= j_tokens && j_tokens <= 1_000_000);
        cvlr_assume!(0 < collateral && collateral <= 1_000_000);
    } else {
        cvlr_assume!(0 < j_tokens && j_tokens <= 1_000_000);
        cvlr_assume!(collateral == 0);
    }
    cvlr_assume!(0 < d_tokens && d_tokens <= 1_000_000);
    let mut obligation = Obligation::new(e);
    obligation.deposits.set(
        collateral_address.clone(),
        DepositPosition {
            j_tokens,
            collateral,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation
        .borrows
        .set(borrow_address.clone(), BorrowPosition { d_tokens, originally_borrowed: 0 });
    obligation.positions_count = 2;
    obligation.set(e, &key);

    let liquidator = nondet_address(e);
    cvlr_assume!(liquidator != key.user);
    (key, liquidator, borrow_address, collateral_address)
}

/// The deposit the stored obligation under `key` holds in `pool`, if any.
fn held_deposit(e: &Env, key: &ObligationKey, pool: &Address) -> Option<DepositPosition> {
    Obligation::try_get(e, key).ok()?.deposits.get(pool.clone())
}

/// The borrow the stored obligation under `key` holds in `pool`, if any.
fn held_borrow(e: &Env, key: &ObligationKey, pool: &Address) -> Option<BorrowPosition> {
    Obligation::try_get(e, key).ok()?.borrows.get(pool.clone())
}

/// The supply shares of `held_deposit`, none without a deposit.
fn held_shares(e: &Env, key: &ObligationKey, pool: &Address) -> i128 {
    held_deposit(e, key, pool).map_or(0, |d| d.j_tokens)
}

fn liquidate_through_the_entry_point(
    e: &Env,
    liquidator: &Address,
    key: &ObligationKey,
    borrow_address: &Address,
    collateral_address: &Address,
) {
    let (repay_amount, demanded): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(repay_amount > 0 && repay_amount <= 1_000_000);
    cvlr_assume!(0 <= demanded && demanded <= 1_000_000);
    cvlr_assume!(
        crate::processors::process_liquidate(
            e,
            &mut crate::oracle::Prices::new(e),
            &ObligationKey::new(liquidator.clone()),
            key,
            borrow_address,
            collateral_address,
            repay_amount,
            demanded,
        )
        .is_ok()
    );
}

/// The runs a rule over `liquidate_through_the_entry_point` keeps. `Whole`, the `*_unrolled` rule, arms the
/// liquidation as the other liquidation rules do. The three parts free its repayment (`REPAYMENT_FREE`), which no
/// claim reads: the pool's cash and debt move by it together and the positions by what the position update takes.
/// They split by the supply shares the seizure takes: none, or some for a liquidator holding no stored obligation
/// before, or for one holding one. `SeizingShares` splits each shares part of the moves rule again by whether the
/// borrower's deposit position is left empty.
#[derive(Clone, Copy)]
enum Part {
    Whole,
    SeizingNoShares,
    SeizingSharesForANewLiquidator,
    SeizingSharesForAKnownLiquidator,
    SeizingShares { known: bool, whole: bool },
}

impl Part {
    fn arm(self) {
        // The armed liquidation reads the floor only for its refusal, so it is drawn (`FLOOR_DRAWN`).
        arm(CACHED_PRICES
            | FLOOR_DRAWN
            | match self {
                Part::Whole => LIQUIDATE | DEBT_WORTH,
                Part::SeizingNoShares => LIQUIDATE | REPAYMENT_FREE | NO_SHARES_SEIZED,
                Part::SeizingShares { whole: true, .. } => {
                    LIQUIDATE | REPAYMENT_FREE | SHARES_SEIZED | WHOLE_POSITION_SEIZED
                }
                Part::SeizingShares { whole: false, .. } => {
                    LIQUIDATE | REPAYMENT_FREE | SHARES_SEIZED | PART_OF_POSITION_SEIZED
                }
                _ => LIQUIDATE | REPAYMENT_FREE | SHARES_SEIZED,
            });
        // Stamped pools, the pool and obligation records walked in their first two slots.
        processor_steps::arm(ACCRUE_TWO | ACCRUE_FRESH | POOL_TWO | OBLIGATION_TWO);
    }

    /// The liquidator's stored obligation as the part takes it, read ahead of the liquidation's own read.
    fn keep(self, e: &Env, liquidator: &ObligationKey) {
        match self {
            Part::SeizingSharesForANewLiquidator | Part::SeizingShares { known: false, .. } => {
                cvlr_assume!(Obligation::try_get(e, liquidator).is_err())
            }
            Part::SeizingSharesForAKnownLiquidator | Part::SeizingShares { known: true, .. } => {
                cvlr_assume!(Obligation::try_get(e, liquidator).is_ok())
            }
            _ => {}
        }
    }

    /// `keep`, with the liquidator's shares in `pool` where a `SeizingShares` part reads them with its premise:
    /// none for a new liquidator, a known one's from the premise's own read, which the record answers alike.
    fn kept_shares(self, e: &Env, liquidator: &ObligationKey, pool: &Address) -> Option<i128> {
        match self {
            Part::SeizingShares { known: false, .. } => {
                self.keep(e, liquidator);
                Some(0)
            }
            Part::SeizingShares { known: true, .. } => match Obligation::try_get(e, liquidator) {
                Ok(stored) => Some(stored.deposits.get(pool.clone()).map_or(0, |d| d.j_tokens)),
                Err(_) => {
                    cvlr_assume!(false);
                    Some(0)
                }
            },
            _ => {
                self.keep(e, liquidator);
                None
            }
        }
    }
}

fn moves_supply_shares(part: Part) {
    reset();
    part.arm();
    let e = Env::default();
    let (key, liquidator, borrow_address, collateral_address) = seeded_liquidation(&e, false);
    let liquidator_key = ObligationKey::new(liquidator.clone());
    let kept = part.kept_shares(&e, &liquidator_key, &collateral_address);
    let supply_before = Pool::try_get(&e, &collateral_address).unwrap().total_j_tokens;
    let (borrower_before, liquidator_before) = (
        held_shares(&e, &key, &collateral_address),
        match kept {
            Some(shares) => shares,
            None => held_shares(&e, &liquidator_key, &collateral_address),
        },
    );
    liquidate_through_the_entry_point(&e, &liquidator, &key, &borrow_address, &collateral_address);
    let supply_after = Pool::try_get(&e, &collateral_address).unwrap().total_j_tokens;
    let (borrower_after, liquidator_after) = (
        held_shares(&e, &key, &collateral_address),
        held_shares(&e, &liquidator_key, &collateral_address),
    );
    cvlr_assert!(supply_after == supply_before);
    cvlr_assert!(borrower_before - borrower_after == liquidator_after - liquidator_before);
}

fn repays_debt(part: Part) {
    reset();
    part.arm();
    let e = Env::default();
    let (key, liquidator, borrow_address, collateral_address) = seeded_liquidation(&e, false);
    part.keep(&e, &ObligationKey::new(liquidator.clone()));
    let before = Pool::try_get(&e, &borrow_address).unwrap();
    let (value_before, shares_before) =
        (before.total_available + before.total_borrowed, before.total_d_tokens);
    let borrower_before = held_borrow(&e, &key, &borrow_address).map_or(0, |b| b.d_tokens);
    liquidate_through_the_entry_point(&e, &liquidator, &key, &borrow_address, &collateral_address);
    let after = Pool::try_get(&e, &borrow_address).unwrap();
    let borrower_after = held_borrow(&e, &key, &borrow_address).map_or(0, |b| b.d_tokens);
    cvlr_assert!(after.total_available + after.total_borrowed == value_before);
    cvlr_assert!(shares_before - after.total_d_tokens == borrower_before - borrower_after);
}

fn debits_collateral(part: Part) {
    reset();
    part.arm();
    let e = Env::default();
    let (key, liquidator, borrow_address, collateral_address) = seeded_liquidation(&e, true);
    part.keep(&e, &ObligationKey::new(liquidator.clone()));
    let total_before = Pool::try_get(&e, &collateral_address).unwrap().total_collateral;
    let held_before = held_deposit(&e, &key, &collateral_address).map_or(0, |d| d.collateral);
    liquidate_through_the_entry_point(&e, &liquidator, &key, &borrow_address, &collateral_address);
    let total_after = Pool::try_get(&e, &collateral_address).unwrap().total_collateral;
    let held_after = held_deposit(&e, &key, &collateral_address).map_or(0, |d| d.collateral);
    cvlr_assert!(total_before - total_after == held_before - held_after);
}

/// `liquidation_rules::a_liquidation_moves_supply_shares_without_minting_or_burning_them`, restated over the armed
/// liquidation (`Part::Whole`).
#[rule]
pub fn a_liquidation_moves_supply_shares_without_minting_or_burning_them_unrolled() {
    moves_supply_shares(Part::Whole);
}

/// Part 1 of 3 of `a_liquidation_moves_supply_shares_without_minting_or_burning_them_unrolled`: seizing no shares.
#[rule]
pub fn a_liquidation_moves_supply_shares_without_minting_or_burning_them_seizing_no_shares() {
    moves_supply_shares(Part::SeizingNoShares);
}

/// Part 2 of 3: seizing shares for a liquidator holding no stored obligation.
#[rule]
pub fn a_liquidation_moves_supply_shares_without_minting_or_burning_them_seizing_shares_for_a_new_liquidator()
 {
    moves_supply_shares(Part::SeizingSharesForANewLiquidator);
}

/// Part 3 of 3: seizing shares for a liquidator holding a stored obligation.
#[rule]
pub fn a_liquidation_moves_supply_shares_without_minting_or_burning_them_seizing_shares_for_a_known_liquidator()
 {
    moves_supply_shares(Part::SeizingSharesForAKnownLiquidator);
}

/// Part 1 of 2 of
/// `a_liquidation_moves_supply_shares_without_minting_or_burning_them_seizing_shares_for_a_new_liquidator`: the whole
/// position seized.
#[rule]
pub fn a_liquidation_moves_supply_shares_without_minting_or_burning_them_seizing_the_whole_position_for_a_new_liquidator()
 {
    moves_supply_shares(Part::SeizingShares { known: false, whole: true });
}

/// Part 2 of 2: part of the position seized.
#[rule]
pub fn a_liquidation_moves_supply_shares_without_minting_or_burning_them_seizing_part_of_the_position_for_a_new_liquidator()
 {
    moves_supply_shares(Part::SeizingShares { known: false, whole: false });
}

/// Part 1 of 2 of
/// `a_liquidation_moves_supply_shares_without_minting_or_burning_them_seizing_shares_for_a_known_liquidator`: the whole
/// position seized.
#[rule]
pub fn a_liquidation_moves_supply_shares_without_minting_or_burning_them_seizing_the_whole_position_for_a_known_liquidator()
 {
    moves_supply_shares(Part::SeizingShares { known: true, whole: true });
}

/// Part 2 of 2: part of the position seized.
#[rule]
pub fn a_liquidation_moves_supply_shares_without_minting_or_burning_them_seizing_part_of_the_position_for_a_known_liquidator()
 {
    moves_supply_shares(Part::SeizingShares { known: true, whole: false });
}

/// `liquidation_rules::a_liquidation_repays_debt_without_retiring_the_pools_value`, restated over the armed
/// liquidation (`Part::Whole`).
#[rule]
pub fn a_liquidation_repays_debt_without_retiring_the_pools_value_unrolled() {
    repays_debt(Part::Whole);
}

/// Part 1 of 3 of `a_liquidation_repays_debt_without_retiring_the_pools_value_unrolled`: seizing no shares.
#[rule]
pub fn a_liquidation_repays_debt_without_retiring_the_pools_value_seizing_no_shares() {
    repays_debt(Part::SeizingNoShares);
}

/// Part 2 of 3: seizing shares for a liquidator holding no stored obligation.
#[rule]
pub fn a_liquidation_repays_debt_without_retiring_the_pools_value_seizing_shares_for_a_new_liquidator()
 {
    repays_debt(Part::SeizingSharesForANewLiquidator);
}

/// Part 3 of 3: seizing shares for a liquidator holding a stored obligation.
#[rule]
pub fn a_liquidation_repays_debt_without_retiring_the_pools_value_seizing_shares_for_a_known_liquidator()
 {
    repays_debt(Part::SeizingSharesForAKnownLiquidator);
}

/// `liquidation_rules::a_liquidation_debits_the_collateral_pools_total`, restated over the armed liquidation
/// (`Part::Whole`).
#[rule]
pub fn a_liquidation_debits_the_collateral_pools_total_unrolled() {
    debits_collateral(Part::Whole);
}

/// Part 1 of 3 of `a_liquidation_debits_the_collateral_pools_total_unrolled`: seizing no shares.
#[rule]
pub fn a_liquidation_debits_the_collateral_pools_total_seizing_no_shares() {
    debits_collateral(Part::SeizingNoShares);
}

/// Part 2 of 3: seizing shares for a liquidator holding no stored obligation.
#[rule]
pub fn a_liquidation_debits_the_collateral_pools_total_seizing_shares_for_a_new_liquidator() {
    debits_collateral(Part::SeizingSharesForANewLiquidator);
}

/// Part 3 of 3: seizing shares for a liquidator holding a stored obligation.
#[rule]
pub fn a_liquidation_debits_the_collateral_pools_total_seizing_shares_for_a_known_liquidator() {
    debits_collateral(Part::SeizingSharesForAKnownLiquidator);
}
