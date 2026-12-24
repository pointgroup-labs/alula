//! The `certora-modular` and `certora-summaries` builds' summaries of the derived `Val` conversions of a pool
//! config, three of its parts and a pool's data (`CERTORA_CONVERSION_HOOKS`, set by
//! `certora/scripts/check_artifacts.py`). An encode fails or answers any map handle and records its value under it;
//! a decode of the recorded handle answers that value, of any other handle fails or answers anything. One record per
//! type: a later encode replaces it. `conversion_fact_rules.rs` proves the round trip the record assumes.

use core::mem::MaybeUninit;

use cvlr::nondet::*;
use soroban_sdk::{Address, ConversionError, Env, Map, TryFromVal, Val};

use crate::{
    accrual::AccrualModel,
    certora_spec::summaries::any_pool,
    interest_rate::AnnualPercentageYields,
    interest_rate_model::{InterestRateModel, kinked::KinkedIRConfig},
    misc::PoolData,
    pool::{PoolConfig, PoolFeeConfig, PoolHealthConfig, PoolStatus},
};

const EMPTY: u32 = 0x0e11;
const FULL: u32 = 0x0f11;
const SUMMARIZED: u32 = 0x5011;

macro_rules! tag {
    ($t:ident) => {
        unsafe { core::ptr::read_volatile(core::ptr::addr_of!($t)) }
    };
    ($t:ident = $v:expr) => {
        unsafe { core::ptr::write_volatile(core::ptr::addr_of_mut!($t), $v) }
    };
}

macro_rules! conversion_record {
    ($record:ident, $t:ty, $any:path) => {
        pub mod $record {
            use super::*;

            // A static starts arbitrary until a rule writes it, so a rule without `reset` may run in either mode.
            static mut MODE: u32 = SUMMARIZED;
            static mut TAG: u32 = EMPTY;
            static mut HANDLE: u64 = 0;
            static mut VALUE: MaybeUninit<$t> = MaybeUninit::uninit();

            pub fn reset() {
                tag!(MODE = SUMMARIZED);
                tag!(TAG = EMPTY);
            }

            /// Encodes and decodes run the original from here on: the fact rules' mode.
            pub fn run_the_original() {
                tag!(MODE = !SUMMARIZED);
            }

            pub fn into_val(
                e: &Env,
                value: &$t,
                original: impl FnOnce(&Env, &$t) -> Result<Val, ConversionError>,
            ) -> Result<Val, ConversionError> {
                let encoded = if tag!(MODE) != SUMMARIZED {
                    original(e, value)?
                } else {
                    if nondet::<bool>() {
                        return Err(ConversionError);
                    }
                    let handle: u64 = nondet();
                    Val::from_payload((handle << 8) | 76)
                };
                unsafe { (*core::ptr::addr_of_mut!(VALUE)).write(value.clone()) };
                tag!(HANDLE = encoded.get_payload());
                tag!(TAG = FULL);
                Ok(encoded)
            }

            pub fn try_from_val(
                e: &Env,
                val: &Val,
                original: impl FnOnce(&Env, &Val) -> Result<$t, ConversionError>,
            ) -> Result<$t, ConversionError> {
                if tag!(MODE) != SUMMARIZED {
                    return original(e, val);
                }
                if tag!(TAG) == FULL && tag!(HANDLE) == val.get_payload() {
                    return Ok(unsafe { (*core::ptr::addr_of!(VALUE)).assume_init_ref() }.clone());
                }
                if nondet::<bool>() { Err(ConversionError) } else { Ok($any(e)) }
            }
        }
    };
}

conversion_record!(health, PoolHealthConfig, any_health);
conversion_record!(curve, KinkedIRConfig, any_curve);
conversion_record!(fees, PoolFeeConfig, any_fees);
conversion_record!(config, PoolConfig, any_config);
conversion_record!(pool_data, PoolData, any_pool_data);

/// Every record empty, every conversion summarized.
pub fn reset() {
    health::reset();
    curve::reset();
    fees::reset();
    config::reset();
    pool_data::reset();
}

pub fn any_health(_e: &Env) -> PoolHealthConfig {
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

pub fn any_curve(_e: &Env) -> KinkedIRConfig {
    KinkedIRConfig {
        base_apr_bps: nondet(),
        kink1_ur_bps: nondet(),
        kink1_apr_bps: nondet(),
        kink2_ur_bps: nondet(),
        kink2_apr_bps: nondet(),
        max_apr_bps: nondet(),
    }
}

fn any_fee_map(e: &Env) -> Option<Map<Address, u32>> {
    let handle: u64 = nondet();
    nondet::<bool>()
        .then(|| Map::try_from_val(e, &Val::from_payload((handle << 8) | 76)).ok().unwrap())
}

pub fn any_fees(e: &Env) -> PoolFeeConfig {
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
        take_rate_beneficiaries: any_fee_map(e),
        operation_fee_beneficiaries: any_fee_map(e),
        referrers: any_fee_map(e),
    }
}

/// Any config: both enums have one variant.
pub fn any_config(e: &Env) -> PoolConfig {
    PoolConfig {
        status: PoolStatus { flags: nondet() },
        fee_config: any_fees(e),
        health_config: any_health(e),
        accrual_model: AccrualModel::Compounded,
        interest_rate_model: InterestRateModel::Kinked(any_curve(e)),
        ir_reactivity_constant: nondet(),
        target_utilization_ratio_bps: nondet(),
    }
}

/// Any pool's data: any pool, any yields and any figures.
pub fn any_pool_data(e: &Env) -> PoolData {
    PoolData {
        pool: any_pool(e),
        apy: AnnualPercentageYields { borrow_bps: nondet(), supply_bps: nondet() },
        total_supply: nondet(),
        total_available_adjusted: nondet(),
        j_token_rate_floor_bps: nondet(),
        d_token_rate_ceil_bps: nondet(),
        oracle_asset_price: nondet(),
    }
}
