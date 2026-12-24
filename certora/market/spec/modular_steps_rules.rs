//! Facts of `processor_steps.rs`'s armed steps, each on its original, and exit, borrow and deposit rules restated
//! over the modular build with the steps they need armed, or split into parts.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{
    certora_spec::{
        borrow_rules, deposit_read_rules, exit_rules,
        flash_borrow_rules::raw_pool_entry,
        modular_liquidation::{self, CACHED_PRICES, DEBT_WORTH},
        modular_money::reset,
        processor_steps::{
            ACCRUE_FRESH, ACCRUE_ONE, ACCRUE_THREE, ACCRUE_TWO, BASIS, BORROW, D_CEIL, FEES_MEMO,
            J_CEIL, J_CEIL_COVERS, J_ISSUE_MEMO, J_WORTH_CEIL, J_WORTH_COVERED, J_WORTH_FLOOR,
            OBLIGATION_TWO, POOL_TWO, RECORDED_READS, UR_CAP, arm, covered_by_the_shares,
            covers_the_tokens, covers_the_tokens_premise, is_borrow_refusal,
            within_the_cash_and_the_headroom, within_the_shares,
        },
        spec_helpers::nondet_address,
        steps,
    },
    error::MCError,
    obligation::Obligation,
    storage::{self, DataKey, MarketStatus},
};

/// **A ceiling share count reads the supply first, buys nothing for nothing and the tokens themselves while no
/// share exists, and otherwise refuses only by overflow.**
#[rule]
pub fn a_ceiling_share_count_keeps_its_zero_cases_and_refuses_only_by_overflow() {
    reset();
    let e = Env::default();
    let pool = steps::any_stored_pool(&e);
    let tokens: i128 = nondet();
    let outcome = pool.compute_j_tokens_from_tokens_ceil_unsummarized(tokens);
    match pool.total_supply() {
        Err(_) => cvlr_assert!(outcome == Err(MCError::OverOrUnderflow)),
        Ok(_) if tokens == 0 => cvlr_assert!(outcome == Ok(0)),
        Ok(_) if pool.total_j_tokens == 0 => cvlr_assert!(outcome == Ok(tokens)),
        Ok(_) => cvlr_assert!(matches!(outcome, Ok(_) | Err(MCError::OverOrUnderflow))),
    }
}

/// **A ceiling share count is at least one share** for a positive amount, share total and supply within the bounds of
/// `covers_the_tokens_premise`.
#[rule]
pub fn a_ceiling_share_count_is_at_least_one_share_for_a_positive_amount() {
    reset();
    let e = Env::default();
    let pool = steps::any_stored_pool(&e);
    let tokens: i128 = nondet();
    let supply = pool.total_supply().unwrap_or(-1);
    cvlr_assume!(covers_the_tokens_premise(tokens, pool.total_j_tokens, supply));
    if let Ok(shares) = pool.compute_j_tokens_from_tokens_ceil_unsummarized(tokens) {
        cvlr_assert!(1 <= shares);
    }
}

/// **A ceiling share count is worth at least the tokens it is issued for**: at least one share, and
/// `shares · supply ≥ tokens · total_shares`, under `covers_the_tokens_premise`.
#[rule]
pub fn a_ceiling_share_count_is_worth_at_least_its_tokens() {
    reset();
    let e = Env::default();
    let pool = steps::any_stored_pool(&e);
    let tokens: i128 = nondet();
    let supply = pool.total_supply().unwrap_or(-1);
    cvlr_assume!(covers_the_tokens_premise(tokens, pool.total_j_tokens, supply));
    if let Ok(shares) = pool.compute_j_tokens_from_tokens_ceil_unsummarized(tokens) {
        cvlr_assert!(covers_the_tokens(shares, tokens, pool.total_j_tokens, supply));
    }
}

/// **A floor worth of shares reads the supply first, is nothing for no shares, refuses more than the total with
/// `InternalError` and otherwise answers.**
#[rule]
pub fn a_floor_worth_of_shares_keeps_its_cases() {
    reset();
    let e = Env::default();
    let pool = steps::any_stored_pool(&e);
    let j_tokens: i128 = nondet();
    let outcome = pool.compute_tokens_from_j_tokens_floor_unsummarized(&e, j_tokens);
    match pool.total_supply() {
        Err(_) => cvlr_assert!(outcome == Err(MCError::OverOrUnderflow)),
        Ok(_) if j_tokens == 0 => cvlr_assert!(outcome == Ok(0)),
        Ok(_) if pool.total_j_tokens < j_tokens => {
            cvlr_assert!(outcome == Err(MCError::InternalError))
        }
        Ok(_) => cvlr_assert!(outcome.is_ok()),
    }
}

/// **A floor worth of shares is between nothing and the supply and covered by the shares**
/// (`worth · total_shares ≤ j_tokens · supply`), under `within_the_shares`.
#[rule]
pub fn a_floor_worth_of_shares_is_covered_by_them() {
    reset();
    let e = Env::default();
    let pool = steps::any_stored_pool(&e);
    let j_tokens: i128 = nondet();
    let supply = pool.total_supply().unwrap_or(-1);
    cvlr_assume!(within_the_shares(j_tokens, pool.total_j_tokens, supply));
    if let Ok(worth) = pool.compute_tokens_from_j_tokens_floor_unsummarized(&e, j_tokens) {
        cvlr_assert!(covered_by_the_shares(worth, j_tokens, pool.total_j_tokens, supply));
    }
}

/// **A ceiling worth of shares refuses only by overflow or with `InternalError`.**
#[rule]
pub fn a_ceiling_worth_of_shares_refuses_only_by_overflow_or_an_internal_error() {
    reset();
    let e = Env::default();
    let pool = steps::any_stored_pool(&e);
    let outcome = pool.compute_tokens_from_j_tokens_ceil_unsummarized(&e, nondet());
    cvlr_assert!(matches!(
        outcome,
        Ok(_) | Err(MCError::OverOrUnderflow) | Err(MCError::InternalError)
    ));
}

/// **A debt share conversion refuses only by overflow or with `InternalError`.**
#[rule]
pub fn a_debt_share_conversion_refuses_only_by_overflow_or_an_internal_error() {
    reset();
    let e = Env::default();
    let pool = steps::any_stored_pool(&e);
    let outcome = pool.compute_d_tokens_from_tokens_ceil_unsummarized(&e, nondet());
    cvlr_assert!(matches!(
        outcome,
        Ok(_) | Err(MCError::OverOrUnderflow) | Err(MCError::InternalError)
    ));
}

/// **The utilization-capped borrow amount refuses only by overflow.**
#[rule]
pub fn the_utilization_capped_borrow_refuses_only_by_overflow() {
    reset();
    let e = Env::default();
    let pool = steps::any_stored_pool(&e);
    let outcome = pool.compute_available_utilization_ratio_capped_borrow_unsummarized(&e);
    cvlr_assert!(matches!(outcome, Ok(_) | Err(MCError::OverOrUnderflow)));
}

fn any_referrer(e: &Env) -> Option<soroban_sdk::Address> {
    nondet::<bool>().then(|| nondet_address(e))
}

/// **A borrow refuses only with its codes**: its health limit's, the borrow gates', a position's, a conversion's
/// and an overflow, over the debt conversion and the utilization headroom as their steps and the health limit as
/// `steps::health_limit`.
#[rule]
pub fn a_borrow_refuses_only_with_its_codes() {
    reset();
    arm(D_CEIL | UR_CAP);
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = steps::any_stored_pool(&e);
    let mut obligation = steps::any_stored_obligation(&e);
    let outcome =
        obligation.borrow_unsummarized(&e, &mut prices, &pool, nondet(), &any_referrer(&e));
    if let Err(code) = outcome {
        cvlr_assert!(is_borrow_refusal(&code));
    }
}

/// **A borrow takes no more than the pool's reducible cash and its utilization headroom, each where it reads**,
/// over the debt conversion and the headroom as their steps, the headroom answering a pool as it answered it before,
/// and its one price read cache-first (`CACHED_PRICES`): the claim reads no price.
#[rule]
pub fn a_borrow_takes_no_more_than_the_reducible_cash_and_the_headroom() {
    reset();
    arm(D_CEIL | UR_CAP);
    modular_liquidation::arm(CACHED_PRICES);
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = steps::any_stored_pool(&e);
    let mut obligation = steps::any_stored_obligation(&e);
    let outcome =
        obligation.borrow_unsummarized(&e, &mut prices, &pool, nondet(), &any_referrer(&e));
    if let Ok(result) = outcome {
        cvlr_assert!(within_the_cash_and_the_headroom(&e, &pool, result.borrower_new_debt));
    }
}

/// Steps a withdrawal arms: the position's worth, the burn's share count, the interest's ceiling worth, read only to
/// refuse on, and the new basis the position keeps.
const WITHDRAW_STEPS: u32 = J_WORTH_FLOOR | J_CEIL | J_WORTH_CEIL | BASIS;
/// Those, and the accrual over the one pool a lender's withdrawal rule records, stamped with this ledger.
const WITHDRAW: u32 = WITHDRAW_STEPS | ACCRUE_ONE | ACCRUE_FRESH;
/// Steps a borrow gate arms: the obligation's borrow, the utilization headroom, and the accrual over the two
/// pools it records, each stamped with this ledger.
const BORROW_GATE: u32 = BORROW | UR_CAP | ACCRUE_TWO | ACCRUE_FRESH;
/// Its headroom and accrual without the armed borrow, for a rule refused for want of headroom: the armed borrow may
/// answer a debt of nothing, which the code refuses.
const BORROW_HEADROOM: u32 = UR_CAP | ACCRUE_TWO | ACCRUE_FRESH;
/// Steps a simulation arms: the withdrawal's, and the accrual over the one pool its lender holds, which may run.
/// Its rules assert on the supply side, the stamp and the stored position, which no conversion's answer moves.
const SIMULATE: u32 = WITHDRAW_STEPS | ACCRUE_ONE;

// Original rules of the money paths, the same body after `reset` with the steps they need armed: a verdict here is a
// verdict on the original over the modular build's summaries and those steps.
macro_rules! over_modular {
    ($($name:ident => $original:path, $steps:expr);* $(;)?) => {
        $(
            #[rule]
            pub fn $name() {
                reset();
                arm($steps);
                $original();
            }
        )*
    };
}

over_modular! {
    withdrawing_more_than_the_pool_can_pay_is_refused_over_modular => crate::certora_spec::exit_rules::withdrawing_more_than_the_pool_can_pay_is_refused, WITHDRAW;
    a_withdrawal_that_would_burn_no_shares_is_refused_over_modular => crate::certora_spec::exit_rules::a_withdrawal_that_would_burn_no_shares_is_refused, WITHDRAW;
    a_withdrawal_debits_only_the_withdrawer_over_modular => crate::certora_spec::exit_rules::a_withdrawal_debits_only_the_withdrawer, WITHDRAW;
    a_withdrawal_never_lowers_the_share_rate_over_modular => crate::certora_spec::exit_rules::a_withdrawal_never_lowers_the_share_rate, WITHDRAW | J_WORTH_COVERED | J_CEIL_COVERS;
    a_withdrawal_burns_no_fewer_shares_than_its_decrease_costs_over_modular => crate::certora_spec::share_price_rules::a_withdrawal_burns_no_fewer_shares_than_its_decrease_costs, WITHDRAW_STEPS | J_WORTH_COVERED | J_CEIL_COVERS;
    a_simulation_moves_only_the_accrual_over_modular => crate::certora_spec::entry_rules::a_simulation_moves_only_the_accrual, SIMULATE;
    a_simulation_moves_no_supply_side_total_over_modular => crate::certora_spec::entry_rules::a_simulation_moves_no_supply_side_total, SIMULATE;
    a_successful_simulation_leaves_the_pool_accrued_to_now_over_modular => crate::certora_spec::entry_rules::a_successful_simulation_leaves_the_pool_accrued_to_now, SIMULATE;
    simulating_a_withdrawal_moves_no_position_over_modular => crate::certora_spec::view_rules::simulating_a_withdrawal_moves_no_position, SIMULATE;
    borrowing_is_refused_on_a_market_that_is_not_active_over_modular => crate::certora_spec::borrow_rules::borrowing_is_refused_on_a_market_that_is_not_active, BORROW_GATE;
    borrowing_against_no_obligation_is_refused_over_modular => crate::certora_spec::borrow_rules::borrowing_against_no_obligation_is_refused, BORROW | UR_CAP;
    borrowing_in_a_pool_the_obligation_supplied_is_refused_over_modular => crate::certora_spec::borrow_rules::borrowing_in_a_pool_the_obligation_supplied_is_refused, BORROW_GATE;
    borrowing_is_refused_when_the_pool_forbids_borrowing_over_modular => crate::certora_spec::borrow_rules::borrowing_is_refused_when_the_pool_forbids_borrowing, BORROW_GATE;
    a_borrow_never_dips_into_the_flash_reservation_over_modular => crate::certora_spec::borrow_rules::a_borrow_never_dips_into_the_flash_reservation, BORROW_GATE;
    a_borrow_from_an_over_cash_pool_is_refused_over_modular => crate::certora_spec::borrow_rules::a_borrow_from_an_over_cash_pool_is_refused, BORROW_HEADROOM;
    the_supply_cap_counts_a_deposit_against_the_pool_it_read_over_modular => crate::certora_spec::deposit_read_rules::the_supply_cap_counts_a_deposit_against_the_pool_it_read, 0;
}

// The same, every price read cache-first (`CACHED_PRICES`).
macro_rules! over_modular_cached {
    ($($name:ident => $original:path, $steps:expr);* $(;)?) => {
        $(
            #[rule]
            pub fn $name() {
                reset();
                arm($steps);
                modular_liquidation::arm(CACHED_PRICES);
                $original();
            }
        )*
    };
}

over_modular_cached! {
    a_pool_lending_to_an_obligation_refuses_its_deposits_whatever_pool_it_read_over_modular => crate::certora_spec::deposit_read_rules::a_pool_lending_to_an_obligation_refuses_its_deposits_whatever_pool_it_read, 0;
}

// The rules about the health limits of positions, whose sums take their terms (`health_terms.rs`).
macro_rules! over_modular_with_health_terms {
    ($($name:ident => $original:path, $steps:expr);* $(;)?) => {
        $(
            #[rule]
            pub fn $name() {
                reset();
                arm($steps);
                crate::certora_spec::health_terms::arm(true);
                $original();
            }
        )*
    };
}

over_modular_with_health_terms! {
    withdrawing_against_an_underwater_position_is_refused_over_modular => crate::certora_spec::exit_rules::withdrawing_against_an_underwater_position_is_refused, WITHDRAW_STEPS | J_WORTH_COVERED | ACCRUE_TWO | ACCRUE_FRESH;
    removing_collateral_against_an_underwater_position_removes_nothing_over_modular => crate::certora_spec::exit_rules::removing_collateral_against_an_underwater_position_removes_nothing, ACCRUE_TWO | ACCRUE_FRESH;
    removing_more_collateral_than_is_held_is_capped_even_with_a_borrow_over_modular => crate::certora_spec::exit_rules::removing_more_collateral_than_is_held_is_capped_even_with_a_borrow, ACCRUE_THREE | ACCRUE_FRESH;
    borrowing_against_a_supply_only_position_is_refused_over_modular => crate::certora_spec::borrow_rules::borrowing_against_a_supply_only_position_is_refused, D_CEIL | UR_CAP | ACCRUE_TWO | ACCRUE_FRESH;
}

/// The underwater withdrawal parts' steps: those of its `_over_modular` form, plus the pool and obligation records
/// walked in their first two slots and every pool read answered by the record, each asserted.
const UNDERWATER_WITHDRAWAL: u32 = WITHDRAW_STEPS
    | J_WORTH_COVERED
    | ACCRUE_TWO
    | ACCRUE_FRESH
    | POOL_TWO
    | OBLIGATION_TWO
    | RECORDED_READS;

/// `withdrawing_against_an_underwater_position_is_refused` on its positions owing debt shares exactly when
/// `owes_debt_shares`, its health sums taking their terms and its debt worth without the quotient (`DEBT_WORTH`).
fn an_underwater_withdrawal_owing(owes_debt_shares: bool) {
    reset();
    arm(UNDERWATER_WITHDRAWAL);
    modular_liquidation::arm(DEBT_WORTH);
    crate::certora_spec::health_terms::arm(true);
    exit_rules::underwater_withdrawal_is_refused(Some(owes_debt_shares));
}

/// **A withdrawal against an underwater position owing no debt share is refused**: Part 1 of 2 of
/// `withdrawing_against_an_underwater_position_is_refused`. The rule draws its debt shares at least zero, so with
/// Part 2 this is exactly the rule.
#[rule]
pub fn withdrawing_against_an_underwater_position_owing_no_debt_share_is_refused() {
    an_underwater_withdrawal_owing(false);
}

/// **A withdrawal against an underwater position owing debt shares is refused**: Part 2 of 2.
#[rule]
pub fn withdrawing_against_an_underwater_position_owing_debt_shares_is_refused() {
    an_underwater_withdrawal_owing(true);
}

/// **A borrow on a `BorrowFrozen` market is refused for the market**: Part 1 of 2 of
/// `borrowing_is_refused_on_a_market_that_is_not_active`, its frozen branch.
#[rule]
pub fn borrowing_on_a_frozen_market_is_refused_for_it() {
    reset();
    arm(BORROW_GATE);
    cvlr_assert!(borrow_rules::a_borrow_refused_for_the_market(true));
}

/// **A borrow on an `Active` market is not refused for the market**: Part 2 of 2, its active branch.
#[rule]
pub fn borrowing_on_an_active_market_is_not_refused_for_it() {
    reset();
    arm(BORROW_GATE);
    cvlr_assert!(!borrow_rules::a_borrow_refused_for_the_market(false));
}

/// **A withdrawal from a position holding no shares is refused as burning none**: Part 1 of 2 of
/// `a_withdrawal_that_would_burn_no_shares_is_refused`, on its positions without shares.
#[rule]
pub fn a_withdrawal_from_a_position_without_shares_is_refused_as_burning_none() {
    reset();
    arm(WITHDRAW);
    cvlr_assert!(exit_rules::a_burn_free_withdrawal_is_refused_for_it(false));
}

/// **A withdrawal from a position holding shares is never refused as burning none and, when it succeeds on worthless
/// shares, burns them whole and keeps the pool's cash**: Part 2 of 2, on its positions with shares.
#[rule]
pub fn a_withdrawal_burning_shares_is_never_refused_as_burning_none() {
    reset();
    arm(WITHDRAW);
    cvlr_assert!(exit_rules::a_burn_free_withdrawal_is_refused_for_it(true));
}

/// **A deposit too small to buy a share is refused with that code**: Part 1 of 2 of
/// `a_deposit_buying_no_share_is_refused_and_writes_no_pool`, its first assertion, the operation fees and the share
/// issue answering the rule's questions as they answered the deposit's.
#[rule]
pub fn a_deposit_buying_no_share_is_refused_with_its_code() {
    reset();
    arm(FEES_MEMO | J_ISSUE_MEMO);
    let e = Env::default();
    storage::set_market_status(&e, &MarketStatus::Active);
    let pool_address = nondet_address(&e);
    let stored: u32 = nondet();
    e.storage().persistent().set(&DataKey::Pool(pool_address.clone()), &stored);

    let amount = deposit_read_rules::helpers::amount();
    let outcome = deposit_read_rules::helpers::deposit(
        &e,
        &deposit_read_rules::helpers::fresh_key(&e),
        &pool_address,
        amount,
    );
    let pool = deposit_read_rules::helpers::the_open_pool_read(&e);
    cvlr_assume!(pool.pool_address == pool_address);
    cvlr_assume!(pool.config.health_config.supply_limit == 0);
    cvlr_assume!(matches!(
        Obligation::new(&e).deposit(&e, &pool, amount, &None),
        Err(MCError::NonPositiveSharesAmount)
    ));

    cvlr_assert!(deposit_read_rules::helpers::refused_with(
        &outcome,
        MCError::NonPositiveSharesAmount
    ));
}

/// **A deposit refused for buying no share leaves its pool's stored entry as it was**: Part 2 of 2, its second
/// assertion, assuming the first (`a_deposit_buying_no_share_is_refused_with_its_code`). Every pool write on this
/// build is the record's `set_pool`, which leaves a fresh vector in the raw entry, and the deposit runs no step that
/// drops a write (only the obligation's accrual does), so an entry still holding its seeded value was not written.
#[rule]
pub fn a_deposit_refused_for_buying_no_share_writes_no_pool() {
    reset();
    let e = Env::default();
    storage::set_market_status(&e, &MarketStatus::Active);
    let pool_address = nondet_address(&e);
    let stored: u32 = nondet();
    e.storage().persistent().set(&DataKey::Pool(pool_address.clone()), &stored);
    let before = raw_pool_entry(&e, &pool_address);

    let amount = deposit_read_rules::helpers::amount();
    let outcome = deposit_read_rules::helpers::deposit(
        &e,
        &deposit_read_rules::helpers::fresh_key(&e),
        &pool_address,
        amount,
    );
    let pool = deposit_read_rules::helpers::the_open_pool_read(&e);
    cvlr_assume!(pool.pool_address == pool_address);
    cvlr_assume!(pool.config.health_config.supply_limit == 0);
    cvlr_assume!(matches!(
        Obligation::new(&e).deposit(&e, &pool, amount, &None),
        Err(MCError::NonPositiveSharesAmount)
    ));
    cvlr_assume!(deposit_read_rules::helpers::refused_with(
        &outcome,
        MCError::NonPositiveSharesAmount
    ));

    cvlr_assert!(raw_pool_entry(&e, &pool_address) == before);
}
