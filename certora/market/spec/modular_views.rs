//! Exact one-entry valuations for the `certora-modular` build, where the steps and shares builds' summaries make an
//! entry valuation's two callees (share conversion and priced value) nondeterministic, so two valuations need not
//! agree. Each summary is the valuation's own body with `Pool::compute_tokens_from_{j,d}_tokens_*` inlined and every
//! callee its original (`original_*`), so the per-entry value is the contract's at the price the read answers
//! (`modular_prices.rs`), except the collateral term `CRITERION` frees.

use soroban_sdk::Env;

use crate::{
    certora_spec::{
        modular_cover::criterion_term,
        modular_liquidation::{CRITERION, is_armed},
    },
    error::MCError,
    math_utils::MathUtils,
    obligation::{BorrowPosition, DepositPosition, Obligation},
    oracle::Prices,
    pool::Pool,
};

/// `Obligation::compute_pool_collateral_value_scaled`, exactly; armed by `CRITERION`, a free term the rule notes
/// (`modular_cover::criterion_term`).
pub fn pool_collateral_value_scaled(
    e: &Env,
    prices: &mut Prices,
    pool: &Pool,
    deposit_position: &DepositPosition,
    scalar_bps: i128,
) -> Result<i128, MCError> {
    if is_armed(CRITERION) {
        return criterion_term(pool);
    }
    let &DepositPosition { j_tokens, collateral, .. } = deposit_position;

    let supply = Pool::original_tokens_from_shares_floor(
        e,
        j_tokens,
        pool.total_j_tokens,
        pool.total_supply()?,
    )?;
    let total_collateral_tokens = supply.checked_add(collateral).map_over_or_underflow()?;

    Obligation::original_asset_value_scaled_floor(
        e,
        prices,
        total_collateral_tokens,
        pool,
        scalar_bps,
    )
}

/// `Obligation::compute_pool_debt_value_scaled`, exactly.
pub fn pool_debt_value_scaled(
    e: &Env,
    prices: &mut Prices,
    pool: &Pool,
    borrow_position: &BorrowPosition,
    scalar_bps: i128,
) -> Result<i128, MCError> {
    let &BorrowPosition { d_tokens, .. } = borrow_position;
    let debt = Pool::original_tokens_from_shares_ceil(
        e,
        d_tokens,
        pool.total_d_tokens,
        pool.total_borrowed,
    )?;

    Obligation::original_asset_value_scaled_ceil(e, prices, debt, pool, scalar_bps)
}
