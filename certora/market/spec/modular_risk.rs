//! The `certora-modular` build's summaries for liquidation, the floor conversions and bad-debt claims. Each doc names
//! the rules proving the facts it grants, most in `modular_risk_rules.rs`, the repayment and incentive-cap ones in
//! `modular_repayment_rules.rs`.

use cvlr::{asserts::*, nondet::*};
use insurance_fund_interface::InsuranceFundClient;
use soroban_sdk::{Address, Env, IntoVal, Val, Vec, token};

use crate::{
    certora_spec::external::{FUND_APPROVES_NOTHING_NEGATIVE, get_status},
    error::MCError,
    obligation::{Obligation, ObligationKey, compute_min_collateral_threshold_scaled},
    oracle::{self, Prices},
    pool::Pool,
    processors::original_settle_bad_debt_request,
};

/// `Obligation::liquidation_gate`, the health gate and the parameters a seizure is priced with: a refusal with any
/// code (`any_code`) or from either of the original's two threshold reads, each an oracle `decimals()` read, or any
/// figures but the incentive cap, the smaller of the two pools'
/// (`the_liquidation_gate_answers_the_smaller_incentive_cap_of_its_pools`). It writes nothing: no pool or obligation
/// (`the_liquidation_gate_writes_no_pool_and_no_obligation`), no other entry and no price into an empty cache
/// (`the_liquidation_gate_leaves_every_entry_and_an_empty_price_cache`); every event is a no-op on the `certora` builds
/// (`events.rs`). Its facts are proved over an empty price cache and assumed over a filled one. Armed (`GATE`), the
/// original.
pub fn liquidation_gate(
    obligation: &Obligation,
    e: &Env,
    prices: &mut Prices,
    borrow_pool: &Pool,
    collateral_pool: &Pool,
) -> Result<(bool, i128, i128, i128, i128, i128), MCError> {
    if crate::certora_spec::modular_liquidation::is_armed(
        crate::certora_spec::modular_liquidation::GATE,
    ) {
        return obligation.liquidation_gate_unsummarized(e, prices, borrow_pool, collateral_pool);
    }
    if nondet::<bool>() {
        return Err(any_code());
    }
    compute_min_collateral_threshold_scaled(e)?;
    if nondet::<bool>() {
        return Err(any_code());
    }
    compute_min_collateral_threshold_scaled(e)?;
    let incentive_cap = borrow_pool
        .config
        .health_config
        .max_liquidation_incentive_bps
        .min(collateral_pool.config.health_config.max_liquidation_incentive_bps);
    Ok((nondet(), incentive_cap, nondet(), nondet(), nondet(), nondet()))
}

/// `Obligation::liquidation_seizure`: the collateral and debt prices read as the code may read them, the
/// repayment cut to anything up to what it was offered, and not below zero for an offer, a position and an
/// incentive cap none of which is negative between two pools at seven decimals
/// (`the_liquidation_seizure_never_raises_the_repayment`,
/// `the_liquidation_seizure_keeps_a_repayment_at_or_over_zero`), then a refusal with any code (`any_code`), or a
/// seizure of at most what the position holds, all of it when the position is drained. It writes no pool and no
/// obligation (`the_liquidation_seizure_takes_*`, which assert both). Its facts are proved over an empty price cache
/// and assumed over a filled one.
#[allow(clippy::too_many_arguments)]
pub fn liquidation_seizure(
    e: &Env,
    prices: &mut Prices,
    borrow_pool: &Pool,
    collateral_pool: &Pool,
    _is_solvent: bool,
    max_liquidation_incentive_bps: i128,
    _liquidation_close_factor_bps: i128,
    _min_collateral_value_threshold: i128,
    _obligation_debt_value: i128,
    _obligation_collateral_value: i128,
    liquidated_amount: &mut i128,
    _position_debt: i128,
    _liquidated_value: i128,
    position_collateral_sum: i128,
) -> Result<(i128, bool), MCError> {
    if nondet::<bool>() {
        oracle::get_asset_price(e, prices, &collateral_pool.token_address)?;
    }
    if nondet::<bool>() {
        oracle::get_asset_price(e, prices, &borrow_pool.token_address)?;
    }
    let offered = *liquidated_amount;
    let repaid: i128 = nondet();
    cvlr_assume!(repaid <= offered);
    if 0 <= offered
        && 0 <= position_collateral_sum
        && 0 <= max_liquidation_incentive_bps
        && borrow_pool.token_decimals == 7
        && collateral_pool.token_decimals == 7
    {
        cvlr_assume!(0 <= repaid);
    }
    *liquidated_amount = repaid;
    if nondet::<bool>() {
        return Err(any_code());
    }
    let (seized, drained): (i128, bool) = (nondet(), nondet());
    if drained {
        cvlr_assume!(seized == position_collateral_sum);
    } else {
        cvlr_assume!(seized <= position_collateral_sum);
    }
    Ok((seized, drained))
}

/// Any code the contract has.
pub fn any_code() -> MCError {
    match nondet::<u8>() {
        0 => MCError::InternalError,
        1 => MCError::InvalidInputAmount,
        2 => MCError::DependencyContractError,
        3 => MCError::MarketIsNotOwned,
        4 => MCError::BorrowForbiddenOnMarket,
        5 => MCError::DepositForbiddenOnMarket,
        6 => MCError::MarketIsFrozen,
        7 => MCError::InvalidMarketConfigOrUpdate,
        8 => MCError::IncorrectRequestType,
        9 => MCError::OverOrUnderflow,
        10 => MCError::TooManyPositions,
        11 => MCError::MinCollateralValueIsNotMet,
        12 => MCError::NonPositiveSharesAmount,
        13 => MCError::InvalidInitialization,
        14 => MCError::PoolDoesNotExist,
        15 => MCError::InvalidLoanPoolConfig,
        16 => MCError::NotEnoughPoolFunds,
        17 => MCError::DepositPoolDoesNotExist,
        18 => MCError::BorrowPoolDoesNotExist,
        19 => MCError::CollateralPoolDoesNotExist,
        20 => MCError::PoolAlreadyContainsQueuedPoolSet,
        21 => MCError::PoolDoesNotHaveQueuedPoolSet,
        22 => MCError::PoolSetIsNotYetApplicable,
        23 => MCError::OperationForbiddenOnPool,
        24 => MCError::MarketAlreadyContainsQueuedInConfigUpdate,
        25 => MCError::MarketDoesNotHaveQueuedInConfigUpdate,
        26 => MCError::MarketConfigUpdateIsNotYetApplicable,
        27 => MCError::PoolBadDebtLocked,
        28 => MCError::ObligationDoesNotExist,
        29 => MCError::DepositPositionDoesNotExist,
        30 => MCError::BorrowPositionDoesNotExist,
        31 => MCError::WithdrawScarcityOverLimit,
        32 => MCError::ScarcityCooldownPeriod,
        33 => MCError::BorrowPositionForAssetExists,
        34 => MCError::DepositPositionForAssetExists,
        35 => MCError::UnhealthyOperation,
        36 => MCError::PoolSupplyLimitExceeded,
        37 => MCError::PoolUtilizationRatioCapExceeded,
        38 => MCError::OracleDoesNotKnowAssetPrice,
        39 => MCError::OracleStalePrice,
        40 => MCError::NonPositiveOraclePrice,
        41 => MCError::OracleUnusableAtConstruction,
        42 => MCError::InvalidLiquidationInputs,
        43 => MCError::ObligationIsHealthy,
        44 => MCError::ObligationContainsOpenCoverBadDebtRequests,
        45 => MCError::BadDebtCoverageCriterionIsNotMet,
        46 => MCError::AssetCannotBeUsedAsCollateral,
        47 => MCError::LiquidationExcessiveDemandedCollateral,
        48 => MCError::InvalidSwap,
        49 => MCError::FlashBorrowAlreadyRegistered,
        50 => MCError::LiquidationLeavesDust,
        51 => MCError::OracleDecimalsUnsupported,
        52 => MCError::TokenDecimalsUnsupported,
        _ => MCError::SwapSlippageExceeded,
    }
}

/// `oracle::get_asset_value_floor`: the price read as the code reads it (`modular_prices::price`), then an
/// overflow or any value (`a_valuation_past_its_price_read_answers_or_overflows`, proved past a validated price and
/// assumed past any other), the same for an equal price, amount and decimals while the run's questions fit two slots
/// (`a_valuation_answers_alike_for_one_price_amount_and_scale`).
pub fn asset_value_floor(
    e: &Env,
    prices: &mut Prices,
    amount: i128,
    token_address: &Address,
    token_decimals: u32,
) -> Result<i128, MCError> {
    let price = crate::certora_spec::modular_prices::price(e, prices, token_address)?;
    crate::certora_spec::modular_liquidation::valuation(price, amount, token_decimals)
}

/// `oracle::get_asset_amount_floor`: the same for the other direction of the conversion, except that only a rule
/// arming `AMOUNTS` has its answers remembered (`an_asset_amount_answers_alike_for_one_price_value_and_scale`).
pub fn asset_amount_floor(
    e: &Env,
    prices: &mut Prices,
    value: i128,
    token_address: &Address,
    token_decimals: u32,
) -> Result<i128, MCError> {
    let price = crate::certora_spec::modular_prices::price(e, prices, token_address)?;
    crate::certora_spec::modular_liquidation::amount(price, value, token_decimals)
}

// Settlements since `reset_settlements`, the last one's pool and received amount, and the obligation it left: a claim
// pass's fact rules read them. The count is written and read volatile, as `steps.rs` does its record.
static mut SETTLEMENTS: u32 = 0;
static mut LAST_SETTLED: Option<(Address, i128)> = None;
static mut LAST_SETTLED_OBLIGATION: Option<ObligationShape> = None;

/// What a settlement leaves of an obligation: the handles of its three maps and its position count.
#[derive(Clone, PartialEq)]
pub struct ObligationShape {
    pub deposits: u64,
    pub borrows: u64,
    pub requests: u64,
    pub positions_count: u32,
}

/// The payload of a host object's handle: two handles agree exactly when they name the same object.
pub fn handle<T: IntoVal<Env, Val> + Clone>(e: &Env, object: &T) -> u64 {
    object.clone().into_val(e).get_payload()
}

pub fn shape(e: &Env, obligation: &Obligation) -> ObligationShape {
    ObligationShape {
        deposits: handle(e, &obligation.deposits),
        borrows: handle(e, &obligation.borrows),
        requests: handle(e, &obligation.insurance_fund_requests_ids),
        positions_count: obligation.positions_count,
    }
}

/// Starts counting settlements.
pub fn reset_settlements() {
    unsafe { core::ptr::write_volatile(core::ptr::addr_of_mut!(SETTLEMENTS), 0) };
}

/// Settlements since `reset_settlements`, the last one's pool and received amount, and the obligation it left.
pub fn settlements() -> (u32, Option<(Address, i128)>, Option<ObligationShape>) {
    let count = unsafe { core::ptr::read_volatile(core::ptr::addr_of!(SETTLEMENTS)) };
    if count == 0 {
        return (0, None, None);
    }
    unsafe {
        (
            count,
            (*core::ptr::addr_of!(LAST_SETTLED)).clone(),
            (*core::ptr::addr_of!(LAST_SETTLED_OBLIGATION)).clone(),
        )
    }
}

/// `settle_bad_debt_request`: the original, counted, with its pool, its received amount and the obligation it
/// leaves recorded.
pub fn settle_bad_debt_request(
    e: &Env,
    obligation: &mut Obligation,
    pool: &mut Pool,
    pool_address: &Address,
    actual_received: i128,
) -> Result<(), MCError> {
    let count = unsafe { core::ptr::read_volatile(core::ptr::addr_of!(SETTLEMENTS)) };
    unsafe {
        core::ptr::write_volatile(core::ptr::addr_of_mut!(SETTLEMENTS), count.wrapping_add(1));
        *core::ptr::addr_of_mut!(LAST_SETTLED) = Some((pool_address.clone(), actual_received));
    }
    let outcome =
        original_settle_bad_debt_request(e, obligation, pool, pool_address, actual_received);
    unsafe { *core::ptr::addr_of_mut!(LAST_SETTLED_OBLIGATION) = Some(shape(e, obligation)) };
    outcome
}

/// One pass of `process_claim_cover_bad_debt_results`'s loop: the request's pool read as the code reads it,
/// the fund's status asked, any of the external calls the pass can make (two balance reads around a claim, a
/// cancellation), then a refusal, nothing more, or the request's settlement for some received amount and the request
/// marked done after the ones before it, then possibly a refusal (`a_claim_pass_*` in `modular_risk_rules.rs`).
/// While the fund approves nothing negative the amount is never negative, proved for a pass that succeeds and assumed
/// for one that refuses. It emits no event: every event is a no-op on the `certora` builds (`events.rs`).
#[allow(clippy::too_many_arguments)]
pub fn claim_cover_request(
    e: &Env,
    _obligation_key: &ObligationKey,
    obligation: &mut Obligation,
    insurance_fund_client: &InsuranceFundClient,
    pool_address: Address,
    request_id: u64,
    _request_deadline: u64,
    completed_requests: &mut Vec<(Address, u64)>,
) -> Result<(), MCError> {
    let mut pool = Pool::try_get(e, &pool_address).map_err(|_| MCError::InternalError)?;
    let _ = get_status(insurance_fund_client, &request_id);
    let token_client = token::Client::new(e, &pool.token_address);
    if nondet::<bool>() {
        token_client.balance(&e.current_contract_address());
    }
    if nondet::<bool>() {
        insurance_fund_client.claim_coverage(&request_id);
    }
    if nondet::<bool>() {
        token_client.balance(&e.current_contract_address());
    }
    if nondet::<bool>() {
        insurance_fund_client.cancel(&request_id);
    }
    if nondet::<bool>() {
        return Err(claim_pass_refusal());
    }
    if nondet::<bool>() {
        return Ok(());
    }
    let received: i128 = nondet();
    if unsafe { FUND_APPROVES_NOTHING_NEGATIVE } {
        cvlr_assume!(received >= 0);
    }
    settle_bad_debt_request(e, obligation, &mut pool, &pool_address, received)?;
    completed_requests.push_back((pool_address, request_id));
    if nondet::<bool>() {
        return Err(claim_pass_refusal());
    }
    Ok(())
}

/// The codes a claim pass refuses with (`a_claim_pass_that_settles_nothing_writes_nothing`); its facts do not
/// pin where it refuses, so the summary may refuse after its external calls or after marking the request done.
fn claim_pass_refusal() -> MCError {
    if nondet::<bool>() { MCError::InternalError } else { MCError::OverOrUnderflow }
}
