//! Native twins of the batch rules (`batch_rules.rs`). They drive the real `submit_requests_batch` entry
//! point, so the transfers and authorization the rules cannot model run here.
#![cfg(test)]

use market::{
    error::MCError,
    obligation::ObligationKey,
    request::{Request, StandardRequest},
};
use soroban_sdk::{Address, testutils::Ledger as _, vec as svec};

use crate::{DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture};

#[test]
fn prop_a_batch_leaves_no_flash_reservation() {
    let TestMarketFixture { e, contract_client, contract_id, users, usdc_pool_address, .. } =
        TestMarketFixture::new();
    contract_client.deposit(
        &ObligationKey::new(users[1].clone()),
        &usdc_pool_address,
        &(100 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );

    let reserved = |pool: &Address| {
        e.as_contract(&contract_id, || market::storage::get_flash_reserved(&e, pool))
    };
    let mut fired = 0;
    for flashed in [1i128, DEFAULT_DEPOSIT_AMOUNT, 50 * DEFAULT_DEPOSIT_AMOUNT] {
        let batch = svec![
            &e,
            Request::FlashBorrow(StandardRequest {
                amount: flashed,
                pool_address: usdc_pool_address.clone(),
            }),
            Request::Deposit(StandardRequest {
                amount: DEFAULT_DEPOSIT_AMOUNT,
                pool_address: usdc_pool_address.clone(),
            }),
        ];
        if contract_client
            .try_submit_requests_batch(&ObligationKey::new(users[0].clone()), &batch, &None)
            .is_err()
        {
            continue;
        }
        assert_eq!(reserved(&usdc_pool_address), 0, "a reservation outlived the batch");
        fired += 1;
    }
    assert!(fired > 0, "no batch went through, so the rule proves nothing");
}

#[test]
fn prop_a_batch_never_lowers_the_share_rate() {
    let mut fired = 0;
    for flashed in [1i128, DEFAULT_DEPOSIT_AMOUNT, 50 * DEFAULT_DEPOSIT_AMOUNT] {
        let TestMarketFixture {
            e,
            contract_client,
            users,
            usdc_pool_address,
            gold_pool_address,
            ..
        } = TestMarketFixture::new();
        contract_client.deposit(
            &ObligationKey::new(users[1].clone()),
            &usdc_pool_address,
            &(100 * DEFAULT_DEPOSIT_AMOUNT),
            &None,
        );
        // Accrue first: at a share rate of exactly one the flooring never bites.
        let borrower = ObligationKey::new(users[2].clone());
        contract_client.add_collateral(
            &borrower,
            &gold_pool_address,
            &(10 * DEFAULT_DEPOSIT_AMOUNT),
            &None,
        );
        contract_client.borrow(&borrower, &usdc_pool_address, &(2 * DEFAULT_DEPOSIT_AMOUNT), &None);
        e.ledger().with_mut(|li| li.timestamp += 30 * 24 * 60 * 60);
        contract_client.refresh_pool(&usdc_pool_address);

        let before = contract_client.get_pool(&usdc_pool_address);
        let (supply_before, shares_before) =
            (before.total_supply().unwrap(), before.total_j_tokens);

        let batch = svec![
            &e,
            Request::FlashBorrow(StandardRequest {
                amount: flashed,
                pool_address: usdc_pool_address.clone(),
            }),
            Request::Deposit(StandardRequest {
                amount: DEFAULT_DEPOSIT_AMOUNT,
                pool_address: usdc_pool_address.clone(),
            }),
        ];
        if contract_client
            .try_submit_requests_batch(&ObligationKey::new(users[0].clone()), &batch, &None)
            .is_err()
        {
            continue;
        }

        let after = contract_client.get_pool(&usdc_pool_address);
        let (supply_after, shares_after) = (after.total_supply().unwrap(), after.total_j_tokens);
        assert!(shares_after >= shares_before);
        assert!(
            supply_after * shares_before >= supply_before * shares_after,
            "a batch flashing {flashed} lowered the share rate"
        );
        fired += 1;
    }
    assert!(fired > 0, "no batch went through, so the rule proves nothing");
}

#[test]
fn prop_a_batch_holds_at_most_one_flash_borrow() {
    let TestMarketFixture {
        e, contract_client, users, usdc_pool_address, gold_pool_address, ..
    } = TestMarketFixture::new();
    for pool in [&usdc_pool_address, &gold_pool_address] {
        contract_client.deposit(
            &ObligationKey::new(users[1].clone()),
            pool,
            &(10 * DEFAULT_DEPOSIT_AMOUNT),
            &None,
        );
    }

    let two_flashes = |first: &Address, second: &Address, amount: i128| {
        let batch = svec![
            &e,
            Request::FlashBorrow(StandardRequest { amount, pool_address: first.clone() }),
            Request::FlashBorrow(StandardRequest { amount, pool_address: second.clone() }),
        ];
        contract_client
            .try_submit_requests_batch(&ObligationKey::new(users[0].clone()), &batch, &None)
            .err()
    };
    for (first, second) in
        [(&usdc_pool_address, &usdc_pool_address), (&usdc_pool_address, &gold_pool_address)]
    {
        assert_eq!(
            two_flashes(first, second, DEFAULT_DEPOSIT_AMOUNT),
            Some(Ok(MCError::FlashBorrowAlreadyRegistered)),
            "two flash borrows were accepted in one batch"
        );
    }

    // At the payable boundary the register refuses; one unit past it the liquidity gate answers first.
    let payable = contract_client.get_pool(&usdc_pool_address).total_available().unwrap();
    assert_eq!(payable, contract_client.get_pool(&gold_pool_address).total_available().unwrap());
    assert_eq!(
        two_flashes(&usdc_pool_address, &gold_pool_address, payable),
        Some(Ok(MCError::FlashBorrowAlreadyRegistered))
    );
    assert_eq!(
        two_flashes(&usdc_pool_address, &gold_pool_address, payable + 1),
        Some(Ok(MCError::NotEnoughPoolFunds)),
        "past the payable cash the refusal is no longer the register's"
    );
}

#[test]
fn prop_an_empty_batch_changes_nothing() {
    let TestMarketFixture { e, contract_client, users, usdc_pool_address, .. } =
        TestMarketFixture::new();
    contract_client.deposit(
        &ObligationKey::new(users[1].clone()),
        &usdc_pool_address,
        &(10 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );

    let before = contract_client.get_pool(&usdc_pool_address);
    let key = ObligationKey::new(users[0].clone());
    contract_client.submit_requests_batch(&key, &svec![&e], &None);
    let after = contract_client.get_pool(&usdc_pool_address);

    assert_eq!(after.total_available, before.total_available);
    assert_eq!(after.total_j_tokens, before.total_j_tokens);
    assert!(
        contract_client.try_get_user_obligation(&key).is_err(),
        "an empty batch created an obligation"
    );
}
