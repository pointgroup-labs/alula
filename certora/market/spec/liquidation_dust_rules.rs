//! What a liquidation's seizure prices: the incentive cap, the repay a whole small position costs, the close
//! factor only outside that regime, and the remainder that is never dust, as facts over
//! `Obligation::liquidation_seizure_unsummarized`, the extracted `liquidation_seizure_body!`; then the bound on a
//! split repayment's incentive cap and arithmetic facts on its steps.
//!
//! The seizure rules hand the body figures drawn within `Figures`'s bounds and an offer of at least zero, with both
//! prices already in the `Prices` map, as the health gate leaves them, so the seizure reads no feed. The floor
//! valuation and amount and the two ceiling conversions are this build's summaries, each an overflow or any answer,
//! the same for one price, amount and scale while the run's questions fit its slots, so a rule can ask for the very
//! figure the body asked for. The originals depend on no more than those three
//! (`a_valuation_answers_alike_for_one_price_amount_and_scale` and the three `answers_alike` rules here); that they
//! refuse only by overflow is proved for the floors (`a_valuation_past_its_price_read_answers_or_overflows`) and the
//! ceilings (`a_ceiling_conversion_past_its_price_read_answers_or_overflows`). Both pools carry the seven decimals of
//! `nondet_pool`.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::{Address, Env, I256};

use crate::{
    certora_spec::{
        conversion_rules::a_product_is_its_host_product,
        modular_ceilings::reset_ceilings,
        modular_liquidation::{AMOUNTS, CACHED_PRICES, CEILINGS, arm, reset_valuations},
        spec_helpers::{nondet_address, nondet_pool},
        steps::reset,
    },
    constants::BPS_FACTOR,
    error::MCError,
    math_utils::{self, MathUtils},
    obligation::Obligation,
    oracle::{self, Prices},
    pool::Pool,
};

/// One dollar in the oracle's fourteen decimals and one unit of a seven-decimal token: the witness's figures.
const USD: i128 = 100_000_000_000_000;
const UNIT: i128 = 10_000_000;

/// The figures `Obligation::liquidate` hands the seizure: the two pools, the gate's answer, and what the
/// position holds and owes, each drawn on its own. Prices are positive and position amounts non-negative, all
/// within `i64`, as the liquidation rules' fixtures are; the floor and values are non-negative, the obligation's
/// debt value positive, and the incentive and close factor in `0..=BPS_FACTOR`, which holds every value a stored
/// pool set can carry.
struct Figures {
    borrow_pool: Pool,
    collateral_pool: Pool,
    is_solvent: bool,
    max_incentive_bps: i128,
    close_factor_bps: i128,
    floor: i128,
    obligation_debt_value: i128,
    obligation_collateral_value: i128,
    position_debt: i128,
    liquidated_value: i128,
    position_collateral_sum: i128,
}

fn any_figures(e: &Env) -> (Figures, Prices) {
    let (figures, prices, _) = any_figures_priced(e);
    (figures, prices)
}

/// `any_figures` with the collateral price it sets.
fn any_figures_priced(e: &Env) -> (Figures, Prices, i128) {
    let (borrow_pool, collateral_pool) = (nondet_pool(e), nondet_pool(e));
    let mut prices = Prices::new(e);
    let (borrow_price, collateral_price): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 < borrow_price && borrow_price <= i64::MAX as i128);
    cvlr_assume!(0 < collateral_price && collateral_price <= i64::MAX as i128);
    prices.set(borrow_pool.token_address.clone(), borrow_price);
    prices.set(collateral_pool.token_address.clone(), collateral_price);

    let figures = Figures {
        borrow_pool,
        collateral_pool,
        is_solvent: nondet(),
        max_incentive_bps: nondet(),
        close_factor_bps: nondet(),
        floor: nondet(),
        obligation_debt_value: nondet(),
        obligation_collateral_value: nondet(),
        position_debt: nondet(),
        liquidated_value: nondet(),
        position_collateral_sum: nondet(),
    };
    cvlr_assume!(0 <= figures.max_incentive_bps && figures.max_incentive_bps <= BPS_FACTOR);
    cvlr_assume!(0 <= figures.close_factor_bps && figures.close_factor_bps <= BPS_FACTOR);
    cvlr_assume!(0 <= figures.floor);
    cvlr_assume!(0 < figures.obligation_debt_value);
    cvlr_assume!(0 <= figures.obligation_collateral_value);
    cvlr_assume!(0 <= figures.position_debt && figures.position_debt <= i64::MAX as i128);
    cvlr_assume!(0 <= figures.liquidated_value);
    cvlr_assume!(
        0 <= figures.position_collateral_sum && figures.position_collateral_sum <= i64::MAX as i128
    );
    (figures, prices, collateral_price)
}

/// The seizure, on those figures, with the repayment it may cut.
fn seize(
    e: &Env,
    prices: &mut Prices,
    f: &Figures,
    liquidated_amount: &mut i128,
) -> Result<(i128, bool), MCError> {
    Obligation::liquidation_seizure_unsummarized(
        e,
        prices,
        &f.borrow_pool,
        &f.collateral_pool,
        f.is_solvent,
        f.max_incentive_bps,
        f.close_factor_bps,
        f.floor,
        f.obligation_debt_value,
        f.obligation_collateral_value,
        liquidated_amount,
        f.position_debt,
        f.liquidated_value,
        f.position_collateral_sum,
    )
}

/// `is_small_position`: either side of the pair worth less than twice the floor, the collateral floored and
/// the debt ceiled, asked in the body's order so the second question is skipped exactly as it skips it.
fn is_small(e: &Env, prices: &mut Prices, f: &Figures) -> Result<bool, MCError> {
    let small_position_value = f.floor.checked_mul(2).map_over_or_underflow()?;
    Ok(collateral_value_floor(e, prices, f, f.position_collateral_sum)? < small_position_value
        || debt_value_ceil(e, prices, f, f.position_debt)? < small_position_value)
}

/// `redeemed_collateral_amount_with_max_incentive`: what the repaid value buys at the full incentive.
fn redeemed_with_incentive(e: &Env, prices: &mut Prices, f: &Figures) -> Result<i128, MCError> {
    let collateral_amount = oracle::get_asset_amount_floor(
        e,
        prices,
        f.liquidated_value,
        &f.collateral_pool.token_address,
        f.collateral_pool.token_decimals,
    )?;
    collateral_amount.fixed_mul_floor(with_incentive(f)?, BPS_FACTOR).map_over_or_underflow()
}

/// `whole_position_repay`: the repay the whole collateral position costs at the full incentive.
fn whole_position_repay(e: &Env, prices: &mut Prices, f: &Figures) -> Result<i128, MCError> {
    let whole_position_value = oracle::get_asset_value_ceil(
        e,
        prices,
        f.position_collateral_sum,
        &f.collateral_pool.token_address,
        f.collateral_pool.token_decimals,
    )?
    .fixed_div_ceil(with_incentive(f)?, BPS_FACTOR)
    .map_over_or_underflow()?;
    oracle::get_asset_amount_ceil(
        e,
        prices,
        whole_position_value,
        &f.borrow_pool.token_address,
        f.borrow_pool.token_decimals,
    )
}

fn with_incentive(f: &Figures) -> Result<i128, MCError> {
    BPS_FACTOR.checked_add(f.max_incentive_bps).map_over_or_underflow()
}

fn collateral_value_floor(
    e: &Env,
    prices: &mut Prices,
    f: &Figures,
    amount: i128,
) -> Result<i128, MCError> {
    oracle::get_asset_value_floor(
        e,
        prices,
        amount,
        &f.collateral_pool.token_address,
        f.collateral_pool.token_decimals,
    )
}

fn debt_value_ceil(
    e: &Env,
    prices: &mut Prices,
    f: &Figures,
    amount: i128,
) -> Result<i128, MCError> {
    oracle::get_asset_value_ceil(
        e,
        prices,
        amount,
        &f.borrow_pool.token_address,
        f.borrow_pool.token_decimals,
    )
}

/// **A seizure that answers takes no more collateral than the position holds, nor than the repaid value buys at
/// the full incentive**, exact to the rounding (the amount the value buys is floored, and so is the incentive on
/// it), on every branch and for any repayment of at least zero.
#[rule]
pub fn the_liquidation_seizure_takes_no_more_than_the_repaid_value_with_its_incentive() {
    reset();
    reset_valuations();
    reset_ceilings();
    arm(AMOUNTS | CEILINGS);
    let e = Env::default();
    let (f, mut prices) = any_figures(&e);
    let mut liquidated_amount: i128 = nondet();
    cvlr_assume!(liquidated_amount >= 0);

    let bound = redeemed_with_incentive(&e, &mut prices, &f);
    let outcome = seize(&e, &mut prices, &f, &mut liquidated_amount);

    if let Ok((seized, _)) = outcome {
        cvlr_assert!(seized <= f.position_collateral_sum);
        cvlr_assert!(bound.is_ok());
        if let Ok(bound) = bound {
            cvlr_assert!(seized <= bound);
        }
    }
}

/// **A seizure that answers leaves no remainder below the floor**: a liquidation clears the debt, or clears the
/// collateral, or leaves both worth at least the floor, the collateral floored and the debt ceiled. It holds on
/// every branch and whatever the gate said, so no incentive, close factor or LTV cap can route around it.
#[rule]
pub fn a_landed_liquidation_seizure_leaves_no_remainder_below_the_floor() {
    reset();
    reset_valuations();
    reset_ceilings();
    arm(AMOUNTS | CEILINGS);
    let e = Env::default();
    let (f, mut prices) = any_figures(&e);
    let mut liquidated_amount: i128 = nondet();
    cvlr_assume!(liquidated_amount >= 0);

    let outcome = seize(&e, &mut prices, &f, &mut liquidated_amount);

    if let Ok((seized, _)) = outcome {
        let collateral_left = f.position_collateral_sum.checked_sub(seized);
        let debt_left = f.position_debt.checked_sub(liquidated_amount);
        if let (Some(collateral_left), Some(debt_left)) = (collateral_left, debt_left)
            && collateral_left > 0
            && debt_left > 0
        {
            let collateral_value = collateral_value_floor(&e, &mut prices, &f, collateral_left);
            let debt_value = debt_value_ceil(&e, &mut prices, &f, debt_left);
            cvlr_assert!(collateral_value.is_ok_and(|value| value >= f.floor));
            cvlr_assert!(debt_value.is_ok_and(|value| value >= f.floor));
        }
    }
}

/// **A seizure that would leave dust refuses with its own code, and one that would not answers**, on the
/// insolvency branch, where neither the close factor nor the LTV cap refuses first: the converse of
/// `a_landed_liquidation_seizure_leaves_no_remainder_below_the_floor`. Every figure the body computes is assumed
/// to answer, so the dust refusal is the only one left; a landing carries the seizure, drained flag and repayment
/// the rule computes.
#[rule]
pub fn a_seizure_that_would_leave_dust_refuses_with_its_own_code() {
    reset();
    reset_valuations();
    reset_ceilings();
    arm(AMOUNTS | CEILINGS);
    let e = Env::default();
    let (mut f, mut prices) = any_figures(&e);
    f.is_solvent = false;
    let offered: i128 = nondet();
    cvlr_assume!(offered >= 0);

    let (small, redeemed) =
        (is_small(&e, &mut prices, &f), redeemed_with_incentive(&e, &mut prices, &f));
    cvlr_assume!(small.is_ok() && redeemed.is_ok());
    let (small, redeemed) = (small.unwrap_or_default(), redeemed.unwrap_or_default());

    let seized = f.position_collateral_sum.min(redeemed);
    let mut repaid = offered;
    if small && seized == f.position_collateral_sum {
        let whole = whole_position_repay(&e, &mut prices, &f);
        cvlr_assume!(whole.is_ok());
        repaid = offered.min(whole.unwrap_or_default());
    }
    let collateral_left = f.position_collateral_sum - seized; // the `min` above is at most the sum
    let debt_left = f.position_debt.checked_sub(repaid);
    cvlr_assume!(debt_left.is_some());
    let debt_left = debt_left.unwrap_or_default();

    let leaves_dust = if collateral_left > 0 && debt_left > 0 {
        let collateral_value = collateral_value_floor(&e, &mut prices, &f, collateral_left);
        let debt_value = debt_value_ceil(&e, &mut prices, &f, debt_left);
        cvlr_assume!(collateral_value.is_ok() && debt_value.is_ok());
        collateral_value.unwrap_or_default() < f.floor || debt_value.unwrap_or_default() < f.floor
    } else {
        false
    };

    let mut liquidated_amount = offered;
    let outcome = seize(&e, &mut prices, &f, &mut liquidated_amount);

    cvlr_assert!((outcome == Err(MCError::LiquidationLeavesDust)) == leaves_dust);
    if !leaves_dust {
        cvlr_assert!(outcome == Ok((seized, collateral_left == 0 && f.floor > 0)));
        cvlr_assert!(liquidated_amount == repaid);
    }
}

/// Which side, if either, puts the pair in the small-position regime: `is_small`'s two questions, asked in the
/// body's order, so the debt is priced only once the collateral is not small.
#[derive(Clone, Copy, PartialEq)]
enum Regime {
    Large,
    SmallInCollateral,
    SmallInDebtAlone,
}

fn regime(e: &Env, prices: &mut Prices, f: &Figures) -> Result<Regime, MCError> {
    let small_position_value = f.floor.checked_mul(2).map_over_or_underflow()?;
    if collateral_value_floor(e, prices, f, f.position_collateral_sum)? < small_position_value {
        return Ok(Regime::SmallInCollateral);
    }
    if debt_value_ceil(e, prices, f, f.position_debt)? < small_position_value {
        return Ok(Regime::SmallInDebtAlone);
    }
    Ok(Regime::Large)
}

/// `a_seizure_that_would_leave_dust_refuses_with_its_own_code`'s inputs up to its first case split: its
/// offer, and its regime (`is_small` is any regime but `Large`) and the seizure the incentive cap gives, both
/// assumed to answer.
fn insolvent_seizure(e: &Env) -> (Figures, Prices, i128, Regime, i128) {
    let (mut f, mut prices) = any_figures(e);
    f.is_solvent = false;
    let offered: i128 = nondet();
    cvlr_assume!(offered >= 0);

    let (found, redeemed) =
        (regime(e, &mut prices, &f), redeemed_with_incentive(e, &mut prices, &f));
    cvlr_assume!(found.is_ok() && redeemed.is_ok());
    let (found, redeemed) = (found.unwrap_or(Regime::Large), redeemed.unwrap_or_default());
    let seized = f.position_collateral_sum.min(redeemed);
    (f, prices, offered, found, seized)
}

/// The same where no small position is bought whole, so the repayment is the offer: what it leaves of each
/// side, the debt's remainder assumed not to overflow.
fn unbought_seizure(e: &Env) -> (Figures, Prices, i128, Regime, i128, i128, i128) {
    let (f, prices, offered, found, seized) = insolvent_seizure(e);
    cvlr_assume!(!(found != Regime::Large && seized == f.position_collateral_sum));
    let collateral_left = f.position_collateral_sum - seized;
    let debt_left = f.position_debt.checked_sub(offered);
    cvlr_assume!(debt_left.is_some());
    (f, prices, offered, found, seized, collateral_left, debt_left.unwrap_or_default())
}

/// The two remainders' values as the dust rule prices them, both assumed to answer.
fn remainder_values(
    e: &Env,
    prices: &mut Prices,
    f: &Figures,
    collateral_left: i128,
    debt_left: i128,
) -> (i128, i128) {
    let collateral_value = collateral_value_floor(e, prices, f, collateral_left);
    let debt_value = debt_value_ceil(e, prices, f, debt_left);
    cvlr_assume!(collateral_value.is_ok() && debt_value.is_ok());
    (collateral_value.unwrap_or_default(), debt_value.unwrap_or_default())
}

/// Part 1's inputs, on `insolvent_seizure`: a small position bought whole, its cost assumed to answer and the
/// repayment cut to it, the debt's remainder assumed not to overflow. Returns the offer, seizure and repayment.
fn bought_whole(e: &Env) -> (Figures, Prices, i128, i128, i128) {
    let (f, mut prices, offered, found, seized) = insolvent_seizure(e);
    cvlr_assume!(found != Regime::Large && seized == f.position_collateral_sum);
    let whole = whole_position_repay(e, &mut prices, &f);
    cvlr_assume!(whole.is_ok());
    let repaid = offered.min(whole.unwrap_or_default());
    cvlr_assume!(f.position_debt.checked_sub(repaid).is_some());
    (f, prices, offered, seized, repaid)
}

/// Part 1 of 5 of `a_seizure_that_would_leave_dust_refuses_with_its_own_code`: a small position bought
/// whole leaves no collateral, so no dust, and lands with the repayment cut to what the position costs.
#[rule]
pub fn a_seizure_that_buys_a_small_position_whole_lands_as_priced() {
    reset();
    reset_valuations();
    reset_ceilings();
    arm(AMOUNTS | CEILINGS | CACHED_PRICES);
    let e = Env::default();
    let (f, mut prices, offered, seized, repaid) = bought_whole(&e);
    let collateral_left = f.position_collateral_sum - seized;

    let mut liquidated_amount = offered;
    let outcome = seize(&e, &mut prices, &f, &mut liquidated_amount);

    cvlr_assert!(outcome != Err(MCError::LiquidationLeavesDust));
    cvlr_assert!(outcome == Ok((seized, collateral_left == 0 && f.floor > 0)));
    cvlr_assert!(liquidated_amount == repaid);
}

/// Reachability: on `bought_whole`, 12 units of collateral at a third of a dollar, against 6 units of one-dollar
/// debt and a 5-dollar floor, are bought whole out of a 6-unit offer and land with Part 1's seizure, drained flag and
/// repayment, so `a_seizure_that_buys_a_small_position_whole_lands_as_priced` is not vacuous. Every summary on the
/// path answers as its original (`answered_as_the_originals`), so the landing is an execution of the seizure's code.
#[rule]
pub fn a_seizure_that_buys_a_small_position_whole_is_reachable() {
    reset();
    reset_valuations();
    reset_ceilings();
    arm(AMOUNTS | CEILINGS | CACHED_PRICES);
    let e = Env::default();
    let (f, mut prices, offered, seized, repaid) = bought_whole(&e);
    cvlr_assume!(f.max_incentive_bps == 1_000 && f.floor == 5 * USD);
    cvlr_assume!(f.position_collateral_sum == 12 * UNIT && f.position_debt == 6 * UNIT);
    cvlr_assume!(f.liquidated_value == 6 * USD && offered == 6 * UNIT);
    answered_as_the_originals(&e, &mut prices, &f);
    let collateral_left = f.position_collateral_sum - seized;

    let mut liquidated_amount = offered;
    let outcome = seize(&e, &mut prices, &f, &mut liquidated_amount);

    cvlr_satisfy!(
        outcome == Ok((seized, collateral_left == 0 && f.floor > 0)) && liquidated_amount == repaid
    );
}

/// Pins every summary the witness above reaches to its original at the key the path asks, which its memo answers
/// alike, at a collateral price of a third of a dollar against a one-dollar debt asset: the two price reads, the
/// floor valuation and amount, and the two ceilings, the second at the whole position's value over the incentive,
/// assumed to answer. At those figures the collateral alone is small, so the debt is never valued.
fn answered_as_the_originals(e: &Env, prices: &mut Prices, f: &Figures) {
    let (collateral, borrow) = (&f.collateral_pool.token_address, &f.borrow_pool.token_address);
    priced_as_its_original(e, prices, collateral, USD / 3);
    priced_as_its_original(e, prices, borrow, USD);
    let (sum, scale) = (f.position_collateral_sum, f.collateral_pool.token_decimals);
    let floor = oracle::get_asset_value_floor_unsummarized;
    as_its_original(e, prices, oracle::get_asset_value_floor, floor, sum, collateral, scale);
    let floor = oracle::get_asset_amount_floor_unsummarized;
    as_its_original(
        e,
        prices,
        oracle::get_asset_amount_floor,
        floor,
        f.liquidated_value,
        collateral,
        scale,
    );
    let ceil = oracle::get_asset_value_ceil_unsummarized;
    as_its_original(e, prices, oracle::get_asset_value_ceil, ceil, sum, collateral, scale);
    let whole_value = oracle::get_asset_value_ceil(e, prices, sum, collateral, scale)
        .ok()
        .zip(with_incentive(f).ok())
        .and_then(|(value, incentive)| value.fixed_div_ceil(incentive, BPS_FACTOR));
    cvlr_assume!(whole_value.is_some());
    let (whole_value, scale) = (whole_value.unwrap_or_default(), f.borrow_pool.token_decimals);
    let ceil = oracle::get_asset_amount_ceil_unsummarized;
    as_its_original(e, prices, oracle::get_asset_amount_ceil, ceil, whole_value, borrow, scale);
}

/// Assumes the price read answers `price` for `token`, and its original alike.
fn priced_as_its_original(e: &Env, prices: &mut Prices, token: &Address, price: i128) {
    cvlr_assume!(oracle::get_asset_price(e, prices, token) == Ok(price));
    cvlr_assume!(oracle::get_asset_price_unsummarized(e, &mut prices.clone(), token) == Ok(price));
}

/// Assumes a conversion's summary answers `amount` of `token` at `scale` as its original does.
fn as_its_original(
    e: &Env,
    prices: &mut Prices,
    summary: impl Fn(&Env, &mut Prices, i128, &Address, u32) -> Result<i128, MCError>,
    original: impl Fn(&Env, &mut Prices, i128, &Address, u32) -> Result<i128, MCError>,
    amount: i128,
    token: &Address,
    scale: u32,
) {
    let answer = summary(e, prices, amount, token, scale);
    cvlr_assume!(answer == original(e, &mut prices.clone(), amount, token, scale));
}

/// Part 2 of 5: otherwise, a seizure that clears either side leaves no dust and lands with the offer.
#[rule]
pub fn a_seizure_that_clears_either_side_lands_as_priced() {
    reset();
    reset_valuations();
    reset_ceilings();
    arm(AMOUNTS | CEILINGS | CACHED_PRICES);
    let e = Env::default();
    let (f, mut prices, offered, _, seized, collateral_left, debt_left) = unbought_seizure(&e);
    cvlr_assume!(!(collateral_left > 0 && debt_left > 0));

    let mut liquidated_amount = offered;
    let outcome = seize(&e, &mut prices, &f, &mut liquidated_amount);

    cvlr_assert!(outcome != Err(MCError::LiquidationLeavesDust));
    cvlr_assert!(outcome == Ok((seized, collateral_left == 0 && f.floor > 0)));
    cvlr_assert!(liquidated_amount == offered);
}

/// Parts 3 to 5: no small position bought whole, both sides left, and what each remainder is worth.
struct BothLeft {
    f: Figures,
    prices: Prices,
    offered: i128,
    regime: Regime,
    seized: i128,
    collateral_left: i128,
    collateral_value: i128,
    debt_value: i128,
}

fn both_left(e: &Env) -> BothLeft {
    let (f, mut prices, offered, regime, seized, collateral_left, debt_left) = unbought_seizure(e);
    cvlr_assume!(collateral_left > 0 && debt_left > 0);
    let (collateral_value, debt_value) =
        remainder_values(e, &mut prices, &f, collateral_left, debt_left);
    BothLeft { f, prices, offered, regime, seized, collateral_left, collateral_value, debt_value }
}

/// Part 3's claim: the seizure lands with the offer.
fn lands_with_the_offer(e: &Env, mut case: BothLeft) {
    let mut liquidated_amount = case.offered;
    let outcome = seize(e, &mut case.prices, &case.f, &mut liquidated_amount);

    cvlr_assert!(outcome != Err(MCError::LiquidationLeavesDust));
    cvlr_assert!(outcome == Ok((case.seized, case.collateral_left == 0 && case.f.floor > 0)));
    cvlr_assert!(liquidated_amount == case.offered);
}

/// Parts 4 and 5's claim: the seizure refuses with `LiquidationLeavesDust`.
fn refuses_for_dust(e: &Env, mut case: BothLeft) {
    let mut liquidated_amount = case.offered;
    let outcome = seize(e, &mut case.prices, &case.f, &mut liquidated_amount);

    cvlr_assert!(outcome == Err(MCError::LiquidationLeavesDust));
}

/// Part 3 of 5: one that leaves both sides worth at least the floor lands with the offer.
#[rule]
pub fn a_seizure_leaving_both_sides_at_or_over_the_floor_lands_as_priced() {
    arm_the_conversions();
    let e = Env::default();
    let case = both_left(&e);
    cvlr_assume!(case.collateral_value >= case.f.floor && case.debt_value >= case.f.floor);
    lands_with_the_offer(&e, case);
}

/// Part 4 of 5: one that leaves both sides, the collateral worth less than the floor, refuses with
/// `LiquidationLeavesDust`.
#[rule]
pub fn a_seizure_that_would_leave_collateral_dust_refuses_with_its_own_code() {
    arm_the_conversions();
    let e = Env::default();
    let case = both_left(&e);
    cvlr_assume!(case.collateral_value < case.f.floor);
    refuses_for_dust(&e, case);
}

/// Part 5 of 5: one that leaves both sides, the collateral at or over the floor and the debt under it,
/// refuses with `LiquidationLeavesDust`.
#[rule]
pub fn a_seizure_that_would_leave_only_debt_dust_refuses_with_its_own_code() {
    arm_the_conversions();
    let e = Env::default();
    let case = both_left(&e);
    cvlr_assume!(case.collateral_value >= case.f.floor && case.debt_value < case.f.floor);
    refuses_for_dust(&e, case);
}

// Parts 3 to 5 again, split by regime, which fixes which of `is_small`'s questions the body asks and so which
// memo slots the remainders can alias.

/// Part 1 of 3 of `a_seizure_leaving_both_sides_at_or_over_the_floor_lands_as_priced`:
/// outside the small-position regime.
#[rule]
pub fn a_large_seizure_leaving_both_sides_at_or_over_the_floor_lands_as_priced() {
    arm_the_conversions_over_cached_prices();
    let e = Env::default();
    let case = both_left(&e);
    cvlr_assume!(case.regime == Regime::Large);
    cvlr_assume!(case.collateral_value >= case.f.floor && case.debt_value >= case.f.floor);
    lands_with_the_offer(&e, case);
}

/// Part 2 of 3: the collateral under twice the floor.
#[rule]
pub fn a_seizure_small_in_collateral_leaving_both_sides_at_or_over_the_floor_lands_as_priced() {
    arm_the_conversions_over_cached_prices();
    let e = Env::default();
    let case = both_left(&e);
    cvlr_assume!(case.regime == Regime::SmallInCollateral);
    cvlr_assume!(case.collateral_value >= case.f.floor && case.debt_value >= case.f.floor);
    lands_with_the_offer(&e, case);
}

/// Part 3 of 3: the collateral at or over twice the floor and the debt under it.
#[rule]
pub fn a_seizure_small_in_debt_alone_leaving_both_sides_at_or_over_the_floor_lands_as_priced() {
    arm_the_conversions_over_cached_prices();
    let e = Env::default();
    let case = both_left(&e);
    cvlr_assume!(case.regime == Regime::SmallInDebtAlone);
    cvlr_assume!(case.collateral_value >= case.f.floor && case.debt_value >= case.f.floor);
    lands_with_the_offer(&e, case);
}

/// Part 1 of 3 of `a_seizure_that_would_leave_collateral_dust_refuses_with_its_own_code`:
/// outside the small-position regime.
#[rule]
pub fn a_large_seizure_that_would_leave_collateral_dust_refuses_with_its_own_code() {
    arm_the_conversions_over_cached_prices();
    let e = Env::default();
    let case = both_left(&e);
    cvlr_assume!(case.regime == Regime::Large);
    cvlr_assume!(case.collateral_value < case.f.floor);
    refuses_for_dust(&e, case);
}

/// Part 2 of 3: the collateral under twice the floor.
#[rule]
pub fn a_seizure_small_in_collateral_that_would_leave_collateral_dust_refuses_with_its_own_code() {
    arm_the_conversions_over_cached_prices();
    let e = Env::default();
    let case = both_left(&e);
    cvlr_assume!(case.regime == Regime::SmallInCollateral);
    cvlr_assume!(case.collateral_value < case.f.floor);
    refuses_for_dust(&e, case);
}

/// Part 3 of 3: the collateral at or over twice the floor and the debt under it.
#[rule]
pub fn a_seizure_small_in_debt_alone_that_would_leave_collateral_dust_refuses_with_its_own_code() {
    arm_the_conversions_over_cached_prices();
    let e = Env::default();
    let case = both_left(&e);
    cvlr_assume!(case.regime == Regime::SmallInDebtAlone);
    cvlr_assume!(case.collateral_value < case.f.floor);
    refuses_for_dust(&e, case);
}

/// Part 1 of 3 of `a_seizure_that_would_leave_only_debt_dust_refuses_with_its_own_code`:
/// outside the small-position regime.
#[rule]
pub fn a_large_seizure_that_would_leave_only_debt_dust_refuses_with_its_own_code() {
    arm_the_conversions_over_cached_prices();
    let e = Env::default();
    let case = both_left(&e);
    cvlr_assume!(case.regime == Regime::Large);
    cvlr_assume!(case.collateral_value >= case.f.floor && case.debt_value < case.f.floor);
    refuses_for_dust(&e, case);
}

/// Part 2 of 3: the collateral under twice the floor.
#[rule]
pub fn a_seizure_small_in_collateral_that_would_leave_only_debt_dust_refuses_with_its_own_code() {
    arm_the_conversions();
    let e = Env::default();
    let case = both_left(&e);
    cvlr_assume!(case.regime == Regime::SmallInCollateral);
    cvlr_assume!(case.collateral_value >= case.f.floor && case.debt_value < case.f.floor);
    refuses_for_dust(&e, case);
}

/// Part 3 of 3: the collateral at or over twice the floor and the debt under it.
#[rule]
pub fn a_seizure_small_in_debt_alone_that_would_leave_only_debt_dust_refuses_with_its_own_code() {
    arm_the_conversions_over_cached_prices();
    let e = Env::default();
    let case = both_left(&e);
    cvlr_assume!(case.regime == Regime::SmallInDebtAlone);
    cvlr_assume!(case.collateral_value >= case.f.floor && case.debt_value < case.f.floor);
    refuses_for_dust(&e, case);
}

fn arm_the_conversions() {
    reset();
    reset_valuations();
    reset_ceilings();
    arm(AMOUNTS | CEILINGS);
}

/// `arm_the_conversions` with the price reads cache-first (`modular_prices::price`): every price these rules read
/// is cached.
fn arm_the_conversions_over_cached_prices() {
    reset();
    reset_valuations();
    reset_ceilings();
    arm(AMOUNTS | CEILINGS | CACHED_PRICES);
}

/// **The close factor binds only outside the small-position regime**, both ways: a pair either side of which is
/// worth less than twice the floor is never refused with `InvalidLiquidationInputs`, and outside that regime a
/// solvent position whose incentive cap answers refuses with it every share above the close factor.
#[rule]
pub fn the_close_factor_binds_only_outside_the_small_position_regime() {
    reset();
    reset_valuations();
    reset_ceilings();
    arm(AMOUNTS | CEILINGS);
    let e = Env::default();
    let (f, mut prices) = any_figures(&e);
    let offered: i128 = nondet();
    cvlr_assume!(offered >= 0);

    let small = is_small(&e, &mut prices, &f);
    let redeemed = redeemed_with_incentive(&e, &mut prices, &f);
    let share = offered.fixed_div_ceil(f.position_debt, BPS_FACTOR);

    let mut liquidated_amount = offered;
    let outcome = seize(&e, &mut prices, &f, &mut liquidated_amount);

    if small == Ok(true) {
        cvlr_assert!(outcome != Err(MCError::InvalidLiquidationInputs));
    }
    if small == Ok(false)
        && f.is_solvent
        && redeemed.is_ok()
        && share.is_some_and(|share| share > f.close_factor_bps)
    {
        cvlr_assert!(outcome == Err(MCError::InvalidLiquidationInputs));
    }
}

/// **A seizure that buys a small position whole repays `min(offered, whole_position_repay)`, and any other
/// landing repays the offer**: `whole_position_repay` is the collateral's ceiled value discounted by the
/// incentive and ceiled into the debt asset. `Obligation::liquidate` refunds the difference;
/// `a_liquidation_never_repays_more_than_it_was_offered_at_a_positive_floor` checks that split.
#[rule]
pub fn a_whole_position_purchase_repays_no_more_than_the_position_is_worth() {
    reset();
    reset_valuations();
    reset_ceilings();
    arm(AMOUNTS | CEILINGS);
    let e = Env::default();
    let (f, mut prices) = any_figures(&e);
    let offered: i128 = nondet();
    cvlr_assume!(offered >= 0);

    let small = is_small(&e, &mut prices, &f);
    let whole = whole_position_repay(&e, &mut prices, &f);

    let mut liquidated_amount = offered;
    let outcome = seize(&e, &mut prices, &f, &mut liquidated_amount);

    if let Ok((seized, _)) = outcome {
        cvlr_assert!(liquidated_amount <= offered);
        if small == Ok(true) && seized == f.position_collateral_sum {
            cvlr_assert!(whole.is_ok());
            if let Ok(whole) = whole {
                cvlr_assert!(liquidated_amount == offered.min(whole));
            }
        } else {
            cvlr_assert!(liquidated_amount == offered);
        }
    }
}

/// **A floor amount is a function of the price it reads, the value and the decimals**: any two tokens served one
/// price, converted at one value and scale, answer alike, so `modular_liquidation::amount` keys it without the
/// token. `a_valuation_answers_alike_for_one_price_amount_and_scale` states the same for the other direction.
#[rule]
pub fn an_asset_amount_answers_alike_for_one_price_value_and_scale() {
    reset();
    let e = Env::default();
    let (token, other) = (nondet_address(&e), nondet_address(&e));
    let (price, value, decimals): (i128, i128, u32) = (nondet(), nondet(), nondet());
    let (mut first, mut second) = (Prices::new(&e), Prices::new(&e));
    first.set(token.clone(), price);
    second.set(other.clone(), price);
    cvlr_assert!(
        oracle::get_asset_amount_floor_unsummarized(&e, &mut first, value, &token, decimals)
            == oracle::get_asset_amount_floor_unsummarized(
                &e,
                &mut second,
                value,
                &other,
                decimals
            )
    );
}

/// **A ceiling valuation is a function of the price it reads, the amount and the decimals**: any two tokens
/// served one price, valued at one amount and scale, answer alike, so `modular_ceilings::asset_value_ceil` keys it
/// without the token.
#[rule]
pub fn a_ceiling_valuation_answers_alike_for_one_price_amount_and_scale() {
    reset();
    let e = Env::default();
    let (token, other) = (nondet_address(&e), nondet_address(&e));
    let (price, amount, decimals): (i128, i128, u32) = (nondet(), nondet(), nondet());
    let (mut first, mut second) = (Prices::new(&e), Prices::new(&e));
    first.set(token.clone(), price);
    second.set(other.clone(), price);
    cvlr_assert!(
        oracle::get_asset_value_ceil_unsummarized(&e, &mut first, amount, &token, decimals)
            == oracle::get_asset_value_ceil_unsummarized(&e, &mut second, amount, &other, decimals)
    );
}

/// **A ceiling amount is a function of the price it reads, the value and the decimals**: the same for the
/// other direction of the conversion, which `modular_ceilings::asset_amount_ceil` remembers.
#[rule]
pub fn an_asset_amount_ceiling_answers_alike_for_one_price_value_and_scale() {
    reset();
    let e = Env::default();
    let (token, other) = (nondet_address(&e), nondet_address(&e));
    let (price, value, decimals): (i128, i128, u32) = (nondet(), nondet(), nondet());
    let (mut first, mut second) = (Prices::new(&e), Prices::new(&e));
    first.set(token.clone(), price);
    second.set(other.clone(), price);
    cvlr_assert!(
        oracle::get_asset_amount_ceil_unsummarized(&e, &mut first, value, &token, decimals)
            == oracle::get_asset_amount_ceil_unsummarized(&e, &mut second, value, &other, decimals)
    );
}

/// **Split in two, a repayment never buys more collateral at the full incentive than paid at once**: the
/// incentive caps of two partials (`split_repayment`) sum to at most the cap of their total wherever all three
/// answer, over the unsummarized conversion. That bounds the seizure `min(position, cap)` of the insolvency and
/// small-position branches, not the LTV-improving branch or a position cap binding one partial only. Assumes its
/// steps on the same draw: `splitting_a_repayment_never_converts_to_more_collateral_than_converting_it_at_once`,
/// its amounts' signs (`splitting_a_repayment_never_converts_to_negative_collateral`) and
/// `splitting_a_repayment_never_adds_more_incentive_than_adding_it_at_once`.
#[rule]
pub fn splitting_a_repayment_never_buys_more_collateral_than_paying_it_at_once() {
    reset();
    arm(CACHED_PRICES);
    let e = Env::default();
    let (f, mut prices) = any_figures(&e);
    let (first, second) = split_repayment();
    let converted = (
        collateral_for(&e, &mut prices, &f, first),
        collateral_for(&e, &mut prices, &f, second),
        collateral_for(&e, &mut prices, &f, first + second),
    );
    cvlr_assume!(split_converts_within(&converted));
    cvlr_assume!(is_no_negative_amount(&converted.0));
    cvlr_assume!(is_no_negative_amount(&converted.1));
    cvlr_assume!(is_no_negative_amount(&converted.2));
    cvlr_assume!(incentive_floors_split_within(f.max_incentive_bps, &converted));

    let one = with_its_incentive(&f, converted.0);
    let other = with_its_incentive(&f, converted.1);
    let at_once = with_its_incentive(&f, converted.2);
    cvlr_assume!(one.is_ok() && other.is_ok() && at_once.is_ok());

    cvlr_assert!(
        one.unwrap_or_default() + other.unwrap_or_default() <= at_once.unwrap_or_default()
    );
}

/// **Splitting a repayment never converts to more collateral than converting it at once**: wherever all three
/// floor amounts answer, the partials' sum fits and is at most the whole's, the first of the split rule's steps.
/// Assumes the collateral price read back from the map (`a_price_a_map_holds_reads_back_as_itself`) and each
/// conversion's quotient narrowed and widened back (`a_narrowed_value_widens_back_to_itself`), recomputed by the
/// conversion's own host operations.
#[rule]
pub fn splitting_a_repayment_never_converts_to_more_collateral_than_converting_it_at_once() {
    reset();
    arm(CACHED_PRICES);
    let e = Env::default();
    let (f, mut prices, collateral_price) = any_figures_priced(&e);
    let (first, second) = split_repayment();
    let token = &f.collateral_pool.token_address;
    cvlr_assume!(a_price_set_reads_back(&e, token, collateral_price));
    for value in [first, second, first + second] {
        cvlr_assume!(a_narrowed_value_widens_back(
            &e,
            &the_conversions_quotient(
                &e,
                value,
                collateral_price,
                f.collateral_pool.token_decimals
            )
        ));
    }
    let converted = (
        collateral_for(&e, &mut prices, &f, first),
        collateral_for(&e, &mut prices, &f, second),
        collateral_for(&e, &mut prices, &f, first + second),
    );

    cvlr_assert!(split_converts_within(&converted));
}

/// `oracle::get_asset_amount_floor`'s quotient before it narrows: the value times the scale over the price.
fn the_conversions_quotient(e: &Env, value: i128, price: i128, decimals: u32) -> I256 {
    let scale = math_utils::i256(e, math_utils::pow10(decimals));
    math_utils::i256(e, value).mul(&scale).div(&math_utils::i256(e, price))
}

/// A price a map holds reads back as itself: the `i128` value encoding's tag packing and shift, one round trip.
pub(crate) fn a_price_set_reads_back(e: &Env, token: &Address, price: i128) -> bool {
    let mut prices = Prices::new(e);
    prices.set(token.clone(), price);
    prices.get(token.clone()) == Some(price)
}

/// **A price a map holds reads back as itself**, `a_price_set_reads_back` on any token and price.
#[rule]
pub fn a_price_a_map_holds_reads_back_as_itself() {
    let e = Env::default();
    let token = nondet_address(&e);
    let price: i128 = nondet();

    cvlr_assert!(a_price_set_reads_back(&e, &token, price));
}

/// A narrowed `I256` widens back to itself: `narrow`'s pieces, small or object, and `i256`'s, one round trip.
pub(crate) fn a_narrowed_value_widens_back(e: &Env, v: &I256) -> bool {
    match math_utils::narrow(e, v) {
        Some(x) => math_utils::i256(e, x) == *v,
        None => true,
    }
}

/// **A narrowed value widens back to itself**, `a_narrowed_value_widens_back` on any four pieces.
#[rule]
pub fn a_narrowed_value_widens_back_to_itself() {
    let e = Env::default();
    let v = I256::from_parts(&e, nondet(), nondet(), nondet(), nondet());

    cvlr_assert!(a_narrowed_value_widens_back(&e, &v));
}

/// **Splitting a repayment never adds more incentive than adding it at once**: on any three answered amounts,
/// none negative, the first two summing to at most the third, and any incentive within `BPS_FACTOR`, the
/// incentive's floors of the first two sum to at most the third's wherever all three answer: the split rule's
/// second step, on bare amounts. Assumes the products' signs
/// (`a_product_of_a_non_negative_integer_and_a_short_factor_is_never_negative`), their superadditivity
/// (`a_short_factor_multiplies_two_parts_to_at_most_their_bound`) and the quotients' bound that follows
/// (`two_parts_never_floor_past_their_bound_by_the_bps_factor`), facts on any operands.
#[rule]
pub fn splitting_a_repayment_never_adds_more_incentive_than_adding_it_at_once() {
    let max_incentive_bps: i128 = nondet();
    cvlr_assume!(0 <= max_incentive_bps && max_incentive_bps <= BPS_FACTOR);
    let (one, other, at_once): (i128, i128, i128) = (nondet(), nondet(), nondet());
    let converted: SplitConversions = (Ok(one), Ok(other), Ok(at_once));
    cvlr_assume!(split_converts_within(&converted));
    cvlr_assume!(is_no_negative_amount(&converted.0));
    cvlr_assume!(is_no_negative_amount(&converted.1));
    cvlr_assume!(is_no_negative_amount(&converted.2));
    if let Ok(incentive) = incentive_at(max_incentive_bps) {
        cvlr_assume!(a_product_by_a_short_factor_is_never_negative(one, incentive));
        cvlr_assume!(a_product_by_a_short_factor_is_never_negative(other, incentive));
        cvlr_assume!(a_product_by_a_short_factor_is_never_negative(at_once, incentive));
        cvlr_assume!(two_products_by_a_short_factor_fit_within(one, other, at_once, incentive));
        if let (Some(x), Some(y), Some(z)) = (
            one.checked_mul(incentive),
            other.checked_mul(incentive),
            at_once.checked_mul(incentive),
        ) {
            cvlr_assume!(two_quotients_by_the_bps_factor_fit_within(x, y, z));
        }
    }

    cvlr_assert!(incentive_floors_split_within(max_incentive_bps, &converted));
}

/// The split rule's claim on three conversions at one incentive: where all three floors answer, the first two sum
/// to at most the third.
fn incentive_floors_split_within(max_incentive_bps: i128, converted: &SplitConversions) -> bool {
    let (Ok(one), Ok(other), Ok(at_once)) = converted else {
        return true;
    };
    match (
        at_its_incentive(max_incentive_bps, Ok(*one)),
        at_its_incentive(max_incentive_bps, Ok(*other)),
        at_its_incentive(max_incentive_bps, Ok(*at_once)),
    ) {
        (Ok(one), Ok(other), Ok(at_once)) => one + other <= at_once,
        _ => true,
    }
}

/// **Splitting a repayment never converts to negative collateral**: each of the split rule's three floor
/// amounts that answers is non-negative, which that rule assumes so its links apply.
#[rule]
pub fn splitting_a_repayment_never_converts_to_negative_collateral() {
    reset();
    arm(CACHED_PRICES);
    let e = Env::default();
    let (f, mut prices) = any_figures(&e);
    let (first, second) = split_repayment();
    let converted = (
        collateral_for(&e, &mut prices, &f, first),
        collateral_for(&e, &mut prices, &f, second),
        collateral_for(&e, &mut prices, &f, first + second),
    );

    cvlr_assert!(is_no_negative_amount(&converted.0));
    cvlr_assert!(is_no_negative_amount(&converted.1));
    cvlr_assert!(is_no_negative_amount(&converted.2));
}

/// A refusal, or an amount of at least zero.
fn is_no_negative_amount(converted: &Result<i128, MCError>) -> bool {
    match converted {
        Ok(amount) => *amount >= 0,
        Err(_) => true,
    }
}

/// `a·b` for `a ≥ 0` and `b` in `0..=u32::MAX` never fits negative: wherever `checked_mul` answers, the product is
/// at least zero.
pub(crate) fn a_product_by_a_short_factor_is_never_negative(a: i128, b: i128) -> bool {
    if a < 0 {
        return true;
    }
    if !(0..=u32::MAX as i128).contains(&b) {
        return true;
    }
    match a.checked_mul(b) {
        Some(x) => x >= 0,
        None => true,
    }
}

/// **A product of a non-negative integer and a short factor that fits is never negative**,
/// `a_product_by_a_short_factor_is_never_negative` on any operands: one multiplication, the floor's first step.
#[rule]
pub fn a_product_of_a_non_negative_integer_and_a_short_factor_is_never_negative() {
    let (a, b): (i128, i128) = (nondet(), nondet());

    cvlr_assert!(a_product_by_a_short_factor_is_never_negative(a, b));
}

/// `a·k + b·k ≤ c·k` for `0 ≤ a`, `a ≤ a + b ≤ c` and `k` in `0..=u32::MAX`, wherever the three products fit,
/// stated as `a·k ≤ c·k − b·k`; `a + b ≥ a` stands for `b ≥ 0` and a sum that fits.
pub(crate) fn two_products_by_a_short_factor_fit_within(
    a: i128,
    b: i128,
    c: i128,
    k: i128,
) -> bool {
    if a < 0 {
        return true;
    }
    if !(0..=u32::MAX as i128).contains(&k) {
        return true;
    }
    let sum = a.wrapping_add(b);
    if sum < a || sum > c {
        return true;
    }
    match (a.checked_mul(k), b.checked_mul(k), c.checked_mul(k)) {
        (Some(x), Some(y), Some(z)) => x <= z.wrapping_sub(y),
        _ => true,
    }
}

/// **A short factor multiplies two parts to at most their bound**, `two_products_by_a_short_factor_fit_within`
/// on any operands: the one nonlinear step of the split repayment's incentive half, in that step's operand
/// order. Assumes the three products as host math (`a_product_that_fits_is_its_host_product`) and their ring step
/// (`a_short_factor_multiplies_a_difference_to_the_difference_of_its_products`), whose `d·k` has non-negative
/// operands.
#[rule]
pub fn a_short_factor_multiplies_two_parts_to_at_most_their_bound() {
    let e = Env::default();
    let (a, b, c, k): (i128, i128, i128, i128) = (nondet(), nondet(), nondet(), nondet());
    let d = c.wrapping_sub(a).wrapping_sub(b);
    cvlr_assume!(a_product_is_its_host_product(&e, a, k));
    cvlr_assume!(a_product_is_its_host_product(&e, b, k));
    cvlr_assume!(a_product_is_its_host_product(&e, c, k));
    cvlr_assume!(products_by_a_short_factor_differ_by_that_of_the_difference(&e, a, b, c, d, k));

    cvlr_assert!(two_products_by_a_short_factor_fit_within(a, b, c, k));
}

/// `x / B + y / B ≤ z / B` for `B` = `BPS_FACTOR`, `0 ≤ x`, `y` in `0..i128::MAX` and `x ≤ z − y` without a wrap:
/// the incentive floor's division step, its premise in the form `two_products_by_a_short_factor_fit_within`
/// concludes and its claim the split rule's own sum.
pub(crate) fn two_quotients_by_the_bps_factor_fit_within(x: i128, y: i128, z: i128) -> bool {
    if x < 0 {
        return true;
    }
    if !(0..=i128::MAX - 1).contains(&y) {
        return true;
    }
    let rest = z.wrapping_sub(y);
    if rest > z || x > rest {
        return true;
    }
    match (x.checked_div(BPS_FACTOR), y.checked_div(BPS_FACTOR), z.checked_div(BPS_FACTOR)) {
        (Some(p), Some(q), Some(r)) => p + q <= r,
        _ => true,
    }
}

/// **Two parts never floor past their bound by the BPS factor**, `two_quotients_by_the_bps_factor_fit_within` on
/// any operands: linear, one division by a constant per part.
#[rule]
pub fn two_parts_never_floor_past_their_bound_by_the_bps_factor() {
    let (x, y, z): (i128, i128, i128) = (nondet(), nondet(), nondet());

    cvlr_assert!(two_quotients_by_the_bps_factor_fit_within(x, y, z));
}

/// `c·k − a·k − b·k = d·k` as host math for `a`, `b`, `c`, `d` in `0..i128::MAX` wherever `d`'s host value is
/// `c − a − b`, and `k` in `0..=u32::MAX`: the ring step of `two_products_by_a_short_factor_fit_within`.
pub(crate) fn products_by_a_short_factor_differ_by_that_of_the_difference(
    e: &Env,
    a: i128,
    b: i128,
    c: i128,
    d: i128,
    k: i128,
) -> bool {
    const BOUND: i128 = i128::MAX - 1;
    if !(0..=u32::MAX as i128).contains(&k) {
        return true;
    }
    if !(0..=BOUND).contains(&a) {
        return true;
    }
    if !(0..=BOUND).contains(&b) {
        return true;
    }
    if !(0..=BOUND).contains(&c) {
        return true;
    }
    if !(0..=BOUND).contains(&d) {
        return true;
    }
    let (a, b, c, d, k) = (
        I256::from_i128(e, a),
        I256::from_i128(e, b),
        I256::from_i128(e, c),
        I256::from_i128(e, d),
        I256::from_i128(e, k),
    );
    if d != c.sub(&a).sub(&b) {
        return true;
    }
    c.mul(&k).sub(&a.mul(&k)).sub(&b.mul(&k)) == d.mul(&k)
}

/// **A short factor multiplies a difference to the difference of its products**,
/// `products_by_a_short_factor_differ_by_that_of_the_difference` on any operands: ring equality on host math.
#[rule]
pub fn a_short_factor_multiplies_a_difference_to_the_difference_of_its_products() {
    let e = Env::default();
    let (a, b, c, d, k): (i128, i128, i128, i128, i128) =
        (nondet(), nondet(), nondet(), nondet(), nondet());

    cvlr_assert!(products_by_a_short_factor_differ_by_that_of_the_difference(&e, a, b, c, d, k));
}

/// Two non-negative partial repaid values whose sum is at most `i64::MAX`.
fn split_repayment() -> (i128, i128) {
    let (first, second): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 <= first && 0 <= second);
    cvlr_assume!(first.checked_add(second).is_some_and(|sum| sum <= i64::MAX as i128));
    (first, second)
}

/// Two answered partials' collateral sums to at most the whole's, the sum fitting; a refusal anywhere passes.
fn split_converts_within(converted: &SplitConversions) -> bool {
    let (Ok(one), Ok(other), Ok(at_once)) = converted else {
        return true;
    };
    if *other > 0 && *one > i128::MAX.wrapping_sub(*other) {
        return false;
    }
    if *other < 0 && *one < i128::MIN.wrapping_sub(*other) {
        return false;
    }
    one.wrapping_add(*other) <= *at_once
}

type SplitConversions = (Result<i128, MCError>, Result<i128, MCError>, Result<i128, MCError>);

/// The collateral a repaid value converts to before the incentive, over the unsummarized floor amount.
fn collateral_for(
    e: &Env,
    prices: &mut Prices,
    f: &Figures,
    liquidated_value: i128,
) -> Result<i128, MCError> {
    oracle::get_asset_amount_floor_unsummarized(
        e,
        prices,
        liquidated_value,
        &f.collateral_pool.token_address,
        f.collateral_pool.token_decimals,
    )
}

/// `redeemed_collateral_amount_with_max_incentive`'s last step, on a conversion's answer.
fn with_its_incentive(
    f: &Figures,
    collateral_amount: Result<i128, MCError>,
) -> Result<i128, MCError> {
    at_its_incentive(f.max_incentive_bps, collateral_amount)
}

/// `with_its_incentive` at an incentive of `max_incentive_bps`.
fn at_its_incentive(
    max_incentive_bps: i128,
    collateral_amount: Result<i128, MCError>,
) -> Result<i128, MCError> {
    collateral_amount?
        .fixed_mul_floor(incentive_at(max_incentive_bps)?, BPS_FACTOR)
        .map_over_or_underflow()
}

/// `with_incentive` at an incentive of `max_incentive_bps`.
fn incentive_at(max_incentive_bps: i128) -> Result<i128, MCError> {
    BPS_FACTOR.checked_add(max_incentive_bps).map_over_or_underflow()
}
