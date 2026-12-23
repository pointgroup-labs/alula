#![cfg(test)]

use market::{error::MCError, obligation::ObligationKey};
use sep_40_oracle::testutils::Asset;
use soroban_sdk::{Symbol, testutils::Ledger, vec};

use crate::{
    DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture, make_oracle_prices_equal,
    make_oracle_prices_negative, make_oracle_prices_zero,
};

#[test]
fn test_get_oracle_price_decimals() {
    let TestMarketFixture { contract_client, .. } = TestMarketFixture::new();

    let decimals = contract_client.get_oracle_price_decimals();
    assert_eq!(decimals, 14);
}

#[test]
fn test_get_pool_asset_oracle_price() {
    let TestMarketFixture { contract_client, usdc_pool_address, .. } = TestMarketFixture::new();

    let price = contract_client.get_pool_asset_oracle_price(&usdc_pool_address);
    assert!(price.is_positive());
}

#[test]
fn test_zero_oracle_price_is_not_accepted() {
    let TestMarketFixture { e, contract_client, usdc_pool_address, oracle_client, .. } =
        TestMarketFixture::new();

    let price = contract_client.get_pool_asset_oracle_price(&usdc_pool_address);
    assert!(price.is_positive());

    make_oracle_prices_zero(&e, &oracle_client);
    e.ledger().with_mut(|li| li.timestamp += 1_u64); // invalidate oracle cache

    assert_eq!(
        contract_client.try_get_pool_asset_oracle_price(&usdc_pool_address),
        Err(Ok(MCError::NonPositiveOraclePrice))
    );
}

#[test]
fn test_negative_oracle_price_is_not_accepted() {
    let TestMarketFixture { e, contract_client, usdc_pool_address, oracle_client, .. } =
        TestMarketFixture::new();

    let price = contract_client.get_pool_asset_oracle_price(&usdc_pool_address);
    assert!(price.is_positive());

    make_oracle_prices_negative(&e, &oracle_client);
    e.ledger().with_mut(|li| li.timestamp += 1_u64); // invalidate oracle cache

    assert_eq!(
        contract_client.try_get_pool_asset_oracle_price(&usdc_pool_address),
        Err(Ok(MCError::NonPositiveOraclePrice))
    );
}

/// The constructor refuses a feed above 38 decimals, but a feed can move its scale later: the
/// minimum collateral check must then return an error instead of trapping, and a lender with no
/// debt can still withdraw.
#[test]
fn test_an_oracle_that_outgrows_its_scale_returns_an_error() {
    let TestMarketFixture {
        e,
        contract_client,
        contract_admin,
        oracle_client,
        gold_pool_address,
        btc_pool_address,
        usdc_pool_address,
        users,
        ..
    } = TestMarketFixture::new();
    let borrower = ObligationKey::new(users[0].clone());
    let lender = ObligationKey::new(users[1].clone());

    contract_client.deposit(&borrower, &gold_pool_address, &(2 * DEFAULT_DEPOSIT_AMOUNT), &None);
    contract_client.deposit(&lender, &usdc_pool_address, &(2 * DEFAULT_DEPOSIT_AMOUNT), &None);

    oracle_client.set_data(
        &contract_admin,
        &Asset::Other(Symbol::new(&e, "USD")),
        &vec![
            &e,
            Asset::Stellar(gold_pool_address.clone()),
            Asset::Stellar(btc_pool_address.clone()),
            Asset::Stellar(usdc_pool_address.clone()),
        ],
        &39,
        &123,
    );
    make_oracle_prices_equal(&e, &oracle_client);
    e.ledger().with_mut(|li| li.timestamp += 1);

    assert_eq!(
        contract_client.try_borrow(&borrower, &usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None),
        Err(Ok(MCError::OracleDecimalsUnsupported))
    );
    contract_client.withdraw(&lender, &usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
}
