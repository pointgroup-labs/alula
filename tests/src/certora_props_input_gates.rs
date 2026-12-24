//! Native twins of the input gates (`input_gate_rules.rs`), the modeled health rules
//! (`modeled_health_rules.rs`) and the flash-borrow freeze rule (`flash_borrow_rules.rs`). The input
//! gates run before any pool or provider is read, so a rule and its twin run the same code.
#![cfg(test)]

use market::{error::MCError, obligation::ObligationKey};
use soroban_sdk::{BytesN, testutils::Address as _, vec as svec};

use crate::{DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture};

#[test]
fn prop_liquidating_with_one_pool_twice_or_oneself_is_refused() {
    let TestMarketFixture {
        e, contract_client, users, usdc_pool_address, gold_pool_address, ..
    } = TestMarketFixture::new();
    let liquidator = &users[0];
    let borrower = ObligationKey::new(users[1].clone());

    assert_eq!(
        contract_client
            .try_liquidate(liquidator, &borrower, &usdc_pool_address, &usdc_pool_address, &1, &0)
            .err(),
        Some(Ok(MCError::InvalidLiquidationInputs)),
        "one pool named twice was accepted"
    );
    // A seeded key names the same user, so it is self-liquidation too.
    for self_key in [
        ObligationKey::new(liquidator.clone()),
        ObligationKey::new_with_seed(liquidator.clone(), BytesN::from_array(&e, &[7u8; 32])),
    ] {
        assert_eq!(
            contract_client
                .try_liquidate(
                    liquidator,
                    &self_key,
                    &usdc_pool_address,
                    &gold_pool_address,
                    &1,
                    &0
                )
                .err(),
            Some(Ok(MCError::InvalidLiquidationInputs)),
            "self-liquidation through {self_key:?} was accepted"
        );
    }
}

#[test]
fn prop_liquidating_for_a_non_positive_amount_is_refused() {
    let TestMarketFixture { contract_client, users, usdc_pool_address, gold_pool_address, .. } =
        TestMarketFixture::new();
    let borrower = ObligationKey::new(users[1].clone());
    for repay_amount in [0i128, -1, -DEFAULT_DEPOSIT_AMOUNT] {
        assert_eq!(
            contract_client
                .try_liquidate(
                    &users[0],
                    &borrower,
                    &usdc_pool_address,
                    &gold_pool_address,
                    &repay_amount,
                    &0
                )
                .err(),
            Some(Ok(MCError::InvalidInputAmount)),
            "a repayment of {repay_amount} was accepted"
        );
    }
}

#[test]
fn prop_a_malformed_swap_path_is_refused() {
    let TestMarketFixture {
        e, contract_client, users, usdc_token_address, gold_token_address, ..
    } = TestMarketFixture::new();
    let key = ObligationKey::new(users[0].clone());
    let provider = soroban_sdk::Address::generate(&e);

    for path in [
        svec![&e],
        svec![&e, usdc_token_address.clone()],
        svec![&e, usdc_token_address.clone(), usdc_token_address.clone()],
        svec![
            &e,
            usdc_token_address.clone(),
            gold_token_address.clone(),
            usdc_token_address.clone()
        ],
    ] {
        let batch = svec![
            &e,
            market::request::Request::SwapExactTokens(market::request::SwapExactTokensRequest {
                swap_provider: provider.clone(),
                path,
                amount_in: 1_000,
                min_amount_out: 0,
            }),
        ];
        assert_eq!(
            contract_client.try_submit_requests_batch(&key, &batch, &None).err(),
            Some(Ok(MCError::InvalidSwap)),
            "a malformed path was accepted"
        );
    }
}

#[test]
fn prop_a_malformed_swap_path_is_refused_for_exact_output() {
    let TestMarketFixture {
        e, contract_client, users, usdc_token_address, gold_token_address, ..
    } = TestMarketFixture::new();
    let key = ObligationKey::new(users[0].clone());
    let provider = soroban_sdk::Address::generate(&e);

    for path in [
        svec![&e, usdc_token_address.clone(), usdc_token_address.clone()],
        svec![
            &e,
            usdc_token_address.clone(),
            gold_token_address.clone(),
            usdc_token_address.clone()
        ],
    ] {
        let batch = svec![
            &e,
            market::request::Request::SwapForExactTokens(
                market::request::SwapForExactTokensRequest {
                    swap_provider: provider.clone(),
                    path,
                    max_amount_in: 1_000,
                    amount_out: 1_000,
                }
            ),
        ];
        assert_eq!(
            contract_client.try_submit_requests_batch(&key, &batch, &None).err(),
            Some(Ok(MCError::InvalidSwap)),
            "a path ending where it started was accepted for exact output"
        );
    }
}

#[test]
fn prop_a_negative_swap_amount_is_refused() {
    let TestMarketFixture {
        e, contract_client, users, usdc_token_address, gold_token_address, ..
    } = TestMarketFixture::new();
    let key = ObligationKey::new(users[0].clone());
    let provider = soroban_sdk::Address::generate(&e);
    let path = svec![&e, usdc_token_address.clone(), gold_token_address.clone()];

    // Each swap request's two amounts, one negative at a time.
    let mut refused = 0;
    for negative in [-1i128, -DEFAULT_DEPOSIT_AMOUNT] {
        for (amount, bound) in [(negative, 0), (1_000, negative)] {
            for request in [
                market::request::Request::SwapExactTokens(
                    market::request::SwapExactTokensRequest {
                        swap_provider: provider.clone(),
                        path: path.clone(),
                        amount_in: amount,
                        min_amount_out: bound,
                    },
                ),
                market::request::Request::SwapForExactTokens(
                    market::request::SwapForExactTokensRequest {
                        swap_provider: provider.clone(),
                        path: path.clone(),
                        max_amount_in: bound,
                        amount_out: amount,
                    },
                ),
            ] {
                assert_eq!(
                    contract_client
                        .try_submit_requests_batch(&key, &svec![&e, request], &None)
                        .err(),
                    Some(Ok(MCError::InvalidInputAmount)),
                    "a swap of {amount} bounded by {bound} was not refused as an invalid input"
                );
                refused += 1;
            }
        }
    }
    assert_eq!(refused, 8, "the grid did not run");
}

// Twins of `modeled_health_rules.rs`, whose `certora-oracle-model` build bounds the feed's `decimals()`
// at 38; the fixture's feed reports 14, so these check one point of that range.

#[test]
fn prop_a_position_carrying_value_has_room_to_borrow() {
    let TestMarketFixture { contract_client, users, usdc_pool_address, gold_pool_address, .. } =
        TestMarketFixture::new();
    contract_client.deposit(
        &ObligationKey::new(users[1].clone()),
        &usdc_pool_address,
        &(100 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );

    let mut had_room = 0;
    for collateral in [DEFAULT_DEPOSIT_AMOUNT, 10 * DEFAULT_DEPOSIT_AMOUNT] {
        let borrower = ObligationKey::new(users[0].clone());
        let fresh = TestMarketFixture::new();
        fresh.contract_client.deposit(
            &ObligationKey::new(fresh.users[1].clone()),
            &fresh.usdc_pool_address,
            &(100 * DEFAULT_DEPOSIT_AMOUNT),
            &None,
        );
        fresh.contract_client.add_collateral(
            &ObligationKey::new(fresh.users[0].clone()),
            &fresh.gold_pool_address,
            &collateral,
            &None,
        );
        assert!(
            fresh
                .contract_client
                .try_borrow(
                    &ObligationKey::new(fresh.users[0].clone()),
                    &fresh.usdc_pool_address,
                    &1,
                    &None
                )
                .is_ok(),
            "a position with {collateral} of collateral could not borrow one unit"
        );
        had_room += 1;
        let _ = (&borrower, &gold_pool_address);
    }
    assert!(had_room > 0, "no position was tried, so the rule proves nothing");
}

#[test]
fn prop_more_collateral_never_lowers_the_borrowing_headroom() {
    let mut measured = 0;
    let mut previous = 0i128;
    for collateral in
        [DEFAULT_DEPOSIT_AMOUNT, 2 * DEFAULT_DEPOSIT_AMOUNT, 10 * DEFAULT_DEPOSIT_AMOUNT]
    {
        let f = TestMarketFixture::new();
        f.contract_client.deposit(
            &ObligationKey::new(f.users[1].clone()),
            &f.usdc_pool_address,
            &(1_000 * DEFAULT_DEPOSIT_AMOUNT),
            &None,
        );
        let borrower = ObligationKey::new(f.users[0].clone());
        f.contract_client.add_collateral(&borrower, &f.gold_pool_address, &collateral, &None);

        // Borrowing `i128::MAX` draws as much as the position allows: the headroom.
        f.contract_client.borrow(&borrower, &f.usdc_pool_address, &i128::MAX, &None);
        let drawn = f
            .contract_client
            .get_user_obligation(&borrower)
            .borrows
            .get(f.usdc_pool_address.clone())
            .unwrap()
            .originally_borrowed;

        assert!(
            drawn >= previous,
            "collateral {collateral} gave headroom {drawn}, below the previous {previous}"
        );
        previous = drawn;
        measured += 1;
    }
    assert!(measured > 1, "fewer than two points measured, so monotonicity proves nothing");
}

// Twin of `flash_borrow_rules.rs`.

#[test]
pub(crate) fn prop_a_market_wide_freeze_does_not_stop_a_flash_borrow() {
    let TestMarketFixture { e, contract_id, contract_client, users, usdc_pool_address, .. } =
        TestMarketFixture::new();
    contract_client.deposit(
        &ObligationKey::new(users[1].clone()),
        &usdc_pool_address,
        &(100 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );

    // 6 = FrozenByAdmin, the strictest status the market has.
    contract_client.update_market_status(&6);

    // Control: the freeze refuses a borrow, so it is in force.
    assert_eq!(
        contract_client
            .try_borrow(&ObligationKey::new(users[0].clone()), &usdc_pool_address, &1, &None)
            .err(),
        Some(Ok(MCError::BorrowForbiddenOnMarket)),
        "the freeze is not in force, so what follows would prove nothing"
    );

    // A flash loan needs a receiver contract, so assert on error identity rather than on success.
    let receiver = soroban_sdk::Address::generate(&e);
    let outcome = contract_client.try_flash_loan(
        &receiver,
        &users[0],
        &usdc_pool_address,
        &DEFAULT_DEPOSIT_AMOUNT,
    );
    assert_ne!(outcome, Err(Ok(MCError::BorrowForbiddenOnMarket)));
    assert_ne!(outcome, Err(Ok(MCError::DepositForbiddenOnMarket)));

    // Under the freeze the flash path still reaches its last gate, the liquidity check.
    let available = contract_client.get_pool_data(&usdc_pool_address).total_available_adjusted;
    assert_eq!(
        contract_client.try_flash_loan(&receiver, &users[0], &usdc_pool_address, &(available + 1)),
        Err(Ok(MCError::NotEnoughPoolFunds)),
        "the flash path did not reach its liquidity gate under a frozen market"
    );

    // The batch flash borrow the rule calls completes under both market-wide freezes.
    for status in [5u32, 6] {
        contract_client.update_market_status(&status);
        let outcome = e.as_contract(&contract_id, || {
            market::storage::clear_flash_reserved(&e, &usdc_pool_address);
            market::processors::process_flash_borrow(
                &e,
                &users[0],
                market::request::StandardRequest {
                    amount: DEFAULT_DEPOSIT_AMOUNT,
                    pool_address: usdc_pool_address.clone(),
                },
            )
            .map(|_| ())
        });
        assert_eq!(outcome, Ok(()), "market status {status} stopped a flash borrow");
    }
}
