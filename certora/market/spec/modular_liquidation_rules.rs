//! Rules of the `certora-modular` build proving facts `modular_liquidation.rs` grants: the position update's, each
//! running the kept original `Obligation::liquidation_position_update_unsummarized` on any positions, pools and
//! seizure; and the valuation and debt-worth memories', each asking its original one question twice. Then originals
//! restated over the summaries, armed as they need.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{
    certora_spec::{
        modular_liquidation::{
            CACHED_PRICES, CRITERIA_UNREACHED, DEBT_WORTH, DECIMALS_MODEL, FLOOR_DRAWN, LIQUIDATE,
            NO_DEPOSITS, POSITION_UPDATE, arm, reset_valuations,
        },
        processor_steps::{self, ACCRUE_FRESH, ACCRUE_ONE, OBLIGATION_TWO, POOL_ONE},
        spec_helpers::nondet_address,
        steps::{any_stored_pool, count_writes, reset, writes},
    },
    error::MCError,
    obligation::{BorrowPosition, DepositPosition, Obligation},
    oracle::{self, Prices},
    pool::Pool,
};

/// A position update run on anything: the positions before and after, the seizure and the demand, the
/// collateral pool's supply shares, the writes it made, and the outcome.
struct Update {
    deposit: DepositPosition,
    borrow: BorrowPosition,
    deposit_after: DepositPosition,
    borrow_after: BorrowPosition,
    sold: i128,
    demanded: i128,
    total_j_tokens: i128,
    pool_writes: u32,
    obligation_writes: u32,
    outcome: Result<(i128, i128, i128, i128), MCError>,
}

fn update(e: &Env) -> Update {
    update_with(e, nondet(), nondet())
}

/// `update` at a given liquidated amount and position debt.
fn update_with(e: &Env, liquidated: i128, position_debt: i128) -> Update {
    let (borrow_pool, collateral_pool) = (any_stored_pool(e), any_stored_pool(e));
    let deposit = DepositPosition {
        j_tokens: nondet(),
        collateral: nondet(),
        originally_deposited: nondet(),
        last_scarcity_withdraw_ts: nondet(),
    };
    let borrow = BorrowPosition { d_tokens: nondet(), originally_borrowed: nondet() };
    let (sold, demanded): (i128, i128) = (nondet(), nondet());
    let (mut deposit_after, mut borrow_after) = (deposit, borrow);
    count_writes();
    let outcome = Obligation::liquidation_position_update_unsummarized(
        e,
        &borrow_pool,
        &collateral_pool,
        &mut deposit_after,
        &mut borrow_after,
        sold,
        nondet(),
        demanded,
        liquidated,
        position_debt,
    );
    let (pool_writes, _, obligation_writes) = writes();
    Update {
        deposit,
        borrow,
        deposit_after,
        borrow_after,
        sold,
        demanded,
        total_j_tokens: collateral_pool.total_j_tokens,
        pool_writes,
        obligation_writes,
        outcome,
    }
}

/// **A liquidation's position update writes no pool and no obligation and refuses only with its own codes**: the
/// demand refusal exactly when the seizure falls short of the demand, and otherwise only `InternalError`,
/// `OverOrUnderflow` or `NonPositiveSharesAmount`.
#[rule]
pub fn the_liquidation_position_update_writes_nothing_and_refuses_only_with_its_codes() {
    reset();
    let e = Env::default();
    let update = update(&e);
    cvlr_assert!(update.pool_writes == 0 && update.obligation_writes == 0);
    if update.sold < update.demanded {
        cvlr_assert!(update.outcome == Err(MCError::LiquidationExcessiveDemandedCollateral));
    } else if let Err(code) = update.outcome {
        cvlr_assert!(
            code == MCError::InternalError
                || code == MCError::OverOrUnderflow
                || code == MCError::NonPositiveSharesAmount
        );
    }
}

/// **A liquidation's position update moves each position by exactly what it takes**, when it answers: the plain
/// collateral and the tokens it reports for the seized shares sum, wrapping, to the seizure, a positive number of debt
/// shares burns, the collateral, supply shares and debt shares each end at what they held less what was taken, never
/// below zero, and the scarcity stamp stays.
#[rule]
pub fn a_liquidation_position_update_moves_each_position_by_exactly_what_it_takes() {
    reset();
    let e = Env::default();
    let update = update(&e);
    if let Ok((plain, j_tokens, from_j_tokens, d_tokens)) = update.outcome {
        let (before, after) = (update.deposit, update.deposit_after);
        cvlr_assert!(plain.wrapping_add(from_j_tokens) == update.sold);
        cvlr_assert!(d_tokens > 0);
        cvlr_assert!(before.collateral.checked_sub(plain) == Some(after.collateral));
        cvlr_assert!(before.j_tokens.checked_sub(j_tokens) == Some(after.j_tokens));
        cvlr_assert!(after.collateral >= 0 && after.j_tokens >= 0);
        cvlr_assert!(after.last_scarcity_withdraw_ts == before.last_scarcity_withdraw_ts);
        cvlr_assert!(
            update.borrow.d_tokens.checked_sub(d_tokens) == Some(update.borrow_after.d_tokens)
        );
        cvlr_assert!(update.borrow_after.d_tokens >= 0);
    }
}

/// **A liquidation's position update takes no negative plain collateral or shares** at a demand, a position and a
/// collateral share total none of which is negative.
#[rule]
pub fn a_liquidation_position_update_takes_nothing_negative_from_a_sound_position() {
    reset();
    let e = Env::default();
    let update = update(&e);
    cvlr_assume!(update.demanded >= 0 && update.total_j_tokens >= 0);
    cvlr_assume!(update.deposit.collateral >= 0 && update.deposit.j_tokens >= 0);
    if let Ok((plain, j_tokens, _, _)) = update.outcome {
        cvlr_assert!(plain >= 0 && j_tokens >= 0);
    }
}

/// Reachability: a position update answers at a demand, a position and a collateral share total none of which is
/// negative, on a branch that reaches no summary: the plain collateral covers the seizure and the whole debt is
/// liquidated, so no share conversion runs.
#[rule]
pub fn a_liquidation_position_update_that_answers_is_reachable() {
    reset();
    let e = Env::default();
    let debt: i128 = nondet();
    let update = update_with(&e, debt, debt);
    cvlr_assume!(update.demanded >= 0 && update.total_j_tokens >= 0);
    cvlr_assume!(update.deposit.collateral >= 0 && update.deposit.j_tokens >= 0);
    cvlr_assume!(update.deposit.collateral >= update.sold);
    cvlr_satisfy!(update.outcome.is_ok());
}

/// **A valuation is a function of the price it reads, the amount and the decimals**: any two tokens served one
/// price, valued at one amount and scale, answer alike. `modular_liquidation::valuation` remembers it under a key
/// that holds no token.
#[rule]
pub fn a_valuation_answers_alike_for_one_price_amount_and_scale() {
    reset();
    let e = Env::default();
    let (token, other) = (nondet_address(&e), nondet_address(&e));
    let (price, amount, decimals): (i128, i128, u32) = (nondet(), nondet(), nondet());
    let (mut first, mut second) = (Prices::new(&e), Prices::new(&e));
    first.set(token.clone(), price);
    second.set(other.clone(), price);
    cvlr_assert!(
        oracle::get_asset_value_floor_unsummarized(&e, &mut first, amount, &token, decimals)
            == oracle::get_asset_value_floor_unsummarized(
                &e,
                &mut second,
                amount,
                &other,
                decimals
            )
    );
}

/// **A share count's ceiling worth is a function of the count and the pool's two totals**: what
/// `modular_liquidation::tokens_from_d_tokens_ceil` remembers of `Pool::compute_tokens_from_d_tokens_ceil`,
/// which asks exactly this of the debt shares.
#[rule]
pub fn a_ceiling_share_worth_answers_alike_for_one_count_and_totals() {
    reset();
    let e = Env::default();
    let (shares, total_shares, total_tokens): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assert!(
        Pool::original_tokens_from_shares_ceil(&e, shares, total_shares, total_tokens)
            == Pool::original_tokens_from_shares_ceil(&e, shares, total_shares, total_tokens)
    );
}

macro_rules! over_modular {
    ($($name:ident => $original:path, $armed:expr);* $(;)?) => {
        $(
            #[rule]
            pub fn $name() {
                reset();
                reset_valuations();
                arm($armed);
                $original();
            }
        )*
    };
}

over_modular! {
    a_liquidation_never_seizes_more_than_the_position_holds_over_modular => crate::certora_spec::liquidation_rules::a_liquidation_never_seizes_more_than_the_position_holds, DEBT_WORTH | CACHED_PRICES | POSITION_UPDATE;
    a_liquidation_debits_the_collateral_pools_total_over_modular => crate::certora_spec::liquidation_rules::a_liquidation_debits_the_collateral_pools_total, LIQUIDATE | DEBT_WORTH | CACHED_PRICES | FLOOR_DRAWN;
    a_liquidation_repays_debt_without_retiring_the_pools_value_over_modular => crate::certora_spec::liquidation_rules::a_liquidation_repays_debt_without_retiring_the_pools_value, LIQUIDATE | DEBT_WORTH | CACHED_PRICES | FLOOR_DRAWN;
    a_liquidation_moves_supply_shares_without_minting_or_burning_them_over_modular => crate::certora_spec::liquidation_rules::a_liquidation_moves_supply_shares_without_minting_or_burning_them, LIQUIDATE | DEBT_WORTH | CACHED_PRICES | FLOOR_DRAWN;
    a_stranger_cannot_cover_a_position_that_still_holds_collateral_over_modular => crate::certora_spec::bad_debt_rules::a_stranger_cannot_cover_a_position_that_still_holds_collateral, DEBT_WORTH;
}

// The same over a borrower with no deposits and one pool stamped with this ledger, armed as the single-borrow cover
// arms them: the two criteria on an obligation they assert holds no deposits (`NO_DEPOSITS`), at the modeled
// decimals its facts and the original's build both read (`DECIMALS_MODEL`), and the accrual pass over that pool
// alone, asserted stamped.
macro_rules! over_modular_one_fresh_borrow {
    ($($name:ident => $original:path, $armed:expr);* $(;)?) => {
        $(
            #[rule]
            pub fn $name() {
                reset();
                reset_valuations();
                arm($armed | NO_DEPOSITS | DECIMALS_MODEL);
                processor_steps::arm(ACCRUE_ONE | ACCRUE_FRESH);
                $original();
            }
        )*
    };
}

over_modular_one_fresh_borrow! {
    the_open_request_gate_answers_only_for_the_request_map_over_modular => crate::certora_spec::bad_debt_rules::the_open_request_gate_answers_only_for_the_request_map, CACHED_PRICES;
    the_open_request_gate_refuses_a_borrower_with_a_request_over_modular => crate::certora_spec::bad_debt_rules::the_open_request_gate_refuses_a_borrower_with_a_request, CACHED_PRICES;
    the_open_request_gate_passes_a_borrower_without_a_request_over_modular => crate::certora_spec::bad_debt_rules::the_open_request_gate_passes_a_borrower_without_a_request, CACHED_PRICES;
}

// The same over one recorded pool stamped with this ledger, its accrual pass asserted so (`ACCRUE_ONE |
// ACCRUE_FRESH`), as each original seeds it.
macro_rules! over_modular_one_fresh_pool {
    ($($name:ident => $original:path, $armed:expr);* $(;)?) => {
        $(
            #[rule]
            pub fn $name() {
                reset();
                reset_valuations();
                arm($armed);
                processor_steps::arm(ACCRUE_ONE | ACCRUE_FRESH);
                $original();
            }
        )*
    };
}

over_modular_one_fresh_pool! {
    the_bad_debt_lock_clears_exactly_when_the_last_request_is_settled_over_modular => crate::certora_spec::bad_debt_rules::the_bad_debt_lock_clears_exactly_when_the_last_request_is_settled, DEBT_WORTH;
    a_settled_cover_never_credits_more_than_the_debt_over_modular => crate::certora_spec::bad_debt_rules::a_settled_cover_never_credits_more_than_the_debt, DEBT_WORTH;
    a_settlement_never_raises_the_pool_debt_over_modular => crate::certora_spec::bad_debt_rules::a_settlement_never_raises_the_pool_debt, DEBT_WORTH;
    a_cover_is_refused_on_an_obligation_with_no_borrow_over_modular => crate::certora_spec::bad_debt_rules::a_cover_is_refused_on_an_obligation_with_no_borrow, CRITERIA_UNREACHED;
}

// The settlement rules the same way, the pool record walked in its first slot and the obligation record in its first
// two only (`POOL_ONE | OBLIGATION_TWO`, asserted: a second pool or a third obligation fails the rule).
macro_rules! over_modular_one_fresh_pool_one_obligation {
    ($($name:ident => $original:path, $armed:expr);* $(;)?) => {
        $(
            #[rule]
            pub fn $name() {
                reset();
                reset_valuations();
                arm($armed);
                processor_steps::arm(ACCRUE_ONE | ACCRUE_FRESH | POOL_ONE | OBLIGATION_TWO);
                $original();
            }
        )*
    };
}

over_modular_one_fresh_pool_one_obligation! {
    the_bad_debt_lock_clears_exactly_when_the_last_request_is_settled_when_it_settles_over_modular => crate::certora_spec::bad_debt_rules::the_bad_debt_lock_clears_exactly_when_the_last_request_is_settled_when_it_settles, DEBT_WORTH;
    the_bad_debt_lock_clears_exactly_when_the_last_request_is_settled_when_it_stays_open_over_modular => crate::certora_spec::bad_debt_rules::the_bad_debt_lock_clears_exactly_when_the_last_request_is_settled_when_it_stays_open, DEBT_WORTH;
    a_settled_cover_never_credits_more_than_the_debt_when_its_request_settles_over_modular => crate::certora_spec::bad_debt_rules::a_settled_cover_never_credits_more_than_the_debt_when_its_request_settles, DEBT_WORTH;
    a_settled_cover_never_credits_more_than_the_debt_when_its_request_stays_open_over_modular => crate::certora_spec::bad_debt_rules::a_settled_cover_never_credits_more_than_the_debt_when_its_request_stays_open, DEBT_WORTH;
    a_settlement_never_raises_the_pool_debt_when_its_request_settles_over_modular => crate::certora_spec::bad_debt_rules::a_settlement_never_raises_the_pool_debt_when_its_request_settles, DEBT_WORTH;
    a_settlement_never_raises_the_pool_debt_when_its_request_stays_open_over_modular => crate::certora_spec::bad_debt_rules::a_settlement_never_raises_the_pool_debt_when_its_request_stays_open, DEBT_WORTH;
}

// The two issuing covers the same way as the single-borrow cover arms them, the pool record walked in its first
// slot and the obligation record in its first two only (`POOL_ONE | OBLIGATION_TWO`, asserted so).
macro_rules! over_modular_one_fresh_borrow_one_obligation {
    ($($name:ident => $original:path, $armed:expr);* $(;)?) => {
        $(
            #[rule]
            pub fn $name() {
                reset();
                reset_valuations();
                arm($armed | NO_DEPOSITS | DECIMALS_MODEL);
                processor_steps::arm(ACCRUE_ONE | ACCRUE_FRESH | POOL_ONE | OBLIGATION_TWO);
                $original();
            }
        )*
    };
}

over_modular_one_fresh_borrow_one_obligation! {
    a_recorded_cover_writes_off_nothing_and_only_shuts_the_pool_over_modular => crate::certora_spec::bad_debt_rules::a_recorded_cover_writes_off_nothing_and_only_shuts_the_pool, DEBT_WORTH | CACHED_PRICES;
    an_issued_cover_shuts_the_pool_without_repricing_a_share_over_modular => crate::certora_spec::bad_debt_rules::an_issued_cover_shuts_the_pool_without_repricing_a_share, DEBT_WORTH | CACHED_PRICES;
}
