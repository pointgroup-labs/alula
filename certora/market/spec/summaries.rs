//! Prover summaries for the `certora-summaries` build; the steps builds take only `pool_accrue_interest`. Each
//! stands in for a function the rules using it only pass through, and keeps every fact those rules read; its doc
//! says where each fact is proved on the original.

use cvlr::{asserts::*, nondet::*};
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::{Address, BytesN, Env, I256, Map, String as SorobanString, TryFromVal, Val};

use crate::{
    accrual::AccrualModel,
    certora_spec::i256_model::pieces,
    constants::{BPS_FACTOR, MAX_IR_MODIFIER, MIN_IR_MODIFIER, SCALED_FIXED_POINT_DENOMINATOR},
    error::MCError,
    interest_rate_model::{InterestRateModel, kinked::KinkedIRConfig},
    math_utils::MathUtils,
    pool::{Pool, PoolConfig, PoolFeeConfig, PoolHealthConfig, PoolStatus},
    spec_helpers::nondet_address,
    storage::DataKey,
};

/// `Pool::accrue_interest`: `InternalError` behind the stamp and no change at it; past it, one of three codes, or
/// debt grown by any amount, non-negative from a non-negative debt, the take-rate bucket by exactly its share, the
/// clock at now, a modifier inside its band kept there, both rates any value, and nothing else moved. Each fact is a
/// rule of `summary_rules.rs`. On the steps builds, armed by `arm_accrual_rates`, the modifier and both rates also
/// keep the facts of `accrual_rates`.
pub fn pool_accrue_interest(pool: &mut Pool, e: &Env) -> Result<(), MCError> {
    let now = e.ledger().timestamp();
    if now < pool.last_accrual_timestamp {
        return Err(MCError::InternalError);
    }
    if stamped(pool, now) {
        return Ok(());
    }
    // Every caller propagates a failure with `?` and drops the pool, so a failure need not say what it
    // wrote; past the stamp these three codes are all the original can return.
    if nondet::<bool>() {
        return Err(match nondet::<u8>() {
            0 => MCError::InvalidInputAmount,
            1 => MCError::InvalidLoanPoolConfig,
            _ => MCError::OverOrUnderflow,
        });
    }

    let accrued: i128 = nondet();
    if pool.total_borrowed >= 0 {
        cvlr_assume!(accrued >= 0);
    }
    let total_borrowed = pool.total_borrowed.checked_add(accrued).map_over_or_underflow()?;
    let take_rate_part = accrued
        .fixed_mul_floor(pool.config.fee_config.take_rate_bps as i128, BPS_FACTOR)
        .map_over_or_underflow()?;
    let take_rate_fees_sum =
        pool.take_rate_fees_sum.checked_add(take_rate_part).map_over_or_underflow()?;

    let in_band = |m: i128| MIN_IR_MODIFIER <= m && m <= MAX_IR_MODIFIER;
    let modifier: i128 = nondet();
    if in_band(pool.interest_rate_modifier_bps) {
        cvlr_assume!(in_band(modifier));
    }
    let (borrow_apr, supply_apr): (i128, i128) = (nondet(), nondet());
    #[cfg(feature = "certora-steps")]
    if unsafe { core::ptr::read_volatile(core::ptr::addr_of!(ACCRUAL_RATES)) } {
        accrual_rates(pool, modifier, borrow_apr, supply_apr);
    }

    pool.total_borrowed = total_borrowed;
    pool.take_rate_fees_sum = take_rate_fees_sum;
    pool.borrow_apr_bps = borrow_apr;
    pool.supply_apr_bps = supply_apr;
    pool.last_accrual_timestamp = now;
    pool.interest_rate_modifier_bps = modifier;
    Ok(())
}

// Armed by the rules that read these facts and disarmed by `steps::reset`: the facts read the utilization, a
// division other rules need not carry. A stray arm only adds proved facts.
#[cfg(feature = "certora-steps")]
static mut ACCRUAL_RATES: bool = false;

/// Whether the steps builds' accrual summary keeps the facts of `accrual_rates` for the rule that runs next.
#[cfg(feature = "certora-steps")]
pub fn arm_accrual_rates(armed: bool) {
    unsafe { core::ptr::write_volatile(core::ptr::addr_of_mut!(ACCRUAL_RATES), armed) };
}

/// At the utilization the pool reads before accruing, a modifier inside its band moves with the error, up at
/// or above the target and down below it (`a_pool_accrual_moves_an_in_band_modifier_with_the_utilization_error`).
/// The borrow rate is at least zero; at a utilization and take rate within 100 %, the lent share fits and the
/// supply rate lies between nothing and both that share and the borrow rate. The accrual stores what `supply_apr`
/// answers (`a_pool_accrual_stores_a_non_negative_borrow_rate_and_the_supply_rate_it_asks_for`), which keeps
/// these bounds (`the_supply_rate_is_between_nothing_and_the_borrow_rate`,
/// `the_supply_rate_never_exceeds_the_borrow_rate_it_is_given`).
#[cfg(feature = "certora-steps")]
fn accrual_rates(pool: &Pool, modifier: i128, borrow_apr: i128, supply_apr: i128) {
    cvlr_assume!(borrow_apr >= 0);
    let Ok(utilization) = pool.compute_utilization_ratio_bps() else {
        return;
    };
    let was = pool.interest_rate_modifier_bps;
    if MIN_IR_MODIFIER <= was && was <= MAX_IR_MODIFIER {
        if utilization >= pool.config.target_utilization_ratio_bps {
            cvlr_assume!(modifier >= was);
        } else {
            cvlr_assume!(modifier <= was);
        }
    }
    if 0 <= utilization
        && utilization <= BPS_FACTOR
        && pool.config.fee_config.take_rate_bps as i128 <= BPS_FACTOR
    {
        cvlr_assume!(borrow_apr.fixed_mul_floor(utilization, BPS_FACTOR).is_some_and(
            |lent_share| 0 <= supply_apr && supply_apr <= lent_share && supply_apr <= borrow_apr
        ));
    }
}

/// Set by a rule that reads nothing of `bin_pow`'s steps: each step is then any value with no facts and
/// no reads, which is sound whatever this holds — fewer facts only widen the summary.
pub static mut STEP_WITHOUT_FACTS: bool = false;

/// `math_utils::i256_fixed_mul_floor`, `bin_pow`'s step: any value, except that at the one scale
/// `bin_pow` is called with, a non-negative operand scaled by at least one comes back no smaller, one of
/// at least one stays at least one, and by exactly one comes back unchanged (`summary_rules.rs`).
/// Compared by pieces: one new object per step.
pub fn i256_fixed_mul_floor(e: &Env, x: &I256, y: &I256, denominator: &I256) -> I256 {
    let scaled: (i64, u64, u64, u64) = (nondet(), nondet(), nondet(), nondet());
    if unsafe { STEP_WITHOUT_FACTS } {
        return I256::from_parts(e, scaled.0, scaled.1, scaled.2, scaled.3);
    }
    let (x_, y_) = (pieces(e, x), pieces(e, y));
    if pieces(e, denominator) == (0, 0, 0, SCALED_FIXED_POINT_DENOMINATOR as u64) {
        if y_ >= pieces(e, denominator) && x_ >= (0, 0, 0, 0) {
            cvlr_assume!(scaled >= x_);
        }
        // Implied by the fact above, but local: `bin_pow`'s loop then needs no chain of steps back to
        // its seed to know an operand is still at least one.
        if y_ >= pieces(e, denominator) && x_ >= pieces(e, denominator) {
            cvlr_assume!(scaled >= pieces(e, denominator));
        }
        if y_ == pieces(e, denominator) {
            cvlr_assume!(scaled == x_);
        }
    }
    I256::from_parts(e, scaled.0, scaled.1, scaled.2, scaled.3)
}

/// What the last successful `compound_debt` call was asked and answered: debt, multiplier, new debt. Written by the
/// summary only; a rule reading it clears it first.
pub static mut COMPOUND_DEBT: Option<(i128, i128, i128)> = None;

/// `interest_rate::compound_debt`: an overflow, or any debt; from a non-negative debt and a multiplier of at least
/// one, it is no smaller (`summary_rules.rs`) and follows the multipliers' order against the last successful call
/// on the same debt at a multiplier of at least one (`compounding_by_a_larger_multiplier_never_charges_less`).
/// Records each successful call.
pub fn compound_debt(
    e: &Env,
    total_borrowed: i128,
    accrual_multiplier: i128,
) -> Result<i128, MCError> {
    let _ = e;
    if nondet::<bool>() {
        return Err(MCError::OverOrUnderflow);
    }
    let debt: i128 = nondet();
    let grows = total_borrowed >= 0 && accrual_multiplier >= SCALED_FIXED_POINT_DENOMINATOR;
    if grows {
        cvlr_assume!(debt >= total_borrowed);
    }
    // Against the call before this one, as `bin_pow`'s record: before any, it binds nothing.
    if let Some((earlier_debt, earlier_multiplier, earlier)) = unsafe { COMPOUND_DEBT }
        && grows
        && earlier_debt == total_borrowed
        && earlier_multiplier >= SCALED_FIXED_POINT_DENOMINATOR
    {
        if earlier_multiplier <= accrual_multiplier {
            cvlr_assume!(earlier <= debt);
        }
        if accrual_multiplier <= earlier_multiplier {
            cvlr_assume!(debt <= earlier);
        }
    }
    unsafe { COMPOUND_DEBT = Some((total_borrowed, accrual_multiplier, debt)) };
    Ok(debt)
}

/// What the last successful `take_rate_share` call was asked and answered: growth, rate, share, for the accrual
/// rule that relates the bucket it stores to the share it was handed. Written by the summary only; that rule clears
/// it first.
pub static mut TAKE_RATE_SHARE: Option<(i128, u32, i128)> = None;

/// `interest_rate::take_rate_share`: an overflow, or any share, except that of a growth of at least zero at
/// a rate within 100 % it lies between nothing and the growth (`summary_rules.rs`). Records each share it answers.
pub fn take_rate_share(accrued: i128, take_rate_bps: u32) -> Result<i128, MCError> {
    if nondet::<bool>() {
        return Err(MCError::OverOrUnderflow);
    }
    let share: i128 = nondet();
    if accrued >= 0 && take_rate_bps as i128 <= BPS_FACTOR {
        cvlr_assume!(0 <= share && share <= accrued);
    }
    unsafe { TAKE_RATE_SHARE = Some((accrued, take_rate_bps, share)) };
    Ok(share)
}

/// What the last successful `supply_apr` call was asked and answered: borrow rate, utilization, take rate, rate.
/// Written by the summary only; a rule reading it clears it first.
pub static mut SUPPLY_APR: Option<(i128, i128, u32, i128)> = None;

/// `interest_rate::supply_apr`: an overflow, or any rate, except that from a borrow rate of at least zero, a
/// utilization within 100 % and a take rate within 100 % it is an overflow when the lent share
/// `⌊borrow · utilization / 10⁴⌋` is, and otherwise lies between nothing and both that share and the borrow rate
/// (`summary_rules.rs`, `accrual_fact_rules.rs`). Records each rate it answers.
pub fn supply_apr(
    borrow_apr_bps: i128,
    utilization_ratio_bps: i128,
    take_rate_bps: u32,
) -> Result<i128, MCError> {
    if nondet::<bool>() {
        return Err(MCError::OverOrUnderflow);
    }
    let rate: i128 = nondet();
    if borrow_apr_bps >= 0
        && (0..=BPS_FACTOR).contains(&utilization_ratio_bps)
        && take_rate_bps as i128 <= BPS_FACTOR
    {
        let Some(lent_share) = borrow_apr_bps.fixed_mul_floor(utilization_ratio_bps, BPS_FACTOR)
        else {
            return Err(MCError::OverOrUnderflow);
        };
        cvlr_assume!(0 <= rate && rate <= lent_share && rate <= borrow_apr_bps);
    }
    unsafe { SUPPLY_APR = Some((borrow_apr_bps, utilization_ratio_bps, take_rate_bps, rate)) };
    Ok(rate)
}

/// `interest_rate::next_interest_rate_modifier`: an overflow, or any modifier, except that one inside its
/// band stays there and moves with the utilization error: up at or above target, down below it
/// (`summary_rules.rs`).
pub fn next_interest_rate_modifier(
    interest_rate_modifier_bps: i128,
    utilization_diff_bps: i128,
    controller_seconds: u64,
    ir_reactivity_constant: u32,
) -> Result<i128, MCError> {
    let _ = (controller_seconds, ir_reactivity_constant);
    if nondet::<bool>() {
        return Err(MCError::OverOrUnderflow);
    }
    let next: i128 = nondet();
    let in_band = |m: i128| MIN_IR_MODIFIER <= m && m <= MAX_IR_MODIFIER;
    if in_band(interest_rate_modifier_bps) {
        cvlr_assume!(in_band(next));
        if utilization_diff_bps >= 0 {
            cvlr_assume!(next >= interest_rate_modifier_bps);
        } else {
            cvlr_assume!(next <= interest_rate_modifier_bps);
        }
    }
    Ok(next)
}

/// `math_utils::bin_pow_step`, one pass of `bin_pow`'s loop: the exponent halves and the pass is the last
/// exactly when it reaches zero; the operands come back as any values, except that at `bin_pow`'s scale
/// two of at least one stay at least one and two of exactly one stay one (`summary_rules.rs`).
pub fn bin_pow_step(
    e: &Env,
    result_w: &mut I256,
    base_w: &mut I256,
    exp: &mut u64,
    denom: &I256,
) -> bool {
    let result: (i64, u64, u64, u64) = (nondet(), nondet(), nondet(), nondet());
    let base: (i64, u64, u64, u64) = (nondet(), nondet(), nondet(), nondet());
    if unsafe { !STEP_WITHOUT_FACTS } {
        let one = pieces(e, denom);
        if one == (0, 0, 0, SCALED_FIXED_POINT_DENOMINATOR as u64) {
            let (result_in, base_in) = (pieces(e, result_w), pieces(e, base_w));
            if result_in >= one && base_in >= one {
                cvlr_assume!(result >= one && base >= one);
            }
            if result_in == one && base_in == one {
                cvlr_assume!(result == one && base == one);
            }
        }
    }
    *result_w = I256::from_parts(e, result.0, result.1, result.2, result.3);
    *base_w = I256::from_parts(e, base.0, base.1, base.2, base.3);
    *exp /= 2;
    *exp == 0
}

fn any_map<K, V>(e: &Env) -> Map<K, V>
where
    Map<K, V>: TryFromVal<Env, Val>,
{
    let handle: u64 = nondet();
    Map::try_from_val(e, &Val::from_payload((handle << 8) | 76)).ok().unwrap()
}

fn any_string(e: &Env) -> SorobanString {
    let handle: u64 = nondet();
    SorobanString::try_from_val(e, &Val::from_payload((handle << 8) | 73)).ok().unwrap()
}

/// Any pool storage could hold: every number, flag, clock, rate, farm, name and share map arbitrary, with
/// no invariant assumed (a rule states what it needs over the pool it read). Not `spec_helpers::nondet_pool`,
/// whose config is the default: a read from it never sees a forbidding flag, a lock or a non-default limit.
pub fn any_pool(e: &Env) -> Pool {
    let farm = || {
        let handle: u64 = nondet();
        nondet::<bool>()
            .then(|| BytesN::try_from_val(e, &Val::from_payload((handle << 8) | 72)).unwrap())
    };
    Pool {
        pool_address: nondet_address(e),
        token_address: nondet_address(e),
        token_symbol: any_string(e),
        token_decimals: nondet(),
        total_borrowed: nondet(),
        total_d_tokens: nondet(),
        total_j_tokens: nondet(),
        total_available: nondet(),
        total_collateral: nondet(),
        name: any_string(e),
        config: PoolConfig {
            status: PoolStatus { flags: nondet() },
            fee_config: PoolFeeConfig {
                borrow_fee_bps: nondet(),
                flash_loan_fee_bps: nondet(),
                deposit_fee_bps: nondet(),
                withdraw_fee_bps: nondet(),
                withdraw_max_scarcity_fee_bps: nondet(),
                add_collateral_fee_bps: nondet(),
                remove_collateral_fee_bps: nondet(),
                repay_fee_bps: nondet(),
                take_rate_bps: nondet(),
                take_rate_beneficiaries: nondet::<bool>().then(|| any_map(e)),
                operation_fee_beneficiaries: nondet::<bool>().then(|| any_map(e)),
                referrers: nondet::<bool>().then(|| any_map(e)),
            },
            health_config: PoolHealthConfig {
                supply_limit: nondet(),
                utilization_ratio_limit_bps: nondet(),
                withdraw_scarcity_limit_bps: nondet(),
                withdraw_scarcity_cooldown_s: nondet(),
                open_ltv_bps: nondet(),
                close_ltv_bps: nondet(),
                liability_factor_bps: nondet(),
                liquidation_close_factor_bps: nondet(),
                max_liquidation_incentive_bps: nondet(),
            },
            accrual_model: AccrualModel::Compounded,
            interest_rate_model: InterestRateModel::Kinked(KinkedIRConfig {
                base_apr_bps: nondet(),
                kink1_ur_bps: nondet(),
                kink1_apr_bps: nondet(),
                kink2_ur_bps: nondet(),
                kink2_apr_bps: nondet(),
                max_apr_bps: nondet(),
            }),
            ir_reactivity_constant: nondet(),
            target_utilization_ratio_bps: nondet(),
        },
        last_accrual_timestamp: nondet(),
        borrow_apr_bps: nondet(),
        supply_apr_bps: nondet(),
        operation_fees_sum: nondet(),
        take_rate_fees_sum: nondet(),
        interest_rate_modifier_bps: nondet(),
        farm_supply: farm(),
        farm_debt: farm(),
        bad_debt_lock_d: nondet(),
        bad_debt_request_count: nondet(),
    }
}

/// The pool the last `Pool::try_get` summary handed back, for a rule about what a step does with the pool
/// it read. Written by the summary only; a rule clears it before the step.
pub static mut LAST_POOL_READ: Option<Pool> = None;

/// `Pool::try_get`: any pool, or `PoolDoesNotExist` (`a_pool_read_fails_only_with_its_summarys_code`). For a rule
/// about what a step *writes*, which then holds whatever pool it read, or about what it does with that pool; a rule
/// relating the read to a seeded pool cannot run on this build.
pub fn pool_try_get(e: &Env, pool_address: &Address) -> Result<Pool, MCError> {
    let _ = pool_address;
    if nondet::<bool>() {
        return Err(MCError::PoolDoesNotExist);
    }
    let pool = any_pool(e);
    unsafe { LAST_POOL_READ = Some(pool.clone()) };
    Ok(pool)
}

/// The pool the last `Pool::set` wrote, for a rule comparing what a step wrote with what it read: no storage
/// round trip. Written by the summary only, it holds the last write alone; a rule clears it before the step.
pub static mut LAST_POOL_WRITE: Option<Pool> = None;

/// `Pool::set`: a record of the pool written, and a fresh value in its entry. No pool entry is decoded on
/// this build — every read is a summary handing back any pool — so the write need not encode the pool; a
/// fresh object still differs from whatever the entry held, so a rule asking whether it moved sees it move.
pub fn pool_set(pool: &Pool, e: &Env) {
    unsafe { LAST_POOL_WRITE = Some(pool.clone()) };
    let fresh: soroban_sdk::Vec<u32> = soroban_sdk::Vec::new(e);
    e.storage().persistent().set(&DataKey::Pool(pool.pool_address.clone()), &fresh);
}

/// `storage::get_pool`: any pool, or none. The direct read behind an obligation's accrual and its health.
pub fn get_pool(e: &Env, pool_address: &Address) -> Option<Pool> {
    let _ = pool_address;
    nondet::<bool>().then(|| any_pool(e))
}

/// What the last successful `bin_pow` call was asked and answered, for a rule relating a caller's arithmetic to
/// the very multiplier it was handed. Written by the summary only.
pub static mut BIN_POW_BASE: i128 = 0;
pub static mut BIN_POW_EXP: u64 = 0;
pub static mut BIN_POW_RESULT: i128 = 0;
pub static mut BIN_POW_DENOMINATOR: i128 = 0;

/// `math_utils::bin_pow`: exactly the denominator at exponent zero, for every base and denominator
/// (`raising_to_the_zeroth_power_is_never_refused`); otherwise an overflow or any value. At `bin_pow`'s scale, a
/// base of at least one gives at least one and a base of exactly one gives one (`summary_rules.rs`), and an answer
/// at a base of at least one follows the exponents' order against the last successful call at that base
/// (`bin_pow_order_rules.rs`). Records each successful call in the `BIN_POW_*` ghosts.
pub fn bin_pow(e: &Env, base: i128, exp: u64, denominator: i128) -> Result<i128, MCError> {
    let _ = e;
    let result = if exp == 0 {
        denominator
    } else {
        if nondet::<bool>() {
            return Err(MCError::OverOrUnderflow);
        }
        let result: i128 = nondet();
        if denominator == SCALED_FIXED_POINT_DENOMINATOR && base >= denominator {
            cvlr_assume!(result >= denominator);
        }
        if denominator == SCALED_FIXED_POINT_DENOMINATOR && base == denominator {
            cvlr_assume!(result == denominator);
        }
        result
    };
    // Against the call before this one: before any, the record is arbitrary and binds nothing.
    let (earlier_base, earlier_exp, earlier, earlier_denominator) =
        unsafe { (BIN_POW_BASE, BIN_POW_EXP, BIN_POW_RESULT, BIN_POW_DENOMINATOR) };
    if denominator == SCALED_FIXED_POINT_DENOMINATOR
        && earlier_denominator == denominator
        && base >= denominator
        && earlier_base == base
    {
        if earlier_exp <= exp {
            cvlr_assume!(earlier <= result);
        }
        if exp <= earlier_exp {
            cvlr_assume!(result <= earlier);
        }
    }
    unsafe {
        BIN_POW_BASE = base;
        BIN_POW_EXP = exp;
        BIN_POW_RESULT = result;
        BIN_POW_DENOMINATOR = denominator;
    }
    Ok(result)
}

/// Whether `pool_accrue_interest` finds the pool stamped with this ledger. On the modular build a rule arming
/// `processor_steps::POOL_FRESH` has that asserted, so the accrual past the stamp leaves its program.
#[inline(always)]
fn stamped(pool: &Pool, now: u64) -> bool {
    #[cfg(feature = "certora-modular")]
    if crate::certora_spec::processor_steps::armed(crate::certora_spec::processor_steps::POOL_FRESH)
    {
        // The arm is a static, which starts arbitrary: asserted, a stray arm fails its rule, never hides a case.
        cvlr_assert!(now == pool.last_accrual_timestamp);
        return true;
    }
    now == pool.last_accrual_timestamp
}
