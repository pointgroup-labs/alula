//! The liquidation health gate at any liability factor, positive collateral floor up to `i64::MAX` cents and
//! number of positions, on the `certora-modular` build. Its two health sums are the steps build's, noted as
//! they answer (`steps::health_notes`), and the floor reads the modeled oracle `decimals()`, drawn once per
//! rule and assumed at most 38 (`modular_cover::modeled_decimals`), so the floor a rule computes is the gate's.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{
    certora_spec::{
        modular_liquidation::{CACHED_PRICES, DECIMALS_MODEL, GATE, arm},
        spec_helpers::nondet_address,
        steps::{any_stored_obligation, any_stored_pool, clear_health_notes, health_notes, reset},
    },
    error::MCError,
    math_utils,
    obligation::ObligationKey,
    oracle::{self, Prices},
    processors::process_liquidate,
    storage,
};

/// Any positive floor up to `i64::MAX` cents, stored.
fn any_positive_floor(e: &Env) -> i128 {
    let cents: i128 = nondet();
    cvlr_assume!(0 < cents && cents <= i64::MAX as i128);
    storage::set_min_collateral_value_cents(e, cents);
    cents
}

/// Whether the noted sums say healthy: the liability-factor debt within the close-LTV collateral less the
/// floor, `cents · 10^decimals / 100`, once per position with a positive close LTV. `None` when a sum or the
/// floor has no answer.
fn noted_health(e: &Env, cents: i128) -> Option<bool> {
    let (collateral, debt, _) = health_notes();
    let decimals = oracle::get_oracle_price_decimals(e);
    // Operand order matches the gate's: the prover's `__muloti4` is positional, so a commuted product is a new term.
    let floor = cents.checked_mul(math_utils::pow10(decimals))?.checked_div(100)?;
    let (covered, positions) = collateral?;
    let requirement = floor.checked_mul(positions as i128)?;
    Some(debt? <= covered.saturating_sub(requirement))
}

/// **The health gate spares exactly the healthy obligations, at any liability factor, positive floor and number of
/// positions**: it refuses with `ObligationIsHealthy` exactly when the liability-factor debt is within the
/// close-LTV collateral less the floor taken once per position with a positive close LTV, both sums as the
/// obligation's own valuation answers them. It holds for any obligation and two stored pools, beyond the one
/// pair, liability factor 10 000 and zero floor of `a_healthy_obligation_cannot_be_liquidated`.
#[rule]
pub fn a_healthy_obligation_is_spared_at_any_liability_factor_and_floor() {
    reset();
    arm(DECIMALS_MODEL | CACHED_PRICES);
    let e = Env::default();
    let mut prices = Prices::new(&e);
    let cents = any_positive_floor(&e);
    let obligation = any_stored_obligation(&e);
    let (borrow_pool, collateral_pool) = (any_stored_pool(&e), any_stored_pool(&e));
    clear_health_notes();

    let outcome =
        obligation.liquidation_gate_unsummarized(&e, &mut prices, &borrow_pool, &collateral_pool);

    let spared = outcome.err() == Some(MCError::ObligationIsHealthy);
    let healthy = noted_health(&e, cents);
    cvlr_assert!(!spared || healthy == Some(true));
    cvlr_assert!(healthy != Some(true) || spared);
}

/// **A liquidation succeeds only past the health gate of an unhealthy obligation**: on any borrower, liquidator,
/// pools, amounts and positive floor, a successful `process_liquidate` ran the gate and its sums say unhealthy.
/// The gate runs unsummarized (`GATE`); everything else is the modular build's summaries.
#[rule]
pub fn a_liquidation_succeeds_only_against_an_unhealthy_obligation() {
    reset();
    arm(DECIMALS_MODEL | GATE | CACHED_PRICES);
    let e = Env::default();
    let mut prices = Prices::new(&e);
    let cents = any_positive_floor(&e);
    let liquidator = ObligationKey::new(nondet_address(&e));
    let borrower = ObligationKey::new(nondet_address(&e));
    let (borrow_pool, collateral_pool) = (nondet_address(&e), nondet_address(&e));
    clear_health_notes();

    let outcome = process_liquidate(
        &e,
        &mut prices,
        &liquidator,
        &borrower,
        &borrow_pool,
        &collateral_pool,
        nondet(),
        nondet(),
    );

    cvlr_assert!(outcome.is_err() || noted_health(&e, cents) == Some(false));
}
