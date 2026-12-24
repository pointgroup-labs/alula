//! Native twins of the facts the health sums add to the valuation step (`health_terms_fact_rules.rs`), and of one
//! `health_rules.rs` rule. Natively the valuations are the originals, so these run the code each fact is about.
#![cfg(test)]

use market::{
    error::MCError,
    obligation::{BorrowPosition, DepositPosition, Obligation},
    pool::{Pool, PoolConfig},
};
use soroban_sdk::{Address, Env, String as SorobanString, testutils::Address as _};

use crate::TestMarketFixture;

const BPS_FACTOR: i128 = 10_000;
const WORTH_BOUND: i128 = 4 * i64::MAX as i128;

// `health_terms::valuation_box` and `past_a_unit`, restated: the spec module is prover-only.
fn valuation_box(amount: i128, price: i128, decimals: u32, scalar_bps: i128) -> bool {
    decimals == 7
        && (1..=i64::MAX as i128).contains(&price)
        && (0..=WORTH_BOUND).contains(&amount)
        && (0..=2 * BPS_FACTOR).contains(&scalar_bps)
}

fn past_a_unit(amount: i128, price: i128, scalar_bps: i128) -> bool {
    2 * scalar_bps >= BPS_FACTOR
        && ((amount >= 20_000 && price >= 1_000) || amount * price >= 20_000_000)
}

fn pool_at(e: &Env, address: &Address) -> Pool {
    Pool {
        pool_address: address.clone(),
        token_address: address.clone(),
        token_symbol: SorobanString::from_str(e, "S"),
        token_decimals: 7,
        total_borrowed: 0,
        total_d_tokens: 0,
        total_j_tokens: 0,
        total_available: 0,
        total_collateral: 0,
        name: SorobanString::from_str(e, "N"),
        config: PoolConfig::default(),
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
    }
}

type Valuation = fn(&Env, &mut market::oracle::Prices, i128, &Pool, i128) -> Result<i128, MCError>;

/// Values a grid over the box, every corner and both sides of the floor's unit threshold included, and
/// asserts each is answered; when asked, it also asserts each valuation past a unit is at least one and
/// returns how many were.
fn box_grid(value: Valuation, past_a_unit_is_at_least_one: bool) -> u32 {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let mut price_map = market::oracle::Prices::new(&e);
    let (mut past, mut wide) = (0, 0);
    for price in [1, 3, 999, 1_000, 10_000_000, 10_000_001, i64::MAX as i128] {
        e.as_contract(&contract_id, || {
            let pool = pool_at(&e, &Address::generate(&e));
            price_map.set(pool.token_address.clone(), price);
            for amount in [
                0,
                1,
                2,
                19_999,
                20_000,
                10_000_000,
                20_000_000,
                i64::MAX as i128,
                3 * i64::MAX as i128,
                WORTH_BOUND,
            ] {
                for scalar_bps in [0, 1, 4_999, 5_000, 8_000, 10_000, 2 * BPS_FACTOR] {
                    assert!(valuation_box(amount, price, 7, scalar_bps));
                    let valued = value(&e, &mut price_map, amount, &pool, scalar_bps);
                    let at = format!("{amount} at {price} scaled {scalar_bps}: {valued:?}");
                    assert!(valued.is_ok(), "refused inside the box: {at}");
                    wide += amount.checked_mul(price).is_none() as u32;
                    if past_a_unit_is_at_least_one && past_a_unit(amount, price, scalar_bps) {
                        assert!(valued.unwrap() >= 1, "past a unit, below one: {at}");
                        past += 1;
                    }
                }
            }
        });
    }
    assert!(wide > 0, "no worth times its price passed i128, so the 256-bit path never ran");
    past
}

#[test]
fn prop_a_floor_valuation_inside_the_box_is_answered_and_past_a_unit_is_at_least_one() {
    let past = box_grid(Obligation::original_asset_value_scaled_floor, true);
    assert!(past > 0, "no valuation was past a unit, so the bound was never at stake");
    // The threshold is tight: a worth of two units at half the scale values at one, a stroop less at zero.
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.as_contract(&contract_id, || {
        let mut price_map = market::oracle::Prices::new(&e);
        let pool = pool_at(&e, &Address::generate(&e));
        price_map.set(pool.token_address.clone(), 1_000);
        let floor = Obligation::original_asset_value_scaled_floor;
        assert_eq!(floor(&e, &mut price_map, 20_000, &pool, 5_000), Ok(1));
        assert_eq!(floor(&e, &mut price_map, 19_999, &pool, 5_000), Ok(0));
        assert!(!past_a_unit(19_999, 1_000, 5_000));
    });
}

#[test]
fn prop_a_ceiling_valuation_inside_the_box_is_answered() {
    box_grid(Obligation::original_asset_value_scaled_ceil, false);
}

/// **An underwater position can take on no debt** (`an_underwater_obligation_can_take_on_no_debt`) at cents and
/// prices of 2^55 and their maxima, and positions of 1 and 2^55 - 1.
#[test]
fn test_an_underwater_position_at_wide_cents_and_prices_can_take_on_no_debt() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let mut price_map = market::oracle::Prices::new(&e);
    let small = (1_i128 << 55) - 1;
    let mut checked = 0;
    for cents in [1 << 55, i128::MAX] {
        for price in [1 << 55, i64::MAX as i128] {
            for (collateral, d_tokens) in [(1, 1), (1, small), (small, small)] {
                for total in [d_tokens, i64::MAX as i128] {
                    e.as_contract(&contract_id, || {
                        market::storage::set_min_collateral_value_cents(&e, cents);
                        let mut pool = pool_at(&e, &Address::generate(&e));
                        pool.config.health_config.open_ltv_bps = 8000;
                        pool.config.health_config.close_ltv_bps = 8500;
                        (pool.total_borrowed, pool.total_d_tokens) = (total, total);
                        price_map.set(pool.token_address.clone(), price);
                        market::storage::set_pool(&e, &pool.pool_address, &pool);

                        let mut obligation = Obligation::new(&e);
                        obligation.deposits.set(
                            pool.pool_address.clone(),
                            DepositPosition {
                                j_tokens: 0,
                                collateral,
                                originally_deposited: 0,
                                last_scarcity_withdraw_ts: 0,
                            },
                        );
                        obligation.borrows.set(
                            pool.pool_address.clone(),
                            BorrowPosition { d_tokens, originally_borrowed: 0 },
                        );
                        obligation.positions_count = 2;

                        let at = format!(
                            "cents {cents} price {price} {collateral} of {d_tokens}/{total}"
                        );
                        let owed = pool.compute_tokens_from_d_tokens_ceil(&e, d_tokens).unwrap();
                        let floor = Obligation::original_asset_value_scaled_floor;
                        let ceil = Obligation::original_asset_value_scaled_ceil;
                        let backing = floor(&e, &mut price_map, collateral, &pool, 8000).unwrap();
                        let debt = ceil(&e, &mut price_map, owed, &pool, BPS_FACTOR).unwrap();
                        assert!(backing >= 1 && backing <= debt, "{at}: {backing} against {debt}");
                        assert_eq!(
                            obligation.compute_max_healthy_debt_added_amount(
                                &e,
                                &mut price_map,
                                &pool
                            ),
                            Ok(0),
                            "{at}"
                        );
                    });
                    checked += 1;
                }
            }
        }
    }
    assert_eq!(checked, 24);
}
