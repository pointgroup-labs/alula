//! Facts the conversion summaries of `conversions.rs` grant, each on the original encode and decode: an encode's
//! answer decodes back to the value encoded. The pool config's rule summarizes its three parts; a pool's data's
//! rule, its pool's config.

use cvlr::asserts::*;
use cvlr_macros::rule;
use soroban_sdk::{Env, TryFromVal, Val};

use crate::{
    certora_spec::{
        conversions::{self, any_config, any_curve, any_fees, any_health, any_pool_data},
        modular_admin::reset,
    },
    interest_rate_model::{InterestRateModel, kinked::KinkedIRConfig},
    misc::PoolData,
    pool::{PoolConfig, PoolFeeConfig, PoolHealthConfig},
};

// Field by field: a derived `==` on these structs compiles to a `memcmp` loop longer than the loop bound.
fn same_health(h: &PoolHealthConfig, k: &PoolHealthConfig) -> bool {
    ((h.supply_limit ^ k.supply_limit)
        | (h.utilization_ratio_limit_bps ^ k.utilization_ratio_limit_bps)
        | (h.withdraw_scarcity_limit_bps ^ k.withdraw_scarcity_limit_bps)
        | (h.open_ltv_bps ^ k.open_ltv_bps)
        | (h.close_ltv_bps ^ k.close_ltv_bps)
        | (h.liability_factor_bps ^ k.liability_factor_bps)
        | (h.liquidation_close_factor_bps ^ k.liquidation_close_factor_bps)
        | (h.max_liquidation_incentive_bps ^ k.max_liquidation_incentive_bps))
        == 0
        && h.withdraw_scarcity_cooldown_s == k.withdraw_scarcity_cooldown_s
}

fn same_curve(x: &KinkedIRConfig, y: &KinkedIRConfig) -> bool {
    ((x.base_apr_bps ^ y.base_apr_bps)
        | (x.kink1_ur_bps ^ y.kink1_ur_bps)
        | (x.kink1_apr_bps ^ y.kink1_apr_bps)
        | (x.kink2_ur_bps ^ y.kink2_ur_bps)
        | (x.kink2_apr_bps ^ y.kink2_apr_bps)
        | (x.max_apr_bps ^ y.max_apr_bps))
        == 0
}

fn same_fees(f: &PoolFeeConfig, g: &PoolFeeConfig) -> bool {
    ((f.borrow_fee_bps ^ g.borrow_fee_bps)
        | (f.flash_loan_fee_bps ^ g.flash_loan_fee_bps)
        | (f.deposit_fee_bps ^ g.deposit_fee_bps)
        | (f.withdraw_fee_bps ^ g.withdraw_fee_bps)
        | (f.withdraw_max_scarcity_fee_bps ^ g.withdraw_max_scarcity_fee_bps)
        | (f.add_collateral_fee_bps ^ g.add_collateral_fee_bps)
        | (f.remove_collateral_fee_bps ^ g.remove_collateral_fee_bps)
        | (f.repay_fee_bps ^ g.repay_fee_bps)
        | (f.take_rate_bps ^ g.take_rate_bps))
        == 0
        && f.take_rate_beneficiaries == g.take_rate_beneficiaries
        && f.operation_fee_beneficiaries == g.operation_fee_beneficiaries
        && f.referrers == g.referrers
}

fn same_config(a: &PoolConfig, b: &PoolConfig) -> bool {
    let (InterestRateModel::Kinked(x), InterestRateModel::Kinked(y)) =
        (a.interest_rate_model, b.interest_rate_model);
    same_curve(&x, &y)
        && same_health(&a.health_config, &b.health_config)
        && same_fees(&a.fee_config, &b.fee_config)
        && (a.status.flags ^ b.status.flags) | (a.ir_reactivity_constant ^ b.ir_reactivity_constant)
            == 0
        && a.target_utilization_ratio_bps == b.target_utilization_ratio_bps
}

/// **A pool health config decodes back from its own encoding.**
#[rule]
pub fn a_health_config_decodes_back_from_its_encoding() {
    reset();
    conversions::health::run_the_original();
    let e = Env::default();
    let value = any_health(&e);
    if let Ok(encoded) = Val::try_from_val(&e, &value) {
        let back = PoolHealthConfig::try_from_val(&e, &encoded);
        cvlr_assert!(matches!(back, Ok(ref back) if same_health(back, &value)));
    }
}

/// **A kinked curve decodes back from its own encoding.**
#[rule]
pub fn a_kinked_curve_decodes_back_from_its_encoding() {
    reset();
    conversions::curve::run_the_original();
    let e = Env::default();
    let value = any_curve(&e);
    if let Ok(encoded) = Val::try_from_val(&e, &value) {
        let back = KinkedIRConfig::try_from_val(&e, &encoded);
        cvlr_assert!(matches!(back, Ok(ref back) if same_curve(back, &value)));
    }
}

/// **A pool fee config decodes back from its own encoding**, its three beneficiary maps the very maps.
#[rule]
pub fn a_fee_config_decodes_back_from_its_encoding() {
    reset();
    conversions::fees::run_the_original();
    let e = Env::default();
    let value = any_fees(&e);
    if let Ok(encoded) = Val::try_from_val(&e, &value) {
        let back = PoolFeeConfig::try_from_val(&e, &encoded);
        cvlr_assert!(matches!(back, Ok(ref back) if same_fees(back, &value)));
    }
}

/// **A pool config decodes back from its own encoding**, its health config, curve and fee config through
/// their summaries.
#[rule]
pub fn a_pool_config_decodes_back_from_its_encoding() {
    reset();
    conversions::config::run_the_original();
    let e = Env::default();
    let value = any_config(&e);
    if let Ok(encoded) = Val::try_from_val(&e, &value) {
        let back = PoolConfig::try_from_val(&e, &encoded);
        cvlr_assert!(matches!(back, Ok(ref back) if same_config(back, &value)));
    }
}

/// **A pool's data decodes back from its own encoding**, its pool's config through its summary: what a
/// market-data pass's entry reads back as.
#[rule]
pub fn a_pool_data_decodes_back_from_its_encoding() {
    reset();
    conversions::pool_data::run_the_original();
    let e = Env::default();
    let value = any_pool_data(&e);
    if let Ok(encoded) = Val::try_from_val(&e, &value) {
        let back = PoolData::try_from_val(&e, &encoded);
        cvlr_assert!(matches!(back, Ok(ref back) if *back == value));
    }
}
