//! Amount to value at a pinned price, assumed positive because the market refuses a non-positive answer before
//! it values anything. Every rule values a 7-decimal token; the native twins cover other scales. A rule on a
//! `priced_asset` values an amount in `0..=i64::MAX`.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Env, I256};

use crate::{
    certora_spec::i256_model::{cmp, sign},
    math_utils, oracle,
    spec_helpers::nondet_address,
};

/// Pins a positive price for this run and returns the asset it belongs to. Up to `u64::MAX`, $184 467
/// at 14 decimals, so a BTC-priced asset is in; with amounts up to `i64::MAX` every value fits i128.
fn priced_asset(e: &Env) -> soroban_sdk::Address {
    let asset = nondet_address(e);
    let price: i128 = nondet();
    cvlr_assume!(0 < price && price <= u64::MAX as i128);
    crate::certora_spec::external::pin_price(e, &asset, price);
    asset
}

/// **Nothing is worth nothing, rounded either way**, at any price `priced_asset` pins.
#[rule]
pub fn a_zero_amount_has_no_value() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let asset = priced_asset(&e);

    cvlr_assert!(oracle::get_asset_value_floor(&e, &mut prices, 0, &asset, 7) == Ok(0));
    cvlr_assert!(oracle::get_asset_value_ceil(&e, &mut prices, 0, &asset, 7) == Ok(0));
}

/// **Rounding a value up never gives less than rounding it down, and never more than one unit more.**
#[rule]
pub fn valuing_up_costs_at_most_one_unit() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let asset = priced_asset(&e);
    let amount: i128 = nondet();
    cvlr_assume!(0 <= amount && amount <= i64::MAX as i128);

    let floor = oracle::get_asset_value_floor(&e, &mut prices, amount, &asset, 7).unwrap();
    let ceil = oracle::get_asset_value_ceil(&e, &mut prices, amount, &asset, 7).unwrap();

    cvlr_assert!(ceil >= floor);
    cvlr_assert!(ceil - floor <= 1);
}

/// A holding's exact worth at 7 decimals, `amount·price`, as the I256 product the valuation divides,
/// beside `value` scaled back up by the token's `10^7`.
fn exact_and_scaled(
    e: &Env,
    asset: &soroban_sdk::Address,
    amount: i128,
    value: i128,
) -> (I256, I256) {
    let price = oracle::get_asset_price(e, &mut crate::oracle::Prices::new(e), asset).unwrap();
    let exact = math_utils::i256(e, price).mul(&math_utils::i256(e, amount));
    (exact, math_utils::i256(e, value).mul(&math_utils::i256(e, 10_000_000)))
}

/// **Valuing down never credits more than a holding is worth**: `floor·10^7 ≤ amount·price < (floor+1)·10^7`,
/// which pins the floor.
#[rule]
pub fn a_floor_valuation_is_at_most_the_exact_value() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let asset = priced_asset(&e);
    let amount: i128 = nondet();
    cvlr_assume!(0 <= amount && amount <= i64::MAX as i128);

    let floor = oracle::get_asset_value_floor(&e, &mut prices, amount, &asset, 7).unwrap();
    let (exact, scaled) = exact_and_scaled(&e, &asset, amount, floor);

    cvlr_assert!(cmp(&e, &scaled, &exact).is_le());
    let next = scaled.add(&math_utils::i256(&e, 10_000_000));
    cvlr_assert!(cmp(&e, &exact, &next).is_lt());
}

/// **Valuing up never charges less than a holding is worth**: `ceil·10^7 ≥ amount·price`, the debt-side sibling.
#[rule]
pub fn a_ceiling_valuation_is_at_least_the_exact_value() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let asset = priced_asset(&e);
    let amount: i128 = nondet();
    cvlr_assume!(0 <= amount && amount <= i64::MAX as i128);

    let ceil = oracle::get_asset_value_ceil(&e, &mut prices, amount, &asset, 7).unwrap();
    let (exact, scaled) = exact_and_scaled(&e, &asset, amount, ceil);

    cvlr_assert!(cmp(&e, &scaled, &exact).is_ge());
}

/// The remainder the ceiling valuation rounds on, `amount·price mod 10^7`, through the calls it makes.
fn ceiling_remainder(e: &Env, asset: &soroban_sdk::Address, amount: i128) -> I256 {
    let price = oracle::get_asset_price(e, &mut crate::oracle::Prices::new(e), asset).unwrap();
    let numerator = math_utils::i256(e, price).mul(&math_utils::i256(e, amount));
    numerator.mul(&math_utils::i256(e, 1)).rem_euclid(&math_utils::i256(e, math_utils::pow10(7)))
}

/// Part 1 of 2 of `a_ceiling_valuation_is_at_least_the_exact_value`: a holding whose worth divides exactly by `10^7`.
#[rule]
pub fn an_exact_ceiling_valuation_is_at_least_the_exact_value() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let asset = priced_asset(&e);
    let amount: i128 = nondet();
    cvlr_assume!(0 <= amount && amount <= i64::MAX as i128);

    let ceil = oracle::get_asset_value_ceil(&e, &mut prices, amount, &asset, 7).unwrap();
    let (exact, scaled) = exact_and_scaled(&e, &asset, amount, ceil);
    cvlr_assume!(sign(&e, &ceiling_remainder(&e, &asset, amount)).is_eq());

    cvlr_assert!(cmp(&e, &scaled, &exact).is_ge());
}

/// Part 2 of 2: a holding whose worth leaves a remainder.
#[rule]
pub fn an_inexact_ceiling_valuation_is_at_least_the_exact_value() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let asset = priced_asset(&e);
    let amount: i128 = nondet();
    cvlr_assume!(0 <= amount && amount <= i64::MAX as i128);

    let ceil = oracle::get_asset_value_ceil(&e, &mut prices, amount, &asset, 7).unwrap();
    let (exact, scaled) = exact_and_scaled(&e, &asset, amount, ceil);
    cvlr_assume!(!sign(&e, &ceiling_remainder(&e, &asset, amount)).is_eq());

    cvlr_assert!(cmp(&e, &scaled, &exact).is_ge());
}

/// **Valued down, a larger holding is never worth less.**
#[rule]
pub fn more_of_an_asset_is_worth_no_less() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let asset = priced_asset(&e);
    let (less, more): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 <= less && less <= more && more <= i64::MAX as i128);

    let value_less = oracle::get_asset_value_floor(&e, &mut prices, less, &asset, 7).unwrap();
    let value_more = oracle::get_asset_value_floor(&e, &mut prices, more, &asset, 7).unwrap();

    cvlr_assert!(value_less <= value_more);
}

/// **A value is never negative at a positive price, rounded either way.**
#[rule]
pub fn a_value_is_never_negative_at_a_positive_price() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let asset = priced_asset(&e);
    let amount: i128 = nondet();
    cvlr_assume!(0 <= amount && amount <= i64::MAX as i128);

    cvlr_assert!(oracle::get_asset_value_floor(&e, &mut prices, amount, &asset, 7).unwrap() >= 0);
    cvlr_assert!(oracle::get_asset_value_ceil(&e, &mut prices, amount, &asset, 7).unwrap() >= 0);
}

/// Reachability: a positive holding of a `priced_asset` whose two roundings differ by one.
#[rule]
pub fn a_rounded_valuation_is_reachable() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let asset = priced_asset(&e);
    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);

    let floor = oracle::get_asset_value_floor(&e, &mut prices, amount, &asset, 7).unwrap();
    let ceil = oracle::get_asset_value_ceil(&e, &mut prices, amount, &asset, 7).unwrap();

    cvlr_satisfy!(ceil == floor + 1);
}

/// Pins a fixed price for this run, so a rule can pin an amount boundary against it.
fn asset_priced_at(e: &Env, price: i128) -> soroban_sdk::Address {
    let asset = nondet_address(e);
    crate::certora_spec::external::pin_price(e, &asset, price);
    asset
}

/// **At the 14-decimal price of one dollar, a 7-decimal holding is valued down up to
/// 17014118346046923173168730371588 and refused above it.**
#[rule]
pub fn valuing_a_holding_is_refused_exactly_above_its_measured_ceiling() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let asset = asset_priced_at(&e, 100_000_000_000_000);
    let amount: i128 = nondet();
    cvlr_assume!(amount >= 0);

    cvlr_assert!(
        oracle::get_asset_value_floor(&e, &mut prices, amount, &asset, 7).is_err()
            == (amount > 17_014_118_346_046_923_173_168_730_371_588)
    );
}

/// **A positive price at or below `10^7`, the token's own scale, values every holding both ways**, so only a price
/// above it can put a valuation out of reach at all.
#[rule]
pub fn a_price_within_the_token_scale_values_every_holding() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let price: i128 = nondet();
    cvlr_assume!(0 < price && price <= 10_000_000);
    let asset = asset_priced_at(&e, price);
    let amount: i128 = nondet();
    cvlr_assume!(amount >= 0);

    cvlr_assert!(oracle::get_asset_value_floor(&e, &mut prices, amount, &asset, 7).is_ok());
    cvlr_assert!(oracle::get_asset_value_ceil(&e, &mut prices, amount, &asset, 7).is_ok());
}

/// **The two roundings do not share a domain**: at a price of 10 000 001, one holding floors to exactly
/// `i128::MAX` and is refused when ceiled.
#[rule]
pub fn the_ceiling_valuation_refuses_one_holding_more_than_the_floor() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let asset = asset_priced_at(&e, 10_000_001);
    let amount: i128 = 170_141_166_446_352_587_096_428_594_073_024_698_425;

    cvlr_assert!(
        oracle::get_asset_value_floor(&e, &mut prices, amount, &asset, 7) == Ok(i128::MAX)
    );
    cvlr_assert!(oracle::get_asset_value_ceil(&e, &mut prices, amount, &asset, 7).is_err());
}

/// Reachability: at the one-dollar price, some holding is refused when valued down.
#[rule]
pub fn a_refused_valuation_is_reachable() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let asset = asset_priced_at(&e, 100_000_000_000_000);
    let amount: i128 = nondet();
    cvlr_assume!(amount >= 0);

    cvlr_satisfy!(oracle::get_asset_value_floor(&e, &mut prices, amount, &asset, 7).is_err());
}
