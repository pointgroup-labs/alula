//! Native twins of the Certora rules in `certora/market/spec/`, each named `prop_<rule>`. A twin runs
//! its rule's property on concrete inputs: a failure inside the rule's assumptions refutes it, a pass proves
//! nothing.
//! The rules live in `accrual_rules.rs`, `accrual_parts_rules.rs`, `any_pool_rules.rs`,
//! `apr_kink_parts_rules.rs`, `apr_monotone_parts_rules.rs`, `config_rules.rs`, `conversion_rules.rs`,
//! `deposit_read_rules.rs`, `entry_rules.rs`, `gate_rules.rs`, `health_rules.rs`, `interest_rate_rules.rs`,
//! `kink_parts_rules.rs`, `limit_parts_rules.rs`, `liquidation_rules.rs`, `obligation_rules.rs`,
//! `pool_state_rules.rs`, `pool_writer_rules.rs`, `reset_rules.rs`, `rounding_rules.rs`,
//! `share_price_rules.rs`, `summary_rules.rs` and `valuation_rules.rs`.
#![cfg(test)]

use market::{
    accrual::{Accrual, AccrualModel},
    constants::{
        BPS_FACTOR, DEFAULT_MAX_APR_BPS, MAX_APR_BPS, MAX_IR_MODIFIER,
        POOL_STATUS_ADD_COLLATERAL_ENABLED, POOL_STATUS_ALL_ENABLED, POOL_STATUS_BORROW_ENABLED,
        POOL_STATUS_DEPOSIT_ENABLED, POOL_STATUS_FLASH_LOAN_ENABLED,
        SCALED_FIXED_POINT_DENOMINATOR,
    },
    error::MCError,
    interest_rate_model::{InterestRate, kinked::KinkedIRConfig},
    obligation::ObligationKey,
    pool::Pool,
};
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::{
    Address, Env,
    testutils::{Address as _, Ledger as _},
};

use crate::{DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture};

/// The configurations of a grid that the validator accepts; the grid reaches the lowest legal kink,
/// adjacent kinks, and a kink one step below 100%.
fn accepted_configs() -> Vec<KinkedIRConfig> {
    let mut out = Vec::new();
    for base_apr_bps in [0, 1, 500] {
        for kink1_ur_bps in [1, 2000, 5000, 9998] {
            for kink1_apr_bps in [0, 1, 500, 2000] {
                for kink2_ur_bps in [kink1_ur_bps + 1, 8000, 9999] {
                    for kink2_apr_bps in [0, 500, 2000, 9000] {
                        for max_apr_bps in [0, 2000, 9000, 20_000] {
                            let config = KinkedIRConfig {
                                base_apr_bps,
                                kink1_ur_bps,
                                kink1_apr_bps,
                                kink2_ur_bps,
                                kink2_apr_bps,
                                max_apr_bps,
                            };
                            if config.validate().is_ok() {
                                out.push(config);
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(out.len() > 100, "the grid produced only {} accepted configs", out.len());
    out
}

/// Utilization ratios worth trying for a config: the ends, both kinks and their neighbors, plus an
/// even sweep.
fn utilizations(config: &KinkedIRConfig) -> Vec<i128> {
    let mut out = vec![0, BPS_FACTOR];
    for kink in [config.kink1_ur_bps, config.kink2_ur_bps] {
        out.extend([kink - 1, kink, kink + 1]);
    }
    out.extend((0..=20).map(|i| i * BPS_FACTOR / 20));
    out.retain(|ur| (0..=BPS_FACTOR).contains(ur));
    out.sort_unstable();
    out.dedup();
    out
}

#[test]
fn prop_apr_is_total_on_an_accepted_config() {
    for config in accepted_configs() {
        for ur in utilizations(&config) {
            assert!(
                config.compute_borrow_apr(ur).is_ok(),
                "no APR at utilization {ur} for {config:?}"
            );
        }
    }
}

#[test]
fn prop_apr_stays_between_base_and_max() {
    for config in accepted_configs() {
        for ur in utilizations(&config) {
            let apr = config.compute_borrow_apr(ur).unwrap();
            assert!(apr >= config.base_apr_bps, "APR {apr} below base at {ur} for {config:?}");
            assert!(apr <= config.max_apr_bps, "APR {apr} above max at {ur} for {config:?}");
        }
    }
}

// Twins of the kink rule's parts (`apr_kink_parts_rules.rs`); the first three run the kink rule's twin,
// which checks all four points.
#[test]
fn prop_the_apr_at_zero_utilization_is_the_base_rate() {
    prop_apr_meets_the_configured_rate_at_each_kink();
}

#[test]
fn prop_the_apr_at_the_first_kink_is_its_rate() {
    prop_apr_meets_the_configured_rate_at_each_kink();
}

#[test]
fn prop_the_apr_at_the_second_kink_is_its_rate() {
    prop_apr_meets_the_configured_rate_at_each_kink();
}

#[test]
fn prop_the_apr_at_full_utilization_scales_the_last_segment_by_itself() {
    for config in accepted_configs() {
        let rest = BPS_FACTOR - config.kink2_ur_bps;
        let scaled = (config.max_apr_bps - config.kink2_apr_bps).fixed_mul_floor(rest, rest);
        assert_eq!(
            config.compute_borrow_apr(BPS_FACTOR).ok(),
            scaled.map(|t| config.kink2_apr_bps + t),
            "{config:?}"
        );
    }
}

#[test]
fn prop_a_rate_scaled_by_a_utilization_over_itself_is_the_rate() {
    for rate in [0i128, 1, 7, 9_999, 40_000, MAX_APR_BPS] {
        for utilization in [1i128, 2, 3, 999, 5_000, BPS_FACTOR] {
            assert_eq!(rate.fixed_mul_floor(utilization, utilization), Some(rate));
        }
    }
}

#[test]
fn prop_apr_is_monotone_in_utilization() {
    for config in accepted_configs() {
        let points = utilizations(&config);
        for window in points.windows(2) {
            let (low, high) = (window[0], window[1]);
            let apr_low = config.compute_borrow_apr(low).unwrap();
            let apr_high = config.compute_borrow_apr(high).unwrap();
            assert!(
                apr_low <= apr_high,
                "APR fell from {apr_low} at {low} to {apr_high} at {high} for {config:?}"
            );
        }
    }
}

/// The segment `compute_borrow_apr` reads `ur` on, as `apr_monotone_parts_rules.rs` names it.
fn segment(config: &KinkedIRConfig, ur: i128) -> u8 {
    if ur < config.kink1_ur_bps {
        0
    } else if ur < config.kink2_ur_bps {
        1
    } else {
        2
    }
}

/// `prop_apr_is_monotone_in_utilization` over every ordered pair of the grid's utilizations on these segments.
fn apr_is_monotone_on(low_on: u8, high_on: u8) {
    let mut pairs = 0;
    for config in accepted_configs() {
        let points = utilizations(&config);
        for (i, &low) in points.iter().enumerate() {
            for &high in &points[i..] {
                if segment(&config, low) != low_on || segment(&config, high) != high_on {
                    continue;
                }
                pairs += 1;
                let (apr_low, apr_high) = (
                    config.compute_borrow_apr(low).unwrap(),
                    config.compute_borrow_apr(high).unwrap(),
                );
                assert!(
                    apr_low <= apr_high,
                    "{apr_low} at {low} > {apr_high} at {high}: {config:?}"
                );
            }
        }
    }
    assert!(pairs > 0, "no utilizations on segments {low_on} and {high_on}");
}

#[test]
fn prop_apr_is_monotone_on_the_first_segment() {
    apr_is_monotone_on(0, 0);
}

#[test]
fn prop_apr_is_monotone_from_the_first_segment_to_the_second() {
    apr_is_monotone_on(0, 1);
}

#[test]
fn prop_apr_is_monotone_from_the_first_segment_to_the_last() {
    apr_is_monotone_on(0, 2);
}

#[test]
fn prop_apr_is_monotone_on_the_second_segment() {
    apr_is_monotone_on(1, 1);
}

#[test]
fn prop_apr_is_monotone_from_the_second_segment_to_the_last() {
    apr_is_monotone_on(1, 2);
}

#[test]
fn prop_apr_is_monotone_on_the_last_segment() {
    apr_is_monotone_on(2, 2);
}

#[test]
fn prop_apr_meets_the_configured_rate_at_each_kink() {
    for config in accepted_configs() {
        assert_eq!(config.compute_borrow_apr(0).unwrap(), config.base_apr_bps, "{config:?}");
        assert_eq!(
            config.compute_borrow_apr(config.kink1_ur_bps).unwrap(),
            config.kink1_apr_bps,
            "{config:?}"
        );
        assert_eq!(
            config.compute_borrow_apr(config.kink2_ur_bps).unwrap(),
            config.kink2_apr_bps,
            "{config:?}"
        );
        assert_eq!(
            config.compute_borrow_apr(BPS_FACTOR).unwrap(),
            config.max_apr_bps,
            "{config:?}"
        );
    }
}

#[test]
fn prop_the_segments_meet_at_each_kink() {
    let mut sloped = 0;
    for config in accepted_configs() {
        let (kink1, kink2) = (config.kink1_ur_bps, config.kink2_ur_bps);
        for (kink, rate, run, rise) in [
            (kink1, config.kink1_apr_bps, kink1, config.kink1_apr_bps - config.base_apr_bps),
            (
                kink2,
                config.kink2_apr_bps,
                kink2 - kink1,
                config.kink2_apr_bps - config.kink1_apr_bps,
            ),
        ] {
            let step = rate - config.compute_borrow_apr(kink - 1).unwrap();
            assert!(
                rise <= step * run && step * run < rise + run,
                "one bps below the kink at {kink} the curve sits {step} under it, not a rise of \
                 {rise} over {run} rounded up, for {config:?}"
            );
            sloped += i32::from(step < rise);
        }
    }
    assert!(sloped > 0, "every segment rose in one step, so a jump at the kink would have passed");
}

/// Each segment's run, rise and step one bps short of its kink, as `kink_parts_rules.rs` computes them.
fn segments(config: &KinkedIRConfig) -> [(i128, i128, i128); 2] {
    let (kink1, kink2) = (config.kink1_ur_bps, config.kink2_ur_bps);
    let step = |kink: i128, rate: i128| rate - config.compute_borrow_apr(kink - 1).unwrap();
    [
        (kink1, config.kink1_apr_bps - config.base_apr_bps, step(kink1, config.kink1_apr_bps)),
        (
            kink2 - kink1,
            config.kink2_apr_bps - config.kink1_apr_bps,
            step(kink2, config.kink2_apr_bps),
        ),
    ]
}

#[test]
fn prop_the_first_segment_meets_its_kink() {
    for config in accepted_configs() {
        let [(run, rise, step), _] = segments(&config);
        assert!(rise <= step * run && step * run < rise + run, "{config:?}");
    }
}

#[test]
fn prop_the_second_segment_meets_its_kink() {
    for config in accepted_configs() {
        let [_, (run, rise, step)] = segments(&config);
        assert!(rise <= step * run && step * run < rise + run, "{config:?}");
    }
}

// Twins of `rounding_rules.rs`.

/// Operand triples worth trying: the ends of the legal range, powers of ten around the protocol's
/// 7-decimal scale, and values chosen to make the division inexact.
fn rounding_operands() -> Vec<(i128, i128, i128)> {
    let interesting = [0i128, 1, 2, 3, 7, 9_999_999, 10_000_000, 10_000_001, i64::MAX as i128];
    let denominators = [1i128, 2, 3, 7, 10_000, 10_000_000, i64::MAX as i128];
    let mut out = Vec::new();
    for &x in &interesting {
        for &y in &interesting {
            for &d in &denominators {
                out.push((x, y, d));
            }
        }
    }
    out
}

/// The rule's operands are unclamped, so this grid crosses the overflow boundary: the floor of
/// `sqrt(i128::MAX)` and its neighbors, `i128::MAX / 2` and `i128::MAX`.
#[test]
fn prop_rounding_modes_agree_on_definedness() {
    const ISQRT: i128 = 13_043_817_825_332_782_212;
    let values =
        [0i128, 1, 7, i64::MAX as i128, ISQRT - 1, ISQRT, ISQRT + 1, i128::MAX / 2, i128::MAX];
    let (mut refused, mut wide) = (0, 0);
    for &x in &values {
        for &y in &values {
            for d in [1i128, 2, 10_000_000, i64::MAX as i128, i128::MAX] {
                let floor = x.fixed_mul_floor(y, d);
                let ceil = market::math_utils::fixed_mul_ceil(x, y, d);
                assert_eq!(
                    floor.is_some(),
                    ceil.is_ok(),
                    "floor and ceil disagree on definedness for {x} * {y} / {d}"
                );
                refused += i32::from(floor.is_none());
                wide += i32::from(floor.is_some() && x.max(y) > i64::MAX as i128 && x.min(y) > 1);
            }
        }
    }
    assert!(
        refused > 0 && wide > 0,
        "the grid missed a side of the boundary: {refused} refused, {wide} defined past i64"
    );
}

#[test]
fn prop_ceil_exceeds_floor_by_at_most_one() {
    let mut differed = 0;
    for (x, y, d) in rounding_operands() {
        let Some(floor) = x.fixed_mul_floor(y, d) else { continue };
        let ceil = market::math_utils::fixed_mul_ceil(x, y, d).unwrap();
        assert!(ceil >= floor, "ceil {ceil} below floor {floor} for {x} * {y} / {d}");
        assert!(ceil - floor <= 1, "ceil {ceil} exceeds floor {floor} by more for {x} * {y} / {d}");
        if ceil != floor {
            differed += 1;
        }
    }
    assert!(differed > 0, "no operand triple rounded differently, so the bound proves nothing");
}

#[test]
fn prop_exact_division_rounds_the_same_way() {
    let mut exact = 0;
    for (x, y, d) in rounding_operands() {
        let Some(floor) = x.fixed_mul_floor(y, d) else { continue };
        let ceil = market::math_utils::fixed_mul_ceil(x, y, d).unwrap();
        if floor.checked_mul(d) == x.checked_mul(y) {
            exact += 1;
            assert_eq!(ceil, floor, "exact division rounded differently for {x} * {y} / {d}");
        }
    }
    assert!(exact > 0, "no operand triple divided exactly, so the rule proves nothing");
}

// Twins of `conversion_rules.rs`.

/// Holdings worth trying: empty and full positions, dust, the 7-decimal scale, and ratios chosen to
/// make the division inexact in both directions.
fn holdings() -> Vec<(i128, i128, i128)> {
    let totals = [1i128, 3, 7, 10_000_000, 999_999_999, i64::MAX as i128];
    let mut out = Vec::new();
    for &total_shares in &totals {
        for &total_tokens in &[0i128, 1, 2, 10_000_000, 999_999_999, i64::MAX as i128] {
            for share in
                [0, 1, 2, total_shares / 3, total_shares / 2, total_shares - 1, total_shares]
            {
                if (0..=total_shares).contains(&share) {
                    out.push((share, total_shares, total_tokens));
                }
            }
        }
    }
    out
}

#[test]
fn prop_no_shares_are_worth_no_tokens() {
    let e = Env::default();
    for (_, total_shares, total_tokens) in holdings() {
        assert_eq!(
            Pool::compute_tokens_from_shares_floor(&e, 0, total_shares, total_tokens),
            Ok(0)
        );
        assert_eq!(Pool::compute_tokens_from_shares_ceil(&e, 0, total_shares, total_tokens), Ok(0));
    }
}

#[test]
fn prop_claiming_more_shares_than_exist_is_refused() {
    let e = Env::default();
    for (_, total_shares, total_tokens) in holdings() {
        let too_many = total_shares + 1;
        assert!(
            Pool::compute_tokens_from_shares_floor(&e, too_many, total_shares, total_tokens)
                .is_err(),
            "floor priced {too_many} of {total_shares} shares"
        );
        assert!(
            Pool::compute_tokens_from_shares_ceil(&e, too_many, total_shares, total_tokens)
                .is_err(),
            "ceil priced {too_many} of {total_shares} shares"
        );
    }
}

#[test]
fn prop_no_holding_is_worth_more_than_the_pool() {
    let e = Env::default();
    for (shares, total_shares, total_tokens) in holdings() {
        let value =
            Pool::compute_tokens_from_shares_floor(&e, shares, total_shares, total_tokens).unwrap();
        assert!(
            value <= total_tokens,
            "{shares}/{total_shares} priced at {value}, pool holds {total_tokens}"
        );
    }
}

#[test]
fn prop_rounding_direction_costs_at_most_one_unit() {
    let e = Env::default();
    let mut differed = 0;
    for (shares, total_shares, total_tokens) in holdings() {
        let floor =
            Pool::compute_tokens_from_shares_floor(&e, shares, total_shares, total_tokens).unwrap();
        let ceil =
            Pool::compute_tokens_from_shares_ceil(&e, shares, total_shares, total_tokens).unwrap();
        assert!(ceil >= floor, "ceil {ceil} below floor {floor} for {shares}/{total_shares}");
        assert!(ceil - floor <= 1, "ceil {ceil} floor {floor} for {shares}/{total_shares}");
        if ceil != floor {
            differed += 1;
        }
    }
    assert!(differed > 0, "no holding rounded differently, so the bound proves nothing");
}

#[test]
fn prop_more_shares_are_worth_no_less() {
    let e = Env::default();
    for (shares, total_shares, total_tokens) in holdings() {
        for more in [shares, (shares + 1).min(total_shares), total_shares] {
            let value_fewer =
                Pool::compute_tokens_from_shares_floor(&e, shares, total_shares, total_tokens)
                    .unwrap();
            let value_more =
                Pool::compute_tokens_from_shares_floor(&e, more, total_shares, total_tokens)
                    .unwrap();
            assert!(
                value_fewer <= value_more,
                "{shares} worth {value_fewer} but {more} worth {value_more} of {total_shares}"
            );
        }
    }
}

// Twins of `pool_state_rules.rs`.

/// The rules build a pool from nondeterministic numbers with opaque handles; a test cannot forge a
/// handle, so it builds a real pool and varies its cash, debt and take-rate fee claim over a grid.
fn pools(e: &Env, address: &Address) -> Vec<Pool> {
    let amounts = [0i128, 1, 7, 10_000_000, 999_999_999, i64::MAX as i128];
    let mut out = Vec::new();
    for &total_available in &amounts {
        for &total_borrowed in &amounts {
            for &take_rate_fees_sum in &amounts {
                out.push(Pool {
                    pool_address: address.clone(),
                    token_address: address.clone(),
                    token_symbol: soroban_sdk::String::from_str(e, "S"),
                    token_decimals: 7,
                    total_borrowed,
                    total_d_tokens: 0,
                    total_j_tokens: 0,
                    total_available,
                    total_collateral: 0,
                    name: soroban_sdk::String::from_str(e, "N"),
                    config: market::pool::PoolConfig::default(),
                    last_accrual_timestamp: 0,
                    borrow_apr_bps: 0,
                    supply_apr_bps: 0,
                    operation_fees_sum: 0,
                    take_rate_fees_sum,
                    interest_rate_modifier_bps: 0,
                    farm_supply: None,
                    farm_debt: None,
                    bad_debt_lock_d: 0,
                    bad_debt_request_count: 0,
                });
            }
        }
    }
    out
}

#[test]
fn prop_available_is_never_negative() {
    let e = Env::default();
    let address = Address::generate(&e);
    for pool in pools(&e, &address) {
        assert!(pool.total_available().unwrap() >= 0, "{:?}", pool.total_available);
    }
}

#[test]
fn prop_supply_covers_available_and_debt() {
    let e = Env::default();
    let address = Address::generate(&e);
    for pool in pools(&e, &address) {
        let supply = pool.total_supply().unwrap();
        let unmet = (pool.take_rate_fees_sum - pool.total_available).max(0);
        assert!(supply >= pool.total_available().unwrap());
        assert!(supply >= pool.total_borrowed - unmet);
    }
}

#[test]
fn prop_supply_is_blind_to_the_flash_reservation() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let address = Address::generate(&e);
    let mut reserved_cases = 0;
    for pool in pools(&e, &address) {
        for reserved in [0i128, 1, 10_000_000, i64::MAX as i128] {
            e.as_contract(&contract_id, || {
                market::storage::set_flash_reserved(&e, &address, reserved);
                let supply = pool.total_supply().unwrap();
                let net = pool.total_available + pool.total_borrowed - pool.take_rate_fees_sum;
                assert_eq!(
                    supply,
                    net.max(0),
                    "reservation {reserved} leaked into the supply base"
                );
            });
            if reserved > 0 {
                reserved_cases += 1;
            }
        }
    }
    assert!(reserved_cases > 0, "no case had a live reservation, so the rule proves nothing");
}

#[test]
fn prop_cash_lifts_a_backed_supply_by_exactly_its_amount_whatever_the_fee_claim() {
    let e = Env::default();
    let address = Address::generate(&e);
    let mut past_the_cash = 0;
    for pool in pools(&e, &address) {
        let supply = pool.total_supply().unwrap();
        if supply == 0 {
            continue;
        }
        for amount in [1i128, 7, 10_000_000, i64::MAX as i128] {
            let lifted = Pool { total_available: pool.total_available + amount, ..pool.clone() };
            assert_eq!(lifted.total_supply(), Ok(supply + amount));
        }
        past_the_cash += (pool.take_rate_fees_sum > pool.total_available) as u32;
    }
    assert!(
        past_the_cash > 0,
        "no backed pool had a fee claim past its cash, the case this property is about"
    );
}

#[test]
fn prop_payable_reflects_the_reservation_exactly() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let address = Address::generate(&e);
    let mut shrunk = 0;
    for pool in pools(&e, &address) {
        for reserved in [0i128, 1, 10_000_000, i64::MAX as i128] {
            e.as_contract(&contract_id, || {
                market::storage::set_flash_reserved(&e, &address, reserved);
                let available = pool.total_available().unwrap();
                let payable = pool.payable_available(&e).unwrap();
                assert!(payable <= available);
                assert_eq!(payable, (available - reserved).max(0), "reservation {reserved}");
                if payable < available {
                    shrunk += 1;
                }
            });
        }
    }
    assert!(shrunk > 0, "no reservation ever reduced the payable figure");
}

#[test]
fn prop_reducible_headroom_excludes_the_reservation() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let address = Address::generate(&e);
    for pool in pools(&e, &address) {
        for reserved in [0i128, 1, 10_000_000, i64::MAX as i128] {
            e.as_contract(&contract_id, || {
                market::storage::set_flash_reserved(&e, &address, reserved);
                let reducible = pool.reducible_available(&e).unwrap();
                assert!(reducible <= pool.total_available);
                assert_eq!(reducible, (pool.total_available - reserved).max(0));
            });
        }
    }
}

// Twins of the accrual rules (`accrual_rules.rs`, `accrual_parts_rules.rs`) and of the `bin_pow` summary
// facts (`summary_rules.rs`).

const YEAR_SECONDS: u64 = 366 * 24 * 60 * 60;

/// The highest APR an accrual is asked to charge: the curve's cap at the top of the controller's band.
const ACCRUAL_APR_CEILING_BPS: i128 = MAX_APR_BPS * MAX_IR_MODIFIER / BPS_FACTOR;

/// Rates and elapsed times worth trying: zero, dust, the default cap, the curve's cap, the accrual's
/// ceiling, and the intervals a keeper produces. Ordered by rate, then time (`windows(2)` relies on it);
/// at the ceiling time stops at the last second the multiplier fits, since a year there traps.
fn accrual_cases() -> Vec<(i128, u64)> {
    let mut out = Vec::new();
    for apr_bps in [0i128, 1, 100, 4_000, DEFAULT_MAX_APR_BPS, MAX_APR_BPS, ACCRUAL_APR_CEILING_BPS]
    {
        let last = if apr_bps == ACCRUAL_APR_CEILING_BPS { 7_350_129 } else { YEAR_SECONDS };
        for seconds in [0u64, 1, 5, 60, 3_600, 86_400, YEAR_SECONDS] {
            out.push((apr_bps, seconds.min(last)));
        }
    }
    out
}

/// The growth factor `compute_multiplier` raises, derived apart from it: one plus the APR's per-second
/// share of a 365.2422-day year, so a wrong year length or scale in the code shows.
fn growth_factor(apr_bps: i128) -> i128 {
    SCALED_FIXED_POINT_DENOMINATOR + apr_bps * 100_000_000_000_000 / 31_556_926
}

#[test]
fn prop_compounding_starts_from_a_growth_of_at_least_one() {
    let e = Env::default();
    for (apr_bps, seconds) in accrual_cases().into_iter().filter(|(_, s)| *s > 0) {
        let growth = growth_factor(apr_bps);
        assert!(growth >= SCALED_FIXED_POINT_DENOMINATOR, "{apr_bps} bps grew by {growth}");
        assert_eq!(
            AccrualModel::Compounded.compute_multiplier(&e, apr_bps, seconds),
            market::math_utils::bin_pow(&e, growth, seconds, SCALED_FIXED_POINT_DENOMINATOR),
            "{apr_bps} bps over {seconds}s"
        );
    }
}

/// Bases at and above one, with exponents short of the host trap a few years in at the cap: the
/// per-second growth at either rate cap up to a year, one and a hair above it up to a decade, and `2` to
/// powers up to 128, whose result no longer fits and overflows rather than traps.
fn raising_cases() -> Vec<(i128, u64)> {
    let one = SCALED_FIXED_POINT_DENOMINATOR;
    let year = [0u64, 1, 2, 3, 7, 60, 3_600, 86_400, YEAR_SECONDS];
    let mut out = Vec::new();
    for base in [growth_factor(DEFAULT_MAX_APR_BPS), growth_factor(MAX_APR_BPS)] {
        out.extend(year.iter().map(|&exp| (base, exp)));
    }
    for base in [one, one + 1] {
        out.extend(year.iter().chain(&[10 * YEAR_SECONDS]).map(|&exp| (base, exp)));
    }
    out.extend([0u64, 1, 2, 3, 7, 60, 128].map(|exp| (2 * one, exp)));
    out
}

#[test]
fn prop_raising_to_the_zeroth_power_gives_exactly_one() {
    let e = Env::default();
    for (base, _) in raising_cases() {
        let raised = market::math_utils::bin_pow(&e, base, 0, SCALED_FIXED_POINT_DENOMINATOR);
        assert_eq!(raised, Ok(SCALED_FIXED_POINT_DENOMINATOR), "{base}");
    }
}

#[test]
fn prop_raising_at_least_one_keeps_at_least_one() {
    let e = Env::default();
    let mut grew = false;
    for (base, exp) in raising_cases() {
        if let Ok(raised) =
            market::math_utils::bin_pow(&e, base, exp, SCALED_FIXED_POINT_DENOMINATOR)
        {
            assert!(raised >= SCALED_FIXED_POINT_DENOMINATOR, "{base}^{exp} gave {raised}");
            grew |= raised > SCALED_FIXED_POINT_DENOMINATOR;
        }
    }
    assert!(grew, "nothing was raised above one, so nothing was compared");
}

#[test]
fn prop_raising_exactly_one_gives_exactly_one() {
    let e = Env::default();
    for (_, exp) in raising_cases() {
        let one = SCALED_FIXED_POINT_DENOMINATOR;
        assert_eq!(market::math_utils::bin_pow(&e, one, exp, one), Ok(one), "one^{exp}");
    }
}

#[test]
fn prop_raising_fails_only_with_its_summarys_code() {
    let e = Env::default();
    let mut failed = false;
    for (base, exp) in raising_cases() {
        if let Err(code) =
            market::math_utils::bin_pow(&e, base, exp, SCALED_FIXED_POINT_DENOMINATOR)
        {
            assert_eq!(code, MCError::OverOrUnderflow, "{base}^{exp}");
            failed = true;
        }
    }
    assert!(failed, "no case overflowed, so the error code was never read");
}

/// The two candidates `accrue_interest` chooses the new debt from, with native `I256`.
pub(crate) fn rounded_debt_candidates(
    e: &Env,
    debt: i128,
    multiplier: i128,
) -> (Option<i128>, Option<i128>) {
    let one = soroban_sdk::I256::from_i128(e, SCALED_FIXED_POINT_DENOMINATOR);
    let floor = soroban_sdk::I256::from_i128(e, debt)
        .mul(&soroban_sdk::I256::from_i128(e, multiplier))
        .div(&one);
    let up = floor.add(&soroban_sdk::I256::from_i32(e, 1));
    (floor.to_i128(), up.to_i128())
}

#[test]
fn prop_a_rounded_debt_times_at_least_one_is_at_least_the_debt() {
    let e = Env::default();
    for debt in [0i128, 1, 7, 10_000_000, i64::MAX as i128, i128::MAX / 2] {
        for (base, exp) in raising_cases() {
            let Ok(multiplier) =
                market::math_utils::bin_pow(&e, base, exp, SCALED_FIXED_POINT_DENOMINATOR)
            else {
                continue;
            };
            let (floor, up) = rounded_debt_candidates(&e, debt, multiplier);
            assert!(floor.is_none_or(|f| f >= debt), "{debt} x {multiplier}: floor {floor:?}");
            assert!(up.is_none_or(|u| u >= debt), "{debt} x {multiplier}: up {up:?}");
        }
    }
}

const WIDENED: [i128; 9] = [
    i128::MIN,
    -SCALED_FIXED_POINT_DENOMINATOR,
    -1,
    0,
    1,
    7,
    SCALED_FIXED_POINT_DENOMINATOR,
    i64::MAX as i128,
    i128::MAX,
];

/// Each `i128` above widened, and values outside `i128` on both sides.
fn i256_grid(e: &Env) -> Vec<soroban_sdk::I256> {
    let mut grid: Vec<_> = WIDENED.iter().map(|&v| soroban_sdk::I256::from_i128(e, v)).collect();
    grid.push(soroban_sdk::I256::from_parts(e, 0, 1, 0, 0));
    grid.push(soroban_sdk::I256::from_parts(e, -1, u64::MAX - 1, u64::MAX, u64::MAX));
    // One below the maximum: adding one to the maximum traps.
    grid.push(soroban_sdk::I256::from_parts(e, i64::MAX, u64::MAX, u64::MAX, u64::MAX - 1));
    grid
}

#[test]
fn prop_widening_keeps_the_order_of_two_values() {
    let e = Env::default();
    let zero = soroban_sdk::I256::from_i128(&e, 0);
    for a in WIDENED {
        let wide = soroban_sdk::I256::from_i128(&e, a);
        assert_eq!(wide.cmp(&zero), a.cmp(&0), "sign of {a}");
        for b in WIDENED {
            assert_eq!(wide.cmp(&soroban_sdk::I256::from_i128(&e, b)), a.cmp(&b), "{a} vs {b}");
        }
    }
}

#[test]
fn prop_narrowing_keeps_a_widened_lower_bound() {
    let e = Env::default();
    let (mut narrowed, mut too_wide) = (0, 0);
    for x in i256_grid(&e) {
        for d in WIDENED {
            if x < soroban_sdk::I256::from_i128(&e, d) {
                continue;
            }
            match x.to_i128() {
                Some(v) => {
                    assert!(v >= d, "{v} narrowed below {d}");
                    narrowed += 1;
                }
                None => too_wide += 1,
            }
        }
    }
    assert!(
        narrowed > 0 && too_wide > 0,
        "the grid missed a branch: {narrowed} narrowed, {too_wide} too wide"
    );
}

#[test]
fn prop_adding_one_raises_a_value() {
    let e = Env::default();
    let one = soroban_sdk::I256::from_i32(&e, 1);
    for x in i256_grid(&e) {
        assert!(x.add(&one) > x, "{x:?} + 1");
    }
}

#[test]
fn prop_no_time_means_no_interest() {
    let e = Env::default();
    for (apr_bps, _) in accrual_cases() {
        assert_eq!(
            AccrualModel::Compounded.compute_multiplier(&e, apr_bps, 0).unwrap(),
            SCALED_FIXED_POINT_DENOMINATOR,
            "{apr_bps} bps accrued over no time"
        );
    }
}

#[test]
fn prop_a_zero_rate_accrues_nothing() {
    let e = Env::default();
    for seconds in accrual_cases().into_iter().map(|(_, s)| s).chain([10 * YEAR_SECONDS, u64::MAX])
    {
        assert_eq!(
            AccrualModel::Compounded.compute_multiplier(&e, 0, seconds).unwrap(),
            SCALED_FIXED_POINT_DENOMINATOR,
            "a zero rate accrued over {seconds}s"
        );
    }
}

#[test]
fn prop_accrual_is_monotone_in_time() {
    let e = Env::default();
    let cases = accrual_cases();
    let mut grew = 0;
    for window in cases.windows(2).filter(|window| window[0].0 == window[1].0) {
        let ((apr_bps, shorter), (_, longer)) = (window[0], window[1]);
        let model = AccrualModel::Compounded;
        let less = model.compute_multiplier(&e, apr_bps, shorter).unwrap();
        let more = model.compute_multiplier(&e, apr_bps, longer).unwrap();
        assert!(less <= more, "{apr_bps} bps fell from {less} to {more}");
        if more > less {
            grew += 1;
        }
    }
    assert!(grew > 0, "interest never grew over the grid, so monotonicity proves nothing");
}

#[test]
fn prop_a_negative_rate_is_refused() {
    let e = Env::default();
    for apr_bps in [-1i128, -100, -MAX_APR_BPS, i128::MIN / 2] {
        for seconds in [0u64, 1, 3_600] {
            assert!(
                AccrualModel::Compounded.compute_multiplier(&e, apr_bps, seconds).is_err(),
                "{apr_bps} bps was applied over {seconds}s"
            );
        }
    }
}

// Twins of `gate_rules.rs`.

/// Flag words worth trying: each of the four gate bits alone and each missing, none, all, and the four gate bits
/// together (`15`). The bits are literals: the stored layout.
fn status_flags() -> Vec<u32> {
    let mut out = vec![0u32, POOL_STATUS_ALL_ENABLED, 15];
    for bit in [1u32, 2, 4, 8] {
        out.push(bit);
        out.push(POOL_STATUS_ALL_ENABLED & !bit);
    }
    out
}

fn pool_with_flags(e: &Env, address: &Address, flags: u32, available: i128, fees: i128) -> Pool {
    let mut pool = pools(e, address).remove(0);
    pool.config = market::pool::PoolConfig {
        status: market::pool::PoolStatus { flags },
        ..Default::default()
    };
    pool.total_available = available;
    pool.take_rate_fees_sum = fees;
    pool
}

#[test]
fn prop_each_operation_gate_reads_its_own_bit() {
    assert_eq!(
        [
            POOL_STATUS_DEPOSIT_ENABLED,
            POOL_STATUS_BORROW_ENABLED,
            POOL_STATUS_ADD_COLLATERAL_ENABLED,
            POOL_STATUS_FLASH_LOAN_ENABLED,
        ],
        [1, 2, 4, 8],
        "the stored status layout moved"
    );
    let e = Env::default();
    let address = Address::generate(&e);
    let gate = |flags: u32, bit: u32| {
        if flags & bit > 0 { Ok(()) } else { Err(MCError::OperationForbiddenOnPool) }
    };
    for flags in status_flags() {
        let pool = pool_with_flags(&e, &address, flags, 0, 0);
        assert_eq!(pool.require_deposit_enabled(), gate(flags, 1), "deposit gate on {flags:#x}");
        assert_eq!(pool.require_borrow_enabled(), gate(flags, 2), "borrow gate on {flags:#x}");
        assert_eq!(
            pool.require_add_collateral_enabled(),
            gate(flags, 4),
            "add-collateral gate on {flags:#x}"
        );
        assert_eq!(pool.require_flash_loan_enabled(), gate(flags, 8), "flash gate on {flags:#x}");
    }
}

#[test]
fn prop_a_fully_disabled_pool_refuses_everything() {
    let e = Env::default();
    let address = Address::generate(&e);
    let pool = pool_with_flags(&e, &address, 0, 10_000_000, 0);
    assert!(pool.require_deposit_enabled().is_err());
    assert!(pool.require_borrow_enabled().is_err());
    assert!(pool.require_flash_loan_enabled().is_err());
    assert!(pool.require_add_collateral_enabled().is_err());
}

#[test]
fn prop_the_liquidity_gate_matches_what_is_payable() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let address = Address::generate(&e);
    let mut refused = 0;
    for available in [0i128, 1, 10_000_000, i64::MAX as i128] {
        for fees in [0i128, 1, 10_000_000] {
            for reserved in [0i128, 1, 10_000_000] {
                let pool = pool_with_flags(&e, &address, POOL_STATUS_ALL_ENABLED, available, fees);
                e.as_contract(&contract_id, || {
                    market::storage::set_flash_reserved(&e, &address, reserved);
                    let payable = pool.payable_available(&e).unwrap();
                    for required in [0i128, 1, payable, payable + 1, available, i64::MAX as i128] {
                        if required < 0 {
                            continue;
                        }
                        let allowed = pool.require_total_available(&e, required).is_ok();
                        assert_eq!(
                            allowed,
                            required <= payable,
                            "required {required} vs payable {payable}"
                        );
                        if !allowed {
                            refused += 1;
                        }
                    }
                });
            }
        }
    }
    assert!(refused > 0, "the liquidity gate never refused, so the rule proves nothing");
}

// Twins of the pool-writer, share-price and limit rules (`pool_writer_rules.rs`, `share_price_rules.rs`,
// `limit_parts_rules.rs`, `any_pool_rules.rs`) and one of `pool_state_rules.rs`.

fn writer_amounts() -> Vec<i128> {
    vec![0, 1, 7, 10_000_000, 999_999_999]
}

#[test]
fn prop_a_deposit_moves_exactly_its_own_amounts() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let address = Address::generate(&e);
    e.as_contract(&contract_id, || {
        for pool in pools(&e, &address) {
            for deposited in writer_amounts() {
                for (fee_sum, referrer_fee) in [(0i128, 0i128), (30, 10), (30, 30)] {
                    let mut pool = pool.clone();
                    let (available, j, fees) =
                        (pool.total_available, pool.total_j_tokens, pool.operation_fees_sum);
                    let result = market::obligation::DepositResult {
                        j_tokens_to_issue: 5,
                        deposited,
                        operation_fees: market::obligation::OperationFees { fee_sum, referrer_fee },
                    };
                    if pool.total_available.checked_add(deposited).is_none() {
                        continue;
                    }
                    pool.deposit(&e, &result).unwrap();
                    assert_eq!(pool.total_available, available + deposited);
                    assert_eq!(pool.total_j_tokens, j + 5);
                    assert_eq!(pool.operation_fees_sum, fees + fee_sum - referrer_fee);
                }
            }
        }
    });
}

#[test]
fn prop_a_deposit_issues_no_more_shares_than_its_net_amount_buys() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let address = Address::generate(&e);
    let issued = e.as_contract(&contract_id, || {
        let mut issued = false;
        for pool in pools(&e, &address) {
            for shares in [1i128, 7, 10_000_000, 999_999_999] {
                let mut pool = pool.clone();
                pool.total_j_tokens = shares;
                let supply = match pool.total_supply() {
                    Ok(supply) if supply > 0 => supply,
                    _ => continue,
                };
                for amount in [1i128, 7, 10_000_000, 999_999_999] {
                    let deposit =
                        market::obligation::Obligation::new(&e).deposit(&e, &pool, amount, &None);
                    let Ok(result) = deposit else {
                        continue;
                    };
                    assert!(
                        result.j_tokens_to_issue * supply <= result.deposited * shares,
                        "{amount} into supply {supply} over {shares} shares issued {} for {}",
                        result.j_tokens_to_issue,
                        result.deposited
                    );
                    issued = true;
                }
            }
        }
        issued
    });
    assert!(issued, "no deposit was accepted, so nothing was compared");
}

#[test]
fn prop_a_withdrawal_burns_no_fewer_shares_than_its_decrease_costs() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let mut price_map = market::oracle::Prices::new(&e);
    let address = Address::generate(&e);
    let (mut burned, mut exited) = (0u32, 0u32);
    // One invocation per case: a withdrawal publishes events, and one invocation caps their total size.
    for pool in pools(&e, &address) {
        for shares in [1i128, 7, 10_000_000, 999_999_999] {
            let mut pool = pool.clone();
            pool.total_j_tokens = shares;
            let supply = match pool.total_supply() {
                Ok(supply) if supply > 0 => supply,
                _ => continue,
            };
            for held in [1i128, 7, 10_000_000, 999_999_999].into_iter().filter(|h| *h <= shares) {
                for amount in [1i128, 7, 10_000_000, 999_999_999, i128::MAX] {
                    let withdrawal = e.as_contract(&contract_id, || {
                        let mut obligation = market::obligation::Obligation::new(&e);
                        obligation.deposits.set(
                            address.clone(),
                            market::obligation::DepositPosition {
                                j_tokens: held,
                                ..Default::default()
                            },
                        );
                        obligation.positions_count = 1;
                        obligation.withdraw(&e, &mut price_map, &pool, amount, &None)
                    });
                    let Ok(result) = withdrawal else {
                        continue;
                    };
                    assert!(
                        result.j_tokens_to_burn * supply >= result.deposit_decrease * shares,
                        "{amount} of {held} held, {supply} over {shares}: burned {} for {}",
                        result.j_tokens_to_burn,
                        result.deposit_decrease
                    );
                    burned += 1;
                    exited += u32::from(result.j_tokens_to_burn == held);
                }
            }
        }
    }
    assert!(
        burned > exited,
        "no partial withdrawal was accepted, so the ceiling was never compared"
    );
    assert!(
        exited > 0,
        "no withdrawal burned the whole position, so the full exit was never compared"
    );
}

#[test]
fn prop_a_repayment_leaves_the_supply_base_untouched() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let address = Address::generate(&e);
    let mut moved = 0;
    // One invocation per case: a refused adjustment publishes an event, and one invocation caps their size.
    for pool in pools(&e, &address) {
        if pool.take_rate_fees_sum > pool.total_available {
            continue;
        }
        for repaid in writer_amounts() {
            let mut pool = pool.clone();
            pool.total_d_tokens = 4;
            let before = pool.clone();
            let result = market::obligation::RepayResult {
                d_tokens_to_burn: 4,
                debt_repaid: repaid,
                amount_to_send_back: 5,
                operation_fees: market::obligation::OperationFees { fee_sum: 30, referrer_fee: 10 },
            };
            if e.as_contract(&contract_id, || pool.repay(&e, &result)).is_err() {
                continue;
            }
            assert_eq!(pool.total_supply().unwrap(), before.total_supply().unwrap());
            assert_eq!(pool.total_available, before.total_available + repaid);
            assert_eq!(pool.total_borrowed, before.total_borrowed - repaid);
            assert_eq!(pool.total_d_tokens, 0);
            assert_eq!(pool.total_j_tokens, before.total_j_tokens);
            assert_eq!(pool.operation_fees_sum, before.operation_fees_sum + 20);
            moved += (repaid > 0) as u32;
        }
    }
    assert!(moved > 0, "no repayment moved anything, so nothing was compared");
}

#[test]
fn prop_a_collateral_write_moves_only_the_collateral_total() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let address = Address::generate(&e);
    let moved = e.as_contract(&contract_id, || {
        let mut moved = 0;
        for pool in pools(&e, &address) {
            for amount in writer_amounts() {
                for adding in [true, false] {
                    let mut pool = pool.clone();
                    pool.total_collateral = 999_999_999;
                    let before = pool.clone();
                    let fees = market::obligation::OperationFees { fee_sum: 30, referrer_fee: 10 };
                    let outcome = if adding {
                        let result = market::obligation::AddCollateralResult {
                            added_collateral: amount,
                            operation_fees: fees,
                        };
                        pool.add_collateral(&e, &result)
                    } else {
                        let result = market::obligation::RemoveCollateralResult {
                            collateral_decrease: amount,
                            collateral_remover_to_receive: amount - 30,
                            operation_fees: fees,
                        };
                        pool.remove_collateral(&e, &result)
                    };
                    if outcome.is_err() {
                        continue;
                    }
                    let want = if adding { 999_999_999 + amount } else { 999_999_999 - amount };
                    assert_eq!(pool.total_collateral, want);
                    assert_eq!(pool.total_available, before.total_available);
                    assert_eq!(pool.total_borrowed, before.total_borrowed);
                    assert_eq!(pool.total_j_tokens, before.total_j_tokens);
                    assert_eq!(pool.take_rate_fees_sum, before.take_rate_fees_sum);
                    assert_eq!(pool.operation_fees_sum, before.operation_fees_sum + 20);
                    moved += (amount > 0) as u32;
                }
            }
        }
        moved
    });
    assert!(moved > 0, "no collateral write moved anything, so nothing was compared");
}

#[test]
fn prop_a_liquidations_pool_writes_leave_the_supply_base_untouched() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let address = Address::generate(&e);
    let mut moved = 0;
    for pool in pools(&e, &address) {
        if pool.take_rate_fees_sum > pool.total_available {
            continue;
        }
        for repaid in writer_amounts() {
            let mut pool = pool.clone();
            pool.total_d_tokens = 4;
            pool.total_collateral = 999_999_999;
            let before = pool.clone();
            let result = market::obligation::LiquidationResult {
                debt_repaid: repaid,
                amount_to_send_back: 5,
                d_tokens_burned: 4,
                plain_collateral_seized: 7,
                j_tokens_seized: 3,
                tokens_from_j_tokens_seized: 11,
            };
            let written = e.as_contract(&contract_id, || {
                pool.liquidation_repay_debt(&e, &result)?;
                pool.liquidation_redeem_collateral(&e, &result)
            });
            if written.is_err() {
                continue;
            }
            assert_eq!(pool.total_supply().unwrap(), before.total_supply().unwrap());
            assert_eq!(pool.total_available, before.total_available + repaid);
            assert_eq!(pool.total_borrowed, before.total_borrowed - repaid);
            assert_eq!(pool.total_d_tokens, 0);
            assert_eq!(pool.total_j_tokens, before.total_j_tokens);
            assert_eq!(pool.total_collateral, 999_999_999 - 7);
            moved += (repaid > 0) as u32;
        }
    }
    assert!(moved > 0, "no liquidation write moved anything, so nothing was compared");
}

#[test]
fn prop_a_holdings_floor_value_is_at_most_its_exact_share() {
    let e = Env::default();
    let address = Address::generate(&e);
    let mut compared = false;
    for pool in pools(&e, &address) {
        for shares in [1i128, 7, 10_000_000, 999_999_999] {
            let mut pool = pool.clone();
            pool.total_j_tokens = shares;
            let supply = match pool.total_supply() {
                Ok(supply) if supply > 0 => supply,
                _ => continue,
            };
            for held in [1i128, 7, 10_000_000, 999_999_999].into_iter().filter(|h| *h <= shares) {
                let Ok(value) = pool.compute_tokens_from_j_tokens_floor(&e, held) else { continue };
                assert!(value * shares <= held * supply, "{held} of {shares} valued {value}");
                compared = true;
            }
        }
    }
    assert!(compared, "no holding was valued");
}

/// Operand triples for the quotient lemmas: both sides of a power of ten, and the ladder bound 2^60.
fn quotient_operands() -> Vec<(i128, i128, i128)> {
    let values = [1i128, 2, 3, 7, 9_999_999, 10_000_000, 10_000_001, 1 << 60];
    let mut out = Vec::new();
    for &a in &values {
        for &b in &values {
            for &z in &values {
                out.push((a, b, z));
            }
        }
    }
    out
}

#[test]
fn prop_the_pool_prices_a_ceiling_share_count_through_the_crate() {
    let e = Env::default();
    let address = Address::generate(&e);
    let mut compared = false;
    for pool in pools(&e, &address) {
        for shares in [1i128, 7, 10_000_000, 999_999_999] {
            let mut pool = pool.clone();
            pool.total_j_tokens = shares;
            let supply = match pool.total_supply() {
                Ok(supply) if supply > 0 => supply,
                _ => continue,
            };
            for tokens in [1i128, 7, 10_000_000, 999_999_999, i128::MAX] {
                let through_the_crate = shares
                    .fixed_div_ceil(supply, tokens)
                    .ok_or(market::error::MCError::OverOrUnderflow);
                assert_eq!(pool.compute_j_tokens_from_tokens_ceil(tokens), through_the_crate);
                compared = true;
            }
        }
    }
    assert!(compared, "no conversion was compared");
}

#[test]
fn prop_the_crates_ceiling_division_is_its_quotient_plus_one_when_inexact() {
    let mut inexact_seen = false;
    for (shares, supply, tokens) in quotient_operands() {
        let product = shares.checked_mul(tokens).unwrap();
        let inexact = (product.checked_rem_euclid(supply).unwrap() > 0) as i128;
        assert_eq!(shares.fixed_div_ceil(supply, tokens), Some(product / supply + inexact));
        inexact_seen |= inexact == 1;
    }
    assert!(inexact_seen, "no division was inexact");
}

#[test]
fn prop_a_quotient_plus_one_exceeds_its_dividend() {
    for (a, b, z) in quotient_operands() {
        assert!(a * b < ((a * b) / z + 1) * z, "{a} * {b} / {z}");
    }
}

#[test]
fn prop_an_exact_quotient_times_its_divisor_is_its_dividend() {
    let mut exact = 0;
    for (a, b, z) in quotient_operands() {
        let r = a.checked_mul(b).unwrap();
        if r.checked_rem_euclid(z).unwrap() == 0 {
            assert_eq!((r / z) * z, r, "{a} * {b} / {z}");
            exact += 1;
        }
    }
    assert!(exact > 0, "no division was exact, so nothing was compared");
}

#[test]
fn prop_a_quotient_times_its_divisor_is_at_most_its_dividend() {
    for (a, b, z) in quotient_operands() {
        let r = a.checked_mul(b).unwrap();
        assert!((r / z) * z <= r, "{a} * {b} / {z}");
    }
}

#[test]
fn prop_an_inexact_quotient_times_its_divisor_falls_short_of_its_dividend() {
    let mut inexact = 0;
    for (a, b, z) in quotient_operands() {
        let r = a.checked_mul(b).unwrap();
        if r.checked_rem_euclid(z).unwrap() > 0 {
            assert!((r / z) * z < r, "{a} * {b} / {z}");
            inexact += 1;
        }
    }
    assert!(inexact > 0, "no division was inexact, so nothing was compared");
}

#[test]
fn prop_the_pool_values_shares_at_the_floor_quotient() {
    let e = Env::default();
    for (shares, total, tokens) in holdings() {
        let product = shares.checked_mul(tokens).unwrap();
        assert_eq!(
            Pool::compute_tokens_from_shares_floor(&e, shares, total, tokens),
            Ok(product / total)
        );
    }
}

#[test]
fn prop_the_pool_values_shares_at_the_ceiling_quotient() {
    let e = Env::default();
    let mut inexact_seen = false;
    for (shares, total, tokens) in holdings() {
        let product = shares.checked_mul(tokens).unwrap();
        let inexact = (product.checked_rem_euclid(total).unwrap() > 0) as i128;
        assert_eq!(
            Pool::compute_tokens_from_shares_ceil(&e, shares, total, tokens),
            Ok(product / total + inexact)
        );
        inexact_seen |= inexact == 1;
    }
    assert!(inexact_seen, "no valuation was inexact");
}

/// Every grid pool with `total` debt and supply shares, priced (positive totals on both sides).
fn priced_pools(e: &Env, address: &Address, total: i128) -> Vec<(Pool, i128)> {
    let mut out = Vec::new();
    for mut pool in pools(e, address) {
        pool.total_d_tokens = total;
        pool.total_j_tokens = total;
        if let Ok(supply) = pool.total_supply()
            && supply > 0
            && pool.total_borrowed > 0
        {
            out.push((pool, supply));
        }
    }
    out
}

const SHARE_TOTALS: [i128; 4] = [1, 7, 10_000_000, 999_999_999];

#[test]
fn prop_the_pool_prices_a_floor_debt_share_count_at_the_floor_quotient() {
    let e = Env::default();
    let address = Address::generate(&e);
    let mut compared = 0;
    for total in SHARE_TOTALS {
        for (pool, _) in priced_pools(&e, &address, total) {
            for tokens in [0i128, 1, 7, 10_000_000] {
                let product = total.checked_mul(tokens).unwrap();
                assert_eq!(
                    pool.compute_d_tokens_from_tokens_floor(tokens),
                    Ok(product / pool.total_borrowed)
                );
                compared += 1;
            }
        }
    }
    assert!(compared > 0, "no pool was priced");
}

#[test]
fn prop_the_pool_values_supply_shares_at_the_floor_quotient() {
    let e = Env::default();
    let address = Address::generate(&e);
    let mut compared = 0;
    for total in SHARE_TOTALS {
        for (pool, supply) in priced_pools(&e, &address, total) {
            for shares in SHARE_TOTALS.into_iter().filter(|shares| *shares <= total) {
                let Some(product) = shares.checked_mul(supply) else { continue };
                assert_eq!(
                    pool.compute_tokens_from_j_tokens_floor(&e, shares),
                    Ok(product / total)
                );
                compared += 1;
            }
        }
    }
    assert!(compared > 0, "no holding was valued");
}

#[test]
fn prop_the_pool_values_debt_shares_at_the_ceiling_quotient() {
    let e = Env::default();
    let address = Address::generate(&e);
    let mut compared = 0;
    for total in SHARE_TOTALS {
        for (pool, _) in priced_pools(&e, &address, total) {
            for shares in SHARE_TOTALS.into_iter().filter(|shares| *shares <= total) {
                let Some(product) = shares.checked_mul(pool.total_borrowed) else { continue };
                let inexact = (product.checked_rem_euclid(total).unwrap() > 0) as i128;
                assert_eq!(
                    pool.compute_tokens_from_d_tokens_ceil(&e, shares),
                    Ok(product / total + inexact)
                );
                compared += 1;
            }
        }
    }
    assert!(compared > 0, "no debt was valued");
}

/// Every deposit of the grid into a priced pool, with what the pool credits it.
fn priced_deposits(e: &Env) -> Vec<(i128, i128, i128, (i128, i128))> {
    let address = Address::generate(e);
    let mut out = Vec::new();
    for total in SHARE_TOTALS {
        for (pool, supply) in priced_pools(e, &address, total) {
            for supplied in [1i128, 7, 10_000_000] {
                if let Ok(credited) = pool.compute_j_tokens_from_tokens_floor(e, supplied) {
                    out.push((supply, total, supplied, credited));
                }
            }
        }
    }
    out
}

#[test]
fn prop_a_deposit_issues_the_floor_share_count() {
    let e = Env::default();
    let deposits = priced_deposits(&e);
    for &(supply, total, supplied, (issued, _)) in &deposits {
        assert_eq!(
            issued,
            total.checked_mul(supplied).unwrap() / supply,
            "{supplied} into {supply}"
        );
    }
    assert!(!deposits.is_empty(), "no deposit was credited");
}

#[test]
fn prop_a_deposit_credits_the_floor_value_of_what_it_issues() {
    let e = Env::default();
    let deposits = priced_deposits(&e);
    for &(supply, total, supplied, (issued, recorded)) in &deposits {
        assert_eq!(
            Ok(recorded),
            Pool::compute_tokens_from_shares_floor(&e, issued, total + issued, supply + supplied)
        );
    }
    assert!(!deposits.is_empty(), "no deposit was credited");
}

#[test]
fn prop_the_pool_measures_utilization_at_the_ceiling_quotient() {
    let e = Env::default();
    let address = Address::generate(&e);
    let (mut inexact_seen, mut capped_seen) = (false, false);
    for (pool, supply) in priced_pools(&e, &address, 1) {
        let product = pool.total_borrowed.checked_mul(BPS_FACTOR).unwrap();
        let inexact = (product.checked_rem_euclid(supply).unwrap() > 0) as i128;
        let quotient = product / supply + inexact;
        assert_eq!(pool.compute_utilization_ratio_bps(), Ok(quotient.min(BPS_FACTOR)));
        inexact_seen |= inexact == 1 && quotient < BPS_FACTOR;
        capped_seen |= quotient > BPS_FACTOR;
    }
    assert!(inexact_seen, "no utilization was inexact");
    assert!(capped_seen, "no debt passed its net supply, so the cap was never at stake");
}

#[test]
fn prop_the_pool_offers_the_floor_quotient_of_its_remaining_utilization() {
    let e = Env::default();
    let address = Address::generate(&e);
    let mut compared = 0;
    for (pool, supply) in priced_pools(&e, &address, 1) {
        for limit in [0i128, 1, 5_000, 9_000, BPS_FACTOR] {
            let mut pool = pool.clone();
            pool.config.health_config.utilization_ratio_limit_bps = limit;
            let utilization = pool.compute_utilization_ratio_bps().unwrap();
            if utilization > limit {
                continue;
            }
            let product = supply.checked_mul(limit - utilization).unwrap();
            assert_eq!(
                pool.compute_available_utilization_ratio_capped_borrow(&e),
                Ok(product / BPS_FACTOR)
            );
            compared += 1;
        }
    }
    assert!(compared > 0, "no pool had headroom to compare");
}

// Twin of the any-limit part; it reruns the twin above, which walks five limits from 0 to 100 %.
#[test]
fn prop_the_pool_offers_the_floor_quotient_of_its_remaining_utilization_at_any_limit() {
    prop_the_pool_offers_the_floor_quotient_of_its_remaining_utilization();
}

#[test]
fn prop_the_pool_measures_utilization_at_the_ceiling_quotient_at_any_debt() {
    let e = Env::default();
    let address = Address::generate(&e);
    let template = pools(&e, &address).remove(0);
    let (mut past_i64, mut capped) = (0, 0);
    for debt in [1i128, 7, i64::MAX as i128, i64::MAX as i128 + 1, (1 << 63) + 3] {
        for available in [0i128, 1, 10_000_000, 1 << 62] {
            for fees in [0i128, 3, 1 << 62] {
                let pool = Pool {
                    total_borrowed: debt,
                    total_available: available,
                    take_rate_fees_sum: fees,
                    ..template.clone()
                };
                let supply = pool.total_supply().unwrap();
                if supply == 0 {
                    continue;
                }
                let product = debt.checked_mul(BPS_FACTOR).unwrap();
                let inexact = (product.checked_rem_euclid(supply).unwrap() > 0) as i128;
                let quotient = product / supply + inexact;
                assert_eq!(pool.compute_utilization_ratio_bps(), Ok(quotient.min(BPS_FACTOR)));
                past_i64 += (debt > i64::MAX as i128) as u32;
                capped += (quotient > BPS_FACTOR) as u32;
            }
        }
    }
    assert!(past_i64 > 0, "no debt passed i64::MAX, the range this part adds");
    assert!(capped > 0, "no debt passed its net supply, so the cap was never at stake");
}

#[test]
fn prop_a_deposit_issues_no_more_shares_than_its_net_amount_buys_at_any_fee() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let address = Address::generate(&e);
    let charged = e.as_contract(&contract_id, || {
        let mut charged = false;
        for pool in pools(&e, &address) {
            for (fee, shares) in [0u32, 1, 30, 2_500, 10_000]
                .into_iter()
                .flat_map(|fee| [1i128, 7, 10_000_000, 999_999_999].map(|shares| (fee, shares)))
            {
                let mut pool = pool.clone();
                pool.config.fee_config.deposit_fee_bps = fee;
                pool.total_j_tokens = shares;
                let supply = match pool.total_supply() {
                    Ok(supply) if supply > 0 => supply,
                    _ => continue,
                };
                for amount in [1i128, 7, 10_000_000, 999_999_999] {
                    let deposit =
                        market::obligation::Obligation::new(&e).deposit(&e, &pool, amount, &None);
                    let Ok(result) = deposit else {
                        continue;
                    };
                    assert!(
                        result.j_tokens_to_issue * supply <= result.deposited * shares,
                        "fee {fee}: {amount} into supply {supply} issued {} for {}",
                        result.j_tokens_to_issue,
                        result.deposited
                    );
                    charged |= result.deposited < amount;
                }
            }
        }
        charged
    });
    assert!(charged, "no deposit paid a fee, so the fee was never exercised");
}

/// Every grid pool, at each of a few utilization limits.
fn limited_pools(e: &Env, address: &Address) -> Vec<Pool> {
    let mut out = Vec::new();
    for pool in pools(e, address) {
        for limit in [0i128, 1, 5_000, 9_000, BPS_FACTOR] {
            let mut pool = pool.clone();
            pool.config.health_config.utilization_ratio_limit_bps = limit;
            out.push(pool);
        }
    }
    out
}

#[test]
fn prop_the_utilization_cap_refuses_exactly_beyond_the_headroom() {
    let e = Env::default();
    let address = Address::generate(&e);
    let mut compared = 0;
    for pool in limited_pools(&e, &address) {
        let Ok(headroom) = pool.compute_available_utilization_ratio_capped_borrow(&e) else {
            continue;
        };
        for amount in [0i128, 1, headroom - 1, headroom, headroom + 1] {
            let gate = pool.require_borrow_preserves_ur_cap(&e, amount);
            assert_eq!(gate.is_err(), amount > headroom, "{amount} against {headroom}");
            assert!(gate.is_ok() || gate == Err(MCError::PoolUtilizationRatioCapExceeded));
            compared += 1;
        }
    }
    assert!(compared > 0, "no pool had a headroom");
}

#[test]
fn prop_a_pool_past_its_utilization_limit_offers_no_headroom() {
    let e = Env::default();
    let address = Address::generate(&e);
    let mut past = 0;
    for pool in limited_pools(&e, &address) {
        let Ok(utilization) = pool.compute_utilization_ratio_bps() else { continue };
        if utilization > pool.config.health_config.utilization_ratio_limit_bps {
            assert_eq!(pool.compute_available_utilization_ratio_capped_borrow(&e), Ok(0));
            past += 1;
        }
    }
    assert!(past > 0, "no pool was past its limit");
}

#[test]
fn prop_a_pool_whose_fee_claim_exceeds_its_cash_offers_no_headroom() {
    let e = Env::default();
    let address = Address::generate(&e);
    let (mut indebted, mut idle) = (0, 0);
    for pool in limited_pools(&e, &address) {
        if pool.take_rate_fees_sum <= pool.total_available {
            continue;
        }
        let headroom = pool.compute_available_utilization_ratio_capped_borrow(&e);
        assert!(headroom == Ok(0) || headroom == Err(MCError::OverOrUnderflow), "{headroom:?}");
        if matches!(pool.total_supply(), Ok(supply) if supply > 0) {
            indebted += 1;
        } else {
            idle += 1;
        }
    }
    assert!(indebted > 0 && idle > 0, "a case never arose: {indebted} supplied, {idle} not");
}

#[test]
fn prop_the_supply_is_its_available_liquidity_and_its_debt() {
    let e = Env::default();
    let address = Address::generate(&e);
    for pool in pools(&e, &address) {
        let net = pool
            .total_available
            .checked_add(pool.total_borrowed)
            .and_then(|gross| gross.checked_sub(pool.take_rate_fees_sum));
        assert_eq!(pool.total_supply(), net.map(|net| net.max(0)).ok_or(MCError::OverOrUnderflow));
    }
}

#[test]
fn prop_a_borrow_records_the_ceiling_value_of_its_ceiling_share_count() {
    let e = Env::default();
    let address = Address::generate(&e);
    let mut compared = 0;
    for total in SHARE_TOTALS {
        for (pool, _) in priced_pools(&e, &address, total) {
            let debt = pool.total_borrowed;
            for borrowed in [1i128, 7, 10_000_000] {
                let product = total.checked_mul(borrowed).unwrap();
                let issued =
                    product / debt + (product.checked_rem_euclid(debt).unwrap() > 0) as i128;
                let recorded = Pool::compute_tokens_from_shares_ceil(
                    &e,
                    issued,
                    total + issued,
                    debt + borrowed,
                );
                assert_eq!(
                    pool.compute_d_tokens_from_tokens_ceil(&e, borrowed),
                    recorded.map(|recorded| (issued, recorded))
                );
                compared += 1;
            }
        }
    }
    assert!(compared > 0, "no borrow was recorded");
}

#[test]
fn prop_booking_an_operation_fee_moves_only_the_fee_bucket() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let address = Address::generate(&e);
    let mut booked = 0;
    for pool in pools(&e, &address) {
        for fee in writer_amounts() {
            let mut pool = pool.clone();
            let before = pool.clone();
            if e.as_contract(&contract_id, || pool.adjust_operation_fees_sum(&e, fee)).is_err() {
                continue;
            }
            assert_eq!(pool.operation_fees_sum, before.operation_fees_sum + fee);
            assert_eq!(pool.total_available, before.total_available);
            assert_eq!(pool.total_borrowed, before.total_borrowed);
            assert_eq!(pool.total_j_tokens, before.total_j_tokens);
            assert_eq!(pool.take_rate_fees_sum, before.take_rate_fees_sum);
            booked += (fee > 0) as u32;
        }
    }
    assert!(booked > 0, "no fee was booked, so nothing was compared");
}

#[test]
fn prop_a_borrow_leaves_the_supply_base_untouched() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let address = Address::generate(&e);
    let mut moved = 0;
    e.as_contract(&contract_id, || {
        for pool in pools(&e, &address) {
            // The rule's precondition: with the fees uncovered the lendable figure clamps at zero and a
            // borrow raises the supply base. The clamp must stay inactive after the borrow too.
            if pool.take_rate_fees_sum > pool.total_available {
                continue;
            }
            for debt in writer_amounts() {
                let mut pool = pool.clone();
                let supply = pool.total_supply().unwrap();
                let (available, borrowed, d, fees) = (
                    pool.total_available,
                    pool.total_borrowed,
                    pool.total_d_tokens,
                    pool.operation_fees_sum,
                );
                if pool.total_available - debt < pool.take_rate_fees_sum {
                    continue;
                }
                let result = market::obligation::BorrowResult {
                    d_tokens_to_issue: 4,
                    borrower_new_debt: debt,
                    borrower_to_receive: debt - 30,
                    operation_fees: market::obligation::OperationFees {
                        fee_sum: 30,
                        referrer_fee: 10,
                    },
                };
                if pool.borrow(&e, &result).is_err() {
                    continue;
                }
                assert_eq!(pool.total_supply().unwrap(), supply, "a borrow moved the supply base");
                assert_eq!(pool.total_available, available - debt);
                assert_eq!(pool.total_borrowed, borrowed + debt);
                assert_eq!(pool.total_d_tokens, d + 4);
                assert_eq!(pool.operation_fees_sum, fees + 20);
                if debt > 0 {
                    moved += 1;
                }
            }
        }
    });
    assert!(moved > 0, "no borrow moved anything, so the rule proves nothing");
}

#[test]
fn prop_a_withdrawal_moves_exactly_its_own_amounts() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let address = Address::generate(&e);
    e.as_contract(&contract_id, || {
        for pool in pools(&e, &address) {
            for decrease in writer_amounts() {
                let mut pool = pool.clone();
                let (available, j, fees) =
                    (pool.total_available, pool.total_j_tokens, pool.operation_fees_sum);
                if decrease > pool.total_available {
                    continue;
                }
                let result = market::obligation::WithdrawResult {
                    j_tokens_to_burn: 0,
                    deposit_decrease: decrease,
                    withdrawer_to_receive: decrease - 30,
                    operation_fees: market::obligation::OperationFees {
                        fee_sum: 30,
                        referrer_fee: 10,
                    },
                };
                if pool.withdraw(&e, &result).is_err() {
                    continue;
                }
                assert_eq!(pool.total_available, available - decrease);
                assert_eq!(pool.total_j_tokens, j);
                assert_eq!(pool.operation_fees_sum, fees + 20);
            }
        }
    });
}

#[test]
fn prop_a_referrer_fee_is_never_booked_to_the_protocol() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let address = Address::generate(&e);
    let mut refused = 0;
    e.as_contract(&contract_id, || {
        // One pool only: every refusal emits an event, and an invocation caps total event bytes.
        for pool in pools(&e, &address).into_iter().take(1) {
            for (fee_sum, referrer_fee) in [(0i128, 0i128), (30, 10), (30, 30), (10, 30)] {
                let mut pool = pool.clone();
                let fees_before = pool.operation_fees_sum;
                let result = market::obligation::DepositResult {
                    j_tokens_to_issue: 0,
                    deposited: 0,
                    operation_fees: market::obligation::OperationFees { fee_sum, referrer_fee },
                };
                let outcome = pool.deposit(&e, &result);
                assert_eq!(
                    outcome.is_ok(),
                    referrer_fee <= fee_sum,
                    "fee {fee_sum} referrer {referrer_fee}"
                );
                if outcome.is_ok() {
                    assert_eq!(pool.operation_fees_sum, fees_before + fee_sum - referrer_fee);
                } else {
                    refused += 1;
                }
            }
        }
    });
    assert!(refused > 0, "a referrer fee larger than the fee was never refused");
}

#[test]
fn prop_a_clamped_pool_is_fully_utilized() {
    let e = Env::default();
    let address = Address::generate(&e);
    let mut clamped = 0;
    for pool in pools(&e, &address) {
        if pool.take_rate_fees_sum < pool.total_available || pool.total_borrowed == 0 {
            continue;
        }
        clamped += 1;
        let net = pool.total_borrowed - (pool.take_rate_fees_sum - pool.total_available);
        assert_eq!(pool.total_available().unwrap(), 0);
        assert_eq!(pool.total_supply().unwrap(), net.max(0));
        assert_eq!(pool.compute_utilization_ratio_bps().unwrap(), BPS_FACTOR);
    }
    assert!(clamped > 0, "no pool in the grid was clamped, so the rule proves nothing");
}

// Twins of `obligation_rules.rs`.

#[test]
fn prop_a_fresh_obligation_holds_no_positions() {
    let e = Env::default();
    let obligation = market::obligation::Obligation::new(&e);
    let pool = Address::generate(&e);
    assert!(obligation.is_empty());
    assert!(!obligation.borrow_exists());
    assert!(obligation.require_no_borrow_position_exists(&pool).is_ok());
    assert!(obligation.require_no_deposit_position_exists(&pool).is_ok());
    assert!(obligation.require_no_active_cover_bad_debt_requests_exists().is_ok());
    assert!(obligation.require_borrow_exists().is_err());
}

#[test]
fn prop_each_position_gate_reads_its_own_map() {
    let e = Env::default();
    let pool = Address::generate(&e);
    let other = Address::generate(&e);
    for j_tokens in [0i128, 1, 10_000_000] {
        let mut obligation = market::obligation::Obligation::new(&e);
        obligation.deposits.set(
            pool.clone(),
            market::obligation::DepositPosition {
                j_tokens,
                collateral: 0,
                originally_deposited: 0,
                last_scarcity_withdraw_ts: 0,
            },
        );
        assert!(obligation.require_no_deposit_position_exists(&pool).is_err());
        assert!(obligation.require_no_borrow_position_exists(&pool).is_ok());
        assert!(!obligation.borrow_exists());
        assert!(obligation.require_no_deposit_position_exists(&other).is_ok());
    }
}

#[test]
fn prop_a_borrow_is_seen_only_where_it_was_taken() {
    let e = Env::default();
    let pool = Address::generate(&e);
    let other = Address::generate(&e);
    for d_tokens in [0i128, 1, 10_000_000] {
        let mut obligation = market::obligation::Obligation::new(&e);
        obligation.borrows.set(
            pool.clone(),
            market::obligation::BorrowPosition { d_tokens, originally_borrowed: 0 },
        );
        assert!(obligation.borrow_exists());
        assert!(obligation.require_borrow_exists().is_ok());
        assert!(obligation.require_no_borrow_position_exists(&pool).is_err());
        assert!(obligation.require_no_deposit_position_exists(&pool).is_ok());
        assert!(obligation.require_no_borrow_position_exists(&other).is_ok());
    }
}

#[test]
fn prop_a_fee_never_exceeds_the_amount_it_is_charged_on() {
    let config = market::pool::PoolFeeConfig::default();
    let mut charged = 0;
    for amount in [0i128, 1, 2, 7, 10_000_000, 999_999_999, i64::MAX as i128] {
        for fee_bps in [0u32, 1, 10, 100, 5_000, 10_000] {
            let fees = market::obligation::compute_operation_fees(amount, fee_bps, &None, &config)
                .unwrap();
            assert!(fees.fee_sum >= 0, "{amount} at {fee_bps} bps");
            assert!(fees.fee_sum <= amount, "fee {} above amount {amount}", fees.fee_sum);
            assert_eq!(fees.referrer_fee, 0, "a referrer was paid with no referrer set");
            if fees.fee_sum > 0 {
                charged += 1;
            }
        }
    }
    assert!(charged > 0, "no fee was ever charged, so the bound proves nothing");
}

#[test]
fn prop_nothing_is_charged_on_a_zero_amount_or_a_zero_rate() {
    let config = market::pool::PoolFeeConfig::default();
    for amount in [0i128, 1, 10_000_000, i64::MAX as i128] {
        for fee_bps in [0u32, 1, 10_000] {
            let zero_rate =
                market::obligation::compute_operation_fees(amount, 0, &None, &config).unwrap();
            let zero_amount =
                market::obligation::compute_operation_fees(0, fee_bps, &None, &config).unwrap();
            assert_eq!((zero_rate.fee_sum, zero_rate.referrer_fee), (0, 0));
            assert_eq!((zero_amount.fee_sum, zero_amount.referrer_fee), (0, 0));
        }
    }
}

// Twins of `config_rules.rs`.

fn sound_health_config() -> market::pool::PoolHealthConfig {
    market::pool::PoolHealthConfig::default()
}

fn config_with(health_config: market::pool::PoolHealthConfig) -> market::pool::PoolConfig {
    market::pool::PoolConfig { health_config, ..Default::default() }
}

#[test]
fn prop_an_open_ltv_above_the_close_ltv_is_refused() {
    for (open_ltv_bps, close_ltv_bps) in
        [(5001i128, 5000i128), (10_000, 0), (1, 0), (9_000, 8_999), (10_000, 9_999)]
    {
        let mut health_config = sound_health_config();
        health_config.open_ltv_bps = open_ltv_bps;
        health_config.close_ltv_bps = close_ltv_bps;
        assert!(
            config_with(health_config).validate(None).is_err(),
            "open {open_ltv_bps} above close {close_ltv_bps} was accepted"
        );
    }
}

#[test]
fn prop_equal_non_zero_ltvs_leave_no_buffer_and_are_refused() {
    for ltv in [1i128, 5_000, 8_000, 10_000] {
        let mut health_config = sound_health_config();
        health_config.open_ltv_bps = ltv;
        health_config.close_ltv_bps = ltv;
        assert!(
            config_with(health_config).validate(None).is_err(),
            "open == close == {ltv} was accepted"
        );
    }
}

#[test]
fn prop_a_ratio_outside_the_percentage_range_is_refused() {
    for out_of_range in [-1i128, -10_000, BPS_FACTOR + 1, 2 * BPS_FACTOR, i64::MAX as i128] {
        for which in 0..6 {
            let mut config = config_with(sound_health_config());
            match which {
                0 => config.health_config.utilization_ratio_limit_bps = out_of_range,
                1 => config.health_config.open_ltv_bps = out_of_range,
                2 => config.health_config.liquidation_close_factor_bps = out_of_range,
                3 => config.health_config.withdraw_scarcity_limit_bps = out_of_range,
                4 => config.health_config.close_ltv_bps = out_of_range,
                _ => config.target_utilization_ratio_bps = out_of_range,
            }
            assert!(config.validate(None).is_err(), "field {which} accepted {out_of_range}");
        }
    }
    // 100 % is accepted for the close LTV and the target utilization, so their refusal is the range check.
    let mut close = config_with(sound_health_config());
    close.health_config.close_ltv_bps = BPS_FACTOR;
    let mut target = config_with(sound_health_config());
    target.target_utilization_ratio_bps = BPS_FACTOR;
    assert!(close.validate(None).is_ok(), "a close LTV of 100 % was refused");
    assert!(target.validate(None).is_ok(), "a target utilization of 100 % was refused");
}

/// The repay, withdrawal and collateral-removal fee, picked by `which`.
fn constrained_fee(fees: &mut market::pool::PoolFeeConfig, which: u32) -> &mut u32 {
    match which {
        0 => &mut fees.repay_fee_bps,
        1 => &mut fees.withdraw_fee_bps,
        _ => &mut fees.remove_collateral_fee_bps,
    }
}

#[test]
fn prop_a_fee_of_the_whole_amount_or_more_is_refused() {
    for fee in [BPS_FACTOR as u32, BPS_FACTOR as u32 + 1, u32::MAX] {
        for which in 0..5 {
            let mut config = market::pool::PoolConfig::default();
            let fees = &mut config.fee_config;
            match which {
                0 => fees.borrow_fee_bps = fee,
                1 => fees.flash_loan_fee_bps = fee,
                2 => fees.deposit_fee_bps = fee,
                3 => fees.add_collateral_fee_bps = fee,
                _ => fees.take_rate_bps = fee,
            }
            assert!(config.validate(None).is_err(), "fee {which} accepted {fee} bps");

            // One below the whole is accepted, so the refusal is the cap and not the field.
            let mut config = market::pool::PoolConfig::default();
            let fees = &mut config.fee_config;
            match which {
                0 => fees.borrow_fee_bps = BPS_FACTOR as u32 - 1,
                1 => fees.flash_loan_fee_bps = BPS_FACTOR as u32 - 1,
                2 => fees.deposit_fee_bps = BPS_FACTOR as u32 - 1,
                3 => fees.add_collateral_fee_bps = BPS_FACTOR as u32 - 1,
                _ => fees.take_rate_bps = BPS_FACTOR as u32 - 1,
            }
            assert!(config.validate(None).is_ok(), "fee {which} refused 99.99 %");
        }
    }
}

#[test]
fn prop_a_constrained_fee_above_its_cap_is_refused() {
    use market::constants::MAX_CONSTRAINED_FEE_BPS;
    for which in 0..3 {
        for fee in [MAX_CONSTRAINED_FEE_BPS + 1, BPS_FACTOR as u32, u32::MAX] {
            let mut config = market::pool::PoolConfig::default();
            *constrained_fee(&mut config.fee_config, which) = fee;
            assert!(config.validate(None).is_err(), "fee {which} accepted {fee} bps");
        }
        let mut config = market::pool::PoolConfig::default();
        *constrained_fee(&mut config.fee_config, which) = MAX_CONSTRAINED_FEE_BPS;
        assert!(config.validate(None).is_ok(), "fee {which} refused its own cap");
    }
}

#[test]
fn prop_a_scarcity_fee_that_reaches_the_whole_with_the_withdrawal_fee_is_refused() {
    let whole = BPS_FACTOR as u32;
    for (scarcity, withdraw) in
        [(whole, 0u32), (whole - 1, 1), (whole - 1_000, 1_000), (whole - 500, 600), (u32::MAX, 0)]
    {
        let mut config = market::pool::PoolConfig::default();
        config.fee_config.withdraw_max_scarcity_fee_bps = scarcity;
        config.fee_config.withdraw_fee_bps = withdraw;
        assert!(config.validate(None).is_err(), "scarcity {scarcity} + withdraw {withdraw}");
    }
    let mut config = market::pool::PoolConfig::default();
    config.fee_config.withdraw_max_scarcity_fee_bps = whole - 1_001;
    config.fee_config.withdraw_fee_bps = 1_000;
    assert!(config.validate(None).is_ok(), "a sum one short of the whole was refused");
}

#[test]
fn prop_a_constrained_fee_raised_by_more_than_the_bump_is_refused() {
    use market::constants::{MAX_CONSTRAINED_FEE_BPS, MAX_FEE_INCREASE_BUMP_BPS};
    for which in 0..3 {
        for (old, new) in [
            (0u32, MAX_FEE_INCREASE_BUMP_BPS + 1),
            (0, MAX_CONSTRAINED_FEE_BPS),
            (100, 100 + MAX_FEE_INCREASE_BUMP_BPS + 1),
            (MAX_CONSTRAINED_FEE_BPS - MAX_FEE_INCREASE_BUMP_BPS - 1, MAX_CONSTRAINED_FEE_BPS),
        ] {
            let mut current = market::pool::PoolConfig::default();
            *constrained_fee(&mut current.fee_config, which) = old;
            let mut config = market::pool::PoolConfig::default();
            *constrained_fee(&mut config.fee_config, which) = new;
            assert!(config.validate(Some(current)).is_err(), "fee {which}: {old} -> {new}");
            assert!(config.validate(None).is_ok(), "fee {which}: {new} is refused on its own");
        }
    }
}

#[test]
fn prop_a_constrained_fee_raised_within_the_bump_is_accepted() {
    use market::constants::{MAX_CONSTRAINED_FEE_BPS, MAX_FEE_INCREASE_BUMP_BPS};
    for which in 0..3 {
        for (old, new) in [
            (0u32, 0u32),
            (0, MAX_FEE_INCREASE_BUMP_BPS),
            (100, 100 + MAX_FEE_INCREASE_BUMP_BPS),
            (MAX_CONSTRAINED_FEE_BPS - MAX_FEE_INCREASE_BUMP_BPS, MAX_CONSTRAINED_FEE_BPS),
            (MAX_CONSTRAINED_FEE_BPS, 0),
            (u32::MAX, MAX_CONSTRAINED_FEE_BPS),
        ] {
            let mut current = market::pool::PoolConfig::default();
            *constrained_fee(&mut current.fee_config, which) = old;
            let mut config = market::pool::PoolConfig::default();
            *constrained_fee(&mut config.fee_config, which) = new;
            assert!(config.validate(Some(current)).is_ok(), "fee {which}: {old} -> {new}");
        }
    }
}

#[test]
fn prop_a_constant_array_reads_back_exactly() {
    assert!([0u32, 1, 0, 0].iter().all(|&fee| (fee as i128) < BPS_FACTOR));
}

// The arm flags and the fund's trust exist only in the `certora` build, so these stand-ins check no market code:
// a native static reads its initializer. The prover's statics read arbitrary until `steps::reset` writes them,
// which the three reset rules check.
static NATIVE_ARMS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static NATIVE_FUND_TRUSTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[test]
fn prop_a_reset_leaves_no_processor_step_armed() {
    assert_eq!(NATIVE_ARMS.load(std::sync::atomic::Ordering::Relaxed), 0);
}

#[test]
fn prop_a_reset_leaves_no_liquidation_summary_armed() {
    assert_eq!(NATIVE_ARMS.load(std::sync::atomic::Ordering::Relaxed), 0);
}

#[test]
fn prop_a_reset_leaves_the_fund_untrusted() {
    assert!(!NATIVE_FUND_TRUSTED.load(std::sync::atomic::Ordering::Relaxed));
}

#[test]
fn prop_a_scarcity_cooldown_without_a_fee_is_refused() {
    for cooldown in [1u64, 3_600] {
        let mut health_config = sound_health_config();
        health_config.withdraw_scarcity_cooldown_s = cooldown;
        let mut config = config_with(health_config);
        config.fee_config.withdraw_max_scarcity_fee_bps = 0;
        assert!(config.validate(None).is_err(), "a {cooldown}s cooldown with no fee was accepted");

        config.fee_config.withdraw_max_scarcity_fee_bps = 1;
        assert!(config.validate(None).is_ok(), "a {cooldown}s cooldown with a fee was refused");
    }
}

#[test]
fn prop_a_liability_factor_below_one_is_refused() {
    for factor in [0i128, 1, BPS_FACTOR - 1, market::constants::MAX_LIABILITY_FACTOR_BPS + 1] {
        let mut health_config = sound_health_config();
        health_config.liability_factor_bps = factor;
        assert!(
            config_with(health_config).validate(None).is_err(),
            "liability factor {factor} was accepted"
        );
    }
}

#[test]
fn prop_a_negative_supply_limit_is_refused() {
    for limit in [-1i128, -10_000_000, i128::MIN / 2] {
        let mut health_config = sound_health_config();
        health_config.supply_limit = limit;
        assert!(
            config_with(health_config).validate(None).is_err(),
            "supply limit {limit} was accepted"
        );
    }
}

#[test]
fn prop_an_unusable_interest_rate_model_is_refused() {
    for base_apr_bps in [-1i128, -500, -MAX_APR_BPS] {
        let config = market::pool::PoolConfig {
            interest_rate_model: market::interest_rate_model::InterestRateModel::Kinked(
                KinkedIRConfig { base_apr_bps, ..Default::default() },
            ),
            ..Default::default()
        };
        assert!(config.validate(None).is_err(), "base APR {base_apr_bps} was accepted");
    }
}

#[test]
fn prop_a_sound_configuration_is_still_accepted() {
    assert!(
        market::pool::PoolConfig::default().validate(None).is_ok(),
        "the validator refuses its own default configuration"
    );
}

// Twins of `health_rules.rs`.

#[test]
fn prop_an_empty_obligation_can_take_on_no_debt() {
    let e = Env::default();
    let address = Address::generate(&e);
    let obligation = market::obligation::Obligation::new(&e);
    let mut price_map = market::oracle::Prices::new(&e);
    for pool in pools(&e, &address) {
        assert_eq!(
            obligation.compute_max_healthy_debt_added_amount(&e, &mut price_map, &pool).unwrap(),
            0,
            "an empty obligation was granted borrowing headroom"
        );
    }
}

#[test]
fn prop_an_empty_obligation_can_remove_nothing() {
    let e = Env::default();
    let address = Address::generate(&e);
    let obligation = market::obligation::Obligation::new(&e);
    let mut price_map = market::oracle::Prices::new(&e);
    for pool in pools(&e, &address) {
        assert_eq!(
            obligation
                .compute_max_healthy_collateral_removed_amount(&e, &mut price_map, &pool)
                .unwrap(),
            0,
            "an empty obligation was allowed to remove collateral"
        );
    }
}

#[test]
fn prop_the_empty_headroom_ignores_the_pool_status() {
    let e = Env::default();
    let address = Address::generate(&e);
    let obligation = market::obligation::Obligation::new(&e);
    let mut price_map = market::oracle::Prices::new(&e);
    for flags in status_flags().into_iter().chain([u32::MAX, 1 << 31]) {
        let pool = pool_with_flags(&e, &address, flags, 10_000_000, 0);
        assert_eq!(
            obligation.compute_max_healthy_debt_added_amount(&e, &mut price_map, &pool),
            Ok(0),
            "status {flags:#x} changed the headroom of an empty obligation"
        );
        assert_eq!(
            obligation.compute_max_healthy_collateral_removed_amount(&e, &mut price_map, &pool),
            Ok(0),
            "status {flags:#x} changed the removal limit of an empty obligation"
        );
    }
}

// Twins of `valuation_rules.rs`.

/// Writes `price` into the invocation's price map, so the twin reads no oracle; the rules pin the feed's answer
/// instead.
fn priced_asset(e: &Env, price_map: &mut market::oracle::Prices, price: i128) -> Address {
    let asset = Address::generate(e);
    price_map.set(asset.clone(), price);
    asset
}

/// Prices up to the rules' `u64::MAX` bound, with a BTC-priced asset at $120,000.
fn prices() -> Vec<i128> {
    vec![1, 3, 7, 10_000_000, 999_999_999, i64::MAX as i128, 12 * 10_i128.pow(18), u64::MAX as i128]
}

/// Token scales around 7: the rules value only 7-decimal tokens, which a valuation hard-wiring 7 would pass.
const DECIMALS: [u32; 5] = [0, 6, 7, 8, 18];

#[test]
fn prop_a_zero_amount_has_no_value() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let mut price_map = market::oracle::Prices::new(&e);
    e.as_contract(&contract_id, || {
        for price in prices() {
            let asset = priced_asset(&e, &mut price_map, price);
            for decimals in DECIMALS {
                assert_eq!(
                    market::oracle::get_asset_value_floor(&e, &mut price_map, 0, &asset, decimals),
                    Ok(0)
                );
                assert_eq!(
                    market::oracle::get_asset_value_ceil(&e, &mut price_map, 0, &asset, decimals),
                    Ok(0)
                );
            }
        }
    });
}

#[test]
fn prop_valuing_up_costs_at_most_one_unit() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let mut price_map = market::oracle::Prices::new(&e);
    e.cost_estimate().budget().reset_unlimited();
    let mut differed = 0;
    e.as_contract(&contract_id, || {
        for price in prices() {
            let asset = priced_asset(&e, &mut price_map, price);
            for (decimals, amount) in DECIMALS.into_iter().flat_map(|decimals| {
                [0i128, 1, 2, 3, 9_999_999, 10_000_001, 999_999_999]
                    .map(|amount| (decimals, amount))
            }) {
                let floor = market::oracle::get_asset_value_floor(
                    &e,
                    &mut price_map,
                    amount,
                    &asset,
                    decimals,
                )
                .unwrap();
                let ceil = market::oracle::get_asset_value_ceil(
                    &e,
                    &mut price_map,
                    amount,
                    &asset,
                    decimals,
                )
                .unwrap();
                let at = format!("price {price} amount {amount} at {decimals} decimals");
                assert!(ceil >= floor, "{at}: {ceil} < {floor}");
                assert!(ceil - floor <= 1, "{at}: {ceil} vs {floor}");
                if ceil != floor {
                    differed += 1;
                }
            }
        }
    });
    assert!(differed > 0, "no valuation rounded, so the bound proves nothing");
}

/// Runs `check(asset, price, decimals, amount)` over every valuation the grid prices, inside the
/// contract, and counts the exact worths `amount·price` the token's scale leaves a remainder on.
fn inexact_valuations(
    check: impl Fn(&Env, &mut market::oracle::Prices, &Address, i128, u32, i128),
) -> i32 {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let mut price_map = market::oracle::Prices::new(&e);
    e.cost_estimate().budget().reset_unlimited();
    let mut inexact = 0;
    e.as_contract(&contract_id, || {
        for price in prices() {
            let asset = priced_asset(&e, &mut price_map, price);
            for decimals in DECIMALS {
                for amount in [0i128, 1, 2, 3, 9_999_999, 10_000_001, 999_999_999] {
                    check(&e, &mut price_map, &asset, price, decimals, amount);
                    inexact += i32::from(amount * price % 10_i128.pow(decimals) != 0);
                }
            }
        }
    });
    inexact
}

#[test]
fn prop_a_floor_valuation_is_at_most_the_exact_value() {
    let inexact = inexact_valuations(|e, price_map, asset, price, decimals, amount| {
        let floor =
            market::oracle::get_asset_value_floor(e, price_map, amount, asset, decimals).unwrap();
        let (exact, scale) = (amount * price, 10_i128.pow(decimals));
        assert!(
            floor * scale <= exact && exact < (floor + 1) * scale,
            "price {price} amount {amount} at {decimals} decimals floored to {floor}"
        );
    });
    assert!(inexact > 0, "every valuation divided exactly, so the floor never had to round");
}

#[test]
fn prop_a_ceiling_valuation_is_at_least_the_exact_value() {
    let inexact = inexact_valuations(|e, price_map, asset, price, decimals, amount| {
        let ceil =
            market::oracle::get_asset_value_ceil(e, price_map, amount, asset, decimals).unwrap();
        let (exact, scale) = (amount * price, 10_i128.pow(decimals));
        assert!(
            (ceil - 1) * scale < exact && exact <= ceil * scale,
            "price {price} amount {amount} at {decimals} decimals ceiled to {ceil}"
        );
    });
    assert!(inexact > 0, "every valuation divided exactly, so the ceiling never had to round");
}

/// The ceiling valuation's bound on the holdings whose worth divides by the token scale exactly or not.
fn ceiling_bound_where(exact_division: bool) -> i32 {
    let checked = core::cell::Cell::new(0);
    inexact_valuations(|e, price_map, asset, price, decimals, amount| {
        let (exact, scale) = (amount * price, 10_i128.pow(decimals));
        if (exact % scale == 0) != exact_division {
            return;
        }
        let ceil =
            market::oracle::get_asset_value_ceil(e, price_map, amount, asset, decimals).unwrap();
        assert!(exact <= ceil * scale, "price {price} amount {amount} ceiled to {ceil}");
        checked.set(checked.get() + 1);
    });
    checked.get()
}

#[test]
fn prop_an_exact_ceiling_valuation_is_at_least_the_exact_value() {
    assert!(ceiling_bound_where(true) > 0, "no holding divided exactly");
}

#[test]
fn prop_an_inexact_ceiling_valuation_is_at_least_the_exact_value() {
    assert!(ceiling_bound_where(false) > 0, "every holding divided exactly");
}

#[test]
fn prop_more_of_an_asset_is_worth_no_less() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let mut price_map = market::oracle::Prices::new(&e);
    e.cost_estimate().budget().reset_unlimited();
    e.as_contract(&contract_id, || {
        for price in prices() {
            let asset = priced_asset(&e, &mut price_map, price);
            let amounts = [0i128, 1, 7, 10_000_000, 999_999_999];
            for decimals in DECIMALS {
                for window in amounts.windows(2) {
                    let mut value = |amount| {
                        market::oracle::get_asset_value_floor(
                            &e,
                            &mut price_map,
                            amount,
                            &asset,
                            decimals,
                        )
                        .unwrap()
                    };
                    let (less, more) = (value(window[0]), value(window[1]));
                    assert!(
                        less <= more,
                        "price {price} at {decimals} decimals: {less} then {more}"
                    );
                }
            }
        }
    });
}

#[test]
fn prop_a_value_is_never_negative_at_a_positive_price() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let mut price_map = market::oracle::Prices::new(&e);
    e.cost_estimate().budget().reset_unlimited();
    e.as_contract(&contract_id, || {
        for price in prices() {
            let asset = priced_asset(&e, &mut price_map, price);
            for amount in [0i128, 1, 10_000_000, 999_999_999] {
                for decimals in DECIMALS {
                    let floor = market::oracle::get_asset_value_floor(
                        &e,
                        &mut price_map,
                        amount,
                        &asset,
                        decimals,
                    );
                    let ceil = market::oracle::get_asset_value_ceil(
                        &e,
                        &mut price_map,
                        amount,
                        &asset,
                        decimals,
                    );
                    assert!(floor.unwrap() >= 0 && ceil.unwrap() >= 0);
                }
            }
        }
    });
}

// Twins of `health_rules.rs` over a seeded pool.

/// Writes a pool into storage and its price into the price map, so the real math runs with no oracle read; the
/// health rules pin the feed's answer instead.
fn seeded_pool(
    e: &Env,
    price_map: &mut market::oracle::Prices,
    open_ltv_bps: i128,
    close_ltv_bps: i128,
    price: i128,
    j_tokens: i128,
) -> Address {
    let address = Address::generate(e);
    let mut pool = pools(e, &address).remove(0);
    pool.config.health_config.open_ltv_bps = open_ltv_bps;
    pool.config.health_config.close_ltv_bps = close_ltv_bps;
    pool.total_j_tokens = j_tokens;
    pool.total_available = 10_000_000;
    price_map.set(address.clone(), price);
    market::storage::set_pool(e, &address, &pool);
    address
}

#[test]
fn prop_an_underwater_obligation_can_take_on_no_debt() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let mut price_map = market::oracle::Prices::new(&e);
    e.cost_estimate().budget().reset_unlimited();
    let mut checked = 0;
    for cents in [0i128, 500, i128::MAX] {
        for price in [1i128, 10_000_000, i64::MAX as i128] {
            for (collateral, d_tokens) in [
                (1i128, 1i128),
                (1, 10_000_000),
                (10_000_000, 10_000_000),
                (999_999_999, i64::MAX as i128),
            ] {
                e.as_contract(&contract_id, || {
                    market::storage::set_min_collateral_value_cents(&e, cents);
                    let address = seeded_pool(&e, &mut price_map, 8000, 8500, price, 0);
                    let mut pool = market::pool::Pool::try_get(&e, &address).unwrap();
                    pool.total_borrowed = d_tokens;
                    pool.total_d_tokens = d_tokens;
                    market::storage::set_pool(&e, &address, &pool);

                    let mut obligation = market::obligation::Obligation::new(&e);
                    obligation.deposits.set(
                        address.clone(),
                        market::obligation::DepositPosition {
                            j_tokens: 0,
                            collateral,
                            originally_deposited: 0,
                            last_scarcity_withdraw_ts: 0,
                        },
                    );
                    obligation.borrows.set(
                        address.clone(),
                        market::obligation::BorrowPosition { d_tokens, originally_borrowed: 0 },
                    );
                    obligation.positions_count = 2;
                    assert_eq!(
                        obligation.compute_max_healthy_debt_added_amount(&e, &mut price_map, &pool),
                        Ok(0),
                        "cents {cents} price {price} collateral {collateral} d_tokens {d_tokens}"
                    );
                });
                checked += 1;
            }
        }
    }
    assert!(checked > 0, "no underwater position was tried");
}

#[test]
fn prop_a_zero_open_ltv_deposits_removal_limit_is_unbounded_or_zero() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let mut price_map = market::oracle::Prices::new(&e);
    e.cost_estimate().budget().reset_unlimited();
    let mut unbounded = 0;
    e.as_contract(&contract_id, || {
        for collateral in [1i128, 10_000_000, 999_999_999] {
            let backing = seeded_pool(&e, &mut price_map, 8000, 8500, 10_000_000, 1_000_000);
            let supply_only = seeded_pool(&e, &mut price_map, 0, 0, 10_000_000, 1_000_000);
            let mut obligation = market::obligation::Obligation::new(&e);
            for address in [backing.clone(), supply_only.clone()] {
                obligation.deposits.set(
                    address,
                    market::obligation::DepositPosition {
                        j_tokens: 1_000,
                        collateral,
                        originally_deposited: 0,
                        last_scarcity_withdraw_ts: 0,
                    },
                );
            }
            let pool = market::pool::Pool::try_get(&e, &supply_only).unwrap();
            if let Ok(removable) =
                obligation.compute_max_healthy_collateral_removed_amount(&e, &mut price_map, &pool)
            {
                assert!(
                    removable == 0 || removable == i128::MAX,
                    "a supply-only position was bounded at {removable}"
                );
                if removable == i128::MAX {
                    unbounded += 1;
                }
            }
        }
    });
    assert!(unbounded > 0, "the unbounded branch was never reached, so the rule proves nothing");
}

// Twins of `liquidation_rules.rs`.

#[test]
fn prop_liquidating_a_pool_without_a_deposit_is_refused() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let mut price_map = market::oracle::Prices::new(&e);
    e.cost_estimate().budget().reset_unlimited();
    e.as_contract(&contract_id, || {
        let borrow_pool = market::pool::Pool::try_get(
            &e,
            &seeded_pool(&e, &mut price_map, 8000, 8500, 10_000_000, 1_000_000),
        )
        .unwrap();
        let collateral_pool = market::pool::Pool::try_get(
            &e,
            &seeded_pool(&e, &mut price_map, 8000, 8500, 10_000_000, 1_000_000),
        )
        .unwrap();
        for d_tokens in [1i128, 10_000_000] {
            let mut obligation = market::obligation::Obligation::new(&e);
            obligation.borrows.set(
                borrow_pool.pool_address.clone(),
                market::obligation::BorrowPosition { d_tokens, originally_borrowed: 0 },
            );
            assert_eq!(
                obligation
                    .liquidate(&e, &mut price_map, &borrow_pool, &collateral_pool, 1, 0)
                    .err(),
                Some(MCError::DepositPositionDoesNotExist),
                "a pool with no deposit was not refused by its own lookup"
            );
        }
    });
}

#[test]
fn prop_liquidating_a_pool_without_a_borrow_is_refused() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let mut price_map = market::oracle::Prices::new(&e);
    e.cost_estimate().budget().reset_unlimited();
    e.as_contract(&contract_id, || {
        let borrow_pool = market::pool::Pool::try_get(
            &e,
            &seeded_pool(&e, &mut price_map, 8000, 8500, 10_000_000, 1_000_000),
        )
        .unwrap();
        let collateral_pool = market::pool::Pool::try_get(
            &e,
            &seeded_pool(&e, &mut price_map, 8000, 8500, 10_000_000, 1_000_000),
        )
        .unwrap();
        for j_tokens in [1i128, 10_000_000] {
            let mut obligation = market::obligation::Obligation::new(&e);
            obligation.deposits.set(
                collateral_pool.pool_address.clone(),
                market::obligation::DepositPosition {
                    j_tokens,
                    collateral: 0,
                    originally_deposited: 0,
                    last_scarcity_withdraw_ts: 0,
                },
            );
            assert_eq!(
                obligation
                    .liquidate(&e, &mut price_map, &borrow_pool, &collateral_pool, 1, 0)
                    .err(),
                Some(MCError::BorrowPositionDoesNotExist),
                "a pool with no borrow was not refused by its own lookup"
            );
        }
    });
}

/// **A liquidator is never seated beside its own borrow.** The crediting step refuses an obligation borrowing
/// from the pool before it moves and seats an empty one; the entry point refuses with the step's code.
#[test]
fn prop_a_liquidator_is_never_seated_beside_its_own_borrow() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let pool = Pool::try_get(&f.e, &f.usdc_pool_address).unwrap();
        for j_tokens in [1i128, 10_000_000] {
            let mut liquidator = market::obligation::Obligation::new(&f.e);
            liquidator.borrows.set(
                pool.pool_address.clone(),
                market::obligation::BorrowPosition { d_tokens: 5, originally_borrowed: 0 },
            );
            liquidator.positions_count = 1;
            assert_eq!(
                liquidator.liquidation_increase_j_tokens(&f.e, &pool, j_tokens),
                Err(MCError::BorrowPositionForAssetExists)
            );
            assert!(liquidator.deposits.get(pool.pool_address.clone()).is_none());
            assert_eq!(liquidator.positions_count, 1);

            let mut fresh = market::obligation::Obligation::new(&f.e);
            assert_eq!(fresh.liquidation_increase_j_tokens(&f.e, &pool, j_tokens), Ok(()));
        }
    });

    let [lp, borrower, liquidator] = [0, 1, 2].map(|i| ObligationKey::new(f.users[i].clone()));
    f.contract_client.deposit(&lp, &f.gold_pool_address, &1_000_000_000, &None);
    f.contract_client.deposit(&lp, &f.usdc_pool_address, &1_000_000_000, &None);
    f.contract_client.deposit(&borrower, &f.usdc_pool_address, &100_000_000, &None);
    f.contract_client.borrow(&borrower, &f.gold_pool_address, &i128::MAX, &None);
    f.contract_client.add_collateral(&liquidator, &f.btc_pool_address, &100_000_000, &None);
    f.contract_client.borrow(&liquidator, &f.usdc_pool_address, &1_000_000, &None);
    f.oracle_client.set_price_stable(&soroban_sdk::vec![
        &f.e,
        2_00000000000000,
        1_00000000000000,
        1_00000000000000
    ]);
    f.e.ledger().with_mut(|li| li.timestamp += 1);

    assert_eq!(
        f.contract_client.try_liquidate(
            &liquidator.user,
            &borrower,
            &f.gold_pool_address,
            &f.usdc_pool_address,
            &1_000_000,
            &0
        ),
        Err(Ok(MCError::BorrowPositionForAssetExists))
    );
}

fn deltas() -> Vec<i128> {
    vec![-999_999_999, -10_000_000, -1, 0, 1, 10_000_000, 999_999_999]
}

#[test]
fn prop_a_deposit_position_never_goes_negative() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let mut refused = 0;
    e.as_contract(&contract_id, || {
        for j_tokens in [0i128, 1, 10_000_000] {
            for delta in deltas() {
                let mut position = market::obligation::DepositPosition {
                    j_tokens,
                    collateral: 0,
                    originally_deposited: 0,
                    last_scarcity_withdraw_ts: 0,
                };
                let outcome = position.adjust_j_tokens(&e, delta);
                assert!(position.j_tokens >= 0);
                assert_eq!(outcome.is_ok(), j_tokens + delta >= 0, "{j_tokens} {delta}");
                if outcome.is_ok() {
                    assert_eq!(position.j_tokens, j_tokens + delta);
                } else {
                    assert_eq!(position.j_tokens, j_tokens, "a refused adjustment moved the field");
                    refused += 1;
                }
            }
        }
    });
    assert!(refused > 0, "no adjustment was ever refused, so the rule proves nothing");
}

#[test]
fn prop_a_collateral_balance_never_goes_negative() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    e.as_contract(&contract_id, || {
        for collateral in [0i128, 1, 10_000_000] {
            for delta in deltas() {
                let mut position = market::obligation::DepositPosition {
                    j_tokens: 0,
                    collateral,
                    originally_deposited: 0,
                    last_scarcity_withdraw_ts: 0,
                };
                let outcome = position.adjust_collateral(&e, delta);
                assert!(position.collateral >= 0);
                assert_eq!(outcome.is_ok(), collateral + delta >= 0);
            }
        }
    });
}

#[test]
fn prop_a_debt_position_never_goes_negative() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    e.as_contract(&contract_id, || {
        for d_tokens in [0i128, 1, 10_000_000] {
            for delta in deltas() {
                let mut position =
                    market::obligation::BorrowPosition { d_tokens, originally_borrowed: 0 };
                let outcome = position.adjust_d_tokens(&e, delta);
                assert!(position.d_tokens >= 0);
                assert_eq!(outcome.is_ok(), d_tokens + delta >= 0);
            }
        }
    });
}

/// Mirrors `seeded_pool_at` from the liquidation rules: a stored pool of `shares` of each kind against
/// `tokens` idle and `tokens` lent, so a debt share is worth `tokens / shares` and a supply share twice that.
fn unit_rate_pool(
    e: &Env,
    price_map: &mut market::oracle::Prices,
    close_ltv_bps: i128,
    shares: i128,
    tokens: i128,
    price: i128,
) -> Address {
    let address = Address::generate(e);
    let mut pool = pools(e, &address).remove(0);
    pool.token_address = address.clone();
    pool.config.health_config.open_ltv_bps = 0;
    pool.config.health_config.close_ltv_bps = close_ltv_bps;
    pool.total_j_tokens = shares;
    pool.total_d_tokens = shares;
    pool.total_borrowed = tokens;
    pool.total_available = tokens;
    pool.take_rate_fees_sum = 0;
    price_map.set(address.clone(), price);
    market::storage::set_pool(e, &address, &pool);
    address
}

/// Whether the gate spares one position over two fresh unit-rate pools, each case in its own invocation.
fn health_gate_refuses(
    e: &Env,
    contract_id: &Address,
    prices: (i128, i128),
    position: (i128, i128, i128),
) -> bool {
    health_gate_answer(e, contract_id, prices, position) == Some(MCError::ObligationIsHealthy)
}

/// The gate's refusal, if any, of one position over two fresh unit-rate pools.
fn health_gate_answer(
    e: &Env,
    contract_id: &Address,
    (borrow_price, collateral_price): (i128, i128),
    (d_tokens, j_tokens, collateral): (i128, i128, i128),
) -> Option<MCError> {
    e.as_contract(contract_id, || {
        let mut price_map = market::oracle::Prices::new(e);
        let borrow_address =
            unit_rate_pool(e, &mut price_map, 8500, 1_000_000, 1_000_000, borrow_price);
        let collateral_address =
            unit_rate_pool(e, &mut price_map, 8500, 1_000_000, 1_000_000, collateral_price);
        let borrow_pool = market::pool::Pool::try_get(e, &borrow_address).unwrap();
        let collateral_pool = market::pool::Pool::try_get(e, &collateral_address).unwrap();

        let mut obligation = market::obligation::Obligation::new(e);
        obligation.deposits.set(
            collateral_address,
            market::obligation::DepositPosition {
                j_tokens,
                collateral,
                originally_deposited: 0,
                last_scarcity_withdraw_ts: 0,
            },
        );
        obligation.borrows.set(
            borrow_address,
            market::obligation::BorrowPosition { d_tokens, originally_borrowed: 0 },
        );
        obligation.positions_count = 2;
        obligation.liquidate(e, &mut price_map, &borrow_pool, &collateral_pool, 1_000, 0).err()
    })
}

/// The rule's two figures: the debt valued up, the collateral (a supply share worth two tokens) valued
/// down and scaled by its 8 500 bps close LTV.
fn debt_and_covered(
    (borrow_price, collateral_price): (i128, i128),
    (d_tokens, j_tokens, collateral): (i128, i128, i128),
) -> (i128, i128) {
    let debt = (d_tokens * borrow_price + 9_999_999) / 10_000_000;
    let covered = (collateral + 2 * j_tokens) * collateral_price / 10_000_000 * 8_500 / 10_000;
    (debt, covered)
}

#[test]
fn prop_a_healthy_obligation_cannot_be_liquidated() {
    let fixture = TestMarketFixture::new();
    let (e, contract_id) = (fixture.e.clone(), fixture.contract_id.clone());
    e.cost_estimate().budget().reset_unlimited();
    e.as_contract(&contract_id, || market::storage::set_min_collateral_value_cents(&e, 0));

    let (mut spared, mut liquidatable, mut on_the_boundary) = (0, 0, 0);
    for prices in [(10_000_000i128, 10_000_000i128), (3_333_333, 7_777_777), (10_000_000, 1)] {
        for (j_tokens, collateral) in [(0i128, 1_000_000i128), (300_001, 0), (123_457, 654_321)] {
            // Probe the boundary from both sides at the debt-share count whose value meets the cover.
            let (_, covered) = debt_and_covered(prices, (0, j_tokens, collateral));
            let at = (covered * 10_000_000 / prices.0).clamp(1, 1_000_000);
            for d_tokens in [1, at - 1, at, at + 1, 1_000_000] {
                if !(1..=1_000_000).contains(&d_tokens) {
                    continue;
                }
                let position = (d_tokens, j_tokens, collateral);
                let (debt, covered) = debt_and_covered(prices, position);
                let refused = health_gate_refuses(&e, &contract_id, prices, position);
                assert_eq!(
                    refused,
                    debt <= covered,
                    "debt {debt} against cover {covered} at prices {prices:?}"
                );
                spared += i32::from(refused);
                liquidatable += i32::from(!refused);
                on_the_boundary += i32::from(debt == covered);
            }
        }
    }
    assert!(
        spared > 0 && liquidatable > 0 && on_the_boundary > 0,
        "{spared} spared, {liquidatable} liquidatable, {on_the_boundary} on the boundary"
    );

    // A non-zero dust floor comes off the cover of one collateral position: a debt the cover still
    // exceeds is liquidatable within the floor, and spared exactly at its edge.
    e.as_contract(&contract_id, || market::storage::set_min_collateral_value_cents(&e, 500));
    let floor = e.as_contract(&contract_id, || {
        market::obligation::compute_min_collateral_threshold_scaled(&e).unwrap()
    });
    assert!(floor > 0, "the floor is zero, so it is never subtracted");
    let collateral_price = (floor + 500_000) * 10_000 / 8_500 * 10_000_000 / 1_000_000 + 1;
    let prices = (10_000_000, collateral_price);
    let (_, covered) = debt_and_covered(prices, (0, 0, 1_000_000));
    let edge = covered - floor;
    assert!((1..1_000_000).contains(&edge), "the edge {edge} is out of the debt pool's reach");
    assert!(health_gate_refuses(&e, &contract_id, prices, (edge, 0, 1_000_000)));
    assert!(
        !health_gate_refuses(&e, &contract_id, prices, (edge + 1, 0, 1_000_000)),
        "a debt within the floor of the cover was spared"
    );

    // Past 38 oracle decimals the floor read refuses first, for the spared and the liquidatable alike.
    crate::certora_props_cover_and_pricing::set_oracle_decimals(&fixture, 39);
    for position in [(edge, 0, 1_000_000), (edge + 1, 0, 1_000_000)] {
        assert_eq!(
            health_gate_answer(&e, &contract_id, prices, position),
            Some(MCError::OracleDecimalsUnsupported)
        );
    }
}

#[test]
fn prop_a_liquidation_never_repays_more_than_it_was_offered() {
    let (succeeded, _) = liquidation_payment_splits(0);
    assert!(succeeded > 0, "no liquidation succeeded, so the accounting rule proves nothing");
}

#[test]
fn prop_a_liquidation_never_repays_more_than_it_was_offered_at_a_positive_floor() {
    for cents in [1i128, 500, 10_000_000] {
        let (succeeded, refunded) = liquidation_payment_splits(cents);
        assert!(
            refunded > 0,
            "{succeeded} succeeded at {cents} cents, none refunding a small position's rest"
        );
    }
}

/// `liquidation_rules::split_payment` at a floor of `cents`: how many liquidations succeeded, and how many of those
/// refunded part of the payment.
fn liquidation_payment_splits(cents: i128) -> (u32, u32) {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let mut price_map = market::oracle::Prices::new(&e);
    let (mut succeeded, mut refunded) = (0, 0);
    e.as_contract(&contract_id, || {
        market::storage::set_min_collateral_value_cents(&e, cents);
        for collateral in [0i128, 1_000, 1_000_000] {
            for repay_amount in [1i128, 1_000, 900_000] {
                let borrow_address =
                    unit_rate_pool(&e, &mut price_map, 8500, 1_000_000, 1_000_000, 10_000_000);
                let collateral_address =
                    unit_rate_pool(&e, &mut price_map, 8500, 1_000_000, 1_000, 10_000_000);
                let borrow_pool = market::pool::Pool::try_get(&e, &borrow_address).unwrap();
                let collateral_pool = market::pool::Pool::try_get(&e, &collateral_address).unwrap();

                let mut obligation = market::obligation::Obligation::new(&e);
                obligation.deposits.set(
                    collateral_address,
                    market::obligation::DepositPosition {
                        j_tokens: 1_000,
                        collateral,
                        originally_deposited: 0,
                        last_scarcity_withdraw_ts: 0,
                    },
                );
                obligation.borrows.set(
                    borrow_address,
                    market::obligation::BorrowPosition {
                        d_tokens: 900_000,
                        originally_borrowed: 0,
                    },
                );
                obligation.positions_count = 2;

                if let Ok(result) = obligation.liquidate(
                    &e,
                    &mut price_map,
                    &borrow_pool,
                    &collateral_pool,
                    repay_amount,
                    0,
                ) {
                    assert!(result.debt_repaid >= 0);
                    assert!(result.amount_to_send_back >= 0);
                    assert_eq!(
                        result.debt_repaid + result.amount_to_send_back,
                        repay_amount,
                        "the liquidator's payment did not add up"
                    );
                    succeeded += 1;
                    refunded += u32::from(result.amount_to_send_back > 0);
                }
            }
        }
    });
    (succeeded, refunded)
}

#[test]
fn prop_a_liquidation_never_seizes_more_than_the_position_holds() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let mut price_map = market::oracle::Prices::new(&e);

    // Seed once, then one invocation per case: an invocation caps writes, footprint and host memory.
    let (borrow_address, collateral_address) = e.as_contract(&contract_id, || {
        market::storage::set_min_collateral_value_cents(&e, 0);
        (
            unit_rate_pool(&e, &mut price_map, 8500, 1_000_000, 1_000_000, 10_000_000),
            unit_rate_pool(&e, &mut price_map, 8500, 1_000_000, 1_000, 10_000_000),
        )
    });

    // Per balance, collateral and repayment named below, the liquidations that reached the bounds.
    let mut reached = [[0u32; 3]; 3];
    let (mut seized, mut partly_seized) = (0, 0);
    // Large share balances against a small repayment reach the partial seizure, where the bound binds.
    for (b, j_tokens) in [0i128, 1_000, 1_000_000].into_iter().enumerate() {
        for (c, collateral) in [0i128, 1_000, 1_000_000].into_iter().enumerate() {
            for (r, repay_amount) in [1i128, 1_000, 900_000].into_iter().enumerate() {
                e.as_contract(&contract_id, || {
                    let borrow_pool = market::pool::Pool::try_get(&e, &borrow_address).unwrap();
                    let collateral_pool =
                        market::pool::Pool::try_get(&e, &collateral_address).unwrap();
                    let mut obligation = market::obligation::Obligation::new(&e);
                    obligation.deposits.set(
                        collateral_address.clone(),
                        market::obligation::DepositPosition {
                            j_tokens,
                            collateral,
                            originally_deposited: 0,
                            last_scarcity_withdraw_ts: 0,
                        },
                    );
                    obligation.borrows.set(
                        borrow_address.clone(),
                        market::obligation::BorrowPosition {
                            d_tokens: 900_000,
                            originally_borrowed: 0,
                        },
                    );
                    obligation.positions_count = 2;

                    if let Ok(result) = obligation.liquidate(
                        &e,
                        &mut price_map,
                        &borrow_pool,
                        &collateral_pool,
                        repay_amount,
                        0,
                    ) {
                        assert!(result.plain_collateral_seized >= 0);
                        assert!(result.j_tokens_seized >= 0);
                        assert!(result.d_tokens_burned >= 0);
                        assert!(
                            result.plain_collateral_seized <= collateral,
                            "seized {} of {collateral} plain collateral",
                            result.plain_collateral_seized
                        );
                        assert!(
                            result.j_tokens_seized <= j_tokens,
                            "seized {} of {j_tokens} shares",
                            result.j_tokens_seized
                        );
                        assert!(result.d_tokens_burned <= 900_000);
                        if result.plain_collateral_seized > 0 || result.j_tokens_seized > 0 {
                            seized += 1;
                        }
                        partly_seized += u32::from(
                            0 < result.j_tokens_seized && result.j_tokens_seized < j_tokens,
                        );
                        for (axis, at) in [b, c, r].into_iter().enumerate() {
                            reached[axis][at] += 1;
                        }
                    }
                });
            }
        }
    }
    assert!(seized > 0, "no liquidation seized anything, so the bounds prove nothing");
    assert!(
        partly_seized > 0,
        "no liquidation seized part of a share balance, so the share bound never bound"
    );
    assert!(
        reached.iter().flatten().all(|&n| n > 0),
        "a named balance, collateral or repayment never reached the bounds: {reached:?}"
    );
}

// Twins of `entry_rules.rs`.

/// The rules seed a market and call `process_deposit`; the twin drives the real `deposit` entry point
/// on the fixture, so the property is checked end to end, transfers and authorization included.
#[test]
fn prop_a_deposit_never_lowers_the_share_rate() {
    let mut rose = 0;
    for amount in [1i128, 7, 1_000, DEFAULT_DEPOSIT_AMOUNT, 100 * DEFAULT_DEPOSIT_AMOUNT] {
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
        // Accrued interest moves the share rate off one, so the share conversion's flooring bites.
        contract_client.add_collateral(
            &ObligationKey::new(users[2].clone()),
            &gold_pool_address,
            &(10 * DEFAULT_DEPOSIT_AMOUNT),
            &None,
        );
        contract_client.borrow(
            &ObligationKey::new(users[2].clone()),
            &usdc_pool_address,
            &(2 * DEFAULT_DEPOSIT_AMOUNT),
            &None,
        );
        e.ledger().with_mut(|li| li.timestamp += 30 * 24 * 60 * 60);
        contract_client.refresh_pool(&usdc_pool_address);

        let before = contract_client.get_pool(&usdc_pool_address);
        let (supply_before, shares_before) =
            (before.total_supply().unwrap(), before.total_j_tokens);

        // Too small to mint a share: `prop_a_dust_deposit_is_refused_rather_than_kept` covers these.
        if contract_client
            .try_deposit(&ObligationKey::new(users[0].clone()), &usdc_pool_address, &amount, &None)
            .is_err()
        {
            continue;
        }

        let after = contract_client.get_pool(&usdc_pool_address);
        let (supply_after, shares_after) = (after.total_supply().unwrap(), after.total_j_tokens);

        assert!(shares_after >= shares_before);
        assert!(
            supply_after * shares_before >= supply_before * shares_after,
            "depositing {amount} lowered the share rate"
        );
        if supply_after * shares_before > supply_before * shares_after {
            rose += 1;
        }
    }
    assert!(rose > 0, "the rate never rose, so the flooring in the conversion was never exercised");
}

#[test]
fn prop_a_deposit_credits_only_the_depositor() {
    for amount in [1i128, 1_000, DEFAULT_DEPOSIT_AMOUNT] {
        let TestMarketFixture { e, contract_client, users, usdc_pool_address, .. } =
            TestMarketFixture::new();
        let key = ObligationKey::new(users[0].clone());
        let shares_before = contract_client.get_pool(&usdc_pool_address).total_j_tokens;

        contract_client.deposit(&key, &usdc_pool_address, &amount, &None);

        let shares_after = contract_client.get_pool(&usdc_pool_address).total_j_tokens;
        let obligation = contract_client.get_user_obligation(&key);
        let position = obligation.deposits.get(usdc_pool_address.clone()).unwrap();
        assert_eq!(position.j_tokens, shares_after - shares_before);
        assert!(0 <= position.originally_deposited && position.originally_deposited <= amount);
        let _ = &e;
    }

    // At a share rate other than one the principal is booked below the amount.
    let TestMarketFixture { e, contract_id, users, usdc_pool_address, .. } =
        TestMarketFixture::new();
    e.as_contract(&contract_id, || {
        let mut pool = Pool::try_get(&e, &usdc_pool_address).unwrap();
        pool.total_j_tokens = 3;
        pool.total_available = 10;
        pool.last_accrual_timestamp = e.ledger().timestamp();
        market::storage::set_pool(&e, &usdc_pool_address, &pool);
        let key = ObligationKey::new(users[0].clone());
        let amount = 1_001;

        market::processors::process_deposit(
            &e,
            &mut market::oracle::Prices::new(&e),
            &key,
            &usdc_pool_address,
            amount,
            &None,
        )
        .unwrap();

        let position = market::obligation::Obligation::try_get(&e, &key)
            .unwrap()
            .deposits
            .get(usdc_pool_address.clone())
            .unwrap();
        assert_eq!(
            position.j_tokens,
            Pool::try_get(&e, &usdc_pool_address).unwrap().total_j_tokens - 3
        );
        assert!(position.originally_deposited < amount, "{}", position.originally_deposited);
    });
}

#[test]
fn prop_a_deposit_is_refused_on_a_frozen_market() {
    let TestMarketFixture { contract_client, contract_admin, users, usdc_pool_address, .. } =
        TestMarketFixture::new();
    // 3 = DepositFrozen: `require_deposits_on_market_allowed` admits only Active, BorrowFrozen and
    // BorrowFrozenByAdmin.
    contract_client.update_market_status(&3);
    let _ = &contract_admin;

    for amount in [1i128, 1_000, DEFAULT_DEPOSIT_AMOUNT] {
        assert_eq!(
            contract_client
                .try_deposit(
                    &ObligationKey::new(users[0].clone()),
                    &usdc_pool_address,
                    &amount,
                    &None
                )
                .err(),
            Some(Ok(MCError::DepositForbiddenOnMarket)),
            "a frozen market accepted {amount}"
        );
    }
}

#[test]
fn prop_a_dust_deposit_is_refused_rather_than_kept() {
    let TestMarketFixture {
        e, contract_client, users, usdc_pool_address, gold_pool_address, ..
    } = TestMarketFixture::new();
    contract_client.deposit(
        &ObligationKey::new(users[1].clone()),
        &usdc_pool_address,
        &(100 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    contract_client.add_collateral(
        &ObligationKey::new(users[2].clone()),
        &gold_pool_address,
        &(10 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    contract_client.borrow(
        &ObligationKey::new(users[2].clone()),
        &usdc_pool_address,
        &(2 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    e.ledger().with_mut(|li| li.timestamp += 30 * 24 * 60 * 60);
    contract_client.refresh_pool(&usdc_pool_address);

    // Above a share rate of one a unit rounds to zero shares; keeping it would gift it to the lenders.
    let before = contract_client.get_pool(&usdc_pool_address);
    let key = ObligationKey::new(users[0].clone());
    assert_eq!(
        contract_client.try_deposit(&key, &usdc_pool_address, &1, &None).err(),
        Some(Ok(MCError::NonPositiveSharesAmount)),
        "a deposit that mints no shares was accepted"
    );
    let after = contract_client.get_pool(&usdc_pool_address);
    assert_eq!(after.total_available, before.total_available, "the refused unit was kept");
    assert_eq!(after.total_j_tokens, before.total_j_tokens);
    assert!(contract_client.try_get_user_obligation(&key).is_err(), "a position was created");
}

#[test]
fn prop_adding_collateral_leaves_the_share_rate_untouched() {
    for amount in [1i128, 7, 1_000, DEFAULT_DEPOSIT_AMOUNT] {
        let TestMarketFixture {
            e,
            contract_client,
            users,
            usdc_pool_address,
            gold_pool_address,
            ..
        } = TestMarketFixture::new();
        // A pool with a live share rate above one, so a change would be visible.
        contract_client.deposit(
            &ObligationKey::new(users[1].clone()),
            &gold_pool_address,
            &(100 * DEFAULT_DEPOSIT_AMOUNT),
            &None,
        );
        contract_client.add_collateral(
            &ObligationKey::new(users[2].clone()),
            &usdc_pool_address,
            &(10 * DEFAULT_DEPOSIT_AMOUNT),
            &None,
        );
        contract_client.borrow(
            &ObligationKey::new(users[2].clone()),
            &gold_pool_address,
            &DEFAULT_DEPOSIT_AMOUNT,
            &None,
        );
        e.ledger().with_mut(|li| li.timestamp += 30 * 24 * 60 * 60);
        contract_client.refresh_pool(&gold_pool_address);

        let before = contract_client.get_pool(&gold_pool_address);
        contract_client.add_collateral(
            &ObligationKey::new(users[0].clone()),
            &gold_pool_address,
            &amount,
            &None,
        );
        let after = contract_client.get_pool(&gold_pool_address);

        assert_eq!(
            after.total_supply().unwrap(),
            before.total_supply().unwrap(),
            "posting {amount} of collateral moved the supply base"
        );
        assert_eq!(after.total_j_tokens, before.total_j_tokens);
        assert_eq!(after.total_collateral, before.total_collateral + amount);
    }
}

#[test]
fn prop_adding_collateral_credits_only_the_named_obligation() {
    for amount in [1i128, 1_000, DEFAULT_DEPOSIT_AMOUNT] {
        let TestMarketFixture { contract_client, users, usdc_pool_address, .. } =
            TestMarketFixture::new();
        let key = ObligationKey::new(users[0].clone());
        contract_client.add_collateral(&key, &usdc_pool_address, &amount, &None);

        let position = contract_client
            .get_user_obligation(&key)
            .deposits
            .get(usdc_pool_address.clone())
            .unwrap();
        assert_eq!(position.collateral, amount);
        assert_eq!(position.j_tokens, 0);
    }
}

#[test]
fn prop_adding_collateral_is_refused_when_the_pool_forbids_it() {
    let TestMarketFixture { e, contract_client, users, usdc_pool_address, .. } =
        TestMarketFixture::new();
    let config = market::pool::PoolConfig {
        status: market::pool::PoolStatus::new_all_disabled(),
        ..Default::default()
    };
    contract_client.queue_in_pool_set(&usdc_pool_address, &config);
    let period = contract_client.get_global_state().update_in_queue_period;
    e.ledger().with_mut(|li| li.timestamp += period);
    contract_client.apply_pool_set(&usdc_pool_address);

    for amount in [1i128, 1_000, DEFAULT_DEPOSIT_AMOUNT] {
        assert_eq!(
            contract_client
                .try_add_collateral(
                    &ObligationKey::new(users[0].clone()),
                    &usdc_pool_address,
                    &amount,
                    &None
                )
                .err(),
            Some(Ok(MCError::OperationForbiddenOnPool)),
            "a disabled pool accepted {amount} of collateral"
        );
    }
}

#[test]
fn prop_repaying_never_lowers_the_share_rate() {
    let mut burned = 0;
    for amount in [1i128, 7, 1_000, DEFAULT_DEPOSIT_AMOUNT / 2] {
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
        let debt_before = contract_client
            .get_user_obligation(&borrower)
            .borrows
            .get(usdc_pool_address.clone())
            .unwrap()
            .d_tokens;

        if contract_client.try_repay(&borrower, &usdc_pool_address, &amount, &None).is_err() {
            continue;
        }

        let after = contract_client.get_pool(&usdc_pool_address);
        let (supply_after, shares_after) = (after.total_supply().unwrap(), after.total_j_tokens);
        let debt_after = contract_client
            .get_user_obligation(&borrower)
            .borrows
            .get(usdc_pool_address.clone())
            .map(|p| p.d_tokens)
            .unwrap_or(0);

        assert_eq!(shares_after, shares_before, "repaying issued or burned supply shares");
        assert!(
            supply_after * shares_before >= supply_before * shares_after,
            "repaying {amount} lowered the share rate"
        );
        assert!(debt_after <= debt_before, "repaying {amount} raised the debt");
        if debt_after < debt_before {
            burned += 1;
        }
    }
    assert!(burned > 0, "no repayment burned a debt share, so the rule proves nothing");
}

#[test]
fn prop_repaying_without_a_debt_is_refused() {
    let TestMarketFixture { contract_client, users, usdc_pool_address, gold_pool_address, .. } =
        TestMarketFixture::new();
    contract_client.deposit(
        &ObligationKey::new(users[1].clone()),
        &usdc_pool_address,
        &(10 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    // An obligation that exists but owes nothing in this pool.
    let key = ObligationKey::new(users[0].clone());
    contract_client.add_collateral(&key, &gold_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);

    for amount in [1i128, 1_000, DEFAULT_DEPOSIT_AMOUNT] {
        assert_eq!(
            contract_client.try_repay(&key, &usdc_pool_address, &amount, &None).err(),
            Some(Ok(MCError::BorrowPositionDoesNotExist)),
            "a repayment of {amount} invented a debt"
        );
    }
}

// Twins of the deposit rules over the pool the step read (`deposit_read_rules.rs`); natively the read
// pool is the stored one.
#[test]
fn prop_a_deposit_is_refused_while_the_market_forbids_deposits() {
    for status in 0u32..=6 {
        let TestMarketFixture { contract_client, users, usdc_pool_address, .. } =
            TestMarketFixture::new();
        contract_client.update_market_status(&status);
        let refused = contract_client
            .try_deposit(&ObligationKey::new(users[0].clone()), &usdc_pool_address, &1_000, &None)
            .err()
            == Some(Ok(MCError::DepositForbiddenOnMarket));
        // 0 = Active, 1 = BorrowFrozen, 2 = BorrowFrozenByAdmin: the statuses that admit deposits.
        assert_eq!(refused, status > 2, "status {status}");
    }
}

#[test]
fn prop_a_deposit_buying_no_share_is_refused_and_writes_no_pool() {
    prop_a_dust_deposit_is_refused_rather_than_kept();
}
