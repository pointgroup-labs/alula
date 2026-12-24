//! Builders shared by the rules. An address is an opaque handle; a pool's name and symbol are fixed placeholders.

use cvlr::{asserts::*, nondet::*};
use soroban_sdk::{Address, Env, String as SorobanString, TryFromVal, Val};

use crate::{
    constants::POOL_STATUS_ALL_ENABLED,
    pool::{Pool, PoolConfig, PoolStatus},
};

pub fn nondet_address(e: &Env) -> Address {
    let handle: u64 = nondet();
    Address::try_from_val(e, &Val::from_payload((handle << 8) | 77)).unwrap()
}

/// A seven-decimal pool at the default config with every status enabled, stamped at time zero with zero rates and
/// modifier, no farm, no bad-debt lock and no pending request. Its share, collateral and fee totals are arbitrary
/// but for take-rate fees, which are non-negative; borrowed and available lie in `0..=i64::MAX`.
pub fn nondet_pool(e: &Env) -> Pool {
    nondet_pool_with_flags(e, POOL_STATUS_ALL_ENABLED)
}

/// The same pool with its status bits chosen by the caller.
pub fn nondet_pool_with_flags(e: &Env, flags: u32) -> Pool {
    let pool = Pool {
        pool_address: nondet_address(e),
        token_address: nondet_address(e),
        token_symbol: SorobanString::from_bytes(e, b"S"),
        token_decimals: 7,
        total_borrowed: nondet(),
        total_d_tokens: nondet(),
        total_j_tokens: nondet(),
        total_available: nondet(),
        total_collateral: nondet(),
        name: SorobanString::from_bytes(e, b"N"),
        config: PoolConfig { status: PoolStatus { flags }, ..Default::default() },
        last_accrual_timestamp: 0,
        borrow_apr_bps: 0,
        supply_apr_bps: 0,
        operation_fees_sum: nondet(),
        take_rate_fees_sum: nondet(),
        interest_rate_modifier_bps: 0,
        farm_supply: None,
        farm_debt: None,
        bad_debt_lock_d: 0,
        bad_debt_request_count: 0,
    };
    cvlr_assume!(pool.total_borrowed >= 0);
    cvlr_assume!(pool.total_available >= 0);
    cvlr_assume!(pool.take_rate_fees_sum >= 0);
    cvlr_assume!(pool.total_available <= i64::MAX as i128);
    cvlr_assume!(pool.total_borrowed <= i64::MAX as i128);
    pool
}
