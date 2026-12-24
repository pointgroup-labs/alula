//! The determinism facts behind `processor_steps.rs`'s memoized steps and `steps.rs`'s health-limit memo, on the
//! originals: over `free_pool`s, each step's answer is a function of its memo's key, and the health limit asked
//! again answers alike, so a memo that answers an equal question as before keeps the original's behavior. That
//! the fields `free_pool` keeps at `nondet_pool`'s change no answer is assumed, read from the code.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Env, Map};

use crate::{
    certora_spec::spec_helpers::{nondet_address, nondet_pool},
    error::MCError,
    math_utils::MathUtils,
    obligation::{DepositPosition, Obligation, compute_operation_fees},
    oracle::Prices,
    pool::Pool,
    storage,
};

/// A pool with its totals, clock, rates, decimals, bad-debt fields, health limits and fee rates free and at most one
/// referrer; its status, liquidation terms, rate model and controller, farms and beneficiaries keep `nondet_pool`'s.
fn free_pool(e: &Env) -> Pool {
    let mut pool = nondet_pool(e);
    pool.token_decimals = nondet();
    pool.total_borrowed = nondet();
    pool.total_d_tokens = nondet();
    pool.total_j_tokens = nondet();
    pool.total_available = nondet();
    pool.total_collateral = nondet();
    pool.last_accrual_timestamp = nondet();
    pool.borrow_apr_bps = nondet();
    pool.supply_apr_bps = nondet();
    pool.operation_fees_sum = nondet();
    pool.take_rate_fees_sum = nondet();
    pool.interest_rate_modifier_bps = nondet();
    pool.bad_debt_lock_d = nondet();
    pool.bad_debt_request_count = nondet();
    let health = &mut pool.config.health_config;
    health.supply_limit = nondet();
    health.utilization_ratio_limit_bps = nondet();
    health.withdraw_scarcity_limit_bps = nondet();
    health.withdraw_scarcity_cooldown_s = nondet();
    health.open_ltv_bps = nondet();
    health.close_ltv_bps = nondet();
    health.liability_factor_bps = nondet();
    let fees = &mut pool.config.fee_config;
    fees.borrow_fee_bps = nondet();
    fees.flash_loan_fee_bps = nondet();
    fees.deposit_fee_bps = nondet();
    fees.withdraw_fee_bps = nondet();
    fees.withdraw_max_scarcity_fee_bps = nondet();
    fees.add_collateral_fee_bps = nondet();
    fees.remove_collateral_fee_bps = nondet();
    fees.repay_fee_bps = nondet();
    fees.take_rate_bps = nondet();
    if nondet::<bool>() {
        let mut referrers = Map::new(e);
        referrers.set(nondet_address(e), nondet::<u32>());
        fees.referrers = Some(referrers);
    }
    pool
}

/// **A floor worth of shares is a function of the shares, their total and the supply** (`WORTH_MEMO`).
#[rule]
pub fn a_floor_worth_of_shares_is_a_function_of_its_key() {
    let e = Env::default();
    let (p, q) = (free_pool(&e), free_pool(&e));
    cvlr_assume!(p.total_j_tokens == q.total_j_tokens);
    cvlr_assume!(p.total_supply() == q.total_supply());
    let j_tokens: i128 = nondet();
    cvlr_assert!(
        p.compute_tokens_from_j_tokens_floor(&e, j_tokens)
            == q.compute_tokens_from_j_tokens_floor(&e, j_tokens)
    );
}

/// **The utilization headroom is a function of the cash, the debt, the fee claim and the limit**
/// (`HEADROOM_MEMO`).
#[rule]
pub fn the_utilization_headroom_is_a_function_of_its_key() {
    let e = Env::default();
    let (p, q) = (free_pool(&e), free_pool(&e));
    cvlr_assume!(p.total_available == q.total_available);
    cvlr_assume!(p.total_borrowed == q.total_borrowed);
    cvlr_assume!(p.take_rate_fees_sum == q.take_rate_fees_sum);
    cvlr_assume!(
        p.config.health_config.utilization_ratio_limit_bps
            == q.config.health_config.utilization_ratio_limit_bps
    );
    cvlr_assert!(
        p.compute_available_utilization_ratio_capped_borrow(&e)
            == q.compute_available_utilization_ratio_capped_borrow(&e)
    );
}

/// **Operation fees without a referrer are a function of the amount and the rate** (`FEES_MEMO`).
#[rule]
pub fn operation_fees_without_a_referrer_are_a_function_of_their_key() {
    let e = Env::default();
    let (p, q) = (free_pool(&e), free_pool(&e));
    let (amount, fee_bps): (i128, u32) = (nondet(), nondet());
    let answer = |pool: &Pool| {
        compute_operation_fees(amount, fee_bps, &None, &pool.config.fee_config)
            .map(|fees| (fees.fee_sum, fees.referrer_fee))
    };
    cvlr_assert!(answer(&p) == answer(&q));
}

/// What a share issue answers from its key alone, the amount, the share total and the supply: the original's
/// steps on those three, in its order and through its calls (`compute_shares_from_tokens_floor` inline, private).
fn share_issue_of_key(
    e: &Env,
    tokens: i128,
    total_j_tokens: i128,
    supply: Result<i128, MCError>,
) -> Result<(i128, i128), MCError> {
    use soroban_fixed_point_math::FixedPoint;
    let supply = supply?;
    let j_tokens = if tokens == 0 {
        0
    } else if total_j_tokens == 0 {
        tokens
    } else {
        total_j_tokens.fixed_div_floor(supply, tokens).map_over_or_underflow()?
    };
    let new_j_tokens = total_j_tokens.checked_add(j_tokens).map_over_or_underflow()?;
    let new_supply = supply.checked_add(tokens).map_over_or_underflow()?;
    let worth = Pool::compute_tokens_from_shares_floor(e, j_tokens, new_j_tokens, new_supply)?;
    Ok((j_tokens, worth))
}

/// **A deposit's share issue is a function of the amount, the share total and the supply** (`J_ISSUE_MEMO`): any
/// pool's answer is `share_issue_of_key` of its key, so two pools agreeing on it answer alike.
#[rule]
pub fn a_share_issue_is_a_function_of_its_key() {
    a_share_issue_is_a_function_of_its_key_on(None);
}

/// Which branch of the share issue a key takes: 0 issues nothing, refuses, or reads no supply; 1 issues the tokens
/// themselves to a pool without shares; 2 issues a nonzero floor quotient.
fn share_issue_branch(pool: &Pool, tokens: i128) -> u8 {
    use soroban_fixed_point_math::FixedPoint;
    match pool.total_supply() {
        Ok(_) if tokens != 0 && pool.total_j_tokens == 0 => 1,
        Ok(supply)
            if tokens != 0
                && pool
                    .total_j_tokens
                    .fixed_div_floor(supply, tokens)
                    .is_some_and(|shares| shares != 0) =>
        {
            2
        }
        _ => 0,
    }
}

/// `a_share_issue_is_a_function_of_its_key`, on the keys of one branch if given.
fn a_share_issue_is_a_function_of_its_key_on(branch: Option<u8>) {
    let e = Env::default();
    let p = free_pool(&e);
    let tokens: i128 = nondet();
    if let Some(branch) = branch {
        cvlr_assume!(share_issue_branch(&p, tokens) == branch);
    }
    cvlr_assert!(
        p.compute_j_tokens_from_tokens_floor(&e, tokens)
            == share_issue_of_key(&e, tokens, p.total_j_tokens, p.total_supply())
    );
}

/// What a key's share issue answers: 0 no share or a refusal, 1 shares to a pool without any, 2 shares to a pool
/// holding some.
fn share_issue_answer_kind(answer: &Result<(i128, i128), MCError>, total_j_tokens: i128) -> u8 {
    match answer {
        Ok((shares, _)) if *shares != 0 && total_j_tokens == 0 => 1,
        Ok((shares, _)) if *shares != 0 => 2,
        _ => 0,
    }
}

/// `a_share_issue_is_a_function_of_its_key`, on the keys whose answer is of one kind: kinds 0 and 2 and branch 1 of
/// `a_first_share_issue_is_a_function_of_its_key` cover every key, as a kind 1 answer reads a supply and asks a
/// nonzero amount of a pool without shares. Splitting by the compared answer keeps two quotient copies, not three.
fn a_share_issue_is_a_function_of_its_key_answering(kind: u8) {
    let e = Env::default();
    let p = free_pool(&e);
    let tokens: i128 = nondet();
    let answer = share_issue_of_key(&e, tokens, p.total_j_tokens, p.total_supply());
    cvlr_assume!(share_issue_answer_kind(&answer, p.total_j_tokens) == kind);
    cvlr_assert!(p.compute_j_tokens_from_tokens_floor(&e, tokens) == answer);
}

/// Part 1 of 3 of `a_share_issue_is_a_function_of_its_key`, split by case: an issue of no share, or a refusal.
#[rule]
pub fn a_share_issue_of_nothing_is_a_function_of_its_key() {
    a_share_issue_is_a_function_of_its_key_answering(0);
}

/// Part 2 of 3: a nonzero amount to a pool without shares, where the supply reads.
#[rule]
pub fn a_first_share_issue_is_a_function_of_its_key() {
    a_share_issue_is_a_function_of_its_key_on(Some(1));
}

/// Part 3 of 3: shares to a pool holding some.
#[rule]
pub fn a_quotient_share_issue_is_a_function_of_its_key() {
    a_share_issue_is_a_function_of_its_key_answering(2);
}

/// **An answered health limit asked again answers alike** (`steps::memo_health_limit`), for a free pool to borrow
/// from, an obligation with no borrow and at most one deposit whose pool storage may or may not hold, and a zero
/// minimum collateral value: asked on a fresh price map, then on the map the first call left, with nothing written
/// between. On `certora-oracle-model`, whose one decimals answer per run both floor reads share.
#[rule]
pub fn an_answered_health_limit_asked_again_answers_alike() {
    let e = Env::default();
    storage::set_min_collateral_value_cents(&e, 0);
    let pool = free_pool(&e);
    let mut obligation = Obligation::new(&e);
    if nondet::<bool>() {
        let position = DepositPosition {
            j_tokens: nondet(),
            collateral: nondet(),
            originally_deposited: nondet(),
            last_scarcity_withdraw_ts: nondet(),
        };
        obligation.deposits.set(nondet_address(&e), position);
    }
    let mut prices = Prices::new(&e);

    let first = obligation.compute_max_healthy_debt_added_amount(&e, &mut prices, &pool);
    cvlr_assume!(first.is_ok());
    let again = obligation.compute_max_healthy_debt_added_amount(&e, &mut prices, &pool);

    cvlr_assert!(again == first);
}
