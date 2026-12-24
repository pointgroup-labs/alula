//! Native twins of the facts the `certora-steps` and `certora-shares` builds' summaries grant
//! (`steps_fact_rules.rs`, `fee_fact_rules.rs`, `shares_fact_rules.rs`); natively the summarized functions
//! are the originals.
#![cfg(test)]

use market::{
    error::MCError,
    math_utils::pow10,
    obligation::{BorrowPosition, DepositPosition, Obligation, accrue_interest_on_pool},
    pool::{Pool, PoolConfig},
    processors::pay_fee_beneficiary,
};
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::{
    Address, Env, String as SorobanString,
    testutils::{Address as _, IssuerFlags, Ledger as _},
    token::TokenClient,
};

use crate::{TestMarketFixture, certora_props_cover_and_pricing::set_oracle_decimals};

fn pool_shape(e: &Env, address: &Address, decimals: u32) -> Pool {
    Pool {
        pool_address: address.clone(),
        token_address: address.clone(),
        token_symbol: SorobanString::from_str(e, "S"),
        token_decimals: decimals,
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

fn prices() -> [i128; 4] {
    [1, 3, 10_000_001, i64::MAX as i128]
}

fn amounts() -> [i128; 6] {
    [-10_000_000, -1, 0, 1, 10_000_000, i64::MAX as i128]
}

fn scalars() -> [i128; 5] {
    [-1, 0, 1, 7_500, 10_000]
}

fn holds(amount: i128, scalar_bps: i128, price: i128, value: &Result<i128, MCError>) -> bool {
    match *value {
        Err(ref error) => *error == MCError::OverOrUnderflow,
        Ok(value) => {
            (amount < 0 || scalar_bps < 0 || price < 0 || value >= 0)
                && (amount != 0 && scalar_bps != 0 || value == 0)
        }
    }
}

fn valuation_grid(
    value: fn(&Env, &mut market::oracle::Prices, i128, &Pool, i128) -> Result<i128, MCError>,
) {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let mut price_map = market::oracle::Prices::new(&e);
    let mut positive = 0;
    for decimals in [0, 7, 18, 38] {
        for price in prices() {
            e.as_contract(&contract_id, || {
                let pool = pool_shape(&e, &Address::generate(&e), decimals);
                price_map.set(pool.token_address.clone(), price);
                for amount in amounts() {
                    for scalar_bps in scalars() {
                        let valued = value(&e, &mut price_map, amount, &pool, scalar_bps);
                        assert!(
                            holds(amount, scalar_bps, price, &valued),
                            "{amount} at {price} / 10^{decimals} scaled {scalar_bps}: {valued:?}"
                        );
                        positive += matches!(valued, Ok(v) if v > 0) as u32;
                    }
                }
            });
        }
    }
    assert!(positive > 0, "no valuation came out positive, so the sign was never at stake");
}

#[test]
fn prop_a_floor_valuation_keeps_the_sign_and_the_zero_it_is_given() {
    valuation_grid(Obligation::original_asset_value_scaled_floor);
}

#[test]
fn prop_a_ceiling_valuation_keeps_the_sign_and_the_zero_it_is_given() {
    valuation_grid(Obligation::original_asset_value_scaled_ceil);
}

// Natively `pow10` is `10_i128.pow`; the table it stands for under `certora-steps` is what the rule checks.
#[test]
fn prop_the_power_table_is_the_power() {
    let mut power = 1_i128;
    for decimals in 0..=38 {
        assert_eq!(pow10(decimals), power, "10^{decimals}");
        power = power.saturating_mul(10);
    }
}

#[test]
fn prop_accruing_one_pool_writes_only_that_pool() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.ledger().set_timestamp(1_000_000);
    e.as_contract(&contract_id, || {
        let (target, other) = (Address::generate(&e), Address::generate(&e));
        for address in [&target, &other] {
            let pool = Pool {
                total_available: 1_000_000_000,
                total_borrowed: 500_000_000,
                total_d_tokens: 500_000_000,
                total_j_tokens: 1_500_000_000,
                ..pool_shape(&e, address, 7)
            };
            market::storage::set_pool(&e, address, &pool);
        }
        let key = market::obligation::ObligationKey::new(Address::generate(&e));
        let obligation = Obligation::new(&e);
        market::storage::set_obligation(&e, &key, &obligation);
        let other_before = market::storage::get_pool(&e, &other);
        let target_before = market::storage::get_pool(&e, &target).unwrap();

        assert_eq!(accrue_interest_on_pool(&e, &target), Ok(()));

        let target_after = market::storage::get_pool(&e, &target).unwrap();
        assert_ne!(
            target_after, target_before,
            "the accrual moved nothing, so nothing was compared"
        );
        assert_eq!(market::storage::get_pool(&e, &other), other_before);
        assert_eq!(market::storage::get_obligation(&e, &key), Some(obligation));

        let missing = Address::generate(&e);
        assert_eq!(accrue_interest_on_pool(&e, &missing), Err(MCError::PoolDoesNotExist));
        assert_eq!(market::storage::get_pool(&e, &missing), None);
        assert_eq!(market::storage::get_pool(&e, &target), Some(target_after));
    });
}

fn term_pools(e: &Env, address: &Address) -> Vec<Pool> {
    let mut out = Vec::new();
    for (shares, borrowed) in [(1_000_000_003, 0), (3, 1), (7, 999_999_999), (1, 13)] {
        out.push(Pool {
            total_j_tokens: shares,
            total_d_tokens: shares,
            total_available: 1_000_000,
            total_borrowed: borrowed,
            ..pool_shape(e, address, 7)
        });
    }
    out
}

fn term_grid(
    term: impl Fn(&Env, &mut market::oracle::Prices, &Pool, i128, i128) -> (Result<i128, MCError>, bool),
) {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let mut price_map = market::oracle::Prices::new(&e);
    let mut positive = 0;
    for price in prices() {
        e.as_contract(&contract_id, || {
            let address = Address::generate(&e);
            price_map.set(address.clone(), price);
            for pool in term_pools(&e, &address) {
                for shares in [0, 1, 3, pool.total_j_tokens] {
                    for scalar_bps in [0, 1, 7_500, 10_000] {
                        let (valued, inputs_non_negative) =
                            term(&e, &mut price_map, &pool, shares, scalar_bps);
                        if let Ok(value) = valued {
                            assert!(scalar_bps != 0 || value == 0, "scaled out: {value}");
                            assert!(!inputs_non_negative || value >= 0, "negative: {value}");
                            positive += (value > 0) as u32;
                        }
                    }
                }
            }
        });
    }
    assert!(positive > 0, "no term came out positive, so the sign was never at stake");
}

#[test]
fn prop_a_collateral_term_is_zero_scaled_out_and_never_negative_on_non_negative_inputs() {
    term_grid(|e, price_map, pool, shares, scalar_bps| {
        let position = DepositPosition {
            j_tokens: shares,
            collateral: 5,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        };
        let value = Obligation::collateral_term(e, price_map, pool, &position, scalar_bps);
        (value, pool.total_borrowed >= 0)
    });
}

#[test]
fn prop_a_debt_term_is_zero_scaled_out_and_never_negative_on_non_negative_inputs() {
    term_grid(|e, price_map, pool, shares, scalar_bps| {
        let position = BorrowPosition { d_tokens: shares, originally_borrowed: 0 };
        let value = Obligation::debt_term(e, price_map, pool, &position, scalar_bps);
        (value, pool.total_borrowed >= 0)
    });
}

#[test]
fn prop_the_health_limit_is_zero_underwater_and_unbounded_scaled_out() {
    let fixture = TestMarketFixture::new();
    let (e, contract_id) = (fixture.e.clone(), fixture.contract_id.clone());
    let mut price_map = market::oracle::Prices::new(&e);
    let (mut positive, mut refused) = (0, 0);
    // Past 38 oracle decimals only the priced branch reads the floor, which refuses.
    for (open_ltv_bps, debt_shares, decimals) in [
        (0, 1_000, 14),
        (8_000, 0, 14),
        (8_000, 1_000, 14),
        (0, 1_000, 39),
        (8_000, 0, 39),
        (8_000, 1_000, 39),
    ] {
        set_oracle_decimals(&fixture, decimals);
        for scalar_bps in [0, 7_500, 10_000] {
            e.as_contract(&contract_id, || {
                let (collateral, borrowed) = (Address::generate(&e), Address::generate(&e));
                let mut collateral_pool = Pool {
                    total_j_tokens: 1_000_000,
                    total_available: 1_000_000,
                    ..pool_shape(&e, &collateral, 7)
                };
                collateral_pool.config.health_config.open_ltv_bps = open_ltv_bps;
                let debt_pool = Pool {
                    total_d_tokens: 1_000,
                    total_borrowed: 1_000,
                    total_available: 1_000_000,
                    ..pool_shape(&e, &borrowed, 7)
                };
                for pool in [&collateral_pool, &debt_pool] {
                    market::storage::set_pool(&e, &pool.pool_address, pool);
                    price_map.set(pool.token_address.clone(), 10_000_000);
                }
                let mut obligation = Obligation::new(&e);
                obligation.deposits.set(
                    collateral.clone(),
                    DepositPosition {
                        j_tokens: 500_000,
                        collateral: 0,
                        originally_deposited: 0,
                        last_scarcity_withdraw_ts: 0,
                    },
                );
                if debt_shares > 0 {
                    obligation.borrows.set(
                        borrowed,
                        BorrowPosition { d_tokens: debt_shares, originally_borrowed: 0 },
                    );
                }

                let limit = obligation.original_health_limit(
                    &e,
                    &mut price_map,
                    &collateral_pool,
                    scalar_bps,
                );
                let underwater = open_ltv_bps == 0 && debt_shares > 0;
                if underwater {
                    assert_eq!(limit, Ok(0), "underwater at scale {scalar_bps}");
                } else if scalar_bps == 0 {
                    assert_eq!(limit, Ok(i128::MAX));
                } else if decimals > 38 {
                    assert_eq!(limit, Err(MCError::OracleDecimalsUnsupported));
                    refused += 1;
                } else {
                    positive += (limit.unwrap() > 0) as u32;
                }
            });
        }
    }
    assert!(positive > 0, "no limit came out positive, so no case reached the arithmetic");
    assert!(refused > 0, "no priced limit met the wide feed, so its refusal went unchecked");
}

#[test]
fn prop_shares_convert_to_zero_when_there_are_none_and_are_refused_beyond_the_total() {
    let e = Env::default();
    let mut converted = 0;
    for shares in [0, 1, 7, 1_000, i64::MAX as i128] {
        for total_shares in [0, 1, 3, 1_000, i64::MAX as i128] {
            for total_tokens in [0, 1, 10, 999_999] {
                for value in [
                    Pool::original_tokens_from_shares_floor(&e, shares, total_shares, total_tokens),
                    Pool::original_tokens_from_shares_ceil(&e, shares, total_shares, total_tokens),
                ] {
                    if shares == 0 {
                        assert_eq!(value, Ok(0));
                    } else if total_shares < shares {
                        assert_eq!(value, Err(MCError::InternalError));
                    } else {
                        assert!(value.is_ok(), "{shares}/{total_shares} of {total_tokens}");
                        converted += 1;
                    }
                }
            }
        }
    }
    assert!(converted > 0, "no conversion ran past its refusals");
}

#[test]
fn prop_tokens_convert_to_zero_when_there_are_none_and_one_to_one_into_an_empty_pool() {
    let mut converted = 0;
    for tokens in [0, 1, 7, 1_000, i64::MAX as i128] {
        for total_shares in [0, 1, 3, 1_000] {
            for total_tokens in [0, 1, 10, 999_999] {
                for value in [
                    Pool::original_shares_from_tokens_floor(tokens, total_shares, total_tokens),
                    Pool::original_shares_from_tokens_ceil(tokens, total_shares, total_tokens),
                ] {
                    if tokens == 0 {
                        assert_eq!(value, Ok(0));
                    } else if total_shares == 0 {
                        assert_eq!(value, Ok(tokens));
                    } else {
                        assert!(value.is_ok() || value == Err(MCError::OverOrUnderflow));
                        converted += value.is_ok() as u32;
                    }
                }
            }
        }
    }
    assert!(converted > 0, "no conversion ran past its early returns");
}

const FEE_SHARE_BOUND: i128 = i128::MAX / u32::MAX as i128;
const HELD: i128 = 1_000_000_000_000;

/// A market holding `HELD` GOLD, and a GOLD holder it cannot pay.
fn market_paying_gold() -> (TestMarketFixture<'static>, Address) {
    let f = TestMarketFixture::new();
    f.gold_sac.mint(&f.contract_id, &HELD);
    f.gold_issuer.set_flag(IssuerFlags::RevocableFlag);
    let blocked = Address::generate(&f.e);
    f.gold_sac.set_authorized(&blocked, &false);
    (f, blocked)
}

fn payout_pass(
    f: &TestMarketFixture,
    to: &Address,
    bucket: i128,
    share_bps: u32,
    tolerant: bool,
) -> Result<i128, MCError> {
    let e = &f.e;
    e.as_contract(&f.contract_id, || {
        pay_fee_beneficiary(
            e,
            &TokenClient::new(e, &f.gold_token_address),
            &f.contract_id,
            &f.insurance_fund,
            &f.gold_token_address,
            bucket,
            tolerant,
            to.clone(),
            share_bps,
        )
    })
}

#[test]
fn prop_a_fee_payout_pass_writes_nothing_and_refuses_only_by_overflow() {
    let (f, blocked) = market_paying_gold();
    let open = Address::generate(&f.e);
    let stored = f.contract_client.get_pool(&f.gold_pool_address);
    let (mut refused, mut answered) = (0, 0);
    for bucket in [-7i128, 0, 99_999, FEE_SHARE_BOUND + 1, i128::MAX / 2, i128::MAX] {
        for share_bps in [0u32, 1, 3_333, u32::MAX] {
            let amount = bucket.checked_mul(share_bps as i128).map(|p| p.div_euclid(10_000));
            // A strict transfer the market cannot make traps, as it does in the prover.
            let payable = amount.is_none_or(|amount| (0..=HELD).contains(&amount));
            for (tolerant, to) in [(false, &open), (true, &open), (true, &blocked)] {
                if !tolerant && !payable {
                    continue;
                }
                let outcome = payout_pass(&f, to, bucket, share_bps, tolerant);
                assert!(outcome.is_ok() || outcome == Err(MCError::OverOrUnderflow));
                assert_eq!(outcome.is_err(), amount.is_none(), "{bucket} x {share_bps}");
                refused += outcome.is_err() as u32;
                answered += outcome.is_ok() as u32;
            }
        }
    }
    assert_eq!(f.contract_client.get_pool(&f.gold_pool_address), stored);
    assert!(refused > 0 && answered > 0, "a side of the pass was never reached");
}

#[test]
fn prop_a_fee_payout_pass_pays_exactly_its_floored_share() {
    let (f, blocked) = market_paying_gold();
    let open = Address::generate(&f.e);
    let (mut paid_out, mut overflowed) = (0, 0);
    for bucket in [-7i128, 0, 1, 9_999, 123_456_789, FEE_SHARE_BOUND, i128::MAX] {
        for share_bps in [0u32, 1, 3_333, 6_667, 10_000, u32::MAX] {
            let floored = bucket.checked_mul(share_bps as i128).map(|p| p.div_euclid(10_000));
            for (tolerant, to) in [(false, &open), (true, &open), (true, &blocked)] {
                let Some(amount) = floored else {
                    let outcome = payout_pass(&f, to, bucket, share_bps, tolerant);
                    assert_eq!(outcome, Err(MCError::OverOrUnderflow));
                    overflowed += 1;
                    continue;
                };
                let skips = amount == 0 || tolerant && to == &blocked;
                // A strict transfer the market cannot make traps, as it does in the prover.
                if !skips && !(0..=HELD).contains(&amount) {
                    continue;
                }
                let before = f.gold_token_client.balance(to);
                let outcome = payout_pass(&f, to, bucket, share_bps, tolerant);
                let moved = f.gold_token_client.balance(to) - before;
                let expected = if skips { 0 } else { amount };
                assert_eq!(outcome, Ok(expected), "{bucket} x {share_bps}, tolerant {tolerant}");
                assert_eq!(moved, expected, "the beneficiary was not paid its floored share");
                paid_out += (expected > 0) as u32;
            }
        }
    }
    assert!(paid_out > 0 && overflowed > 0, "a side of the pass was never reached");
}

#[test]
fn prop_a_fee_share_inside_the_share_bound_is_the_truncated_product() {
    for bucket in [0i128, 1, 9_999, 10_000, 123_456_789, FEE_SHARE_BOUND - 1, FEE_SHARE_BOUND] {
        for share_bps in [0u32, 1, 3_333, 6_667, 10_000, u32::MAX] {
            assert_eq!(
                bucket.fixed_mul_floor(share_bps as i128, 10_000),
                Some(bucket.wrapping_mul(share_bps as i128) / 10_000),
                "{bucket} x {share_bps}"
            );
        }
    }
}

#[test]
fn prop_a_fee_share_inside_the_share_bound_lies_between_nothing_and_the_bucket() {
    let mut above = 0;
    for bucket in [0i128, 1, 9_999, 10_000, 123_456_789, FEE_SHARE_BOUND - 1, FEE_SHARE_BOUND] {
        for share_bps in [0u32, 1, 3_333, 6_667, 9_999, 10_000, 10_001, u32::MAX] {
            let amount = bucket.wrapping_mul(share_bps as i128) / 10_000;
            assert!(amount >= 0, "{bucket} x {share_bps}");
            if share_bps <= 10_000 {
                assert!(amount <= bucket, "{bucket} x {share_bps}");
            } else {
                above += (amount > bucket) as u32;
            }
        }
    }
    assert!(
        above > 0,
        "a share above 100 % never paid past the bucket, so its exemption is untested"
    );
}
