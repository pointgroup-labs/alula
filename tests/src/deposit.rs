#![cfg(test)]

use market::{
    constants::*,
    error::MCError,
    obligation::ObligationKey,
    pool::{PoolConfig, PoolHealthConfig},
};
use soroban_sdk::{
    Address,
    testutils::{Address as _, Ledger},
};

use crate::{
    DEFAULT_COLLATERAL_AMOUNT, DEFAULT_DEPOSIT_AMOUNT, DEFAULT_USER_ASSET_MINT_AMOUNT,
    TestMarketFixture, get_obligation_collateral, get_obligation_initially_borrowed,
    get_obligation_j_tokens_as_tokens, get_pool_total_available, get_pool_total_collateral,
    get_pool_total_supply,
};

#[test]
fn test_deposit() {
    let TestMarketFixture {
        e, contract_client, gold_pool_address, users, gold_token_client, ..
    } = TestMarketFixture::new();
    let creditor = &users[0];

    let creditor_balance_before = gold_token_client.balance(creditor);
    contract_client.deposit(
        &ObligationKey::new(creditor.clone()),
        &gold_pool_address,
        &DEFAULT_DEPOSIT_AMOUNT,
        &None,
    );
    let creditor_balance_after = gold_token_client.balance(creditor);

    assert_eq!(
        creditor_balance_before.checked_sub(creditor_balance_after).unwrap(),
        DEFAULT_DEPOSIT_AMOUNT
    );

    let pool_total_available = get_pool_total_available(&contract_client, &gold_pool_address);
    let pool_total_supply = get_pool_total_supply(&contract_client, &gold_pool_address).unwrap();

    assert_eq!(pool_total_available, DEFAULT_DEPOSIT_AMOUNT);
    assert_eq!(pool_total_supply, DEFAULT_DEPOSIT_AMOUNT);

    let obligation_j_tokens_as_tokens =
        get_obligation_j_tokens_as_tokens(&e, &contract_client, creditor, &gold_pool_address)
            .unwrap();

    assert_eq!(obligation_j_tokens_as_tokens, DEFAULT_DEPOSIT_AMOUNT);
    assert_eq!(
        get_obligation_initially_borrowed(&contract_client, creditor, &gold_pool_address),
        Err(MCError::BorrowPositionDoesNotExist)
    );
}

#[test]
fn test_deposit_zero() {
    let TestMarketFixture { contract_client, usdc_token_address, users, .. } =
        TestMarketFixture::new();
    let creditor = &users[0];

    assert_eq!(
        contract_client.try_deposit(
            &ObligationKey::new(creditor.clone()),
            &usdc_token_address,
            &0,
            &None
        ),
        Err(Ok(MCError::InvalidInputAmount))
    );
}

#[test]
fn test_exceed_supply_limit() {
    #[allow(clippy::inconsistent_digit_grouping)]
    const SUPPLY_LIMIT: i128 = 1_000_000_0000000;

    let pool_config = PoolConfig {
        health_config: PoolHealthConfig { supply_limit: SUPPLY_LIMIT, ..Default::default() },
        ..Default::default()
    };

    let TestMarketFixture { contract_client, usdc_token_address, users, .. } =
        TestMarketFixture::new_with_pool_config(pool_config);
    let creditor = &users[0];

    contract_client.deposit(
        &ObligationKey::new(creditor.clone()),
        &usdc_token_address,
        &SUPPLY_LIMIT,
        &None,
    );

    assert_eq!(
        contract_client.try_deposit(
            &ObligationKey::new(creditor.clone()),
            &usdc_token_address,
            &1,
            &None
        ),
        Err(Ok(MCError::PoolSupplyLimitExceeded)),
    );
}

/// Collateral sits outside `total_supply`, so the limit adds it back: deposits and collateral share one
/// cap, whichever arrives first, and an oversized request fails on the cap rather than overflowing.
#[test]
fn test_the_supply_limit_bounds_deposits_and_collateral() {
    const SUPPLY_LIMIT: i128 = 1_000;
    const FIRST: i128 = 700;

    let pool_config = PoolConfig {
        health_config: PoolHealthConfig { supply_limit: SUPPLY_LIMIT, ..Default::default() },
        ..Default::default()
    };
    let TestMarketFixture { contract_client, usdc_pool_address, gold_pool_address, users, .. } =
        TestMarketFixture::new_with_pool_config(pool_config);
    let lender = ObligationKey::new(users[0].clone());
    let pledger = ObligationKey::new(users[1].clone());
    let room = |pool: &Address| {
        SUPPLY_LIMIT
            - get_pool_total_supply(&contract_client, pool).unwrap()
            - get_pool_total_collateral(&contract_client, pool)
    };

    contract_client.deposit(&lender, &usdc_pool_address, &FIRST, &None);
    let left = room(&usdc_pool_address);
    assert_eq!(
        contract_client.try_add_collateral(&pledger, &usdc_pool_address, &(left + 1), &None),
        Err(Ok(MCError::PoolSupplyLimitExceeded)),
    );
    contract_client.add_collateral(&pledger, &usdc_pool_address, &left, &None);

    contract_client.add_collateral(&pledger, &gold_pool_address, &FIRST, &None);
    let left = room(&gold_pool_address);
    assert_eq!(
        contract_client.try_deposit(&lender, &gold_pool_address, &(left + 1), &None),
        Err(Ok(MCError::PoolSupplyLimitExceeded)),
    );
    contract_client.deposit(&lender, &gold_pool_address, &left, &None);

    assert_eq!(
        contract_client.try_deposit(&lender, &usdc_pool_address, &i128::MAX, &None),
        Err(Ok(MCError::PoolSupplyLimitExceeded)),
    );
    assert_eq!(
        contract_client.try_add_collateral(&pledger, &gold_pool_address, &i128::MAX, &None),
        Err(Ok(MCError::PoolSupplyLimitExceeded)),
    );
}

#[test]
fn test_add_collateral() {
    let TestMarketFixture { contract_client, gold_pool_address, users, gold_token_client, .. } =
        TestMarketFixture::new();
    let creditor = &users[0];

    let creditor_balance_before = gold_token_client.balance(creditor);
    contract_client.add_collateral(
        &ObligationKey::new(creditor.clone()),
        &gold_pool_address,
        &DEFAULT_COLLATERAL_AMOUNT,
        &None,
    );
    let creditor_balance_after = gold_token_client.balance(creditor);

    assert_eq!(
        creditor_balance_before.checked_sub(creditor_balance_after).unwrap(),
        DEFAULT_DEPOSIT_AMOUNT
    );

    let obligation_collateral =
        get_obligation_collateral(&contract_client, creditor, &gold_pool_address).unwrap();
    assert_eq!(obligation_collateral, DEFAULT_COLLATERAL_AMOUNT);

    let pool_collateral = get_pool_total_collateral(&contract_client, &gold_pool_address);
    assert_eq!(pool_collateral, DEFAULT_COLLATERAL_AMOUNT);
}

#[test]
fn test_add_collateral_zero() {
    let TestMarketFixture { contract_client, gold_pool_address, users, .. } =
        TestMarketFixture::new();
    let creditor = &users[0];

    assert_eq!(
        contract_client.try_add_collateral(
            &ObligationKey::new(creditor.clone()),
            &gold_pool_address,
            &0,
            &None
        ),
        Err(Ok(MCError::InvalidInputAmount))
    );
}

#[test]
fn test_add_collateral_negative() {
    let TestMarketFixture { contract_client, gold_pool_address, users, .. } =
        TestMarketFixture::new();
    let creditor = &users[0];

    assert_eq!(
        contract_client.try_add_collateral(
            &ObligationKey::new(creditor.clone()),
            &gold_pool_address,
            &-1,
            &None
        ),
        Err(Ok(MCError::InvalidInputAmount))
    );
}

#[test]
fn test_deposit_non_existing_tokens() {
    const DEPOSIT_AMOUNT: i128 = DEFAULT_USER_ASSET_MINT_AMOUNT + 1;

    let TestMarketFixture { contract_client, users, gold_pool_address, .. } =
        TestMarketFixture::new();
    let creditor = &users[0];

    assert!(
        contract_client
            .try_deposit(
                &ObligationKey::new(creditor.clone()),
                &gold_pool_address,
                &DEPOSIT_AMOUNT,
                &None
            )
            .is_err()
    );
}

#[test]
fn test_deposit_negative() {
    let TestMarketFixture { contract_client, gold_pool_address, users, .. } =
        TestMarketFixture::new();
    let creditor = &users[0];

    assert_eq!(
        contract_client.try_deposit(
            &ObligationKey::new(creditor.clone()),
            &gold_pool_address,
            &-1,
            &None
        ),
        Err(Ok(MCError::InvalidInputAmount))
    );
}

#[test]
fn test_deposit_pool_does_not_exist() {
    let TestMarketFixture { e, contract_client, users, .. } = TestMarketFixture::new();
    let creditor = &users[0];

    let missing_pool_address = Address::generate(&e);

    assert_eq!(
        contract_client.try_deposit(
            &ObligationKey::new(creditor.clone()),
            &missing_pool_address,
            &DEFAULT_DEPOSIT_AMOUNT,
            &None
        ),
        Err(Ok(MCError::PoolDoesNotExist))
    );
}

#[test]
fn test_deposit_multiple_shareholders() {
    let TestMarketFixture {
        e, contract_client, gold_pool_address, usdc_pool_address, users, ..
    } = TestMarketFixture::new();
    let creditor_1 = &users[0];
    let creditor_2 = &users[1];
    let borrower = &users[2];

    contract_client.deposit(
        &ObligationKey::new(creditor_1.clone()),
        &gold_pool_address,
        &DEFAULT_DEPOSIT_AMOUNT,
        &None,
    );
    contract_client.deposit(
        &ObligationKey::new(creditor_2.clone()),
        &gold_pool_address,
        &(DEFAULT_DEPOSIT_AMOUNT / 2),
        &None,
    );

    let pool_available = get_pool_total_available(&contract_client, &gold_pool_address);
    let obligation_1_j_tokens_as_tokens =
        get_obligation_j_tokens_as_tokens(&e, &contract_client, creditor_1, &gold_pool_address)
            .unwrap();
    let obligation_2_j_tokens_as_tokens =
        get_obligation_j_tokens_as_tokens(&e, &contract_client, creditor_2, &gold_pool_address)
            .unwrap();

    assert_eq!(pool_available, (3 * DEFAULT_DEPOSIT_AMOUNT) / 2);
    assert_eq!(obligation_1_j_tokens_as_tokens, DEFAULT_DEPOSIT_AMOUNT);
    assert_eq!(obligation_2_j_tokens_as_tokens, DEFAULT_DEPOSIT_AMOUNT / 2);

    // -- Accrue debt on the pool --

    // - Borrow to have a non-zero supply APY -
    const BORROWER_BORROWED: i128 = DEFAULT_DEPOSIT_AMOUNT / 3;

    contract_client.deposit(
        &ObligationKey::new(borrower.clone()),
        &usdc_pool_address,
        &DEFAULT_DEPOSIT_AMOUNT,
        &None,
    );
    contract_client.borrow(
        &ObligationKey::new(borrower.clone()),
        &gold_pool_address,
        &BORROWER_BORROWED,
        &None,
    );

    // - Wait 1 month -

    e.ledger().with_mut(|li| {
        li.timestamp += SECONDS_IN_YEAR / 12;
    });
    contract_client.refresh_pool(&gold_pool_address);

    // - Assert that the total debt has increased -

    let pool_total_available = get_pool_total_available(&contract_client, &gold_pool_address);
    let pool_total_supply = get_pool_total_supply(&contract_client, &gold_pool_address).unwrap();
    let obligation_1_j_tokens_as_tokens =
        get_obligation_j_tokens_as_tokens(&e, &contract_client, creditor_1, &gold_pool_address)
            .unwrap();
    let obligation_2_j_tokens_as_tokens =
        get_obligation_j_tokens_as_tokens(&e, &contract_client, creditor_2, &gold_pool_address)
            .unwrap();

    assert_eq!(pool_total_available, (3 * DEFAULT_DEPOSIT_AMOUNT) / 2 - BORROWER_BORROWED);
    assert!(pool_total_supply > (3 * DEFAULT_DEPOSIT_AMOUNT) / 2);
    assert!(obligation_1_j_tokens_as_tokens > DEFAULT_DEPOSIT_AMOUNT);
    assert!(obligation_2_j_tokens_as_tokens > DEFAULT_DEPOSIT_AMOUNT / 2);
}
