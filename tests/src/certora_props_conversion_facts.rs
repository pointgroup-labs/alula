//! Native twins of the facts the `certora-modular` build's conversion summaries grant
//! (`conversion_fact_rules.rs`); natively the derived conversions run unhooked.
#![cfg(test)]

use market::{
    accrual::AccrualModel,
    interest_rate_model::{InterestRateModel, kinked::KinkedIRConfig},
    pool::{PoolConfig, PoolFeeConfig, PoolHealthConfig, PoolStatus},
};
use soroban_sdk::{Address, Env, TryFromVal, Val, map, testutils::Address as _};

// Inside and outside the 56-bit range a `Val` holds inline, and both ends of the type.
const WIDE: [i128; 6] = [0, -1, 1 << 55, -(1 << 56) - 3, i128::MIN, i128::MAX];

fn round_trip<T: Clone + core::fmt::Debug + PartialEq + TryFromVal<Env, Val>>(e: &Env, value: &T)
where
    Val: TryFromVal<Env, T>,
{
    let encoded = Val::try_from_val(e, value).unwrap();
    assert_eq!(T::try_from_val(e, &encoded).ok(), Some(value.clone()));
}

fn healths() -> impl Iterator<Item = PoolHealthConfig> {
    WIDE.into_iter().map(|x| PoolHealthConfig {
        supply_limit: x,
        utilization_ratio_limit_bps: x.wrapping_neg(),
        withdraw_scarcity_limit_bps: x / 3,
        withdraw_scarcity_cooldown_s: (x as u64).wrapping_mul(7),
        open_ltv_bps: x ^ 5,
        close_ltv_bps: x,
        liability_factor_bps: !x,
        liquidation_close_factor_bps: x >> 9,
        max_liquidation_incentive_bps: x.wrapping_add(11),
    })
}

fn curves() -> impl Iterator<Item = KinkedIRConfig> {
    WIDE.into_iter().map(|x| KinkedIRConfig {
        base_apr_bps: x,
        kink1_ur_bps: !x,
        kink1_apr_bps: x >> 3,
        kink2_ur_bps: x.wrapping_neg() / 2,
        kink2_apr_bps: x ^ 1,
        max_apr_bps: x.wrapping_sub(1),
    })
}

fn fee_configs(e: &Env) -> [PoolFeeConfig; 3] {
    let beneficiary = Address::generate(e);
    [
        PoolFeeConfig::default(),
        PoolFeeConfig {
            borrow_fee_bps: u32::MAX,
            take_rate_bps: 7,
            take_rate_beneficiaries: Some(map![e, (beneficiary.clone(), 10_000u32)]),
            referrers: Some(map![e]),
            ..Default::default()
        },
        PoolFeeConfig {
            repay_fee_bps: 1,
            operation_fee_beneficiaries: Some(map![e, (beneficiary, 3u32)]),
            ..Default::default()
        },
    ]
}

#[test]
fn prop_a_health_config_decodes_back_from_its_encoding() {
    let e = Env::default();
    for value in healths() {
        round_trip(&e, &value);
    }
}

#[test]
fn prop_a_kinked_curve_decodes_back_from_its_encoding() {
    let e = Env::default();
    for value in curves() {
        round_trip(&e, &value);
    }
}

#[test]
fn prop_a_fee_config_decodes_back_from_its_encoding() {
    let e = Env::default();
    for value in fee_configs(&e) {
        round_trip(&e, &value);
    }
}

#[test]
fn prop_a_pool_config_decodes_back_from_its_encoding() {
    let e = Env::default();
    for ((health, curve), fees) in healths().zip(curves()).zip(fee_configs(&e).into_iter().cycle())
    {
        let value = PoolConfig {
            status: PoolStatus { flags: health.supply_limit as u32 },
            fee_config: fees,
            health_config: health,
            accrual_model: AccrualModel::Compounded,
            interest_rate_model: InterestRateModel::Kinked(curve),
            ir_reactivity_constant: curve.kink1_ur_bps as u32,
            target_utilization_ratio_bps: curve.max_apr_bps,
        };
        round_trip(&e, &value);
    }
}

/// Every pool of the test market, as it reports itself and with four of its figures at each `WIDE` value.
#[test]
fn prop_a_pool_data_decodes_back_from_its_encoding() {
    let f = crate::TestMarketFixture::new();
    let mut seen = 0;
    for pool in f.contract_client.get_all_pools().iter() {
        let data = f.contract_client.get_pool_data(&pool);
        round_trip(&f.e, &data);
        for x in WIDE {
            let mut wide = data.clone();
            wide.total_supply = x;
            wide.j_token_rate_floor_bps = x;
            wide.pool.total_borrowed = x;
            wide.pool.operation_fees_sum = x;
            round_trip(&f.e, &wide);
            seen += 1;
        }
    }
    assert!(seen > 0);
}
