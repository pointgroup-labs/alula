//! Pool configuration validation: the bounds `PoolConfig::validate` enforces. Each rule leaves at the default what
//! it does not draw: `config_with` draws the health parameters, `nondet_config` the fees too.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{
    constants::{
        BPS_FACTOR, MAX_CONSTRAINED_FEE_BPS, MAX_FEE_INCREASE_BUMP_BPS, MAX_LIABILITY_FACTOR_BPS,
    },
    interest_rate_model::{InterestRateModel, kinked::KinkedIRConfig},
    pool::{PoolConfig, PoolFeeConfig, PoolHealthConfig},
};

fn nondet_health_config() -> PoolHealthConfig {
    PoolHealthConfig {
        supply_limit: nondet(),
        utilization_ratio_limit_bps: nondet(),
        withdraw_scarcity_limit_bps: nondet(),
        withdraw_scarcity_cooldown_s: nondet(),
        open_ltv_bps: nondet(),
        close_ltv_bps: nondet(),
        liability_factor_bps: nondet(),
        liquidation_close_factor_bps: nondet(),
        max_liquidation_incentive_bps: nondet(),
    }
}

fn config_with(health_config: PoolHealthConfig) -> PoolConfig {
    PoolConfig { health_config, ..Default::default() }
}

/// Every fee arbitrary; the share maps absent, since every fee bound is checked before them.
fn nondet_fee_config() -> PoolFeeConfig {
    PoolFeeConfig {
        borrow_fee_bps: nondet(),
        flash_loan_fee_bps: nondet(),
        deposit_fee_bps: nondet(),
        withdraw_fee_bps: nondet(),
        withdraw_max_scarcity_fee_bps: nondet(),
        add_collateral_fee_bps: nondet(),
        remove_collateral_fee_bps: nondet(),
        repay_fee_bps: nondet(),
        take_rate_bps: nondet(),
        take_rate_beneficiaries: None,
        operation_fee_beneficiaries: None,
        referrers: None,
    }
}

fn nondet_config() -> PoolConfig {
    PoolConfig {
        health_config: nondet_health_config(),
        fee_config: nondet_fee_config(),
        ..Default::default()
    }
}

/// The repay, withdrawal or collateral-removal fee, picked by `which`: the three an update may raise by at most
/// `MAX_FEE_INCREASE_BUMP_BPS`.
fn constrained_fee(fees: &mut PoolFeeConfig, which: u32) -> &mut u32 {
    match which {
        0 => &mut fees.repay_fee_bps,
        1 => &mut fees.withdraw_fee_bps,
        _ => &mut fees.remove_collateral_fee_bps,
    }
}

/// **An open LTV above the close LTV is refused**: borrowing reaches the open LTV and liquidation starts at the
/// close LTV.
#[rule]
pub fn an_open_ltv_above_the_close_ltv_is_refused() {
    let e = Env::default();
    let _ = &e;
    let mut health_config = nondet_health_config();
    let (open_ltv_bps, close_ltv_bps): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(close_ltv_bps < open_ltv_bps);
    health_config.open_ltv_bps = open_ltv_bps;
    health_config.close_ltv_bps = close_ltv_bps;

    cvlr_assert!(config_with(health_config).validate(None).is_err());
}

/// A non-zero open LTV equal to the close LTV leaves no buffer between borrowing and liquidation,
/// so it is refused too.
#[rule]
pub fn equal_non_zero_ltvs_leave_no_buffer_and_are_refused() {
    let mut health_config = nondet_health_config();
    let ltv: i128 = nondet();
    cvlr_assume!(ltv != 0);
    health_config.open_ltv_bps = ltv;
    health_config.close_ltv_bps = ltv;

    cvlr_assert!(config_with(health_config).validate(None).is_err());
}

/// **No element of the constant `[0, 1, 0, 0]` reads as `BPS_FACTOR` or more.** A control on the build, not the
/// contract: with LLVM's store merging on, the prover reads the `1` as arbitrary.
#[rule]
pub fn a_constant_array_reads_back_exactly() {
    let mut refused = false;
    for fee in [0u32, 1, 0, 0] {
        if fee as i128 >= BPS_FACTOR {
            refused = true;
        }
    }
    cvlr_assert!(!refused);
}

/// **A scarcity cooldown with no scarcity fee is refused.** The clock is stamped only when a fee is charged,
/// so the pair would leave the cooldown disarmed.
#[rule]
pub fn a_scarcity_cooldown_without_a_fee_is_refused() {
    let mut config = config_with(nondet_health_config());
    cvlr_assume!(config.health_config.withdraw_scarcity_cooldown_s > 0);
    config.fee_config.withdraw_max_scarcity_fee_bps = 0;

    cvlr_assert!(config.validate(None).is_err());
}

/// Six percentage ratios are each refused outside 0..=100 %: the utilization and scarcity limits, both LTVs, the
/// close factor and the target utilization. The ordering check passes a close LTV above 100 %; only its range
/// check refuses it.
#[rule]
pub fn a_ratio_outside_the_percentage_range_is_refused() {
    let mut config = config_with(nondet_health_config());
    let out_of_range: i128 = nondet();
    cvlr_assume!(out_of_range < 0 || out_of_range > BPS_FACTOR);

    let which: u32 = nondet();
    cvlr_assume!(which < 6);
    match which {
        0 => config.health_config.utilization_ratio_limit_bps = out_of_range,
        1 => config.health_config.open_ltv_bps = out_of_range,
        2 => config.health_config.liquidation_close_factor_bps = out_of_range,
        3 => config.health_config.withdraw_scarcity_limit_bps = out_of_range,
        4 => config.health_config.close_ltv_bps = out_of_range,
        _ => config.target_utilization_ratio_bps = out_of_range,
    }

    cvlr_assert!(config.validate(None).is_err());
}

/// **A fee of the whole amount or more is refused**, for the four unconstrained operation fees and the
/// take rate, whatever the other fees and the health parameters hold.
#[rule]
pub fn a_fee_of_the_whole_amount_or_more_is_refused() {
    let mut config = nondet_config();
    let fee: u32 = nondet();
    cvlr_assume!(fee as i128 >= BPS_FACTOR);

    let which: u32 = nondet();
    cvlr_assume!(which < 5);
    let fees = &mut config.fee_config;
    match which {
        0 => fees.borrow_fee_bps = fee,
        1 => fees.flash_loan_fee_bps = fee,
        2 => fees.deposit_fee_bps = fee,
        3 => fees.add_collateral_fee_bps = fee,
        _ => fees.take_rate_bps = fee,
    }

    cvlr_assert!(config.validate(None).is_err());
}

/// **The repay, withdrawal and collateral-removal fees are capped at `MAX_CONSTRAINED_FEE_BPS`**, whatever the
/// other fees and the health parameters hold.
#[rule]
pub fn a_constrained_fee_above_its_cap_is_refused() {
    let mut config = nondet_config();
    let fee: u32 = nondet();
    cvlr_assume!(fee > MAX_CONSTRAINED_FEE_BPS);
    let which: u32 = nondet();
    cvlr_assume!(which < 3);
    *constrained_fee(&mut config.fee_config, which) = fee;

    cvlr_assert!(config.validate(None).is_err());
}

/// **A scarcity fee that reaches the whole amount together with a withdrawal fee within its cap is refused**:
/// both are charged on one withdrawal, so their sum is what a user can lose.
#[rule]
pub fn a_scarcity_fee_that_reaches_the_whole_with_the_withdrawal_fee_is_refused() {
    let config = nondet_config();
    let (scarcity, withdraw) =
        (config.fee_config.withdraw_max_scarcity_fee_bps, config.fee_config.withdraw_fee_bps);
    cvlr_assume!(withdraw <= MAX_CONSTRAINED_FEE_BPS);
    cvlr_assume!(scarcity as i128 + withdraw as i128 >= BPS_FACTOR);

    cvlr_assert!(config.validate(None).is_err());
}

/// **An update may raise a constrained fee by at most `MAX_FEE_INCREASE_BUMP_BPS`** over the live config; checked
/// for new fees within their cap.
#[rule]
pub fn a_constrained_fee_raised_by_more_than_the_bump_is_refused() {
    let (old, new): (u32, u32) = (nondet(), nondet());
    cvlr_assume!(new <= MAX_CONSTRAINED_FEE_BPS);
    cvlr_assume!(old as u64 + (MAX_FEE_INCREASE_BUMP_BPS as u64) < new as u64);
    let which: u32 = nondet();
    cvlr_assume!(which < 3);

    let mut current = nondet_config();
    *constrained_fee(&mut current.fee_config, which) = old;
    let mut config = nondet_config();
    *constrained_fee(&mut config.fee_config, which) = new;

    cvlr_assert!(config.validate(Some(current)).is_err());
}

/// **A constrained fee within its cap, raised within the bump or lowered, is accepted**, so the guard above does
/// not refuse every update of a live pool. Both configurations are otherwise the default.
#[rule]
pub fn a_constrained_fee_raised_within_the_bump_is_accepted() {
    let (old, new): (u32, u32) = (nondet(), nondet());
    cvlr_assume!(new <= MAX_CONSTRAINED_FEE_BPS);
    cvlr_assume!(new as u64 <= old as u64 + MAX_FEE_INCREASE_BUMP_BPS as u64);
    let which: u32 = nondet();
    cvlr_assume!(which < 3);

    let mut current = PoolConfig::default();
    *constrained_fee(&mut current.fee_config, which) = old;
    let mut config = PoolConfig::default();
    *constrained_fee(&mut config.fee_config, which) = new;

    cvlr_assert!(config.validate(Some(current)).is_ok());
}

/// A liability factor below one or above `MAX_LIABILITY_FACTOR_BPS` is refused: below one it would scale a debt
/// down and make a position look healthier.
#[rule]
pub fn a_liability_factor_below_one_is_refused() {
    let mut health_config = nondet_health_config();
    let liability_factor_bps: i128 = nondet();
    cvlr_assume!(
        liability_factor_bps < BPS_FACTOR || liability_factor_bps > MAX_LIABILITY_FACTOR_BPS
    );
    health_config.liability_factor_bps = liability_factor_bps;

    cvlr_assert!(config_with(health_config).validate(None).is_err());
}

/// A negative supply limit is refused.
#[rule]
pub fn a_negative_supply_limit_is_refused() {
    let mut health_config = nondet_health_config();
    let supply_limit: i128 = nondet();
    cvlr_assume!(supply_limit < 0);
    health_config.supply_limit = supply_limit;

    cvlr_assert!(config_with(health_config).validate(None).is_err());
}

/// A kinked interest rate model with a negative base APR is refused.
#[rule]
pub fn an_unusable_interest_rate_model_is_refused() {
    let model = KinkedIRConfig {
        base_apr_bps: nondet(),
        kink1_ur_bps: nondet(),
        kink1_apr_bps: nondet(),
        kink2_ur_bps: nondet(),
        kink2_apr_bps: nondet(),
        max_apr_bps: nondet(),
    };
    cvlr_assume!(model.base_apr_bps < 0);

    let config =
        PoolConfig { interest_rate_model: InterestRateModel::Kinked(model), ..Default::default() };

    cvlr_assert!(config.validate(None).is_err());
}

/// **The validator accepts the default configuration**, so the refusal rules above do not pass a validator that
/// refuses everything.
#[rule]
pub fn a_sound_configuration_is_still_accepted() {
    cvlr_assert!(PoolConfig::default().validate(None).is_ok());
}

/// Reachability: some nondeterministic health parameters pass validation, with the rest of the configuration at
/// its defaults.
#[rule]
pub fn an_accepted_configuration_is_reachable() {
    let health_config = nondet_health_config();
    let config = config_with(health_config);

    cvlr_satisfy!(config.validate(None).is_ok());
}
