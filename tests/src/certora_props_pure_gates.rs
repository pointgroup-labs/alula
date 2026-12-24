//! Native twins of the refusal gates of pure functions (`interest_rate_rules.rs`, `rounding_rules.rs`,
//! `obligation_rules.rs`, `valuation_rules.rs`): the interest-rate curve validators, fixed-point products
//! and powers, operation fees and holding valuations. Each test checks which of its inputs a function
//! refuses; one checks where `bin_pow` traps instead. The four tests without a `prop_` prefix twin no rule.
#![cfg(test)]

use market::{
    constants::{BPS_FACTOR, MAX_APR_BPS, SCALED_FIXED_POINT_DENOMINATOR, SECONDS_IN_YEAR},
    error::MCError,
    interest_rate_model::{InterestRate, kinked::KinkedIRConfig},
    math_utils::{bin_pow, bin_pow_ceil, fixed_mul_ceil},
    obligation::compute_operation_fees,
    pool::PoolFeeConfig,
};
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::{Address, Env, Map, testutils::Address as _};

use crate::TestMarketFixture;

const KINK_LAYOUTS: [(i128, i128); 9] = [
    (-1, 8000),
    (0, 8000),
    (1, 2),
    (1, 8000),
    (7000, 7000),
    (8001, 8000),
    (7000, 9999),
    (7000, 10_000),
    (7000, 10_001),
];

const APR_LADDERS: [(i128, i128, i128, i128); 8] = [
    (1, 3000, 6000, 40_000),
    (0, 0, 0, 0),
    (-1, 3000, 6000, 40_000),
    (i128::MIN, 3000, 6000, 40_000),
    (3001, 3000, 6000, 40_000),
    (1, 6001, 6000, 40_000),
    (1, 3000, 6000, MAX_APR_BPS),
    (1, 3000, 6000, MAX_APR_BPS + 1),
];

fn config_of(kinks: (i128, i128), ladder: (i128, i128, i128, i128)) -> KinkedIRConfig {
    KinkedIRConfig {
        kink1_ur_bps: kinks.0,
        kink2_ur_bps: kinks.1,
        base_apr_bps: ladder.0,
        kink1_apr_bps: ladder.1,
        kink2_apr_bps: ladder.2,
        max_apr_bps: ladder.3,
    }
}

const KINK_MESSAGE: &str = "Utilization ratios for kink points must be positive, strictly \
                            increasing and strictly less than 100%";
const LADDER_MESSAGE: &str = "APRs for kink points must be non-negative, in non-descending order, \
                              and max_apr_bps must not exceed MAX_APR_BPS";

#[test]
fn prop_the_kink_gate_reads_only_the_utilization_layout() {
    let sound_ladder = APR_LADDERS[0];
    let (mut accepted, mut refused) = (0, 0);
    for kinks in KINK_LAYOUTS {
        let config = config_of(kinks, sound_ladder);
        let ordered = 0 < kinks.0 && kinks.0 < kinks.1 && kinks.1 < BPS_FACTOR;
        assert_eq!(config.validate().is_ok(), ordered, "{config:?}");
        if ordered {
            accepted += 1;
        } else {
            refused += 1;
            assert_eq!(config.validate().unwrap_err(), KINK_MESSAGE, "wrong branch for {config:?}");
        }
    }
    assert!(accepted > 0 && refused > 0, "the layout grid never flipped, so it proves nothing");
}

#[test]
fn prop_the_ladder_gate_refuses_a_negative_base_apr_and_every_descent() {
    let sound_kinks = (7000i128, 8000i128);
    let (mut accepted, mut refused) = (0, 0);
    for ladder in APR_LADDERS {
        let config = config_of(sound_kinks, ladder);
        let (base, kink1, kink2, max) = ladder;
        let ordered =
            0 <= base && base <= kink1 && kink1 <= kink2 && kink2 <= max && max <= MAX_APR_BPS;
        assert_eq!(config.validate().is_ok(), ordered, "{config:?}");
        if ordered {
            accepted += 1;
        } else {
            refused += 1;
            assert_eq!(
                config.validate().unwrap_err(),
                LADDER_MESSAGE,
                "wrong branch for {config:?}"
            );
        }
    }
    assert!(accepted > 0 && refused > 0, "the ladder grid never flipped, so it proves nothing");
    let negative_base = config_of(sound_kinks, (-1, 3000, 6000, 40_000));
    assert_eq!(negative_base.validate().unwrap_err(), LADDER_MESSAGE);
}

#[test]
fn prop_the_default_curve_refuses_an_apr_only_far_above_full_utilization() {
    const LAST_ACCEPTED: i128 = 5_004_152_454_719_683_286_226_097_168_122_238;
    let config = KinkedIRConfig::default();
    let mut refused = 0;
    for ur in [
        0,
        BPS_FACTOR,
        BPS_FACTOR + 1,
        LAST_ACCEPTED / 2,
        LAST_ACCEPTED - 1,
        LAST_ACCEPTED,
        LAST_ACCEPTED + 1,
        LAST_ACCEPTED + 2,
        i128::MAX,
    ] {
        let refusal = config.compute_borrow_apr(ur).is_err();
        assert_eq!(refusal, ur > LAST_ACCEPTED, "utilization {ur}");
        refused += i32::from(refusal);
    }
    assert!(refused > 0, "no utilization overflowed, so the boundary proves nothing");
    assert_eq!(config.compute_borrow_apr(LAST_ACCEPTED + 1), Err(MCError::OverOrUnderflow));
}

/// The widest legal curve, the full `MAX_APR_BPS` spread past a kink at 2 bps, first refuses at 8.5e32 bps
/// of utilization; a refusal needs `spread * (ur - kink2)` to overflow, and no legal curve has a wider spread
/// past a lower kink.
#[test]
fn the_earliest_refusal_of_any_legal_curve_is_far_above_full_utilization() {
    const EARLIEST: i128 = 850_705_917_302_346_158_658_436_518_579_423;
    let widest = KinkedIRConfig {
        base_apr_bps: 0,
        kink1_ur_bps: 1,
        kink1_apr_bps: 0,
        kink2_ur_bps: 2,
        kink2_apr_bps: 0,
        max_apr_bps: MAX_APR_BPS,
    };
    assert!(widest.validate().is_ok());
    assert!(widest.compute_borrow_apr(EARLIEST - 1).is_ok());
    assert_eq!(widest.compute_borrow_apr(EARLIEST), Err(MCError::OverOrUnderflow));
    assert!(EARLIEST / BPS_FACTOR > 10_i128.pow(28), "the refusal is within reach of a real pool");
}

fn wide_operands() -> Vec<(i128, i128, i128)> {
    const ISQRT: i128 = 13_043_817_825_332_782_212;
    let values = [0i128, 1, 7, 10_000_000, ISQRT - 1, ISQRT, ISQRT + 1, i128::MAX / 2, i128::MAX];
    let denominators = [1i128, 2, 10_000, 10_000_000, i128::MAX];
    let mut out = Vec::new();
    for &x in &values {
        for &y in &values {
            for &d in &denominators {
                out.push((x, y, d));
            }
        }
    }
    out
}

#[test]
fn prop_a_fixed_point_product_is_refused_exactly_when_the_numerator_overflows() {
    let mut refused = 0;
    for (x, y, d) in wide_operands() {
        let overflowed = x.checked_mul(y).is_none();
        assert_eq!(fixed_mul_ceil(x, y, d).is_err(), overflowed, "{x} * {y} / {d}");
        assert_eq!(x.fixed_mul_floor(y, d).is_none(), overflowed, "{x} * {y} / {d}");
        refused += i32::from(overflowed);
    }
    assert!(refused > 0, "no product overflowed, so the boundary proves nothing");
}

#[test]
fn prop_a_zero_denominator_is_refused_rather_than_trapping() {
    for (x, y, _) in wide_operands() {
        assert_eq!(fixed_mul_ceil(x, y, 0), Err(MCError::OverOrUnderflow), "{x} * {y} / 0");
    }
}

#[test]
fn prop_raising_to_the_first_power_is_refused_exactly_when_the_scale_times_the_base_overflows() {
    let e = Env::default();
    e.cost_estimate().budget().reset_unlimited();
    let mut refused = 0;
    for denominator in [1i128, 2, 10_000, 1_000_000_000, SCALED_FIXED_POINT_DENOMINATOR] {
        let ceiling = i128::MAX / denominator;
        for base in [0, 1, ceiling - 1, ceiling, ceiling.saturating_add(1), i128::MAX] {
            let overflowed = denominator.checked_mul(base).is_none();
            assert_eq!(
                bin_pow(&e, base, 1, denominator).is_err(),
                overflowed,
                "base {base} at scale {denominator}"
            );
            refused += i32::from(overflowed);
        }
    }
    assert!(refused > 0, "no first power overflowed, so the boundary proves nothing");
}

/// The first power forms `denominator * base` to return `base`, so it refuses bases the second accepts.
#[test]
fn the_second_power_accepts_bases_the_first_power_refuses() {
    let e = Env::default();
    e.cost_estimate().budget().reset_unlimited();
    let denominator = SCALED_FIXED_POINT_DENOMINATOR;
    for base in [i128::MAX / denominator + 1, 10_i128.pow(21), 13_043_817_825_332_782_212_000] {
        assert!(bin_pow(&e, base, 1, denominator).is_err(), "base {base} at the first power");
        assert!(bin_pow(&e, base, 2, denominator).is_ok(), "base {base} at the second power");
    }
}

#[test]
fn prop_raising_to_the_zeroth_power_is_never_refused() {
    let e = Env::default();
    e.cost_estimate().budget().reset_unlimited();
    for denominator in [0i128, 1, 10_000, SCALED_FIXED_POINT_DENOMINATOR, i128::MAX] {
        for base in [0i128, 1, -1, i128::MAX, i128::MIN] {
            assert_eq!(bin_pow(&e, base, 0, denominator), Ok(denominator), "{base} ^ 0");
            assert_eq!(bin_pow_ceil(&e, base, 0, denominator), Ok(denominator), "{base} ^ 0");
        }
    }
}

/// The growth factor an accrual at the protocol's maximum APR raises to the elapsed seconds.
fn max_apr_growth_factor() -> i128 {
    let scaled_apr =
        MAX_APR_BPS.fixed_mul_ceil(SCALED_FIXED_POINT_DENOMINATOR, BPS_FACTOR).unwrap();
    SCALED_FIXED_POINT_DENOMINATOR + scaled_apr / SECONDS_IN_YEAR as i128
}

/// At the maximum APR, `bin_pow` compounds over 73 501 090 seconds and refuses 73 501 091, whose growth
/// no longer fits i128.
#[test]
fn bin_pow_refuses_a_compounding_of_more_than_two_years_at_the_maximum_apr() {
    let e = Env::default();
    e.cost_estimate().budget().reset_unlimited();
    let growth = max_apr_growth_factor();
    assert!(bin_pow(&e, growth, 73_501_090, SCALED_FIXED_POINT_DENOMINATOR).is_ok());
    assert_eq!(
        bin_pow(&e, growth, 73_501_091, SCALED_FIXED_POINT_DENOMINATOR),
        Err(MCError::OverOrUnderflow)
    );
}

/// At 148 095 861 seconds the I256 squaring itself overflows: the host traps instead of returning
/// `OverOrUnderflow`.
#[test]
#[should_panic(expected = "overflow has occurred")]
fn bin_pow_traps_instead_of_refusing_once_the_i256_squaring_overflows() {
    let e = Env::default();
    e.cost_estimate().budget().reset_unlimited();
    let _ = bin_pow(&e, max_apr_growth_factor(), 148_095_861, SCALED_FIXED_POINT_DENOMINATOR);
}

#[test]
fn prop_a_fee_is_refused_exactly_when_the_amount_times_the_rate_overflows() {
    let config = PoolFeeConfig::default();
    let mut refused = 0;
    for fee_bps in [0u32, 1, 10, 1_000, 10_000, u32::MAX] {
        let ceiling = if fee_bps == 0 { i128::MAX } else { i128::MAX / fee_bps as i128 };
        for amount in [0, 1, 10_000_000, ceiling - 1, ceiling, ceiling.saturating_add(1), i128::MAX]
        {
            let overflowed = amount.checked_mul(fee_bps as i128).is_none();
            assert_eq!(
                compute_operation_fees(amount, fee_bps, &None, &config).is_err(),
                overflowed,
                "amount {amount} at {fee_bps} bps"
            );
            refused += i32::from(overflowed);
        }
    }
    assert!(refused > 0, "no fee overflowed, so the boundary proves nothing");
    assert_eq!(
        compute_operation_fees(
            17_014_118_346_046_923_173_168_730_371_588_411,
            10_000,
            &None,
            &config
        )
        .err(),
        Some(MCError::OverOrUnderflow)
    );
}

#[test]
fn prop_a_full_referrer_split_is_refused_on_fees_the_protocol_alone_would_take() {
    const LAST_ACCEPTED: i128 = 170_141_183_460_469_231_731_687_303_715_884_100_000;
    let e = Env::default();
    let referrer = Address::generate(&e);
    let mut referrers = Map::new(&e);
    referrers.set(referrer.clone(), BPS_FACTOR as u32);
    let plain = PoolFeeConfig::default();
    let with_referrer = PoolFeeConfig { referrers: Some(referrers), ..plain.clone() };

    let mut refused = 0;
    for amount in [0, 1, 10_000_000, LAST_ACCEPTED - 1, LAST_ACCEPTED, LAST_ACCEPTED + 1, i128::MAX]
    {
        assert!(
            compute_operation_fees(amount, 1, &None, &plain).is_ok(),
            "the protocol-only fee refused amount {amount}"
        );
        let refusal =
            compute_operation_fees(amount, 1, &Some(referrer.clone()), &with_referrer).is_err();
        assert_eq!(refusal, amount > LAST_ACCEPTED, "amount {amount}");
        refused += i32::from(refusal);
    }
    assert!(refused > 0, "no split overflowed, so the boundary proves nothing");
    assert_eq!(i128::MAX - LAST_ACCEPTED, 5_727, "the refusal window moved");
}

fn priced_asset(e: &Env, prices: &mut market::oracle::Prices, price: i128) -> Address {
    let asset = Address::generate(e);
    prices.set(asset.clone(), price);
    asset
}

#[test]
fn prop_valuing_a_holding_is_refused_exactly_above_its_measured_ceiling() {
    const LAST_ACCEPTED: i128 = 17_014_118_346_046_923_173_168_730_371_588;
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let mut prices = market::oracle::Prices::new(&e);
    e.as_contract(&contract_id, || {
        let asset = priced_asset(&e, &mut prices, 100_000_000_000_000);
        let mut refused = 0;
        for amount in [
            0,
            1,
            10_000_000,
            LAST_ACCEPTED - 1,
            LAST_ACCEPTED,
            LAST_ACCEPTED + 1,
            LAST_ACCEPTED * 2,
            i128::MAX,
        ] {
            let refusal =
                market::oracle::get_asset_value_floor(&e, &mut prices, amount, &asset, 7).is_err();
            assert_eq!(refusal, amount > LAST_ACCEPTED, "amount {amount}");
            refused += i32::from(refusal);
        }
        assert!(refused > 0, "no valuation overflowed, so the boundary proves nothing");
        assert_eq!(
            market::oracle::get_asset_value_floor(&e, &mut prices, LAST_ACCEPTED + 1, &asset, 7),
            Err(MCError::OverOrUnderflow)
        );
    });
}

#[test]
fn prop_a_price_within_the_token_scale_values_every_holding() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let mut prices = market::oracle::Prices::new(&e);
    e.as_contract(&contract_id, || {
        for price in [1i128, 7, 9_999_999, 10_000_000] {
            let asset = priced_asset(&e, &mut prices, price);
            for amount in [0i128, 1, 10_000_000, i128::MAX / 2, i128::MAX] {
                assert!(
                    market::oracle::get_asset_value_floor(&e, &mut prices, amount, &asset, 7)
                        .is_ok(),
                    "price {price} refused amount {amount} floored"
                );
                assert!(
                    market::oracle::get_asset_value_ceil(&e, &mut prices, amount, &asset, 7)
                        .is_ok(),
                    "price {price} refused amount {amount} ceiled"
                );
            }
        }
        let above = priced_asset(&e, &mut prices, 10_000_001);
        assert!(
            market::oracle::get_asset_value_floor(&e, &mut prices, i128::MAX, &above, 7).is_err(),
            "one unit above the token scale still valued everything"
        );
    });
}

#[test]
fn prop_the_ceiling_valuation_refuses_one_holding_more_than_the_floor() {
    const AMOUNT: i128 = 170_141_166_446_352_587_096_428_594_073_024_698_425;
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    e.cost_estimate().budget().reset_unlimited();
    let mut prices = market::oracle::Prices::new(&e);
    e.as_contract(&contract_id, || {
        let asset = priced_asset(&e, &mut prices, 10_000_001);
        assert_eq!(
            market::oracle::get_asset_value_floor(&e, &mut prices, AMOUNT, &asset, 7),
            Ok(i128::MAX)
        );
        assert_eq!(
            market::oracle::get_asset_value_ceil(&e, &mut prices, AMOUNT, &asset, 7),
            Err(MCError::OverOrUnderflow)
        );
        assert!(
            market::oracle::get_asset_value_ceil(&e, &mut prices, AMOUNT - 1, &asset, 7).is_ok()
        );
        assert!(
            market::oracle::get_asset_value_floor(&e, &mut prices, AMOUNT + 1, &asset, 7).is_err()
        );
    });
}
