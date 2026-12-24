//! Native twins of the differential rules (`differential_rules.rs`): two derivations of one quantity each.
//! Every grid counts how often rounding bit and fails if it never did, since an exact pair agrees either
//! way. A grid point that reads storage runs in its own `as_contract`: invocation resource limits are per
//! top-level invocation.
#![cfg(test)]

use market::{
    constants::BPS_FACTOR,
    obligation::{BorrowPosition, DepositPosition, Obligation},
    oracle,
    pool::{Pool, PoolConfig},
};
use soroban_sdk::{Address, Env, String as SorobanString, testutils::Address as _};

use crate::TestMarketFixture;

/// A pool whose `token_address` is its own address, so one seeded price serves both sides of a pair.
fn pool_shape(e: &Env, address: &Address) -> Pool {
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

/// Puts the pool and a price for its asset where both sides of a pair will read them.
fn seed(e: &Env, price_map: &mut oracle::Prices, pool: &Pool, price: i128) {
    price_map.set(pool.token_address.clone(), price);
    market::storage::set_pool(e, &pool.pool_address, pool);
}

/// Share counts against the tokens behind them, most at an inexact share rate; at a rate of exactly one
/// every pair agrees for the wrong reason.
fn rates() -> Vec<(i128, i128)> {
    let shares = [1i128, 2, 3, 7, 1_000_003];
    let tokens = [0i128, 1, 2, 3, 13, 1_000_000, 999_999_999];
    let mut out = Vec::new();
    for &share in &shares {
        for &token in &tokens {
            out.push((share, token));
        }
    }
    out
}

/// Prices either side of the 7-decimal token scale, so the valuation divides unevenly too, then $1, a $120,000
/// BTC price and the rules' `u64::MAX` bound.
fn prices() -> Vec<i128> {
    vec![1, 3, 9_999_999, 10_000_001, 100_000_000_000_000, 12 * 10_i128.pow(18), u64::MAX as i128]
}

fn holdings(total: i128) -> Vec<i128> {
    [0, 1, 3, total / 3, total - 1, total]
        .into_iter()
        .filter(|&held| 0 <= held && held <= total)
        .collect()
}

fn one_borrow(e: &Env, pool: &Pool, d_tokens: i128) -> Obligation {
    let mut obligation = Obligation::new(e);
    obligation
        .borrows
        .set(pool.pool_address.clone(), BorrowPosition { d_tokens, originally_borrowed: 0 });
    obligation.positions_count = 1;
    obligation
}

fn one_deposit(e: &Env, pool: &Pool, j_tokens: i128, collateral: i128) -> Obligation {
    let mut obligation = Obligation::new(e);
    obligation.deposits.set(
        pool.pool_address.clone(),
        DepositPosition {
            j_tokens,
            collateral,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation.positions_count = 1;
    obligation
}

#[test]
fn prop_an_obligations_debt_value_is_its_only_borrow_valued_at_the_oracle_ceiling() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let mut price_map = oracle::Prices::new(&e);
    let address = Address::generate(&e);
    let (mut compared, mut rounded) = (0, 0);
    for (d_tokens_total, borrowed) in rates() {
        for price in prices() {
            for d_tokens in holdings(d_tokens_total) {
                e.as_contract(&contract_id, || {
                    let pool = Pool {
                        total_d_tokens: d_tokens_total,
                        total_borrowed: borrowed,
                        ..pool_shape(&e, &address)
                    };
                    seed(&e, &mut price_map, &pool, price);

                    let obligation = one_borrow(&e, &pool, d_tokens);
                    let Ok(by_obligation) = obligation.compute_debt_value(&e, &mut price_map)
                    else {
                        return;
                    };
                    let debt = pool.compute_tokens_from_d_tokens_ceil(&e, d_tokens).unwrap();
                    let by_oracle =
                        oracle::get_asset_value_ceil(&e, &mut price_map, debt, &address, 7)
                            .unwrap();

                    assert_eq!(
                        by_obligation, by_oracle,
                        "{d_tokens}/{d_tokens_total} of {borrowed} at {price}"
                    );
                    if by_obligation != 0 {
                        compared += 1;
                    }
                    if by_oracle
                        != oracle::get_asset_value_floor(&e, &mut price_map, debt, &address, 7)
                            .unwrap()
                    {
                        rounded += 1;
                    }
                });
            }
        }
    }
    assert!(compared > 0, "every agreement was on a zero value, so the pair never met");
    assert!(rounded > 0, "the valuation never rounded, so either direction would have agreed");
}

#[test]
fn prop_an_obligations_collateral_value_is_its_only_deposit_valued_at_the_oracle_floor() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let mut price_map = oracle::Prices::new(&e);
    let address = Address::generate(&e);
    let (mut compared, mut rounded) = (0, 0);
    for (j_tokens_total, available) in rates() {
        for price in prices() {
            for j_tokens in holdings(j_tokens_total) {
                for collateral in [0i128, 1, 999_999_999] {
                    e.as_contract(&contract_id, || {
                        let pool = Pool {
                            total_j_tokens: j_tokens_total,
                            total_available: available,
                            ..pool_shape(&e, &address)
                        };
                        seed(&e, &mut price_map, &pool, price);

                        let obligation = one_deposit(&e, &pool, j_tokens, collateral);
                        let Ok(by_obligation) =
                            obligation.compute_collateral_value(&e, &mut price_map)
                        else {
                            return;
                        };
                        let supply = pool.compute_tokens_from_j_tokens_floor(&e, j_tokens).unwrap();
                        let held = supply + collateral;
                        let by_oracle =
                            oracle::get_asset_value_floor(&e, &mut price_map, held, &address, 7)
                                .unwrap();

                        assert_eq!(
                            by_obligation, by_oracle,
                            "{j_tokens}/{j_tokens_total} of {available} plus {collateral} at \
                             {price}"
                        );
                        if by_obligation != 0 {
                            compared += 1;
                        }
                        if by_oracle
                            != oracle::get_asset_value_ceil(&e, &mut price_map, held, &address, 7)
                                .unwrap()
                        {
                            rounded += 1;
                        }
                    });
                }
            }
        }
    }
    assert!(compared > 0, "every agreement was on a zero value, so the pair never met");
    assert!(rounded > 0, "the valuation never rounded, so either direction would have agreed");
}

/// **The collateral pair agrees at an oracle value of floor(2^127 / 10^7)**: a holding of 2^64 at a price of 2^63.
#[test]
fn test_the_collateral_pair_agrees_at_a_wide_oracle_value() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let mut price_map = oracle::Prices::new(&e);
    let address = Address::generate(&e);
    e.as_contract(&contract_id, || {
        let pool = Pool {
            total_j_tokens: 1,
            total_available: i64::MAX as i128,
            total_borrowed: i64::MAX as i128,
            ..pool_shape(&e, &address)
        };
        seed(&e, &mut price_map, &pool, 1 << 63);

        let obligation = one_deposit(&e, &pool, 1, 2);
        let by_obligation = obligation.compute_collateral_value(&e, &mut price_map);
        let held = pool.compute_tokens_from_j_tokens_floor(&e, 1).unwrap() + 2;
        assert_eq!(held, 1 << 64);
        let by_oracle = oracle::get_asset_value_floor(&e, &mut price_map, held, &address, 7);

        // floor(2^127 / 10^7), computed outside the contract's math.
        assert_eq!(by_oracle, Ok(17_014_118_346_046_923_173_168_730_371_588));
        assert_eq!(by_obligation, by_oracle);
    });
}

/// **The debt pair agrees at prices 2^55 and `u64::MAX`**, position shares 1 and 2^55 - 1, and pool totals of
/// `i64::MAX`, 2^55 - 1 or 3.
#[test]
fn test_the_debt_pair_agrees_at_wide_prices_and_totals() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let mut price_map = oracle::Prices::new(&e);
    let address = Address::generate(&e);
    let (small, wide) = ((1_i128 << 55) - 1, i64::MAX as i128);
    let mut rounded = 0;
    for price in [1 << 55, u64::MAX as i128] {
        for (d_tokens_total, borrowed) in [(small, wide), (wide, wide), (wide, small), (wide, 3)] {
            for d_tokens in [1, small] {
                e.as_contract(&contract_id, || {
                    let pool = Pool {
                        total_d_tokens: d_tokens_total,
                        total_borrowed: borrowed,
                        ..pool_shape(&e, &address)
                    };
                    seed(&e, &mut price_map, &pool, price);

                    let obligation = one_borrow(&e, &pool, d_tokens);
                    let by_obligation = obligation.compute_debt_value(&e, &mut price_map);
                    let debt = pool.compute_tokens_from_d_tokens_ceil(&e, d_tokens).unwrap();
                    let by_oracle =
                        oracle::get_asset_value_ceil(&e, &mut price_map, debt, &address, 7);

                    let at = format!("{d_tokens}/{d_tokens_total} of {borrowed} at {price}");
                    assert!(by_oracle.is_ok(), "{at}");
                    assert_eq!(by_obligation, by_oracle, "{at}");
                    if by_oracle
                        != oracle::get_asset_value_floor(&e, &mut price_map, debt, &address, 7)
                    {
                        rounded += 1;
                    }
                });
            }
        }
    }
    assert!(rounded > 0, "the valuation never rounded, so either direction would have agreed");
}

#[test]
fn prop_the_utilization_ratio_is_the_pools_debt_priced_as_a_share_of_its_supply() {
    let e = Env::default();
    let address = Address::generate(&e);
    let (mut compared, mut rounded, mut capped) = (0, 0, 0);
    for available in [0i128, 1, 3, 9_999, 10_000, 10_001, 999_999_999] {
        for borrowed in [0i128, 1, 2, 7, 4_999, 123_457, 999_999_999] {
            for fees in [0i128, 20_000] {
                let pool = Pool {
                    total_borrowed: borrowed,
                    total_available: available,
                    take_rate_fees_sum: fees,
                    ..pool_shape(&e, &address)
                };
                let supply = pool.total_supply().unwrap();
                if supply < BPS_FACTOR {
                    continue;
                }
                let by_pool = pool.compute_utilization_ratio_bps().unwrap();
                let share = Pool::compute_tokens_from_shares_ceil(&e, BPS_FACTOR, supply, borrowed)
                    .unwrap();

                assert_eq!(by_pool, share.min(BPS_FACTOR), "{borrowed} of {supply}");
                if by_pool != 0 {
                    compared += 1;
                }
                if share
                    != Pool::compute_tokens_from_shares_floor(&e, BPS_FACTOR, supply, borrowed)
                        .unwrap()
                {
                    rounded += 1;
                }
                capped += (share > BPS_FACTOR) as u32;
            }
        }
    }
    assert!(compared > 0, "every ratio was zero, so the pair never met");
    assert!(rounded > 0, "the ratio never rounded, so either direction would have agreed");
    assert!(capped > 0, "no debt passed its net supply, so the cap was never at stake");
}

#[test]
fn prop_converting_tokens_to_supply_shares_mirrors_converting_shares_to_tokens() {
    let e = Env::default();
    let address = Address::generate(&e);
    let (mut compared, mut rounded) = (0, 0);
    for (j_tokens, available) in rates() {
        if j_tokens == 0 {
            continue;
        }
        let pool = Pool {
            total_j_tokens: j_tokens,
            total_available: available,
            ..pool_shape(&e, &address)
        };
        let supply = pool.total_supply().unwrap();
        for tokens in holdings(supply) {
            let Ok(by_division) = pool.compute_j_tokens_from_tokens_ceil(tokens) else { continue };
            let by_multiplication =
                Pool::compute_tokens_from_shares_ceil(&e, tokens, supply, j_tokens).unwrap();

            assert_eq!(by_division, by_multiplication, "{tokens} of {supply} into {j_tokens}");
            if by_division != 0 {
                compared += 1;
            }
            if by_multiplication
                != Pool::compute_tokens_from_shares_floor(&e, tokens, supply, j_tokens).unwrap()
            {
                rounded += 1;
            }
        }
    }
    assert!(compared > 0, "every agreement was on zero shares, so the pair never met");
    assert!(rounded > 0, "the conversion never rounded, so either direction would have agreed");
}

#[test]
fn prop_converting_tokens_to_debt_shares_mirrors_converting_shares_to_tokens() {
    let e = Env::default();
    let address = Address::generate(&e);
    let (mut compared, mut rounded) = (0, 0);
    for (d_tokens, borrowed) in rates() {
        if d_tokens == 0 {
            continue;
        }
        let pool =
            Pool { total_d_tokens: d_tokens, total_borrowed: borrowed, ..pool_shape(&e, &address) };
        for tokens in holdings(borrowed) {
            let Ok(by_division) = pool.compute_d_tokens_from_tokens_floor(tokens) else { continue };
            let by_multiplication =
                Pool::compute_tokens_from_shares_floor(&e, tokens, borrowed, d_tokens).unwrap();

            assert_eq!(by_division, by_multiplication, "{tokens} of {borrowed} into {d_tokens}");
            if by_division != 0 {
                compared += 1;
            }
            if by_multiplication
                != Pool::compute_tokens_from_shares_ceil(&e, tokens, borrowed, d_tokens).unwrap()
            {
                rounded += 1;
            }
        }
    }
    assert!(compared > 0, "every agreement was on zero shares, so the pair never met");
    assert!(rounded > 0, "the conversion never rounded, so either direction would have agreed");
}

#[test]
fn prop_a_sole_borrower_owes_exactly_the_pools_own_debt_value() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let mut price_map = oracle::Prices::new(&e);
    let address = Address::generate(&e);
    let (mut compared, mut rounded) = (0, 0);
    for (d_tokens_total, borrowed) in rates() {
        if d_tokens_total == 0 {
            continue;
        }
        for price in prices() {
            e.as_contract(&contract_id, || {
                let pool = Pool {
                    total_d_tokens: d_tokens_total,
                    total_borrowed: borrowed,
                    ..pool_shape(&e, &address)
                };
                seed(&e, &mut price_map, &pool, price);

                let obligation = one_borrow(&e, &pool, d_tokens_total);
                let Ok(by_position) = obligation.compute_debt_value(&e, &mut price_map) else {
                    return;
                };
                let by_pool = oracle::get_asset_value_ceil(
                    &e,
                    &mut price_map,
                    pool.total_debt().unwrap(),
                    &pool.token_address,
                    pool.token_decimals,
                )
                .unwrap();

                assert_eq!(
                    by_position, by_pool,
                    "{d_tokens_total} shares of {borrowed} at {price}"
                );
                if by_pool != 0 {
                    compared += 1;
                }
                if by_pool
                    != oracle::get_asset_value_floor(&e, &mut price_map, borrowed, &address, 7)
                        .unwrap()
                {
                    rounded += 1;
                }
            });
        }
    }
    assert!(compared > 0, "every agreement was on a zero value, so the pair never met");
    assert!(rounded > 0, "the valuation never rounded, so either direction would have agreed");
}

#[test]
fn prop_a_sole_depositor_holds_exactly_the_pools_own_collateral_value() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let mut price_map = oracle::Prices::new(&e);
    let address = Address::generate(&e);
    let (mut compared, mut rounded) = (0, 0);
    for (j_tokens_total, available) in rates() {
        for price in prices() {
            for collateral in [0i128, 1, 999_999_999] {
                e.as_contract(&contract_id, || {
                    let pool = Pool {
                        total_j_tokens: j_tokens_total,
                        total_available: available,
                        total_collateral: collateral,
                        ..pool_shape(&e, &address)
                    };
                    seed(&e, &mut price_map, &pool, price);

                    let obligation = one_deposit(&e, &pool, j_tokens_total, collateral);
                    let Ok(by_position) = obligation.compute_collateral_value(&e, &mut price_map)
                    else {
                        return;
                    };
                    let pool_held = pool
                        .compute_tokens_from_j_tokens_floor(&e, pool.total_j_tokens)
                        .unwrap()
                        .checked_add(pool.total_collateral)
                        .unwrap();
                    let by_pool = oracle::get_asset_value_floor(
                        &e,
                        &mut price_map,
                        pool_held,
                        &pool.token_address,
                        pool.token_decimals,
                    )
                    .unwrap();

                    assert_eq!(
                        by_position, by_pool,
                        "{j_tokens_total} shares of {available} plus {collateral} at {price}"
                    );
                    if by_pool != 0 {
                        compared += 1;
                    }
                    let held = pool.compute_tokens_from_j_tokens_floor(&e, j_tokens_total).unwrap()
                        + collateral;
                    if by_pool
                        != oracle::get_asset_value_ceil(&e, &mut price_map, held, &address, 7)
                            .unwrap()
                    {
                        rounded += 1;
                    }
                });
            }
        }
    }
    assert!(compared > 0, "every agreement was on a zero value, so the pair never met");
    assert!(rounded > 0, "the valuation never rounded, so either direction would have agreed");
}

/// **The advertised share rates are the pool's own price of `BPS_FACTOR` shares**: the rate views'
/// `FixedPoint` division and the share conversions' `SorobanFixedPoint` multiplication land on one bps figure.
#[test]
fn prop_the_advertised_share_rates_are_the_pools_own_price_of_a_bps_factor_share() {
    let TestMarketFixture { e, contract_id, oracle_client, contract_admin, .. } =
        TestMarketFixture::new();
    let mut price_map = oracle::Prices::new(&e);
    let address = Address::generate(&e);
    // `get_pool_data` builds its own price map, so the seeded price has to come from the feed.
    oracle_client.set_data(
        &contract_admin,
        &sep_40_oracle::testutils::Asset::Other(soroban_sdk::Symbol::new(&e, "USD")),
        &soroban_sdk::vec![&e, sep_40_oracle::testutils::Asset::Stellar(address.clone())],
        &14,
        &123,
    );
    oracle_client.set_price_stable(&soroban_sdk::vec![&e, 10_000_000]);
    let (mut compared, mut rounded_supply, mut rounded_debt) = (0, 0, 0);
    for shares in [BPS_FACTOR, 10_003, 1_000_003] {
        for available in [0i128, 7, 999_999_999] {
            for borrowed in [0i128, 3, 123_457] {
                e.as_contract(&contract_id, || {
                    let pool = Pool {
                        total_j_tokens: shares,
                        total_d_tokens: shares,
                        total_available: available,
                        total_borrowed: borrowed,
                        ..pool_shape(&e, &address)
                    };
                    seed(&e, &mut price_map, &pool, 10_000_000);

                    let supply = pool.total_supply().unwrap();
                    let by_supply_shares =
                        pool.compute_tokens_from_j_tokens_floor(&e, BPS_FACTOR).unwrap();
                    let by_debt_shares =
                        pool.compute_tokens_from_d_tokens_ceil(&e, BPS_FACTOR).unwrap();
                    let data = pool.clone().get_pool_data(&e).unwrap();

                    assert_eq!(
                        data.j_token_rate_floor_bps, by_supply_shares,
                        "{shares} supply shares over {supply} tokens"
                    );
                    assert_eq!(
                        data.d_token_rate_ceil_bps, by_debt_shares,
                        "{shares} debt shares over {borrowed} borrowed"
                    );
                    if data.j_token_rate_floor_bps != 0 && data.d_token_rate_ceil_bps != 0 {
                        compared += 1;
                    }
                    if by_supply_shares
                        != Pool::compute_tokens_from_shares_ceil(&e, BPS_FACTOR, shares, supply)
                            .unwrap()
                    {
                        rounded_supply += 1;
                    }
                    if by_debt_shares
                        != Pool::compute_tokens_from_shares_floor(&e, BPS_FACTOR, shares, borrowed)
                            .unwrap()
                    {
                        rounded_debt += 1;
                    }
                });
            }
        }
    }
    assert!(compared > 0, "every rate read zero, so the pair never met");
    assert!(rounded_supply > 0, "the supply rate never rounded, so either direction agrees");
    assert!(rounded_debt > 0, "the debt rate never rounded, so either direction agrees");
}

/// **A position frees no more of an asset than it holds beyond what it owes.** The open LTV and liability
/// factor share one non-unit scalar, so both scalings round; the minimum-collateral floor is zeroed.
#[test]
fn prop_a_position_can_free_no_more_of_an_asset_than_it_holds_beyond_what_it_owes() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let mut price_map = oracle::Prices::new(&e);
    let address = Address::generate(&e);
    let (mut freed, mut collateral_scaling_bit, mut debt_scaling_bit) = (0, 0, 0);
    for scalar in [1i128, 5_000, 7_000, 9_999] {
        for price in [1i128, 10_000_000, 30_000_001] {
            for collateral in [0i128, 1, 4, 999, 1_000_000_007] {
                for (d_tokens, total_d_tokens, borrowed) in [
                    (0i128, 10_000i128, 1_000i128),
                    (1, 4, 4),
                    (3, 7, 5),
                    (7, 1_000_003, 999_999_999),
                ] {
                    e.as_contract(&contract_id, || {
                        market::storage::set_min_collateral_value_cents(&e, 0);
                        let mut pool = Pool {
                            total_d_tokens,
                            total_borrowed: borrowed,
                            ..pool_shape(&e, &address)
                        };
                        pool.config.health_config.open_ltv_bps = scalar;
                        pool.config.health_config.liability_factor_bps = scalar;
                        seed(&e, &mut price_map, &pool, price);

                        let owed = pool.compute_tokens_from_d_tokens_ceil(&e, d_tokens).unwrap();
                        let mut obligation = one_deposit(&e, &pool, 0, collateral);
                        obligation.borrows.set(
                            address.clone(),
                            BorrowPosition { d_tokens, originally_borrowed: 0 },
                        );
                        obligation.positions_count = 2;

                        let Ok(freeable) = obligation
                            .compute_max_healthy_collateral_removed_amount(
                                &e,
                                &mut price_map,
                                &pool,
                            )
                        else {
                            return;
                        };

                        assert!(
                            freeable <= i128::max(collateral - owed, 0),
                            "{freeable} freed from {collateral} held against {owed} owed at \
                             {scalar} bps and price {price}"
                        );
                        if freeable > 0 && owed > 0 {
                            freed += 1;
                        }
                        let held_value = oracle::get_asset_value_floor(
                            &e,
                            &mut price_map,
                            collateral,
                            &address,
                            7,
                        )
                        .unwrap();
                        if held_value * scalar % BPS_FACTOR != 0 {
                            collateral_scaling_bit += 1;
                        }
                        let owed_value =
                            oracle::get_asset_value_ceil(&e, &mut price_map, owed, &address, 7)
                                .unwrap();
                        if owed_value * scalar % BPS_FACTOR != 0 {
                            debt_scaling_bit += 1;
                        }
                    });
                }
            }
        }
    }
    assert!(freed > 0, "no case left room alongside a real debt, so the bound was never tested");
    assert!(collateral_scaling_bit > 0, "the open LTV divided out exactly every time");
    assert!(debt_scaling_bit > 0, "the liability factor divided out exactly every time");
}
