//! Native twins of the position rules (`obligation_rules.rs`, `health_rules.rs`,
//! `modeled_health_rules.rs`). The health twins store each pool and seed its price in the price map, where the
//! rules pin the feed's answer: an unseeded price on this path panics the host instead of returning `Err`.
#![cfg(test)]

use market::{
    error::MCError,
    obligation::{BorrowPosition, DepositPosition, Obligation},
    pool::Pool,
};
use soroban_sdk::{Address, Env, testutils::Address as _};

use crate::TestMarketFixture;

fn deltas() -> Vec<i128> {
    vec![i128::MIN, -999_999_999, -10_000_000, -1, 0, 1, 10_000_000, 999_999_999, i128::MAX]
}

fn currents() -> Vec<i128> {
    vec![i128::MIN, -5, -1, 0, 1, 5, 10_000_000, i64::MAX as i128, i128::MAX]
}

/// A pool at an open LTV of `scalar_bps` and a liability factor of 100 %, stored with its price seeded in
/// `prices` so the valuation never asks the feed for a price.
fn stored_pool(
    e: &Env,
    prices: &mut market::oracle::Prices,
    scalar_bps: i128,
    price: i128,
) -> Address {
    let address = Address::generate(e);
    let mut pool = Pool {
        pool_address: address.clone(),
        token_address: address.clone(),
        token_symbol: soroban_sdk::String::from_str(e, "S"),
        token_decimals: 7,
        total_borrowed: 1_000_000,
        total_d_tokens: 1_000_000,
        total_j_tokens: 1_000_000,
        total_available: 1_000_000,
        total_collateral: 0,
        name: soroban_sdk::String::from_str(e, "N"),
        config: market::pool::PoolConfig::default(),
        last_accrual_timestamp: 0,
        borrow_apr_bps: 0,
        supply_apr_bps: 0,
        operation_fees_sum: 0,
        take_rate_fees_sum: 0,
        interest_rate_modifier_bps: 0,
        farm_supply: None,
        farm_debt: None,
        bad_debt_lock_d: 0,
        bad_debt_request_count: 0,
    };
    pool.config.health_config.open_ltv_bps = scalar_bps;
    pool.config.health_config.liability_factor_bps = market::constants::BPS_FACTOR;
    pool.config.health_config.close_ltv_bps = 8_500;
    market::storage::set_pool(e, &address, &pool);
    prices.set(address.clone(), price);
    address
}

fn plain_collateral(collateral: i128) -> DepositPosition {
    DepositPosition {
        j_tokens: 0,
        collateral,
        originally_deposited: 0,
        last_scarcity_withdraw_ts: 0,
    }
}

#[test]
fn prop_a_position_adjustment_is_refused_exactly_when_the_result_would_be_negative_or_overflow() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let (mut negatives, mut overflows) = (0, 0);
    e.as_contract(&contract_id, || {
        for current in currents() {
            for delta in deltas() {
                let mut position = plain_collateral(0);
                position.j_tokens = current;
                let outcome = position.adjust_j_tokens(&e, delta);

                match current.checked_add(delta) {
                    None => {
                        assert_eq!(
                            outcome,
                            Err(MCError::OverOrUnderflow),
                            "{current} {delta} did not overflow-refuse"
                        );
                        overflows += 1;
                    }
                    Some(sum) if sum < 0 => {
                        assert_eq!(
                            outcome,
                            Err(MCError::InternalError),
                            "{current} {delta} did not negative-refuse"
                        );
                        assert_eq!(position.j_tokens, current, "a refused adjustment moved");
                        negatives += 1;
                    }
                    Some(sum) => {
                        assert!(outcome.is_ok(), "{current} {delta} was refused");
                        assert_eq!(position.j_tokens, sum);
                    }
                }
            }
        }
    });
    assert!(negatives > 0, "nothing was refused for being negative, so the gate proves nothing");
    assert!(overflows > 0, "nothing overflowed, so the second error code proves nothing");
}

#[test]
fn prop_the_three_position_adjustments_share_one_refusal_rule() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let mut refused = 0;
    e.as_contract(&contract_id, || {
        for current in currents() {
            for delta in deltas() {
                let mut deposit = DepositPosition {
                    j_tokens: current,
                    collateral: current,
                    originally_deposited: current,
                    last_scarcity_withdraw_ts: 0,
                };
                let mut sibling = deposit;
                let mut borrow = BorrowPosition { d_tokens: current, originally_borrowed: current };

                let by_j_tokens = deposit.adjust_j_tokens(&e, delta);
                let by_collateral = sibling.adjust_collateral(&e, delta);
                let by_d_tokens = borrow.adjust_d_tokens(&e, delta);

                assert_eq!(by_j_tokens, by_collateral, "{current} {delta}");
                assert_eq!(by_collateral, by_d_tokens, "{current} {delta}");
                assert_eq!(deposit.j_tokens, sibling.collateral, "{current} {delta}");
                assert_eq!(sibling.collateral, borrow.d_tokens, "{current} {delta}");
                if by_j_tokens.is_err() {
                    refused += 1;
                }
            }
        }
    });
    assert!(refused > 0, "no adjustment was refused, so the shared error path proves nothing");
}

#[test]
fn prop_a_successful_position_adjustment_moves_only_its_own_field() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let (mut moved, mut refused) = (0, 0);
    // One invocation per delta: the refusal path emits an event, and one invocation's event budget cannot
    // hold the whole grid.
    for delta in deltas() {
        e.as_contract(&contract_id, || {
            for j_tokens in [0i128, 1, 10_000_000] {
                for collateral in [0i128, 7, 999_999_999] {
                    for originally_deposited in [0i128, 3] {
                        let before = DepositPosition {
                            j_tokens,
                            collateral,
                            originally_deposited,
                            last_scarcity_withdraw_ts: 42,
                        };

                        let mut by_j_tokens = before;
                        if by_j_tokens.adjust_j_tokens(&e, delta).is_ok() {
                            assert_eq!(Some(by_j_tokens.j_tokens), j_tokens.checked_add(delta));
                            moved += 1;
                        } else {
                            assert_eq!(by_j_tokens.j_tokens, j_tokens);
                            refused += 1;
                        }
                        assert_eq!(by_j_tokens.collateral, collateral, "collateral moved");
                        assert_eq!(by_j_tokens.originally_deposited, originally_deposited);
                        assert_eq!(by_j_tokens.last_scarcity_withdraw_ts, 42);

                        let mut by_collateral = before;
                        if by_collateral.adjust_collateral(&e, delta).is_ok() {
                            assert_eq!(
                                Some(by_collateral.collateral),
                                collateral.checked_add(delta)
                            );
                        } else {
                            assert_eq!(by_collateral.collateral, collateral);
                        }
                        assert_eq!(by_collateral.j_tokens, j_tokens, "j_tokens moved");
                        assert_eq!(by_collateral.originally_deposited, originally_deposited);
                        assert_eq!(by_collateral.last_scarcity_withdraw_ts, 42);

                        let mut by_d_tokens =
                            BorrowPosition { d_tokens: j_tokens, originally_borrowed: collateral };
                        if by_d_tokens.adjust_d_tokens(&e, delta).is_ok() {
                            assert_eq!(Some(by_d_tokens.d_tokens), j_tokens.checked_add(delta));
                        } else {
                            assert_eq!(by_d_tokens.d_tokens, j_tokens);
                        }
                        assert_eq!(by_d_tokens.originally_borrowed, collateral);
                    }
                }
            }
        });
    }
    assert!(moved > 0 && refused > 0, "only one outcome was seen, so the split proves nothing");
}

#[test]
fn prop_an_empty_obligation_reads_the_same_zero_limit_whatever_the_pool_scales_by() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let mut prices = market::oracle::Prices::new(&e);
    let mut measured = 0;
    e.as_contract(&contract_id, || {
        let obligation = Obligation::new(&e);
        for scalar in [0i128, 1, 7_000, 10_000, i128::MAX] {
            let address = stored_pool(&e, &mut prices, scalar, 1);
            let mut pool = Pool::try_get(&e, &address).unwrap();
            pool.config.health_config.liability_factor_bps = scalar;

            assert_eq!(
                obligation.compute_max_healthy_debt_added_amount(&e, &mut prices, &pool),
                Ok(0),
                "scalar {scalar}"
            );
            assert_eq!(
                obligation.compute_max_healthy_collateral_removed_amount(&e, &mut prices, &pool),
                Ok(0),
                "scalar {scalar}"
            );
            measured += 1;
        }
    });
    assert!(measured > 1, "fewer than two scalars tried, so independence proves nothing");
}

#[test]
fn prop_a_zero_scaled_asset_is_unbounded_at_any_collateral_floor() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let mut prices = market::oracle::Prices::new(&e);
    let mut unbounded = 0;
    e.as_contract(&contract_id, || {
        for price in [1_000_000i128, 100_000_000_000_000] {
            let backing = stored_pool(&e, &mut prices, 7_000, price);
            let entry = stored_pool(&e, &mut prices, 0, price);
            let pool = Pool::try_get(&e, &entry).unwrap();

            for cents in [0i128, 500, i128::MAX / 2, i128::MAX] {
                market::storage::set_min_collateral_value_cents(&e, cents);
                for collateral in [1_000_000i128, 10_000_000, i64::MAX as i128] {
                    let mut obligation = Obligation::new(&e);
                    obligation.deposits.set(backing.clone(), plain_collateral(collateral));
                    obligation.positions_count = 1;

                    assert_eq!(
                        obligation.compute_max_healthy_collateral_removed_amount(
                            &e,
                            &mut prices,
                            &pool
                        ),
                        Ok(i128::MAX),
                        "price {price} cents {cents} collateral {collateral}"
                    );
                    unbounded += 1;
                }
            }
        }
    });
    assert!(unbounded > 0, "the unbounded branch was never reached, so the rule proves nothing");
}

#[test]
fn prop_a_scaled_out_collateral_position_reads_zero_at_any_collateral_floor() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let mut prices = market::oracle::Prices::new(&e);
    let mut with_debt = 0;
    e.as_contract(&contract_id, || {
        let price = 100_000_000_000_000;
        let scaled_out = stored_pool(&e, &mut prices, 0, price);
        let entry = stored_pool(&e, &mut prices, 7_000, price);
        let pool = Pool::try_get(&e, &entry).unwrap();

        for cents in [0i128, 500, i128::MAX / 2, i128::MAX] {
            market::storage::set_min_collateral_value_cents(&e, cents);
            for collateral in [0i128, 1_000_000, i64::MAX as i128] {
                for d_tokens in [0i128, 1, 1_000_000] {
                    let mut obligation = Obligation::new(&e);
                    obligation.deposits.set(scaled_out.clone(), plain_collateral(collateral));
                    obligation
                        .borrows
                        .set(entry.clone(), BorrowPosition { d_tokens, originally_borrowed: 0 });
                    obligation.positions_count = 2;

                    assert_eq!(
                        obligation.compute_max_healthy_debt_added_amount(&e, &mut prices, &pool),
                        Ok(0),
                        "cents {cents} collateral {collateral} d_tokens {d_tokens}"
                    );
                    assert_eq!(
                        obligation.compute_max_healthy_collateral_removed_amount(
                            &e,
                            &mut prices,
                            &pool
                        ),
                        Ok(0),
                        "cents {cents} collateral {collateral} d_tokens {d_tokens}"
                    );
                    if d_tokens > 0 && collateral > 0 {
                        with_debt += 1;
                    }
                }
            }
        }
    });
    assert!(with_debt > 0, "no position held both collateral and debt, so the rule proves nothing");
}

/// Under the rule's `certora-oracle-model` the feed answers any decimals up to 38; this twin runs the fixture's 14.
#[test]
fn prop_the_live_borrowing_limit_refuses_only_by_arithmetic() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let mut prices = market::oracle::Prices::new(&e);
    let (mut numbers, mut refusals) = (0, 0);
    e.as_contract(&contract_id, || {
        let backing = stored_pool(&e, &mut prices, 7_000, 1);
        let entry = stored_pool(&e, &mut prices, 7_000, 1);
        let pool = Pool::try_get(&e, &entry).unwrap();

        for cents in [0i128, 1, 500, i128::MAX / 2, i128::MAX] {
            market::storage::set_min_collateral_value_cents(&e, cents);
            for collateral in [i64::MAX as i128, i128::MAX / 4] {
                let mut obligation = Obligation::new(&e);
                obligation.deposits.set(backing.clone(), plain_collateral(collateral));
                obligation.positions_count = 1;

                match obligation.compute_max_healthy_debt_added_amount(&e, &mut prices, &pool) {
                    Ok(limit) => {
                        assert!(limit >= 0, "cents {cents} collateral {collateral} gave {limit}");
                        numbers += 1;
                    }
                    Err(error) => {
                        assert_eq!(
                            error,
                            MCError::OverOrUnderflow,
                            "cents {cents} collateral {collateral} refused with the wrong error"
                        );
                        refusals += 1;
                    }
                }
            }
        }
    });
    assert!(numbers > 0, "the live branch never produced a number");
    assert!(refusals > 0, "the live branch never refused, so the error identity proves nothing");
}
