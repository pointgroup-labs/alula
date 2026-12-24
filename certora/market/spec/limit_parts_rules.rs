//! The utilization cap of `limit_rules.rs` on any pool in memory (`any_pool`, every config field arbitrary, the
//! limit included): its gate, its shut-off above the limit, the supply it divides, the headroom it offers, and
//! utilization at any debt. The rules run on the summarized build but reach no summary.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{certora_spec::summaries::any_pool, constants::BPS_FACTOR, error::MCError};

const LADDER_BOUND: i128 = 1 << 64;

/// **The utilization cap refuses, with `PoolUtilizationRatioCapExceeded`, exactly an amount above its
/// headroom** `compute_available_utilization_ratio_capped_borrow`, wherever that headroom computes.
#[rule]
pub fn the_utilization_cap_refuses_exactly_beyond_the_headroom() {
    let e = Env::default();
    let pool = any_pool(&e);
    let headroom = pool.compute_available_utilization_ratio_capped_borrow(&e);
    cvlr_assume!(headroom.is_ok());
    let amount: i128 = nondet();

    let gate = pool.require_borrow_preserves_ur_cap(&e, amount);
    cvlr_assert!(gate.is_err() == (amount > headroom.unwrap()));
    cvlr_assert!(gate.is_ok() || gate == Err(MCError::PoolUtilizationRatioCapExceeded));
}

/// **A pool past its utilization limit offers no headroom**: zero, not a negative figure.
#[rule]
pub fn a_pool_past_its_utilization_limit_offers_no_headroom() {
    let e = Env::default();
    let pool = any_pool(&e);
    let utilization = pool.compute_utilization_ratio_bps();
    cvlr_assume!(utilization.is_ok());
    cvlr_assume!(utilization.unwrap() > pool.config.health_config.utilization_ratio_limit_bps);

    cvlr_assert!(pool.compute_available_utilization_ratio_capped_borrow(&e) == Ok(0));
}

/// **A pool whose take-rate fee claim exceeds its cash offers no headroom** at a limit in `0..=10 000` bps: zero, or
/// an overflow error. Its supply falls short of its debt, so utilization reads the whole, or clamps to zero.
#[rule]
pub fn a_pool_whose_fee_claim_exceeds_its_cash_offers_no_headroom() {
    let e = Env::default();
    let pool = any_pool(&e);
    cvlr_assume!(pool.take_rate_fees_sum > pool.total_available);
    let limit = pool.config.health_config.utilization_ratio_limit_bps;
    cvlr_assume!(0 <= limit && limit <= BPS_FACTOR);

    let headroom = pool.compute_available_utilization_ratio_capped_borrow(&e);
    cvlr_assert!(headroom == Ok(0) || headroom == Err(MCError::OverOrUnderflow));
}

/// **The supply is the pool's cash plus its debt, less its take-rate fee claim and floored at zero**, or an
/// overflow error: the base the utilization ratio divides by.
#[rule]
pub fn the_supply_is_its_available_liquidity_and_its_debt() {
    let e = Env::default();
    let pool = any_pool(&e);
    let net = pool
        .total_available
        .checked_add(pool.total_borrowed)
        .and_then(|gross| gross.checked_sub(pool.take_rate_fees_sum));

    cvlr_assert!(
        pool.total_supply()
            == net.map(|net| if net > 0 { net } else { 0 }).ok_or(MCError::OverOrUnderflow)
    );
}

/// **The pool offers the floor quotient of its remaining utilization** as borrowing headroom,
/// `supply · (limit − utilization) / 10 000`, for a supply in `1..=2^64`, a limit in `0..=10 000` bps and a
/// utilization within the limit.
#[rule]
pub fn the_pool_offers_the_floor_quotient_of_its_remaining_utilization_at_any_limit() {
    let e = Env::default();
    let pool = any_pool(&e);
    let supply = pool.total_supply();
    cvlr_assume!(supply.is_ok());
    let supply = supply.unwrap();
    cvlr_assume!(0 < supply && supply <= LADDER_BOUND);
    let limit = pool.config.health_config.utilization_ratio_limit_bps;
    cvlr_assume!(0 <= limit && limit <= BPS_FACTOR);
    let utilization = pool.compute_utilization_ratio_bps();
    cvlr_assume!(utilization.is_ok());
    let utilization = utilization.unwrap();
    cvlr_assume!(0 <= utilization && utilization <= limit);
    let product = supply.checked_mul(limit - utilization).unwrap();
    cvlr_assert!(
        pool.compute_available_utilization_ratio_capped_borrow(&e) == Ok(product / BPS_FACTOR)
    );
}

/// **The pool measures utilization at the ceiling quotient** `debt · 10 000 / supply`, capped at full
/// utilization, for a supply in `1..=2^64` and any non-negative debt whose product with 10 000 fits in `i128`,
/// past `nondet_pool`'s `i64::MAX` too, which a borrow of the whole headroom can leave.
#[rule]
pub fn the_pool_measures_utilization_at_the_ceiling_quotient_at_any_debt() {
    let e = Env::default();
    let pool = any_pool(&e);
    let supply = pool.total_supply();
    cvlr_assume!(supply.is_ok());
    let (supply, debt) = (supply.unwrap(), pool.total_borrowed);
    cvlr_assume!(0 < supply && supply <= LADDER_BOUND && 0 <= debt);
    let product = debt.checked_mul(BPS_FACTOR).unwrap();
    let inexact = if product.checked_rem_euclid(supply).unwrap() > 0 { 1 } else { 0 };
    let quotient = product / supply + inexact;
    cvlr_assert!(
        pool.compute_utilization_ratio_bps()
            == Ok(if quotient < BPS_FACTOR { quotient } else { BPS_FACTOR })
    );
}
