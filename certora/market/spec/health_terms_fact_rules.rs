//! The facts the armed health sums (`health_terms.rs`) add to the steps build's valuation step, each proved on
//! the kept original.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{
    certora_spec::{
        health_terms::{past_a_unit, valuation_box},
        steps::{self, reset},
    },
    obligation::Obligation,
    oracle,
};

/// **A floor valuation inside `valuation_box` is answered, and at least one where `past_a_unit` holds.**
#[rule]
pub fn a_floor_valuation_inside_the_box_is_answered_and_past_a_unit_is_at_least_one() {
    reset();
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = steps::any_stored_pool(&e);
    let (amount, scalar_bps): (i128, i128) = (nondet(), nondet());
    // Reading the price first caches it, so the valuation reads the same price.
    let price = oracle::get_asset_price(&e, &mut prices, &pool.token_address);
    cvlr_assume!(price.is_ok());
    let price = price.unwrap_or(0);
    cvlr_assume!(valuation_box(amount, price, pool.token_decimals, scalar_bps));

    let value =
        Obligation::original_asset_value_scaled_floor(&e, &mut prices, amount, &pool, scalar_bps);

    cvlr_assert!(value.is_ok());
    if past_a_unit(amount, price, scalar_bps) {
        cvlr_assert!(value.unwrap_or(0) >= 1);
    }
}

/// **A ceiling valuation inside `valuation_box` is answered.**
#[rule]
pub fn a_ceiling_valuation_inside_the_box_is_answered() {
    reset();
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = steps::any_stored_pool(&e);
    let (amount, scalar_bps): (i128, i128) = (nondet(), nondet());
    let price = oracle::get_asset_price(&e, &mut prices, &pool.token_address);
    cvlr_assume!(price.is_ok());
    cvlr_assume!(valuation_box(amount, price.unwrap_or(0), pool.token_decimals, scalar_bps));

    let value =
        Obligation::original_asset_value_scaled_ceil(&e, &mut prices, amount, &pool, scalar_bps);

    cvlr_assert!(value.is_ok());
}
