//! The `certora-modular` build's summaries of the money paths' arithmetic steps: the withdrawal scarcity fee
//! and the operation fees. Withdraw, borrow and repay run their own code over them and over the share conversions of
//! `shares.rs`, exact only where that module says; each fact a summary grants is proved in `modular_money_rules.rs`,
//! except the brake's (`modular_brake.rs`) and the fee record's (`modular_fee_record.rs`).

use cvlr::{asserts::*, nondet::*};
use soroban_sdk::{Address, Env, Symbol, symbol_short};

use crate::{
    certora_spec::{
        modular_brake, modular_fee_record as fee_record,
        processor_steps::{BRAKE_EXACT, BRAKE_PINNED, FEES_RECORDED, armed},
        shares::SHARES_BOUND,
        steps,
    },
    constants::BPS_FACTOR,
    error::MCError,
    obligation::{DepositPosition, OperationFees},
    pool::{Pool, PoolFeeConfig},
};

// The scarcity fee's last question and answer, for the rule that passes it through, in temporary storage, which
// the host models as a map.
const ASKED_DECREASE: Symbol = symbol_short!("sf_dec");
const ASKED_STAMP: Symbol = symbol_short!("sf_stamp");
const ASKED_CASH: Symbol = symbol_short!("sf_cash");
const ASKED_FEES: Symbol = symbol_short!("sf_fees");
const ASKED_DEBT: Symbol = symbol_short!("sf_debt");
const ASKED_UTILIZATION_LIMIT: Symbol = symbol_short!("sf_ulim");
const ASKED_SCARCITY_LIMIT: Symbol = symbol_short!("sf_slim");
const ASKED_COOLDOWN: Symbol = symbol_short!("sf_cool");
const ASKED_MAX_FEE: Symbol = symbol_short!("sf_maxf");
const ANSWER_KIND: Symbol = symbol_short!("sf_kind");
const ANSWER_FEE: Symbol = symbol_short!("sf_fee");

/// `steps::reset`.
pub fn reset() {
    steps::reset();
}

/// A pool whose debt and cash lie in `[0, i64::MAX]`, whose share totals lie in `[0, SHARES_BOUND]`, and whose fee
/// claim is not negative.
pub fn sane(pool: &Pool) -> bool {
    0 <= pool.total_borrowed
        && pool.total_borrowed <= i64::MAX as i128
        && 0 <= pool.total_available
        && pool.total_available <= i64::MAX as i128
        && 0 <= pool.take_rate_fees_sum
        && 0 <= pool.total_j_tokens
        && pool.total_j_tokens <= SHARES_BOUND
        && 0 <= pool.total_d_tokens
        && pool.total_d_tokens <= SHARES_BOUND
}

/// Every code the scarcity fee refuses with.
pub fn is_scarcity_refusal(code: &MCError) -> bool {
    matches!(
        code,
        MCError::WithdrawScarcityOverLimit
            | MCError::ScarcityCooldownPeriod
            | MCError::OverOrUnderflow
    )
}

/// `compute_operation_fees`: nothing at a zero rate or amount; otherwise an overflow, or fees whose sum lies in
/// `0..=amount` for a non-negative amount at a rate of at most `BPS_FACTOR`, and whose referrer part is zero without a
/// referrer (the `operation_fees_*` rules of `modular_money_rules.rs`). A rule that arms `FEES_RECORDED` gets the
/// last referrer-free answer again for an equal question (`modular_fee_record.rs`).
pub fn operation_fees(
    original_amount: i128,
    fee_bps: u32,
    referrer: &Option<Address>,
    _pool_fee_config: &PoolFeeConfig,
) -> Result<OperationFees, MCError> {
    // Ahead of the refusal, as in the original: a zero rate or amount is never refused.
    if fee_bps == 0 || original_amount == 0 {
        return Ok(OperationFees { fee_sum: 0, referrer_fee: 0 });
    }
    if referrer.is_none() && armed(FEES_RECORDED) {
        let e = Env::default();
        if let Some(answer) = fee_record::recorded_operation_fees(&e, original_amount, fee_bps) {
            return answer
                .map(|fee_sum| OperationFees { fee_sum, referrer_fee: 0 })
                .ok_or(MCError::OverOrUnderflow);
        }
        let answer = any_operation_fees(original_amount, fee_bps, referrer);
        let fee_sum = answer.as_ref().ok().map(|fees| fees.fee_sum);
        fee_record::record_operation_fees(&e, original_amount, fee_bps, fee_sum);
        return answer;
    }
    any_operation_fees(original_amount, fee_bps, referrer)
}

fn any_operation_fees(
    original_amount: i128,
    fee_bps: u32,
    referrer: &Option<Address>,
) -> Result<OperationFees, MCError> {
    if nondet::<bool>() {
        return Err(MCError::OverOrUnderflow);
    }
    let fees = OperationFees { fee_sum: nondet(), referrer_fee: nondet() };
    if 0 <= original_amount && fee_bps as i128 <= BPS_FACTOR {
        cvlr_assume!(0 <= fees.fee_sum && fees.fee_sum <= original_amount);
    }
    if referrer.is_none() {
        cvlr_assume!(fees.referrer_fee == 0);
    }
    Ok(fees)
}

/// `compute_withdraw_scarcity_fee_bps`: zero for an empty pool, never more than zero at a zero maximum fee
/// (`an_empty_pool_or_a_zero_maximum_charges_no_scarcity_fee`); zero for a rule that arms `BRAKE_PINNED` where
/// `modular_brake.rs` finds the withdrawal charges nothing; with `BRAKE_EXACT` also, where it finds the withdrawal tips
/// the pool over, the refusal `Terms::tipping_refusal` names, else an overflow or a fee; otherwise one of its three
/// refusals (`the_scarcity_fee_refuses_only_with_its_codes`) or any fee. Each refusal has a case it is never raised in
/// (`may_refuse_with`). Records the question and the answer for `last_scarcity_question` and `last_scarcity_fee_bps`.
pub fn withdraw_scarcity_fee_bps(
    e: &Env,
    pool: &Pool,
    deposit_decrease: i128,
    deposit_position: &DepositPosition,
) -> Result<u32, MCError> {
    let (kind, fee) = encoded(any_scarcity_answer(e, pool, deposit_decrease, deposit_position));
    let record = e.storage().temporary();
    record.set(&ASKED_DECREASE, &deposit_decrease);
    record.set(&ASKED_STAMP, &deposit_position.last_scarcity_withdraw_ts);
    record.set(&ASKED_CASH, &pool.total_available);
    record.set(&ASKED_FEES, &pool.take_rate_fees_sum);
    record.set(&ASKED_DEBT, &pool.total_borrowed);
    let health = &pool.config.health_config;
    record.set(&ASKED_UTILIZATION_LIMIT, &health.utilization_ratio_limit_bps);
    record.set(&ASKED_SCARCITY_LIMIT, &health.withdraw_scarcity_limit_bps);
    record.set(&ASKED_COOLDOWN, &health.withdraw_scarcity_cooldown_s);
    record.set(&ASKED_MAX_FEE, &pool.config.fee_config.withdraw_max_scarcity_fee_bps);
    record.set(&ANSWER_FEE, &fee);
    record.set(&ANSWER_KIND, &kind);
    decoded(kind, fee)
}

/// Forgets the scarcity fee's last answer: the prover's initial storage is arbitrary.
pub fn forget_scarcity_fee(e: &Env) {
    e.storage().temporary().remove(&ANSWER_KIND);
}

/// Whether the scarcity fee ran since `forget_scarcity_fee`.
pub fn scarcity_fee_ran(e: &Env) -> bool {
    e.storage().temporary().has(&ANSWER_KIND)
}

/// What the scarcity fee was last asked: the decrease, the position's stamp, the pool's cash, fee bucket and debt,
/// and the pool config the brake reads.
pub struct ScarcityQuestion {
    pub decrease: i128,
    pub stamp: u64,
    pub cash: i128,
    pub fees: i128,
    pub debt: i128,
    pub utilization_limit_bps: i128,
    pub scarcity_limit_bps: i128,
    pub cooldown_s: u64,
    pub max_fee_bps: u32,
}

/// The scarcity fee's last question, once it ran.
pub fn last_scarcity_question(e: &Env) -> ScarcityQuestion {
    let record = e.storage().temporary();
    ScarcityQuestion {
        decrease: record.get(&ASKED_DECREASE).unwrap_or(0),
        stamp: record.get(&ASKED_STAMP).unwrap_or(0),
        cash: record.get(&ASKED_CASH).unwrap_or(0),
        fees: record.get(&ASKED_FEES).unwrap_or(0),
        debt: record.get(&ASKED_DEBT).unwrap_or(0),
        utilization_limit_bps: record.get(&ASKED_UTILIZATION_LIMIT).unwrap_or(0),
        scarcity_limit_bps: record.get(&ASKED_SCARCITY_LIMIT).unwrap_or(0),
        cooldown_s: record.get(&ASKED_COOLDOWN).unwrap_or(0),
        max_fee_bps: record.get(&ASKED_MAX_FEE).unwrap_or(0),
    }
}

/// What the scarcity fee answered last, once it ran.
pub fn last_scarcity_fee_bps(e: &Env) -> Result<u32, MCError> {
    let record = e.storage().temporary();
    decoded(record.get(&ANSWER_KIND).unwrap_or(3), record.get(&ANSWER_FEE).unwrap_or(0))
}

/// A withdrawal the liquidity of a sane pool covers.
pub fn covered(pool: &Pool, deposit_decrease: i128) -> bool {
    sane(pool)
        && 0 <= deposit_decrease
        && pool.total_available().is_ok_and(|available| deposit_decrease <= available)
}

/// Whether the scarcity fee may refuse with `code`: never over the limit at a whole-liquidity allowance for a
/// covered withdrawal (`a_whole_liquidity_allowance_is_never_over_the_limit_for_a_covered_withdrawal`), never in a
/// cooldown of zero for a stamp not in the future (`a_cooldown_of_zero_never_holds_a_withdrawal_back`), never by
/// overflow for a covered withdrawal at limits within the whole and a stamp the cooldown can be added to
/// (`the_scarcity_fee_never_overflows_on_a_covered_withdrawal`).
pub fn may_refuse_with(
    e: &Env,
    pool: &Pool,
    deposit_decrease: i128,
    deposit_position: &DepositPosition,
    code: &MCError,
) -> bool {
    let health = &pool.config.health_config;
    let stamp = deposit_position.last_scarcity_withdraw_ts;
    match code {
        MCError::WithdrawScarcityOverLimit => {
            !(health.withdraw_scarcity_limit_bps == BPS_FACTOR && covered(pool, deposit_decrease))
        }
        MCError::ScarcityCooldownPeriod => {
            !(health.withdraw_scarcity_cooldown_s == 0 && stamp <= e.ledger().timestamp())
        }
        _ => {
            !(covered(pool, deposit_decrease)
                && 0 <= health.utilization_ratio_limit_bps
                && health.utilization_ratio_limit_bps <= BPS_FACTOR
                && 0 <= health.withdraw_scarcity_limit_bps
                && health.withdraw_scarcity_limit_bps <= BPS_FACTOR
                && stamp.checked_add(health.withdraw_scarcity_cooldown_s).is_some())
        }
    }
}

fn encoded(answer: Result<u32, MCError>) -> (u32, u32) {
    match answer {
        Ok(fee) => (0, fee),
        Err(MCError::WithdrawScarcityOverLimit) => (1, 0),
        Err(MCError::ScarcityCooldownPeriod) => (2, 0),
        Err(_) => (3, 0),
    }
}

fn decoded(kind: u32, fee: u32) -> Result<u32, MCError> {
    match kind {
        0 => Ok(fee),
        1 => Err(MCError::WithdrawScarcityOverLimit),
        2 => Err(MCError::ScarcityCooldownPeriod),
        _ => Err(MCError::OverOrUnderflow),
    }
}

fn any_scarcity_answer(
    e: &Env,
    pool: &Pool,
    deposit_decrease: i128,
    deposit_position: &DepositPosition,
) -> Result<u32, MCError> {
    let supply = pool.total_supply()?;
    if supply == 0 {
        return Ok(0);
    }
    if (armed(BRAKE_PINNED) || armed(BRAKE_EXACT))
        && modular_brake::pinned_premise(pool, deposit_decrease)
    {
        let terms = modular_brake::Terms::of(pool, deposit_decrease);
        if armed(BRAKE_PINNED) && terms.charges_nothing(deposit_decrease) {
            return Ok(0);
        }
        if armed(BRAKE_EXACT) && terms.tips_when_pinned() {
            if let Some(code) = terms.tipping_refusal(e, pool, deposit_decrease, deposit_position) {
                return Err(code);
            }
            // Neither refusal code: the original's other answers are an overflow or a fee.
            if nondet::<bool>() {
                let code = MCError::OverOrUnderflow;
                cvlr_assume!(may_refuse_with(e, pool, deposit_decrease, deposit_position, &code));
                return Err(code);
            }
            let fee: u32 = nondet();
            cvlr_assume!(pool.config.fee_config.withdraw_max_scarcity_fee_bps != 0 || fee == 0);
            return Ok(fee);
        }
    }
    if nondet::<bool>() {
        let code = match nondet::<u8>() {
            0 => MCError::WithdrawScarcityOverLimit,
            1 => MCError::ScarcityCooldownPeriod,
            _ => MCError::OverOrUnderflow,
        };
        cvlr_assume!(may_refuse_with(e, pool, deposit_decrease, deposit_position, &code));
        return Err(code);
    }
    let fee: u32 = nondet();
    cvlr_assume!(pool.config.fee_config.withdraw_max_scarcity_fee_bps != 0 || fee == 0);
    Ok(fee)
}
