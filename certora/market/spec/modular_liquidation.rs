//! The `certora-modular` build's mask of the summaries a rule arms for itself (`arm`); the two-slot memories behind the
//! floor valuation and amount summaries; a liquidation's position update, whose facts `modular_liquidation_rules.rs`
//! proves; and two summaries a rule arms: a liquidation with its pricing left free, and a debt worth answered without
//! its 256-bit quotient.

use cvlr::{asserts::*, nondet::*};
use soroban_sdk::Env;

use crate::{
    certora_spec::modular_risk::any_code,
    error::MCError,
    obligation::{
        BorrowPosition, DepositPosition, LiquidationResult, Obligation,
        compute_min_collateral_threshold_scaled,
    },
    oracle::{self, Prices},
    pool::Pool,
};

const EMPTY: u32 = 0x0e11;
const FULL: u32 = 0x0f11;

macro_rules! get {
    ($s:ident) => {
        unsafe { core::ptr::read_volatile(core::ptr::addr_of!($s)) }
    };
}

macro_rules! put {
    ($s:ident = $v:expr) => {
        unsafe { core::ptr::write_volatile(core::ptr::addr_of_mut!($s), $v) }
    };
}

// Two valuations, field by field: a slot is read only once its tag says it was filled.
static mut VTAG_0: u32 = EMPTY;
static mut VTAG_1: u32 = EMPTY;
static mut VPRICE_0: i128 = 0;
static mut VPRICE_1: i128 = 0;
static mut VAMOUNT_0: i128 = 0;
static mut VAMOUNT_1: i128 = 0;
static mut VDECIMALS_0: u32 = 0;
static mut VDECIMALS_1: u32 = 0;
static mut VOVERFLOW_0: u32 = 0;
static mut VOVERFLOW_1: u32 = 0;
static mut VVALUE_0: i128 = 0;
static mut VVALUE_1: i128 = 0;

/// Forgets every valuation.
pub fn reset_valuations() {
    put!(VTAG_0 = EMPTY);
    put!(VTAG_1 = EMPTY);
}

/// `oracle::get_asset_value_floor` past its price read: an overflow or any value
/// (`a_valuation_past_its_price_read_answers_or_overflows`, proved past a validated price and assumed past any other),
/// the same for an equal price, amount and decimals while the run's questions fit two slots
/// (`a_valuation_answers_alike_for_one_price_amount_and_scale`).
pub fn valuation(price: i128, amount: i128, decimals: u32) -> Result<i128, MCError> {
    if get!(VTAG_0) == FULL
        && get!(VPRICE_0) == price
        && get!(VAMOUNT_0) == amount
        && get!(VDECIMALS_0) == decimals
    {
        return answer(get!(VOVERFLOW_0), get!(VVALUE_0));
    }
    if get!(VTAG_1) == FULL
        && get!(VPRICE_1) == price
        && get!(VAMOUNT_1) == amount
        && get!(VDECIMALS_1) == decimals
    {
        return answer(get!(VOVERFLOW_1), get!(VVALUE_1));
    }
    let (overflow, value): (u32, i128) = (nondet(), nondet());
    if get!(VTAG_0) != FULL {
        put!(VPRICE_0 = price);
        put!(VAMOUNT_0 = amount);
        put!(VDECIMALS_0 = decimals);
        put!(VOVERFLOW_0 = overflow);
        put!(VVALUE_0 = value);
        put!(VTAG_0 = FULL);
    } else if get!(VTAG_1) != FULL {
        put!(VPRICE_1 = price);
        put!(VAMOUNT_1 = amount);
        put!(VDECIMALS_1 = decimals);
        put!(VOVERFLOW_1 = overflow);
        put!(VVALUE_1 = value);
        put!(VTAG_1 = FULL);
    }
    answer(overflow, value)
}

fn answer(overflow: u32, value: i128) -> Result<i128, MCError> {
    if overflow != 0 { Err(MCError::OverOrUnderflow) } else { Ok(value) }
}

/// `Obligation::liquidate` with its pricing left free (`liquidate`).
pub const LIQUIDATE: u32 = 1;
/// `Pool::compute_tokens_from_d_tokens_ceil` without its quotient (`tokens_from_d_tokens_ceil`).
pub const DEBT_WORTH: u32 = 2;
/// `oracle::get_asset_amount_floor` remembered per price, value and scale (`amount`).
pub const AMOUNTS: u32 = 4;
/// The two ceiling conversions of `oracle.rs`, remembered per key (`modular_ceilings.rs`).
pub const CEILINGS: u32 = 8;
/// One borrow position's cover step free, with its call recorded (`modular_cover::issue_cover_borrow`).
pub const COVER_STEP: u32 = 16;
/// The modeled build's oracle `decimals()`: one per run, assumed at most 38 (`modular_cover::modeled_decimals`).
pub const DECIMALS_MODEL: u32 = 32;
/// Every `Obligation::compute_pool_collateral_value_scaled`, the cover criterion's per-pool term, free with its first
/// two answers noted, and each debt valuation's answer noted (`modular_cover::criterion_term`,
/// `modular_cover::note_debt_value`).
pub const CRITERION: u32 = 64;
/// `Obligation::require_insolvent` refusing with any code or running the original, its call noted
/// (`modular_cover::require_insolvent`).
pub const CRITERION_REFUSES: u32 = 128;
/// `Obligation::require_priced_if_borrowing` refusing with any code or running the original, its call noted
/// (`modular_pricing::require_priced_if_borrowing`).
pub const PRICE_GATE_REFUSES: u32 = 256;
/// The armed `Obligation::liquidate` pricing no debt and repaying any value at all (`liquidate`).
pub const REPAYMENT_FREE: u32 = 512;
/// The armed `Obligation::liquidate` keeping only its runs that seize supply shares (`liquidate`).
pub const SHARES_SEIZED: u32 = 1024;
/// The armed `Obligation::liquidate` keeping only its runs that seize no supply shares (`liquidate`).
pub const NO_SHARES_SEIZED: u32 = 2048;
/// The armed ceiling conversions answering at least zero for an input of at least zero at a positive price and
/// seven decimals (`modular_ceilings.rs`).
pub const CEILING_SIGNS: u32 = 4096;
/// Every `oracle::get_asset_price` read: a cached price as the code reads it, past a miss a feed refusal or any
/// positive price (`modular_prices::price`).
pub const CACHED_PRICES: u32 = 8192;
/// `Obligation::liquidation_gate` as its original, for a rule tying the gate to the entry point
/// (`modular_risk::liquidation_gate`).
pub const GATE: u32 = 16384;
/// `Obligation::liquidation_position_update` as its original, for a rule whose claim its summary assumes
/// (`liquidation_position_update`).
pub const POSITION_UPDATE: u32 = 32768;
/// The two cover criteria on an obligation they assert holds no deposits, answering as their originals do
/// there (`modular_cover::require_no_liquidatable_collateral`, `modular_cover::require_insolvent`).
pub const NO_DEPOSITS: u32 = 65536;
/// The cover's collateral criterion asserted unreached, a run reaching it ended there: for a rule claiming the
/// cover refuses ahead of its criteria (`modular_cover::require_no_liquidatable_collateral`).
pub const CRITERIA_UNREACHED: u32 = 131072;
/// With `CRITERION_REFUSES`, a run not taking the noted refusal ends at the call: for a rule that assumes that
/// refusal (`modular_cover::require_insolvent`).
pub const NOTED_REFUSALS_ONLY: u32 = 262144;
/// The minimum-collateral floor an overflow or any value, its last answer again for an equal stored cents and
/// oracle decimals (`modular_cover::min_collateral_threshold`).
pub const FLOOR_DRAWN: u32 = 524288;
/// The armed `Obligation::liquidate` keeping only its runs that leave the deposit position empty (`liquidate`).
pub const WHOLE_POSITION_SEIZED: u32 = 1048576;
/// The armed `Obligation::liquidate` keeping only its runs that leave the deposit position holding something
/// (`liquidate`).
pub const PART_OF_POSITION_SEIZED: u32 = 2097152;
/// The cover's two criteria any refusal or a pass, reading and writing nothing, on an obligation they assert
/// holds at most one deposit, the cover step armed (`modular_cover::criteria_free`).
pub const CRITERIA_FREE: u32 = 4194304;
/// The armed cover step keeping only its runs that queue its position for removal
/// (`modular_cover::issue_cover_borrow`).
pub const POSITION_DROPPED: u32 = 8388608;
/// The armed cover step keeping only its runs that leave its position in place
/// (`modular_cover::issue_cover_borrow`).
pub const POSITION_KEPT: u32 = 16777216;
/// The modeled oracle `decimals()` without its bound: one per run, any `u32` (`modular_cover::modeled_decimals`).
pub const DECIMALS_ANY: u32 = 33554432;

// Zero-initialized, so it starts arbitrary in the prover: `steps::reset` clears it before any rule arms.
static mut ARMED: u32 = 0;

/// Arms the summaries in `mask` for this rule and forgets the debt-worth and amount memories; a rule calls it first,
/// since a static the rule writes starts arbitrary.
pub fn arm(mask: u32) {
    put!(ARMED = mask);
    put!(DTAG_0 = EMPTY);
    put!(DTAG_1 = EMPTY);
    put!(ATAG_0 = EMPTY);
    put!(ATAG_1 = EMPTY);
}

fn armed(summary: u32) -> bool {
    get!(ARMED) & summary != 0
}

/// Whether the rule running armed the ceiling conversions of `modular_ceilings.rs`.
pub fn ceilings_armed() -> bool {
    armed(CEILINGS)
}

/// Whether this rule armed `summary`.
pub fn is_armed(summary: u32) -> bool {
    armed(summary)
}

/// Whether no summary is armed and neither the debt-worth nor the amount memory holds an answer, as `steps::reset`
/// leaves them.
pub fn disarmed() -> bool {
    get!(ARMED) == 0
        && get!(DTAG_0) == EMPTY
        && get!(DTAG_1) == EMPTY
        && get!(ATAG_0) == EMPTY
        && get!(ATAG_1) == EMPTY
}

// Two amount conversions, field by field, for a rule that asks for a figure the seizure asked for.
static mut ATAG_0: u32 = EMPTY;
static mut ATAG_1: u32 = EMPTY;
static mut APRICE_0: i128 = 0;
static mut APRICE_1: i128 = 0;
static mut AVALUE_0: i128 = 0;
static mut AVALUE_1: i128 = 0;
static mut ADECIMALS_0: u32 = 0;
static mut ADECIMALS_1: u32 = 0;
static mut AOVERFLOW_0: u32 = 0;
static mut AOVERFLOW_1: u32 = 0;
static mut AAMOUNT_0: i128 = 0;
static mut AAMOUNT_1: i128 = 0;

/// `oracle::get_asset_amount_floor` past its price read: an overflow or any amount
/// (`a_valuation_past_its_price_read_answers_or_overflows`, proved past a validated price and assumed past any other),
/// and, armed, the same for an equal price, value and decimals while the run's questions fit two slots
/// (`an_asset_amount_answers_alike_for_one_price_value_and_scale`).
pub fn amount(price: i128, value: i128, decimals: u32) -> Result<i128, MCError> {
    if !armed(AMOUNTS) {
        return if nondet::<bool>() { Err(MCError::OverOrUnderflow) } else { Ok(nondet()) };
    }
    if get!(ATAG_0) == FULL
        && get!(APRICE_0) == price
        && get!(AVALUE_0) == value
        && get!(ADECIMALS_0) == decimals
    {
        return answer(get!(AOVERFLOW_0), get!(AAMOUNT_0));
    }
    if get!(ATAG_1) == FULL
        && get!(APRICE_1) == price
        && get!(AVALUE_1) == value
        && get!(ADECIMALS_1) == decimals
    {
        return answer(get!(AOVERFLOW_1), get!(AAMOUNT_1));
    }
    let (overflow, amount): (u32, i128) = (nondet(), nondet());
    if get!(ATAG_0) != FULL {
        put!(APRICE_0 = price);
        put!(AVALUE_0 = value);
        put!(ADECIMALS_0 = decimals);
        put!(AOVERFLOW_0 = overflow);
        put!(AAMOUNT_0 = amount);
        put!(ATAG_0 = FULL);
    } else if get!(ATAG_1) != FULL {
        put!(APRICE_1 = price);
        put!(AVALUE_1 = value);
        put!(ADECIMALS_1 = decimals);
        put!(AOVERFLOW_1 = overflow);
        put!(AAMOUNT_1 = amount);
        put!(ATAG_1 = FULL);
    }
    answer(overflow, amount)
}

static mut DTAG_0: u32 = EMPTY;
static mut DTAG_1: u32 = EMPTY;
static mut DSHARES_0: i128 = 0;
static mut DSHARES_1: i128 = 0;
static mut DTOTAL_SHARES_0: i128 = 0;
static mut DTOTAL_SHARES_1: i128 = 0;
static mut DTOTAL_TOKENS_0: i128 = 0;
static mut DTOTAL_TOKENS_1: i128 = 0;
static mut DWORTH_0: i128 = 0;
static mut DWORTH_1: i128 = 0;

/// `Pool::compute_tokens_from_d_tokens_ceil`, armed: nothing for no shares and `InternalError` for more than the
/// pool's (`shares_convert_to_zero_when_there_are_none_and_are_refused_beyond_the_total`), and otherwise any worth, the
/// same for the same shares and totals while the run's questions fit two slots
/// (`a_ceiling_share_worth_answers_alike_for_one_count_and_totals`). For positive shares, a pool debt of at least
/// zero and a product that fits an `i128`, the worth lies between nothing and that debt (the exact ceiling quotient
/// there, `a_held_share_count_is_worth_its_ceiling_quotient_where_the_product_fits`). Unarmed, the code.
pub fn tokens_from_d_tokens_ceil(
    pool: &Pool,
    e: &Env,
    d_tokens_amount: i128,
) -> Result<i128, MCError> {
    if !armed(DEBT_WORTH) {
        return pool.compute_tokens_from_d_tokens_ceil_unsummarized(e, d_tokens_amount);
    }
    let (shares, total_shares, total_tokens) =
        (d_tokens_amount, pool.total_d_tokens, pool.total_borrowed);
    if shares == 0 {
        return Ok(0);
    }
    if total_shares < shares {
        return Err(MCError::InternalError);
    }
    if get!(DTAG_0) == FULL
        && get!(DSHARES_0) == shares
        && get!(DTOTAL_SHARES_0) == total_shares
        && get!(DTOTAL_TOKENS_0) == total_tokens
    {
        return Ok(get!(DWORTH_0));
    }
    if get!(DTAG_1) == FULL
        && get!(DSHARES_1) == shares
        && get!(DTOTAL_SHARES_1) == total_shares
        && get!(DTOTAL_TOKENS_1) == total_tokens
    {
        return Ok(get!(DWORTH_1));
    }
    let worth: i128 = nondet();
    if 0 < shares && 0 <= total_tokens && shares.checked_mul(total_tokens).is_some() {
        cvlr_assume!(0 <= worth && worth <= total_tokens);
    }
    if get!(DTAG_0) != FULL {
        put!(DSHARES_0 = shares);
        put!(DTOTAL_SHARES_0 = total_shares);
        put!(DTOTAL_TOKENS_0 = total_tokens);
        put!(DWORTH_0 = worth);
        put!(DTAG_0 = FULL);
    } else if get!(DTAG_1) != FULL {
        put!(DSHARES_1 = shares);
        put!(DTOTAL_SHARES_1 = total_shares);
        put!(DTOTAL_TOKENS_1 = total_tokens);
        put!(DWORTH_1 = worth);
        put!(DTAG_1 = FULL);
    }
    Ok(worth)
}

/// `Obligation::liquidate`, armed: the code with its pricing left free. The two lookups; at most one threshold read
/// and one read of each pool's price, each refusing as the code does; a refusal with any code (`any_code`); the debt
/// as the code takes it; any repayment up to the smaller of the offer and the debt (a whole small position may cost
/// less than the offer, the rest refunded; `a_liquidation_repays_at_most_the_smaller_of_its_offer_and_the_debt`, over
/// an empty price cache), with no lower bound, which no rule arming it reads; any seizure; and the position update and
/// the writes as the code makes them. With `REPAYMENT_FREE` the debt is not priced and the repayment is any value;
/// with `SHARES_SEIZED` or `NO_SHARES_SEIZED` only the runs seizing supply shares, or none, are kept, and with
/// `WHOLE_POSITION_SEIZED` or `PART_OF_POSITION_SEIZED` only those leaving the deposit position empty, or not. Up to
/// the position update it keeps no bound but the repayment's, so it widens the summaries the code runs there
/// (`modular_risk.rs`); the position update keeps its facts. Unarmed, the code.
pub fn liquidate(
    obligation: &mut Obligation,
    e: &Env,
    prices: &mut Prices,
    borrow_pool: &Pool,
    collateral_pool: &Pool,
    repay_amount: i128,
    demanded_collateral_amount: i128,
) -> Result<LiquidationResult, MCError> {
    if !armed(LIQUIDATE) {
        return obligation.liquidate_unsummarized(
            e,
            prices,
            borrow_pool,
            collateral_pool,
            repay_amount,
            demanded_collateral_amount,
        );
    }
    let (mut deposit_position, mut borrow_position) = (
        obligation
            .deposits
            .get(collateral_pool.pool_address.clone())
            .ok_or(MCError::DepositPositionDoesNotExist)?,
        obligation
            .borrows
            .get(borrow_pool.pool_address.clone())
            .ok_or(MCError::BorrowPositionDoesNotExist)?,
    );
    if nondet::<bool>() {
        compute_min_collateral_threshold_scaled(e)?;
    }
    if nondet::<bool>() {
        oracle::get_asset_price(e, prices, &borrow_pool.token_address)?;
    }
    if nondet::<bool>() {
        oracle::get_asset_price(e, prices, &collateral_pool.token_address)?;
    }
    if nondet::<bool>() {
        return Err(any_code());
    }

    let (position_debt, liquidated_amount): (i128, i128) = if armed(REPAYMENT_FREE) {
        (nondet(), nondet())
    } else {
        let position_debt =
            borrow_pool.compute_tokens_from_d_tokens_ceil(e, borrow_position.d_tokens)?;
        let liquidated_amount: i128 = nondet();
        cvlr_assume!(liquidated_amount <= repay_amount.min(position_debt));
        (position_debt, liquidated_amount)
    };
    let (collateral_to_sell_to_liquidator, is_all_collateral_drained): (i128, bool) =
        (nondet(), nondet());
    let (plain_collateral_seized, j_tokens_seized, tokens_from_j_tokens_seized, d_tokens_to_burn) =
        Obligation::liquidation_position_update(
            e,
            borrow_pool,
            collateral_pool,
            &mut deposit_position,
            &mut borrow_position,
            collateral_to_sell_to_liquidator,
            is_all_collateral_drained,
            demanded_collateral_amount,
            liquidated_amount,
            position_debt,
        )?;
    if armed(SHARES_SEIZED) {
        cvlr_assume!(j_tokens_seized > 0);
    }
    if armed(NO_SHARES_SEIZED) {
        cvlr_assume!(j_tokens_seized <= 0);
    }
    if armed(WHOLE_POSITION_SEIZED) {
        cvlr_assume!(deposit_position.is_empty());
    }
    if armed(PART_OF_POSITION_SEIZED) {
        cvlr_assume!(!deposit_position.is_empty());
    }

    if deposit_position.is_empty() {
        obligation.try_remove_deposit_position(e, &collateral_pool.pool_address)?;
    } else {
        obligation.deposits.set(collateral_pool.pool_address.clone(), deposit_position);
    }
    if borrow_position.is_empty() {
        obligation.try_remove_borrow_position(e, &borrow_pool.pool_address)?;
    } else {
        obligation.borrows.set(borrow_pool.pool_address.clone(), borrow_position);
    }

    let amount_to_send_back =
        if liquidated_amount < repay_amount { repay_amount - liquidated_amount } else { 0 };
    Ok(LiquidationResult {
        j_tokens_seized,
        amount_to_send_back,
        debt_repaid: liquidated_amount,
        d_tokens_burned: d_tokens_to_burn,
        plain_collateral_seized,
        tokens_from_j_tokens_seized,
    })
}

/// `Obligation::liquidation_position_update`, writing nothing: the demand check as the code makes it, then one of
/// the update's refusals, or a seizure whose plain collateral and reported share tokens sum, wrapping, to what is sold,
/// burning a positive number of debt shares, leaving each position's collateral, supply shares and debt shares exactly
/// what they held less what was taken, never below zero, and keeping the scarcity stamp; neither the plain collateral
/// nor the shares taken is negative at a demand, a position and a collateral share total none of which is negative
/// (`*_liquidation_position_update_*` in `modular_liquidation_rules.rs`, where the original writes no pool and no
/// obligation). The two originally-held amounts may come back as anything. Armed with `POSITION_UPDATE`, the original.
#[allow(clippy::too_many_arguments)]
pub fn liquidation_position_update(
    e: &Env,
    borrow_pool: &Pool,
    collateral_pool: &Pool,
    deposit_position: &mut DepositPosition,
    borrow_position: &mut BorrowPosition,
    collateral_to_sell_to_liquidator: i128,
    is_all_collateral_drained: bool,
    demanded_collateral_amount: i128,
    liquidated_amount: i128,
    position_debt: i128,
) -> Result<(i128, i128, i128, i128), MCError> {
    if armed(POSITION_UPDATE) {
        return Obligation::liquidation_position_update_unsummarized(
            e,
            borrow_pool,
            collateral_pool,
            deposit_position,
            borrow_position,
            collateral_to_sell_to_liquidator,
            is_all_collateral_drained,
            demanded_collateral_amount,
            liquidated_amount,
            position_debt,
        );
    }
    if collateral_to_sell_to_liquidator < demanded_collateral_amount {
        return Err(MCError::LiquidationExcessiveDemandedCollateral);
    }
    if nondet::<bool>() {
        return Err(refusal());
    }
    let (plain, j_tokens, from_j_tokens, d_tokens): (i128, i128, i128, i128) =
        (nondet(), nondet(), nondet(), nondet());
    cvlr_assume!(plain.wrapping_add(from_j_tokens) == collateral_to_sell_to_liquidator);
    cvlr_assume!(d_tokens > 0);
    if demanded_collateral_amount >= 0
        && deposit_position.collateral >= 0
        && deposit_position.j_tokens >= 0
        && collateral_pool.total_j_tokens >= 0
    {
        cvlr_assume!(plain >= 0 && j_tokens >= 0);
    }

    deposit_position.collateral = left(deposit_position.collateral, plain);
    deposit_position.j_tokens = left(deposit_position.j_tokens, j_tokens);
    deposit_position.originally_deposited = nondet();
    borrow_position.d_tokens = left(borrow_position.d_tokens, d_tokens);
    borrow_position.originally_borrowed = nondet();
    Ok((plain, j_tokens, from_j_tokens, d_tokens))
}

/// What a position keeps of `held` once `taken` is gone: exactly the difference, which is at least zero.
fn left(held: i128, taken: i128) -> i128 {
    let left = held.checked_sub(taken);
    cvlr_assume!(left.is_some_and(|left| left >= 0));
    left.unwrap_or_default()
}

/// The codes the update refuses with past the demand check.
fn refusal() -> MCError {
    match nondet::<u8>() {
        0 => MCError::InternalError,
        1 => MCError::OverOrUnderflow,
        _ => MCError::NonPositiveSharesAmount,
    }
}
