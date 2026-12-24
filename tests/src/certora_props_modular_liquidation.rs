//! Native twins of the facts the `certora-modular` build's liquidation summaries grant
//! (`modular_liquidation_rules.rs`): those of the position update and of the valuation and debt-worth memories.
//! Natively the update is inline in `Obligation::liquidate`, so its twins read its effect off the result and
//! the obligation it leaves.
#![cfg(test)]

use market::{
    error::MCError,
    obligation::{LiquidationResult, Obligation, ObligationKey},
    oracle,
    pool::Pool,
    storage,
};
use soroban_sdk::Address;

use crate::{DEFAULT_COLLATERAL_AMOUNT, DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture};

/// A borrower three years into a 65 % loan against gold supply shares and some plain gold.
fn liquidatable<'a>() -> (TestMarketFixture<'a>, ObligationKey) {
    let f = TestMarketFixture::new();
    let (borrower, lender) = (f.users[0].clone(), f.users[1].clone());
    f.contract_client.deposit(
        &ObligationKey::new(lender),
        &f.usdc_pool_address,
        &(2 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    let key = ObligationKey::new(borrower);
    f.contract_client.deposit(&key, &f.gold_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    f.contract_client.add_collateral(
        &key,
        &f.gold_pool_address,
        &(DEFAULT_COLLATERAL_AMOUNT / 10),
        &None,
    );
    f.contract_client.borrow(
        &key,
        &f.usdc_pool_address,
        &((DEFAULT_DEPOSIT_AMOUNT * 65) / 100),
        &None,
    );
    f.pass_time(3 * 365 * 24 * 60 * 60);
    f.contract_client.refresh_pool(&f.usdc_pool_address);
    f.contract_client.refresh_pool(&f.gold_pool_address);
    (f, key)
}

/// Runs `check` on the borrower's liquidation at each of five repayments and five demands, with the outcome,
/// the obligation before and after, the two pools and the demand; asserts that no run changes the stored
/// pools or obligation and that at least one lands.
fn liquidations(
    check: impl Fn(&Result<LiquidationResult, MCError>, &Obligation, &Obligation, &Pool, &Pool, i128),
) {
    let (f, key) = liquidatable();
    let mut prices = oracle::Prices::new(&f.e);
    let mut landed = 0;
    for repay_amount in [1, 1_000, 10_000, 30_000, i64::MAX as i128] {
        for demanded in [0, 100, 5_000, 1_000_000, i64::MAX as i128] {
            f.e.as_contract(&f.contract_id, || {
                let borrow_pool = Pool::try_get(&f.e, &f.usdc_pool_address).unwrap();
                let collateral_pool = Pool::try_get(&f.e, &f.gold_pool_address).unwrap();
                let held = storage::get_obligation(&f.e, &key).unwrap();
                let mut obligation = held.clone();
                let outcome = obligation.liquidate(
                    &f.e,
                    &mut prices,
                    &borrow_pool,
                    &collateral_pool,
                    repay_amount,
                    demanded,
                );
                landed += outcome.is_ok() as u32;
                check(&outcome, &held, &obligation, &borrow_pool, &collateral_pool, demanded);
                assert_eq!(Pool::try_get(&f.e, &f.usdc_pool_address).unwrap(), borrow_pool);
                assert_eq!(Pool::try_get(&f.e, &f.gold_pool_address).unwrap(), collateral_pool);
                assert_eq!(storage::get_obligation(&f.e, &key).unwrap(), held);
            });
        }
    }
    assert!(landed > 0, "no liquidation landed");
}

#[test]
fn prop_the_liquidation_position_update_writes_nothing_and_refuses_only_with_its_codes() {
    let refused = core::cell::Cell::new(0);
    liquidations(|outcome, _, _, _, _, _| {
        if let Err(code) = outcome {
            refused.set(refused.get() + 1);
            assert!(
                matches!(
                    code,
                    MCError::LiquidationExcessiveDemandedCollateral
                        | MCError::InternalError
                        | MCError::OverOrUnderflow
                        | MCError::NonPositiveSharesAmount
                        | MCError::InvalidLiquidationInputs
                ),
                "{code:?}"
            );
        }
    });
    assert!(refused.get() > 0, "no liquidation was refused");
}

#[test]
fn prop_a_liquidation_position_update_moves_each_position_by_exactly_what_it_takes() {
    liquidations(|outcome, held, left, borrow_pool, collateral_pool, demanded| {
        let Ok(result) = outcome else { return };
        assert!(result.plain_collateral_seized + result.tokens_from_j_tokens_seized >= demanded);
        assert!(result.d_tokens_burned > 0);
        let deposit = held.deposits.get(collateral_pool.pool_address.clone()).unwrap();
        let (collateral, j_tokens) = (
            deposit.collateral - result.plain_collateral_seized,
            deposit.j_tokens - result.j_tokens_seized,
        );
        assert!(collateral >= 0 && j_tokens >= 0);
        match left.deposits.get(collateral_pool.pool_address.clone()) {
            Some(after) => {
                assert_eq!((after.collateral, after.j_tokens), (collateral, j_tokens));
                assert_eq!(after.last_scarcity_withdraw_ts, deposit.last_scarcity_withdraw_ts);
            }
            None => assert_eq!((collateral, j_tokens), (0, 0)),
        }
        let d_tokens = held.borrows.get(borrow_pool.pool_address.clone()).unwrap().d_tokens
            - result.d_tokens_burned;
        assert!(d_tokens >= 0);
        match left.borrows.get(borrow_pool.pool_address.clone()) {
            Some(after) => assert_eq!(after.d_tokens, d_tokens),
            None => assert_eq!(d_tokens, 0),
        }
    });
}

#[test]
fn prop_a_liquidation_position_update_takes_nothing_negative_from_a_sound_position() {
    liquidations(|outcome, _, _, _, _, _| {
        if let Ok(result) = outcome {
            assert!(result.plain_collateral_seized >= 0 && result.j_tokens_seized >= 0);
        }
    });
}

#[test]
fn prop_a_valuation_answers_alike_for_one_price_amount_and_scale() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        for price in [-7, 0, 1, 12_345_678, i64::MAX as i128] {
            for amount in [-3, 0, 1, 10_000_000, i64::MAX as i128, i128::MAX] {
                for decimals in [0, 7, 18, 38] {
                    let value = |token: &Address| {
                        let mut prices = oracle::Prices::new(&f.e);
                        prices.set(token.clone(), price);
                        oracle::get_asset_value_floor(&f.e, &mut prices, amount, token, decimals)
                    };
                    assert_eq!(value(&f.gold_pool_address), value(&f.btc_pool_address));
                }
            }
        }
    });
}

#[test]
fn prop_a_ceiling_share_worth_answers_alike_for_one_count_and_totals() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        for shares in [0, 1, 999, 1_000_000, i64::MAX as i128] {
            for total_shares in [0, 1, 1_000, 1_000_000, i64::MAX as i128] {
                for total_tokens in [0, 1, 1_300_000, i64::MAX as i128] {
                    let worth = || {
                        Pool::original_tokens_from_shares_ceil(
                            &f.e,
                            shares,
                            total_shares,
                            total_tokens,
                        )
                    };
                    assert_eq!(worth(), worth());
                }
            }
        }
    });
}
