//! The facts behind the repayment `modular_risk::liquidation_seizure` hands back, the incentive cap
//! `modular_risk::liquidation_gate` answers, the repayment the armed `modular_liquidation::liquidate` takes
//! and the signs the armed ceilings of `modular_ceilings.rs` keep, each proved on its `_unsummarized` original.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{
    certora_spec::{
        modular_ceilings::reset_ceilings,
        modular_liquidation::{CEILING_SIGNS, CEILINGS, DEBT_WORTH, arm, reset_valuations},
        spec_helpers::nondet_address,
        steps::{any_stored_obligation, any_stored_pool, reset},
    },
    obligation::{LiquidationResult, Obligation},
    oracle::{self, Prices},
    pool::Pool,
};

/// The repayment the seizure leaves of `offered`, priced from any other figures over an empty price cache, on either
/// outcome; both pools at seven decimals for `at_seven`.
fn repaid_after_seizure(
    e: &Env,
    offered: i128,
    held: i128,
    incentive_cap: i128,
    at_seven: bool,
) -> i128 {
    let (borrow_pool, collateral_pool): (Pool, Pool) = (any_stored_pool(e), any_stored_pool(e));
    if at_seven {
        cvlr_assume!(borrow_pool.token_decimals == 7 && collateral_pool.token_decimals == 7);
    }
    let mut repaid = offered;
    let _ = Obligation::liquidation_seizure_unsummarized(
        e,
        &mut Prices::new(e),
        &borrow_pool,
        &collateral_pool,
        nondet(),
        incentive_cap,
        nondet(),
        nondet(),
        nondet(),
        nondet(),
        &mut repaid,
        nondet(),
        nondet(),
        held,
    );
    repaid
}

/// **A seizure never raises the repayment it was offered**, on either outcome, over an empty price cache. The ceilings
/// are armed: the claim holds whatever they answer.
#[rule]
pub fn the_liquidation_seizure_never_raises_the_repayment() {
    reset();
    reset_ceilings();
    arm(CEILINGS);
    let e = Env::default();
    let offered: i128 = nondet();
    cvlr_assert!(repaid_after_seizure(&e, offered, nondet(), nondet(), false) <= offered);
}

/// **A seizure keeps a repayment at or over zero** when the offer, the position and the incentive cap are, between
/// two pools at seven decimals over an empty price cache, on either outcome. The ceilings are armed with their signs
/// (the two rules below).
#[rule]
pub fn the_liquidation_seizure_keeps_a_repayment_at_or_over_zero() {
    reset();
    reset_ceilings();
    arm(CEILINGS | CEILING_SIGNS);
    let e = Env::default();
    let (offered, held, incentive_cap): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(0 <= offered && 0 <= held && 0 <= incentive_cap);
    cvlr_assert!(0 <= repaid_after_seizure(&e, offered, held, incentive_cap, true));
}

/// **A ceiling valuation of nothing negative is nothing negative** at a positive price and seven decimals: what
/// `CEILING_SIGNS` grants the armed `oracle::get_asset_value_ceil`. The price is the feed's, validated.
#[rule]
pub fn a_ceiling_valuation_of_nothing_negative_is_nothing_negative() {
    reset();
    let e = Env::default();
    let amount: i128 = nondet();
    cvlr_assume!(0 <= amount);
    let token = nondet_address(&e);
    if let Ok(value) =
        oracle::get_asset_value_ceil_unsummarized(&e, &mut Prices::new(&e), amount, &token, 7)
    {
        cvlr_assert!(0 <= value);
    }
}

/// **An asset amount ceiling of nothing negative is nothing negative** at a positive price and seven decimals:
/// what `CEILING_SIGNS` grants the armed `oracle::get_asset_amount_ceil`. The price is the feed's, validated.
#[rule]
pub fn an_asset_amount_ceiling_of_nothing_negative_is_nothing_negative() {
    reset();
    let e = Env::default();
    let value: i128 = nondet();
    cvlr_assume!(0 <= value);
    let token = nondet_address(&e);
    if let Ok(amount) =
        oracle::get_asset_amount_ceil_unsummarized(&e, &mut Prices::new(&e), value, &token, 7)
    {
        cvlr_assert!(0 <= amount);
    }
}

/// **The health gate answers the smaller of the two pools' incentive caps**, over an empty price cache.
#[rule]
pub fn the_liquidation_gate_answers_the_smaller_incentive_cap_of_its_pools() {
    reset();
    let e = Env::default();
    let mut prices = Prices::new(&e);
    let obligation = any_stored_obligation(&e);
    let (borrow_pool, collateral_pool): (Pool, Pool) = (any_stored_pool(&e), any_stored_pool(&e));
    if let Ok((_, incentive_cap, ..)) =
        obligation.liquidation_gate_unsummarized(&e, &mut prices, &borrow_pool, &collateral_pool)
    {
        cvlr_assert!(
            incentive_cap
                == borrow_pool
                    .config
                    .health_config
                    .max_liquidation_incentive_bps
                    .min(collateral_pool.config.health_config.max_liquidation_incentive_bps)
        );
    }
}

/// A liquidation that landed on any obligation, pools and offer: the offer, the debt the code priced (the debt
/// worth remembered, so asked first it is the same answer), and the result.
struct Landed {
    offered: i128,
    debt: i128,
    result: LiquidationResult,
}

fn landed_liquidation(e: &Env) -> Option<Landed> {
    let mut obligation = any_stored_obligation(e);
    let (borrow_pool, collateral_pool): (Pool, Pool) = (any_stored_pool(e), any_stored_pool(e));
    obligation.deposits.get(collateral_pool.pool_address.clone())?;
    let d_tokens = obligation.borrows.get(borrow_pool.pool_address.clone())?.d_tokens;
    let debt = borrow_pool.compute_tokens_from_d_tokens_ceil(e, d_tokens).ok()?;
    let offered: i128 = nondet();
    let result = obligation
        .liquidate_unsummarized(
            e,
            &mut Prices::new(e),
            &borrow_pool,
            &collateral_pool,
            offered,
            nondet(),
        )
        .ok()?;
    Some(Landed { offered, debt, result })
}

/// **A liquidation repays at most the smaller of its offer and the debt**, over an empty price cache.
#[rule]
pub fn a_liquidation_repays_at_most_the_smaller_of_its_offer_and_the_debt() {
    reset();
    reset_valuations();
    arm(DEBT_WORTH);
    let e = Env::default();
    if let Some(landed) = landed_liquidation(&e) {
        cvlr_assert!(landed.result.debt_repaid <= landed.offered.min(landed.debt));
    }
}
