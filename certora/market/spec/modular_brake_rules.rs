//! The facts `modular_brake.rs` grants, over every input the scarcity fee reads under `pinned_premise`, on the
//! `limit_rules.rs` terms it evaluates and on the original fee's answers; the four tipping facts `BRAKE_EXACT` needs
//! are stated given the terms' two bounds and are unproved. Then the referrer-free operation fees' equal answers
//! behind `modular_fee_record.rs`, and `entry_rules.rs`'s simulation rule over the modular build with the record armed.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::Env;

use crate::{
    certora_spec::{
        limit_rules::{safe_headroom, tips_the_pool_over},
        modular_brake::pinned_premise,
        modular_fee_record::forget_fee_records,
        modular_money::reset,
        processor_steps::{FEES_RECORDED, arm},
        summaries::any_pool,
    },
    constants::BPS_FACTOR,
    error::MCError,
    obligation::{DepositPosition, original_operation_fees, original_withdraw_scarcity_fee_bps},
    pool::Pool,
    spec_helpers::nondet_pool,
};

/// A withdrawal with every input the fee reads drawn.
fn drawn(e: &Env) -> (Pool, i128, DepositPosition) {
    let mut pool = nondet_pool(e);
    let health = &mut pool.config.health_config;
    health.utilization_ratio_limit_bps = nondet();
    health.withdraw_scarcity_limit_bps = nondet();
    health.withdraw_scarcity_cooldown_s = nondet();
    pool.config.fee_config.withdraw_max_scarcity_fee_bps = nondet();
    let position = DepositPosition {
        j_tokens: nondet(),
        collateral: nondet(),
        originally_deposited: nondet(),
        last_scarcity_withdraw_ts: nondet(),
    };
    (pool, nondet(), position)
}

/// A pinned withdrawal, with every input the fee reads drawn.
fn pinned(e: &Env) -> (Pool, i128, DepositPosition) {
    let (pool, decrease, position) = drawn(e);
    cvlr_assume!(pinned_premise(&pool, decrease));
    (pool, decrease, position)
}

/// Whether the position's cooldown still runs: never once its end overflows, where the brake overflows instead.
fn inside_the_window(e: &Env, pool: &Pool, position: &DepositPosition) -> bool {
    position
        .last_scarcity_withdraw_ts
        .checked_add(pool.config.health_config.withdraw_scarcity_cooldown_s)
        .is_some_and(|end| e.ledger().timestamp() < end)
}

fn supply(pool: &Pool) -> i128 {
    pool.total_supply().unwrap()
}

fn at_threshold(pool: &Pool) -> i128 {
    supply(pool) - safe_headroom(pool) - pool.total_borrowed
}

/// The free headroom is never negative: a ratio within the limit keeps the debt's ceiling share of the limit
/// within the supply.
fn the_headroom_is_not_negative(pool: &Pool) -> bool {
    safe_headroom(pool) >= 0
}

/// The liquidity standing at the limit is never negative: the debt's ceiling share of a limit within the whole
/// is at least the debt, and with the headroom shut the cash covers the withdrawal.
fn the_threshold_is_backed(pool: &Pool) -> bool {
    at_threshold(pool) >= 0
}

/// **The brake's terms are defined on a pinned withdrawal**: none of the helpers the summary evaluates there
/// fails, so the summary drops no answer.
#[rule]
pub fn the_brake_terms_are_defined_on_a_pinned_withdrawal() {
    let e = Env::default();
    let (pool, decrease, _) = pinned(&e);
    let limit = pool.config.health_config.utilization_ratio_limit_bps;
    let supply = pool.total_supply();
    cvlr_assert!(supply.is_ok());
    let supply = supply.unwrap_or(0);
    let ratio = pool.compute_utilization_ratio_bps();
    cvlr_assert!(ratio.is_ok());
    let open = ratio.unwrap_or(0) <= limit && limit > 0;
    let share = pool.total_borrowed.fixed_div_ceil(limit, BPS_FACTOR);
    cvlr_assert!(!open || share.is_some());
    let headroom = if open { supply - share.unwrap_or(0) } else { 0 };
    let allowed = (supply - headroom - pool.total_borrowed)
        .fixed_mul_floor(pool.config.health_config.withdraw_scarcity_limit_bps, BPS_FACTOR);
    cvlr_assert!(allowed.is_some());
    let remaining = supply - decrease;
    cvlr_assert!(remaining >= 0);
    cvlr_assert!(
        remaining == 0 || pool.total_borrowed.fixed_div_ceil(remaining, BPS_FACTOR).is_some()
    );
}

/// **At a whole utilization limit the free headroom is never negative** on a pinned withdrawal's pool: the
/// debt's share of the whole is the debt, which the cash leaves below the supply.
#[rule]
pub fn the_free_headroom_is_never_negative_at_a_whole_limit() {
    let e = Env::default();
    let (pool, _, _) = pinned(&e);
    cvlr_assume!(pool.config.health_config.utilization_ratio_limit_bps == BPS_FACTOR);
    cvlr_assert!(the_headroom_is_not_negative(&pool));
}

/// **Below a whole utilization limit the free headroom is never negative** on a pinned withdrawal's pool.
#[rule]
pub fn the_free_headroom_is_never_negative_below_a_whole_limit() {
    let e = Env::default();
    let (pool, _, _) = pinned(&e);
    cvlr_assume!(pool.config.health_config.utilization_ratio_limit_bps < BPS_FACTOR);
    cvlr_assert!(the_headroom_is_not_negative(&pool));
}

/// **The liquidity standing at the utilization limit is never negative** on a pinned withdrawal's pool.
#[rule]
pub fn the_liquidity_at_the_threshold_is_never_negative_on_a_pinned_withdrawal() {
    let e = Env::default();
    let (pool, _, _) = pinned(&e);
    cvlr_assert!(the_threshold_is_backed(&pool));
}

/// **A pinned withdrawal inside the free headroom never tips the pool over its utilization limit.**
#[rule]
pub fn a_withdrawal_inside_the_free_headroom_never_tips_the_pool() {
    let e = Env::default();
    let (pool, decrease, _) = pinned(&e);
    cvlr_assume!(decrease <= safe_headroom(&pool));
    cvlr_assert!(!tips_the_pool_over(&pool, decrease));
}

/// **A pinned withdrawal that does not tip the pool over pays no scarcity fee.**
#[rule]
pub fn a_pinned_withdrawal_that_does_not_tip_the_pool_pays_no_scarcity_fee() {
    let e = Env::default();
    let (pool, decrease, position) = pinned(&e);
    cvlr_assume!(!tips_the_pool_over(&pool, decrease));
    cvlr_assert!(original_withdraw_scarcity_fee_bps(&e, &pool, decrease, &position) == Ok(0));
}

/// A pinned withdrawal that tips the pool over, its free headroom and the liquidity at the threshold not negative
/// (`the_free_headroom_is_never_negative_*`, `the_liquidity_at_the_threshold_*`), with its pool's `safe_headroom` and
/// `max_braked_withdrawal`, each evaluated once.
fn pinned_tipping(e: &Env) -> (Pool, i128, DepositPosition, i128, i128) {
    let (pool, decrease, position) = pinned(e);
    let headroom = safe_headroom(&pool);
    let at_threshold = supply(&pool) - headroom - pool.total_borrowed;
    cvlr_assume!(headroom >= 0);
    cvlr_assume!(at_threshold >= 0);
    cvlr_assume!(tips_the_pool_over(&pool, decrease));
    let max_braked_withdrawal = headroom
        + at_threshold
            .fixed_mul_floor(pool.config.health_config.withdraw_scarcity_limit_bps, BPS_FACTOR)
            .unwrap();
    (pool, decrease, position, headroom, max_braked_withdrawal)
}

/// **A pinned withdrawal that tips the pool over and asks past the allowance is refused over the limit**, given
/// the two bounds above for its pool.
#[rule]
pub fn a_pinned_withdrawal_tipping_past_the_allowance_is_over_the_limit() {
    let e = Env::default();
    let (pool, decrease, position, _, max_braked_withdrawal) = pinned_tipping(&e);
    cvlr_assume!(decrease > max_braked_withdrawal);
    let outcome = original_withdraw_scarcity_fee_bps(&e, &pool, decrease, &position);
    cvlr_assert!(outcome == Err(MCError::WithdrawScarcityOverLimit));
}

/// **A pinned withdrawal that tips the pool over within the allowance is never refused over the limit**, given
/// the two bounds above for its pool. With `a_pinned_withdrawal_that_does_not_tip_the_pool_pays_no_scarcity_fee`
/// and the rule above: refused over the limit exactly when it tips the pool over past the allowance.
#[rule]
pub fn a_pinned_withdrawal_tipping_within_the_allowance_is_not_over_the_limit() {
    let e = Env::default();
    let (pool, decrease, position, _, max_braked_withdrawal) = pinned_tipping(&e);
    cvlr_assume!(decrease <= max_braked_withdrawal);
    let outcome = original_withdraw_scarcity_fee_bps(&e, &pool, decrease, &position);
    cvlr_assert!(outcome != Err(MCError::WithdrawScarcityOverLimit));
}

/// **A pinned withdrawal that tips the pool over within the allowance and dips past the free headroom inside the
/// position's cooldown is held back**, given the two bounds above for its pool.
#[rule]
pub fn a_pinned_dip_inside_the_window_is_held_back() {
    let e = Env::default();
    let (pool, decrease, position, safe_headroom, max_braked_withdrawal) = pinned_tipping(&e);
    cvlr_assume!(decrease <= max_braked_withdrawal);
    cvlr_assume!(decrease > safe_headroom && inside_the_window(&e, &pool, &position));
    let outcome = original_withdraw_scarcity_fee_bps(&e, &pool, decrease, &position);
    cvlr_assert!(outcome == Err(MCError::ScarcityCooldownPeriod));
}

/// **A pinned withdrawal that tips the pool over within the allowance but is no dip inside the window is not held
/// back**, given the two bounds above for its pool. With the rule above: within the allowance, held back exactly
/// for a dip past the free headroom inside the cooldown.
#[rule]
pub fn a_pinned_withdrawal_that_is_no_dip_inside_the_window_is_not_held_back() {
    let e = Env::default();
    let (pool, decrease, position, safe_headroom, max_braked_withdrawal) = pinned_tipping(&e);
    cvlr_assume!(decrease <= max_braked_withdrawal);
    cvlr_assume!(!(decrease > safe_headroom && inside_the_window(&e, &pool, &position)));
    let outcome = original_withdraw_scarcity_fee_bps(&e, &pool, decrease, &position);
    cvlr_assert!(outcome != Err(MCError::ScarcityCooldownPeriod));
}

/// **Operation fees without a referrer answer an equal amount and rate equally**, for any amount and rate, under any
/// two fee configs (`summaries::any_pool`'s).
#[rule]
pub fn operation_fees_without_a_referrer_answer_an_equal_question_equally() {
    let e = Env::default();
    let (pool, other) = (any_pool(&e), any_pool(&e));
    let (amount, fee_bps): (i128, u32) = (nondet(), nondet());
    let fees = |config| {
        original_operation_fees(amount, fee_bps, &None, config)
            .map(|fees| (fees.fee_sum, fees.referrer_fee))
    };
    cvlr_assert!(fees(&pool.config.fee_config) == fees(&other.config.fee_config));
}

// `entry_rules.rs`'s simulation rule, the same body after `reset`, with the referrer-free operation fees answering a
// repeat of their last question as they answered it (`modular_fee_record.rs`), from a record cleared first.
macro_rules! over_modular_with_fees_recorded {
    ($($name:ident => $original:path),* $(,)?) => {
        $(
            #[rule]
            pub fn $name() {
                reset();
                arm(FEES_RECORDED);
                forget_fee_records(&Env::default());
                $original();
            }
        )*
    };
}

over_modular_with_fees_recorded! {
    a_simulated_withdrawal_reports_exactly_what_a_withdrawal_moves_with_fees_recorded_over_modular => crate::certora_spec::entry_rules::a_simulated_withdrawal_reports_exactly_what_a_withdrawal_moves,
}
