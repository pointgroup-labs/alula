//! Rules of the `certora-modular` build for the money paths, the proofs of `modular_money.rs`'s facts and of
//! `shares.rs`'s modular ones, and `limit_rules.rs`'s exact brake rules by parts.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::{Address, Env};

use crate::{
    certora_spec::{
        conversion_rules::a_wide_product_divides_back,
        modular_liquidation::{self, DECIMALS_MODEL},
        modular_money::{self, is_scarcity_refusal, reset},
        processor_steps::{
            ACCRUE_FRESH, ACCRUE_ONE, BASIS, CEIL_WITHIN_THE_POOL, FEES_MEMO, J_CEIL, J_ISSUE,
            J_WORTH_CEIL, J_WORTH_COVERED, J_WORTH_FLOOR, QUOTIENT_FREE, QUOTIENT_MEMO, arm,
        },
        shares::quotient,
        spec_helpers::nondet_address,
        steps,
    },
    constants::BPS_FACTOR,
    error::MCError,
    obligation::{
        DepositPosition, Obligation, ObligationKey, original_operation_fees,
        original_withdraw_scarcity_fee_bps,
    },
    pool::Pool,
    processors::process_withdraw,
    spec_helpers::nondet_pool,
    storage,
};

/// Shares a pool has issued: `0 < shares ≤ total_shares`, `0 ≤ total_tokens`.
fn held_shares() -> (i128, i128, i128) {
    let (shares, total_shares, total_tokens): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(0 < shares && shares <= total_shares && 0 <= total_tokens);
    (shares, total_shares, total_tokens)
}

/// A positive amount priced against a pool with shares and tokens.
fn priced_amount() -> (i128, i128, i128) {
    let (tokens, total_shares, total_tokens): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(0 < tokens && 0 < total_shares && 0 < total_tokens);
    (tokens, total_shares, total_tokens)
}

/// **Held shares are worth the floor quotient** `shares · total_tokens / total_shares` wherever that product fits
/// an `i128` (`held_shares`).
#[rule]
pub fn a_held_share_count_is_worth_its_floor_quotient_where_the_product_fits() {
    reset();
    let e = Env::default();
    let (shares, total_shares, total_tokens) = held_shares();
    let exact = quotient(shares, total_tokens, total_shares, false);
    cvlr_assume!(exact.is_some());
    cvlr_assert!(
        Pool::original_tokens_from_shares_floor(&e, shares, total_shares, total_tokens)
            == Ok(exact.unwrap_or(0))
    );
}

/// **Held shares are worth the ceiling quotient** wherever the product fits an `i128`.
#[rule]
pub fn a_held_share_count_is_worth_its_ceiling_quotient_where_the_product_fits() {
    reset();
    let e = Env::default();
    let (shares, total_shares, total_tokens) = held_shares();
    let exact = quotient(shares, total_tokens, total_shares, true);
    cvlr_assume!(exact.is_some());
    cvlr_assert!(
        Pool::original_tokens_from_shares_ceil(&e, shares, total_shares, total_tokens)
            == Ok(exact.unwrap_or(0))
    );
}

/// **Held shares whose product with the tokens overflows an `i128` are worth between nothing and the whole pool**,
/// rounding either way: the crate's 256-bit fallback.
#[rule]
pub fn a_held_share_count_past_the_product_bound_is_worth_at_most_the_pool() {
    reset();
    let e = Env::default();
    let (shares, total_shares, total_tokens) = held_shares();
    cvlr_assume!(shares.checked_mul(total_tokens).is_none());
    let floor = Pool::original_tokens_from_shares_floor(&e, shares, total_shares, total_tokens);
    let ceil = Pool::original_tokens_from_shares_ceil(&e, shares, total_shares, total_tokens);
    cvlr_assert!(floor.is_ok_and(|value| 0 <= value && value <= total_tokens));
    cvlr_assert!(ceil.is_ok_and(|value| 0 <= value && value <= total_tokens));
}

/// Part 1 of 2 of `a_held_share_count_past_the_product_bound_is_worth_at_most_the_pool`: rounding down, given that
/// the wide product divides back (`a_wide_product_divides_back_to_its_other_factor`).
#[rule]
pub fn a_held_share_count_past_the_product_bound_is_worth_at_most_the_pool_rounding_down() {
    reset();
    let e = Env::default();
    let (shares, total_shares, total_tokens) = held_shares();
    cvlr_assume!(shares.checked_mul(total_tokens).is_none());
    cvlr_assume!(a_wide_product_divides_back(&e, shares, total_tokens));
    let floor = Pool::original_tokens_from_shares_floor(&e, shares, total_shares, total_tokens);
    cvlr_assert!(floor.is_ok_and(|value| 0 <= value && value <= total_tokens));
}

/// Part 2 of 2: rounding up, given the same.
#[rule]
pub fn a_held_share_count_past_the_product_bound_is_worth_at_most_the_pool_rounding_up() {
    reset();
    let e = Env::default();
    let (shares, total_shares, total_tokens) = held_shares();
    cvlr_assume!(shares.checked_mul(total_tokens).is_none());
    cvlr_assume!(a_wide_product_divides_back(&e, shares, total_tokens));
    let ceil = Pool::original_tokens_from_shares_ceil(&e, shares, total_shares, total_tokens);
    cvlr_assert!(ceil.is_ok_and(|value| 0 <= value && value <= total_tokens));
}

/// **A positive amount at positive totals buys the floor quotient** `tokens · total_shares / total_tokens` of
/// shares, and overflows exactly where that product does not fit an `i128`.
#[rule]
pub fn an_amount_buys_its_floor_quotient_of_shares_or_overflows() {
    reset();
    let (tokens, total_shares, total_tokens) = priced_amount();
    cvlr_assert!(
        Pool::original_shares_from_tokens_floor(tokens, total_shares, total_tokens)
            == quotient(total_shares, tokens, total_tokens, false).ok_or(MCError::OverOrUnderflow)
    );
}

/// **A positive amount at positive totals costs the ceiling quotient** of shares, and overflows exactly where the
/// product does not fit an `i128`.
#[rule]
pub fn an_amount_costs_its_ceiling_quotient_of_shares_or_overflows() {
    reset();
    let (tokens, total_shares, total_tokens) = priced_amount();
    cvlr_assert!(
        Pool::original_shares_from_tokens_ceil(tokens, total_shares, total_tokens)
            == quotient(total_shares, tokens, total_tokens, true).ok_or(MCError::OverOrUnderflow)
    );
}

/// **A negative amount at positive totals buys a negative floor count of shares, or overflows**: what
/// `NEGATIVE_FLOOR` lets the floor conversion answer there instead of any count.
#[rule]
pub fn a_negative_amount_buys_a_negative_floor_count_of_shares_or_overflows() {
    reset();
    let (tokens, total_shares, total_tokens): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(tokens < 0 && 0 < total_shares && 0 < total_tokens);
    let floor = Pool::original_shares_from_tokens_floor(tokens, total_shares, total_tokens);
    cvlr_assert!(
        matches!(floor, Ok(shares) if shares < 0) || floor == Err(MCError::OverOrUnderflow)
    );
}

/// **Pricing a nonzero amount against shares backed by no tokens is an overflow**, rounding either way.
#[rule]
pub fn pricing_against_shares_backed_by_nothing_is_an_overflow() {
    reset();
    let (tokens, total_shares): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(tokens != 0 && total_shares != 0);
    let floor = Pool::original_shares_from_tokens_floor(tokens, total_shares, 0);
    let ceil = Pool::original_shares_from_tokens_ceil(tokens, total_shares, 0);
    cvlr_assert!(floor == Err(MCError::OverOrUnderflow));
    cvlr_assert!(ceil == Err(MCError::OverOrUnderflow));
}

fn nondet_referrer(e: &Env) -> Option<Address> {
    nondet::<bool>().then(|| nondet_address(e))
}

fn nondet_position() -> DepositPosition {
    DepositPosition {
        j_tokens: nondet(),
        collateral: nondet(),
        originally_deposited: nondet(),
        last_scarcity_withdraw_ts: nondet(),
    }
}

/// **The scarcity fee refuses only with its three codes.**
#[rule]
pub fn the_scarcity_fee_refuses_only_with_its_codes() {
    reset();
    let e = Env::default();
    let pool = steps::any_stored_pool(&e);
    let outcome = original_withdraw_scarcity_fee_bps(&e, &pool, nondet(), &nondet_position());
    if let Err(code) = outcome {
        cvlr_assert!(is_scarcity_refusal(&code));
    }
}

/// **An empty pool charges no scarcity fee, and a zero maximum fee charges none anywhere.**
#[rule]
pub fn an_empty_pool_or_a_zero_maximum_charges_no_scarcity_fee() {
    reset();
    let e = Env::default();
    let pool = steps::any_stored_pool(&e);
    let outcome = original_withdraw_scarcity_fee_bps(&e, &pool, nondet(), &nondet_position());
    if pool.total_supply() == Ok(0) {
        cvlr_assert!(outcome == Ok(0));
    }
    if pool.config.fee_config.withdraw_max_scarcity_fee_bps == 0 {
        cvlr_assert!(outcome.unwrap_or(0) == 0);
    }
}

fn scarcity_refusal(e: &Env, pool: &Pool, decrease: i128, position: &DepositPosition) -> MCError {
    let outcome = original_withdraw_scarcity_fee_bps(e, pool, decrease, position);
    cvlr_assume!(outcome.is_err());
    outcome.err().unwrap()
}

/// **At a whole-liquidity allowance the scarcity fee is never over the limit** for a withdrawal a sane pool's
/// liquidity covers (`modular_money::covered`), the zero withdrawal included once the fee claim outgrows the cash.
#[rule]
pub fn a_whole_liquidity_allowance_is_never_over_the_limit_for_a_covered_withdrawal() {
    reset();
    let e = Env::default();
    let pool = steps::any_stored_pool(&e);
    let (decrease, position): (i128, DepositPosition) = (nondet(), nondet_position());
    cvlr_assume!(pool.config.health_config.withdraw_scarcity_limit_bps == BPS_FACTOR);
    cvlr_assume!(modular_money::covered(&pool, decrease));
    cvlr_assert!(
        scarcity_refusal(&e, &pool, decrease, &position) != MCError::WithdrawScarcityOverLimit
    );
}

/// **A cooldown of zero never holds a withdrawal back** whose stamp is not in the future.
#[rule]
pub fn a_cooldown_of_zero_never_holds_a_withdrawal_back() {
    reset();
    let e = Env::default();
    let pool = steps::any_stored_pool(&e);
    let (decrease, position): (i128, DepositPosition) = (nondet(), nondet_position());
    cvlr_assume!(pool.config.health_config.withdraw_scarcity_cooldown_s == 0);
    cvlr_assume!(position.last_scarcity_withdraw_ts <= e.ledger().timestamp());
    cvlr_assert!(
        scarcity_refusal(&e, &pool, decrease, &position) != MCError::ScarcityCooldownPeriod
    );
}

/// **The scarcity fee never overflows** for a withdrawal a sane pool's liquidity covers, at limits within the
/// whole and a stamp the cooldown can be added to.
#[rule]
pub fn the_scarcity_fee_never_overflows_on_a_covered_withdrawal() {
    reset();
    let e = Env::default();
    let pool = steps::any_stored_pool(&e);
    let (decrease, position): (i128, DepositPosition) = (nondet(), nondet_position());
    let health = &pool.config.health_config;
    cvlr_assume!(modular_money::covered(&pool, decrease));
    cvlr_assume!(0 <= health.utilization_ratio_limit_bps);
    cvlr_assume!(health.utilization_ratio_limit_bps <= BPS_FACTOR);
    cvlr_assume!(0 <= health.withdraw_scarcity_limit_bps);
    cvlr_assume!(health.withdraw_scarcity_limit_bps <= BPS_FACTOR);
    cvlr_assume!(
        position
            .last_scarcity_withdraw_ts
            .checked_add(health.withdraw_scarcity_cooldown_s)
            .is_some()
    );
    cvlr_assert!(scarcity_refusal(&e, &pool, decrease, &position) != MCError::OverOrUnderflow);
}

/// **Operation fees refuse only by overflow.**
#[rule]
pub fn operation_fees_refuse_only_by_overflow() {
    reset();
    let e = Env::default();
    let pool = steps::any_stored_pool(&e);
    let outcome =
        original_operation_fees(nondet(), nondet(), &nondet_referrer(&e), &pool.config.fee_config);
    cvlr_assert!(outcome.is_ok() || outcome.err() == Some(MCError::OverOrUnderflow));
}

/// **Operation fees are nothing at a zero rate or a zero amount.**
#[rule]
pub fn operation_fees_are_nothing_at_a_zero_rate_or_amount() {
    reset();
    let e = Env::default();
    let pool = steps::any_stored_pool(&e);
    let (amount, fee_bps): (i128, u32) = (nondet(), nondet());
    cvlr_assume!(fee_bps == 0 || amount == 0);
    let outcome =
        original_operation_fees(amount, fee_bps, &nondet_referrer(&e), &pool.config.fee_config);
    cvlr_assert!(outcome.is_ok_and(|fees| fees.fee_sum == 0 && fees.referrer_fee == 0));
}

/// **Operation fees on a non-negative amount at a rate of at most the whole are between nothing and the amount.**
#[rule]
pub fn operation_fees_within_the_whole_rate_are_at_most_the_amount() {
    reset();
    let e = Env::default();
    let pool = steps::any_stored_pool(&e);
    let (amount, fee_bps): (i128, u32) = (nondet(), nondet());
    cvlr_assume!(0 <= amount && fee_bps as i128 <= BPS_FACTOR);
    let outcome =
        original_operation_fees(amount, fee_bps, &nondet_referrer(&e), &pool.config.fee_config);
    if let Ok(fees) = outcome {
        cvlr_assert!(0 <= fees.fee_sum && fees.fee_sum <= amount);
    }
}

/// **Operation fees pay no referrer part without a referrer.**
#[rule]
pub fn operation_fees_pay_no_referrer_without_one() {
    reset();
    let e = Env::default();
    let pool = steps::any_stored_pool(&e);
    let outcome = original_operation_fees(nondet(), nondet(), &None, &pool.config.fee_config);
    if let Ok(fees) = outcome {
        cvlr_assert!(fees.referrer_fee == 0);
    }
}

// `limit_rules.rs`'s brake rules `the_withdrawal_scarcity_brake_refuses_exactly_beyond_its_allowance`,
// `the_scarcity_cooldown_refuses_exactly_a_second_dip_inside_the_window` and
// `a_withdrawal_inside_the_safe_headroom_leaves_the_cooldown_clock_alone`, by parts: what the fee answers on the pool
// and amount they seed, and that a lender's withdrawal asks it about the same amount, stamp, cash, fee claim and debt
// (the config it hands is the stored pool's, read from the code) and passes its refusal and its stamp through. The
// helpers below restate `limit_rules.rs`'s `safe_headroom`, `max_braked_withdrawal_from` and `tips_the_pool_over`.

fn brake_headroom(pool: &Pool) -> i128 {
    let limit = pool.config.health_config.utilization_ratio_limit_bps;
    let supply = pool.total_supply().unwrap();
    if pool.compute_utilization_ratio_bps().unwrap() <= limit && limit > 0 {
        supply - pool.total_borrowed.fixed_div_ceil(limit, BPS_FACTOR).unwrap()
    } else {
        0
    }
}

/// The free headroom plus the scarcity allowance, at a `brake_headroom` already evaluated.
fn brake_allowance_over(pool: &Pool, headroom: i128) -> i128 {
    let supply = pool.total_supply().unwrap();
    let at_threshold = supply - headroom - pool.total_borrowed;
    headroom
        + at_threshold
            .fixed_mul_floor(pool.config.health_config.withdraw_scarcity_limit_bps, BPS_FACTOR)
            .unwrap()
}

fn tips_the_pool_over(pool: &Pool, amount: i128) -> bool {
    let remaining = pool.total_supply().unwrap() - amount;
    let utilization = if remaining == 0 {
        0
    } else {
        pool.total_borrowed.fixed_div_ceil(remaining, BPS_FACTOR).unwrap()
    };
    utilization > pool.config.health_config.utilization_ratio_limit_bps
}

/// The scarcity-fee inputs of the pools `limit_rules.rs`'s brake rules seed, in memory: a `nondet_pool` with supply
/// shares in `0..=i64::MAX`, limits in `0..=10 000` bps, a cooldown of at most a day and a positive supply, and a
/// withdrawal in `1..=i64::MAX` its liquidity covers.
fn braked_pool(e: &Env) -> (Pool, i128) {
    let mut pool = nondet_pool(e);
    cvlr_assume!(pool.total_j_tokens >= 0 && pool.total_j_tokens <= i64::MAX as i128);
    let health = &mut pool.config.health_config;
    health.utilization_ratio_limit_bps = nondet();
    health.withdraw_scarcity_limit_bps = nondet();
    health.withdraw_scarcity_cooldown_s = nondet();
    cvlr_assume!(
        0 <= health.utilization_ratio_limit_bps && health.utilization_ratio_limit_bps <= BPS_FACTOR
    );
    cvlr_assume!(
        0 <= health.withdraw_scarcity_limit_bps && health.withdraw_scarcity_limit_bps <= BPS_FACTOR
    );
    cvlr_assume!(health.withdraw_scarcity_cooldown_s <= 24 * 60 * 60);
    cvlr_assume!(pool.total_supply().unwrap() > 0);
    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);
    cvlr_assume!(amount <= pool.total_available().unwrap());
    (pool, amount)
}

/// **The brake refuses a withdrawal over the limit exactly when it tips the pool over its utilization limit and
/// asks for more than the free headroom plus the scarcity allowance**, on the pools the brake rules seed, given the
/// three `a_braked_pools_*` bounds.
#[rule]
pub fn the_brake_refuses_over_the_limit_exactly_beyond_its_allowance() {
    reset();
    let e = Env::default();
    let (pool, amount) = braked_pool(&e);
    let headroom = brake_headroom(&pool);
    // The three `a_braked_pools_*` facts idle the code's two clamps, as for the cooldown rule below.
    cvlr_assume!(headroom >= 0);
    cvlr_assume!(pool.total_supply().unwrap() - headroom - pool.total_borrowed >= 0);
    let position = nondet_position();
    let outcome = original_withdraw_scarcity_fee_bps(&e, &pool, amount, &position);
    cvlr_assert!(
        (outcome == Err(MCError::WithdrawScarcityOverLimit))
            == (tips_the_pool_over(&pool, amount)
                && amount > brake_allowance_over(&pool, headroom))
    );
}

/// **Within the allowance the brake holds a withdrawal back exactly when it tips the pool over, dips past the
/// free headroom, and comes inside the cooldown after the position's stamp**, on the pools the brake rules
/// seed and a stamp not in the future, given the three `a_braked_pools_*` bounds.
#[rule]
pub fn the_brake_holds_back_exactly_a_dip_inside_the_cooldown() {
    reset();
    let e = Env::default();
    let (pool, amount) = braked_pool(&e);
    let headroom = brake_headroom(&pool);
    cvlr_assume!(amount <= brake_allowance_over(&pool, headroom));
    // The three `a_braked_pools_*` facts: the code's clamps take one branch.
    cvlr_assume!(headroom >= 0);
    cvlr_assume!(pool.total_supply().unwrap() - headroom - pool.total_borrowed >= 0);
    let position = nondet_position();
    let stamp = position.last_scarcity_withdraw_ts;
    cvlr_assume!(stamp <= e.ledger().timestamp());
    let cooldown = pool.config.health_config.withdraw_scarcity_cooldown_s;
    // The code answers a stamp the cooldown cannot be added to with an overflow, never the cooldown.
    let inside = stamp.checked_add(cooldown).is_some_and(|end| e.ledger().timestamp() < end);
    let outcome = original_withdraw_scarcity_fee_bps(&e, &pool, amount, &position);
    cvlr_assert!(
        (outcome == Err(MCError::ScarcityCooldownPeriod))
            == (tips_the_pool_over(&pool, amount) && amount > headroom && inside)
    );
}

// The brake's two clamps, idle on every pool the brake rules seed, stated as `modular_brake_rules.rs` states them on
// its pinned pools.

/// **On the pools the brake rules seed, the free headroom is never negative at a whole utilization limit**: the
/// debt's share of the whole is the debt, below the supply.
#[rule]
pub fn a_braked_pools_free_headroom_is_never_negative_at_a_whole_limit() {
    reset();
    let e = Env::default();
    let (pool, _) = braked_pool(&e);
    cvlr_assume!(pool.config.health_config.utilization_ratio_limit_bps == BPS_FACTOR);
    cvlr_assert!(brake_headroom(&pool) >= 0);
}

/// **On the pools the brake rules seed, the free headroom is never negative below a whole utilization limit**:
/// at a positive limit `L`, `⌈b·BPS/s⌉ ≤ L` gives `⌈b·BPS/L⌉ ≤ s`; a zero limit leaves no headroom.
#[rule]
pub fn a_braked_pools_free_headroom_is_never_negative_below_a_whole_limit() {
    reset();
    let e = Env::default();
    let (pool, _) = braked_pool(&e);
    cvlr_assume!(pool.config.health_config.utilization_ratio_limit_bps < BPS_FACTOR);
    cvlr_assert!(brake_headroom(&pool) >= 0);
}

/// **On the pools the brake rules seed, the liquidity standing at the utilization limit is never negative**: the
/// debt's ceiling share of a limit within the whole is at least the debt, and with the headroom shut the cash
/// covers the withdrawal.
#[rule]
pub fn a_braked_pools_liquidity_at_the_threshold_is_never_negative() {
    reset();
    let e = Env::default();
    let (pool, _) = braked_pool(&e);
    let headroom = brake_headroom(&pool);
    cvlr_assert!(pool.total_supply().unwrap() - headroom - pool.total_borrowed >= 0);
}

/// **A withdrawal inside the free headroom pays no scarcity fee**, on the pools the brake rules seed; its two parts
/// below imply it.
#[rule]
pub fn a_withdrawal_inside_the_free_headroom_pays_no_scarcity_fee() {
    reset();
    let e = Env::default();
    let (pool, amount) = braked_pool(&e);
    cvlr_assume!(amount <= brake_headroom(&pool));
    let outcome = original_withdraw_scarcity_fee_bps(&e, &pool, amount, &nondet_position());
    cvlr_assert!(outcome == Ok(0));
}

/// **A withdrawal inside the free headroom does not tip the pool over its utilization limit**, on the pools the
/// brake rules seed: Part 1 of 2 of `a_withdrawal_inside_the_free_headroom_pays_no_scarcity_fee`.
#[rule]
pub fn a_braked_withdrawal_inside_the_free_headroom_never_tips_the_pool() {
    reset();
    let e = Env::default();
    let (pool, amount) = braked_pool(&e);
    cvlr_assume!(amount <= brake_headroom(&pool));
    cvlr_assert!(!tips_the_pool_over(&pool, amount));
}

/// **A withdrawal that does not tip the pool over pays no scarcity fee**, on the pools the brake rules seed: Part 2
/// of 2.
#[rule]
pub fn a_braked_withdrawal_that_does_not_tip_the_pool_pays_no_scarcity_fee() {
    reset();
    let e = Env::default();
    let (pool, amount) = braked_pool(&e);
    cvlr_assume!(!tips_the_pool_over(&pool, amount));
    let outcome = original_withdraw_scarcity_fee_bps(&e, &pool, amount, &nondet_position());
    cvlr_assert!(outcome == Ok(0));
}

/// **A lender's withdrawal last asks the scarcity fee about exactly its amount, its position's stamp, its pool's
/// cash, fee claim and debt, and its pool's utilization and scarcity limits, cooldown and maximum fee, refuses over
/// the limit or in a cooldown exactly when that answer does, and on success leaves a remaining position the ledger's
/// time as its stamp for a positive fee and its old stamp otherwise**, on the seeding of `limit_rules.rs`'s brake
/// rules with the limits, cooldown, maximum fee and stamp left free and a withdrawal's steps armed (`WITHDRAW` of
/// `modular_steps_rules.rs`).
#[rule]
pub fn a_lenders_withdrawal_passes_the_scarcity_fee_through() {
    reset();
    arm(BASIS | J_CEIL | J_WORTH_CEIL | J_WORTH_FLOOR | ACCRUE_ONE | ACCRUE_FRESH);
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let mut pool = nondet_pool(&e);
    pool.token_address = pool.pool_address.clone();
    pool.last_accrual_timestamp = e.ledger().timestamp();
    cvlr_assume!(pool.total_j_tokens >= 0 && pool.total_j_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.total_d_tokens >= 0 && pool.total_d_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.total_collateral >= 0 && pool.total_collateral <= i64::MAX as i128);
    storage::set_flash_reserved(&e, &pool.pool_address, 0);
    pool.config.health_config.utilization_ratio_limit_bps = nondet();
    pool.config.health_config.withdraw_scarcity_limit_bps = nondet();
    pool.config.health_config.withdraw_scarcity_cooldown_s = nondet();
    pool.config.fee_config.withdraw_max_scarcity_fee_bps = nondet();
    pool.config.fee_config.withdraw_fee_bps = 0;
    cvlr_assume!(pool.total_supply().unwrap() > 0);
    storage::set_pool(&e, &pool.pool_address, &pool);

    let stamp: u64 = nondet();
    let j_tokens: i128 = nondet();
    cvlr_assume!(0 < j_tokens && j_tokens <= pool.total_j_tokens);
    let key = ObligationKey::new(nondet_address(&e));
    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(
        pool.pool_address.clone(),
        DepositPosition {
            j_tokens,
            collateral: 0,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: stamp,
        },
    );
    obligation.positions_count = 1;
    obligation.set(&e, &key);

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);
    cvlr_assume!(amount <= pool.compute_tokens_from_j_tokens_floor(&e, j_tokens).unwrap());
    cvlr_assume!(amount <= pool.payable_available(&e).unwrap());

    modular_money::forget_scarcity_fee(&e);
    let outcome = process_withdraw(&e, &mut prices, &key, &pool.pool_address, amount, &None);

    cvlr_assert!(modular_money::scarcity_fee_ran(&e));
    let answer = modular_money::last_scarcity_fee_bps(&e);
    let asked = modular_money::last_scarcity_question(&e);
    cvlr_assert!(asked.decrease == amount && asked.stamp == stamp);
    cvlr_assert!(asked.cash == pool.total_available);
    cvlr_assert!(asked.fees == pool.take_rate_fees_sum && asked.debt == pool.total_borrowed);
    let health = &pool.config.health_config;
    cvlr_assert!(asked.utilization_limit_bps == health.utilization_ratio_limit_bps);
    cvlr_assert!(asked.scarcity_limit_bps == health.withdraw_scarcity_limit_bps);
    cvlr_assert!(asked.cooldown_s == health.withdraw_scarcity_cooldown_s);
    cvlr_assert!(asked.max_fee_bps == pool.config.fee_config.withdraw_max_scarcity_fee_bps);
    let over = MCError::WithdrawScarcityOverLimit;
    cvlr_assert!(matches!(&outcome, Err(error) if *error == over) == (answer == Err(over)));
    let cooling = MCError::ScarcityCooldownPeriod;
    cvlr_assert!(matches!(&outcome, Err(error) if *error == cooling) == (answer == Err(cooling)));
    if outcome.is_ok() {
        let fee = answer.unwrap_or(0);
        let left = Obligation::try_get(&e, &key)
            .ok()
            .and_then(|obligation| obligation.deposits.get(pool.pool_address.clone()));
        if let Some(position) = left {
            let want = if fee > 0 { e.ledger().timestamp() } else { stamp };
            cvlr_assert!(position.last_scarcity_withdraw_ts == want);
        }
    }
}

// Original rules of the money paths, the same body after `reset`: a verdict here is a verdict on the original over
// the modular build's summaries.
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
    withdrawing_without_a_deposit_is_refused_over_modular => crate::certora_spec::exit_rules::withdrawing_without_a_deposit_is_refused,
    a_dust_deposit_is_refused_rather_than_kept_over_modular => crate::certora_spec::entry_rules::a_dust_deposit_is_refused_rather_than_kept,
    refreshing_an_obligation_never_lowers_the_share_rate_over_modular => crate::certora_spec::view_rules::refreshing_an_obligation_never_lowers_the_share_rate,
    the_two_flash_paths_agree_on_the_liquidity_gate_over_modular => crate::certora_spec::flash_loan_rules::the_two_flash_paths_agree_on_the_liquidity_gate,
}

// The same with steps armed (`processor_steps::arm`), and the health limit answering a question asked again as it
// answered it (`steps::memo_health_limit`) for a rule that reads the limit its operation reads again, at the
// modeled decimals its backing rule reads (`DECIMALS_MODEL`). A rule whose seeding stamps its one pool with this
// ledger accrues that slot alone, the accrual asserted a no-op.
const ONE_FRESH_POOL: u32 = ACCRUE_ONE | ACCRUE_FRESH;
macro_rules! over_modular_armed {
    ($($name:ident => $original:path, $steps:expr, $limit_memo:expr);* $(;)?) => {
        $(
            #[rule]
            pub fn $name() {
                reset();
                arm($steps);
                steps::memo_health_limit($limit_memo);
                if $limit_memo {
                    modular_liquidation::arm(DECIMALS_MODEL);
                }
                $original();
            }
        )*
    };
}

over_modular_armed! {
    a_capped_borrow_is_clamped_by_the_reservation_free_field_over_modular => crate::certora_spec::borrow_rules::a_capped_borrow_is_clamped_by_the_reservation_free_field, CEIL_WITHIN_THE_POOL, true;
    a_deposit_never_lowers_the_share_rate_over_modular => crate::certora_spec::entry_rules::a_deposit_never_lowers_the_share_rate, J_ISSUE, false;
    a_deposit_credits_only_the_depositor_over_modular => crate::certora_spec::entry_rules::a_deposit_credits_only_the_depositor, J_ISSUE, false;
    // Both arm the lender's withdrawal steps over its one fresh pool, as
    // `a_lenders_withdrawal_passes_the_scarcity_fee_through` does. The first also arms `J_WORTH_COVERED`: an unbounded
    // worth, which `BASIS` gives the original too, admits a negative decrease, which the summary may refuse over the
    // limit.
    the_withdrawal_scarcity_brake_never_binds_at_its_default_setting_over_modular => crate::certora_spec::limit_rules::the_withdrawal_scarcity_brake_never_binds_at_its_default_setting, BASIS | J_CEIL | J_WORTH_CEIL | J_WORTH_FLOOR | J_WORTH_COVERED | ACCRUE_ONE | ACCRUE_FRESH, false;
    a_pool_that_charges_no_scarcity_fee_never_arms_its_cooldown_over_modular => crate::certora_spec::limit_rules::a_pool_that_charges_no_scarcity_fee_never_arms_its_cooldown, BASIS | J_CEIL | J_WORTH_CEIL | J_WORTH_FLOOR | ACCRUE_ONE | ACCRUE_FRESH, false;
    a_refused_withdrawal_leaves_the_pool_untouched_over_modular => crate::certora_spec::exit_rules::a_refused_withdrawal_leaves_the_pool_untouched, ONE_FRESH_POOL, false;
    a_repayment_moves_exactly_the_debt_it_settles_over_modular => crate::certora_spec::entry_rules::a_repayment_moves_exactly_the_debt_it_settles, ONE_FRESH_POOL, false;
    an_overpaid_repayment_is_handed_back_not_kept_over_modular => crate::certora_spec::entry_rules::an_overpaid_repayment_is_handed_back_not_kept, ONE_FRESH_POOL, false;
    repaying_never_lowers_the_share_rate_over_modular => crate::certora_spec::entry_rules::repaying_never_lowers_the_share_rate, ONE_FRESH_POOL, false;
    a_simulated_withdrawal_reports_exactly_what_a_withdrawal_moves_over_modular => crate::certora_spec::entry_rules::a_simulated_withdrawal_reports_exactly_what_a_withdrawal_moves, ACCRUE_ONE, false;
    a_refused_simulation_names_the_gate_the_withdrawal_would_name_over_modular => crate::certora_spec::entry_rules::a_refused_simulation_names_the_gate_the_withdrawal_would_name, ACCRUE_ONE, false;
}

/// The simulation parts' steps: the withdrawal's worth, interest ceiling and new basis; its burn's ceiling quotient,
/// any, and its referrer-free fees, both answering a repeated question alike, so the withdrawal reuses what the
/// simulation priced; and the accrual over the lender's one pool, which may run.
const SIMULATED_PARTS: u32 =
    ACCRUE_ONE | J_WORTH_FLOOR | J_WORTH_CEIL | BASIS | QUOTIENT_MEMO | QUOTIENT_FREE | FEES_MEMO;

/// Part 1 of 2 of `a_simulated_withdrawal_reports_exactly_what_a_withdrawal_moves`, with `SIMULATED_PARTS` armed: a
/// withdrawal of the whole deposit.
#[rule]
pub fn a_simulated_withdrawal_reports_exactly_what_a_withdrawal_moves_taking_the_whole_deposit() {
    reset();
    arm(SIMULATED_PARTS);
    steps::memo_health_limit(false);
    crate::certora_spec::entry_rules::simulated_withdrawal_reports_what_it_moves(Some(true));
}

/// Part 2 of 2: a withdrawal of part of the deposit.
#[rule]
pub fn a_simulated_withdrawal_reports_exactly_what_a_withdrawal_moves_taking_part_of_the_deposit() {
    reset();
    arm(SIMULATED_PARTS);
    steps::memo_health_limit(false);
    crate::certora_spec::entry_rules::simulated_withdrawal_reports_what_it_moves(Some(false));
}
