// use aggregated_oracle::PriceFeedClient;
use sep_40_oracle::{Asset, PriceFeedClient};
use soroban_sdk::{Address, Env, Map};

use crate::{
    constants::*,
    error::MCError,
    math_utils::{self, MathUtils},
    storage::{self},
};

/// Prices read so far in this invocation. It starts empty at each entry point and never reaches storage,
/// so a price is reused within one call and never by a later transaction in the same ledger.
pub type Prices = Map<Address, i128>;

// Fetches the latest price for a given asset from the oracle contract.
// Validates that the price is non-negative and not stale.
// The price is expected to be in the format defined by the oracle (e.g., scaled by 10^decimals).
//
// # Arguments
// * `e` - The Soroban environment.
// * `token_address` - The address of the token/asset for which the price is requested.
//
// # Returns
// * `Ok(i128)` - The latest price of the asset if available and valid.
// * `Err(MCError)` - An error if the price is not available, stale
#[cfg_attr(
    feature = "certora-modular",
    crate::summarized(crate::certora_spec::modular_prices::price)
)]
pub fn get_asset_price(
    e: &Env,
    prices: &mut Prices,
    token_address: &Address,
) -> Result<i128, MCError> {
    if let Some(price) = prices.get(token_address.clone()) {
        return Ok(price);
    }

    let oracle = storage::get_oracle(e);
    let oracle_contract = PriceFeedClient::new(e, &oracle);

    let asset = Asset::Stellar(token_address.clone());

    #[cfg(not(feature = "certora"))]
    let answer = oracle_contract.lastprice(&asset);
    #[cfg(feature = "certora")]
    let answer = crate::certora_spec::external::lastprice(&oracle_contract, &asset);
    let price_data = answer.ok_or(MCError::OracleDoesNotKnowAssetPrice)?;
    if price_data.price <= 0 {
        return Err(MCError::NonPositiveOraclePrice);
    }

    // Validate price is not too old and not from the future
    let now = e.ledger().timestamp();
    let age = now.saturating_sub(price_data.timestamp);
    if age > MAX_ORACLE_PRICE_AGE_SECONDS || price_data.timestamp > now {
        return Err(MCError::OracleStalePrice);
    }

    prices.set(token_address.clone(), price_data.price);

    Ok(price_data.price)
}

// -- Amount => Value conversions --

/// Returns the value of a given asset amount, scaled by the oracle's price decimals, floored
///
/// The calculation performed is: (amount * price) / 10^(token_decimals)
///
/// # Arguments
/// * `e` - The Soroban environment.
/// * `amount` - The amount of the asset, scaled by 10^(token_decimals)
/// * `token_address` - The address of the token/asset
/// * `token_decimals` - The decimal precision of the token
///
/// # Returns
/// * `Ok(i128)` - The calculated value of the asset amount, scaled by the oracle's decimals
/// * `Err(MCError)` - An error if the price is unavailable, stale, or if a math overflow occurs
#[cfg_attr(
    feature = "certora-modular",
    crate::summarized(crate::certora_spec::modular_risk::asset_value_floor)
)]
pub fn get_asset_value_floor(
    e: &Env,
    prices: &mut Prices,
    amount: i128,
    token_address: &Address,
    token_decimals: u32,
) -> Result<i128, MCError> {
    let price = math_utils::i256(e, get_asset_price(e, prices, token_address)?);
    let amount = math_utils::i256(e, amount);

    let numerator = price.mul(&amount);
    let denominator = math_utils::i256(e, math_utils::pow10(token_decimals));

    let value = numerator.div(&denominator);

    math_utils::narrow(e, &value).map_over_or_underflow()
}

/// Returns the value of a given asset amount, scaled by the oracle's price decimals, ceiled
///
/// The calculation performed is: (amount * price) / 10^(token_decimals)
///
/// # Arguments
/// * `e` - The Soroban environment.
/// * `amount` - The amount of the asset, scaled by 10^(token_decimals)
/// * `token_address` - The address of the token/asset
/// * `token_decimals` - The decimal precision of the token
///
/// # Returns
/// * `Ok(i128)` - The calculated value of the asset amount, scaled by the oracle's decimals
/// * `Err(MCError)` - An error if the price is unavailable, stale, or if a math overflow occurs
#[cfg_attr(
    feature = "certora-modular",
    crate::summarized(crate::certora_spec::modular_ceilings::asset_value_ceil)
)]
pub fn get_asset_value_ceil(
    e: &Env,
    prices: &mut Prices,
    amount: i128,
    token_address: &Address,
    token_decimals: u32,
) -> Result<i128, MCError> {
    let price = math_utils::i256(e, get_asset_price(e, prices, token_address)?);
    let amount = math_utils::i256(e, amount);

    let numerator = price.mul(&amount);
    let denominator = math_utils::i256(e, math_utils::pow10(token_decimals));

    let value =
        math_utils::i256_fixed_div_ceil(e, &numerator, &denominator, &math_utils::i256(e, 1));

    math_utils::narrow(e, &value).map_over_or_underflow()
}

// -- Value => Amount conversions --

/// Returns the amount of a given asset for a specific value, floored
///
/// The calculation performed is: (value * 10^token_decimals) / price
///
/// # Arguments
/// * `e` - The Soroban environment
/// * `value` - The value of the asset, scaled by the oracle's price decimals
/// * `token_address` - The address of the token/asset
/// * `token_decimals` - The decimal precision of the token
///
/// # Returns
/// * `Ok(i128)` - The calculated amount of the asset, scaled by 10^(token_decimals)
/// * `Err(MCError)` - An error if the price is unavailable, stale, or if a math overflow occurs
#[cfg_attr(
    feature = "certora-modular",
    crate::summarized(crate::certora_spec::modular_risk::asset_amount_floor)
)]
pub fn get_asset_amount_floor(
    e: &Env,
    prices: &mut Prices,
    value: i128,
    token_address: &Address,
    token_decimals: u32,
) -> Result<i128, MCError> {
    let price = math_utils::i256(e, get_asset_price(e, prices, token_address)?);
    let value_i256 = math_utils::i256(e, value);

    let token_scale = math_utils::i256(e, math_utils::pow10(token_decimals));
    let numerator = value_i256.mul(&token_scale);

    let amount = numerator.div(&price);

    math_utils::narrow(e, &amount).map_over_or_underflow()
}

/// Returns the amount of a given asset for a specific value, ceiled
#[cfg_attr(
    feature = "certora-modular",
    crate::summarized(crate::certora_spec::modular_ceilings::asset_amount_ceil)
)]
pub fn get_asset_amount_ceil(
    e: &Env,
    prices: &mut Prices,
    value: i128,
    token_address: &Address,
    token_decimals: u32,
) -> Result<i128, MCError> {
    let price = math_utils::i256(e, get_asset_price(e, prices, token_address)?);
    let value_i256 = math_utils::i256(e, value);

    let token_scale = math_utils::i256(e, math_utils::pow10(token_decimals));
    let numerator = value_i256.mul(&token_scale);

    let amount = math_utils::i256_fixed_div_ceil(e, &numerator, &price, &math_utils::i256(e, 1));

    math_utils::narrow(e, &amount).map_over_or_underflow()
}

/// Retrieves the decimal precision used by the oracle for price values
///
/// # Arguments
/// * `e` - The Soroban environment
///
/// # Returns
/// * `u32` - The number of decimal places used by the price feed (e.g., 7, 9, or 18)
///
/// # Panics
/// * Panics if the oracle contract call fails, as the protocol cannot safely
///   perform valuations without knowing the price scale
pub fn get_oracle_price_decimals(e: &Env) -> u32 {
    #[cfg(feature = "certora-oracle-model")]
    {
        let key = soroban_sdk::symbol_short!("CRTdec");
        let decimals: u32 =
            e.storage().instance().get(&key).unwrap_or_else(cvlr::nondet::nondet::<u32>);
        cvlr::asserts::cvlr_assume!(decimals <= 38);
        e.storage().instance().set(&key, &decimals);
        decimals
    }

    #[cfg(not(feature = "certora-oracle-model"))]
    {
        #[cfg(feature = "certora-modular")]
        if crate::certora_spec::modular_cover::decimals_modeled() {
            return crate::certora_spec::modular_cover::modeled_decimals(e);
        }

        let oracle_address = storage::get_oracle(e);
        let oracle_contract = PriceFeedClient::new(e, &oracle_address);

        oracle_contract.decimals()
    }
}
