//! Health limits on the branches that return before the oracle's uncached `decimals()` read; any pool price they
//! read is pinned.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{
    constants::BPS_FACTOR,
    obligation::Obligation,
    spec_helpers::{nondet_pool, nondet_pool_with_flags},
    storage,
};

/// **Nothing can be borrowed against nothing**: an obligation with no positions, when its limit succeeds, may add
/// exactly zero debt, whatever the pool's totals.
#[rule]
pub fn an_empty_obligation_can_take_on_no_debt() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = nondet_pool(&e);
    let obligation = Obligation::new(&e);

    let headroom =
        obligation.compute_max_healthy_debt_added_amount(&e, &mut prices, &pool).unwrap();

    cvlr_assert!(headroom == 0);
}

/// **An obligation with no positions, when its limit succeeds, can remove exactly nothing.**
#[rule]
pub fn an_empty_obligation_can_remove_nothing() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = nondet_pool(&e);
    let obligation = Obligation::new(&e);

    let removable =
        obligation.compute_max_healthy_collateral_removed_amount(&e, &mut prices, &pool).unwrap();

    cvlr_assert!(removable == 0);
}

/// **No status word, known bits or not, gives an empty obligation a limit**: both limits are `Ok(0)`. The limit
/// reads no status bit; the rule guards against a status shortcut ahead of the solvency check.
#[rule]
pub fn the_empty_headroom_ignores_the_pool_status() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let obligation = Obligation::new(&e);

    let pool = nondet_pool_with_flags(&e, nondet());

    cvlr_assert!(obligation.compute_max_healthy_debt_added_amount(&e, &mut prices, &pool) == Ok(0));
    cvlr_assert!(
        obligation.compute_max_healthy_collateral_removed_amount(&e, &mut prices, &pool) == Ok(0)
    );
}

/// Seeds a 7-decimal `nondet_pool`, its token at its own address, with the given LTVs, non-negative supply shares
/// and a pinned price in `1..=i64::MAX`, so the health math runs on the contract's own cached path.
fn seeded_pool(e: &Env, open_ltv_bps: i128, close_ltv_bps: i128) -> soroban_sdk::Address {
    let mut pool = nondet_pool(e);
    pool.config.health_config.open_ltv_bps = open_ltv_bps;
    pool.config.health_config.close_ltv_bps = close_ltv_bps;
    pool.token_address = pool.pool_address.clone();
    cvlr_assume!(pool.total_j_tokens >= 0);
    cvlr_assume!(pool.token_decimals == 7);

    let price: i128 = nondet();
    cvlr_assume!(0 < price && price <= i64::MAX as i128);
    crate::certora_spec::external::pin_price(e, &pool.token_address, price);
    storage::set_pool(e, &pool.pool_address, &pool);
    pool.pool_address
}

/// **An underwater obligation cannot borrow more, at any price in `1..=i64::MAX` and any non-negative floor.**
/// Collateral in a pool and a debt of at least as many tokens in the same pool, its d-tokens worth one token each:
/// the scaled debt reaches the scaled collateral, so the headroom is exactly zero and the floor is never read.
#[rule]
pub fn an_underwater_obligation_can_take_on_no_debt() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let cents: i128 = nondet();
    cvlr_assume!(cents >= 0);
    storage::set_min_collateral_value_cents(&e, cents);

    let mut pool = nondet_pool(&e);
    pool.config.health_config.open_ltv_bps = 8000;
    pool.config.health_config.close_ltv_bps = 8500;
    pool.token_address = pool.pool_address.clone();
    cvlr_assume!(pool.total_j_tokens >= 0);
    cvlr_assume!(pool.total_borrowed > 0 && pool.total_d_tokens == pool.total_borrowed);
    let price: i128 = nondet();
    cvlr_assume!(0 < price && price <= i64::MAX as i128);
    crate::certora_spec::external::pin_price(&e, &pool.token_address, price);
    storage::set_pool(&e, &pool.pool_address, &pool);

    let (collateral, d_tokens): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 < collateral && collateral <= d_tokens && d_tokens <= pool.total_d_tokens);
    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(
        pool.pool_address.clone(),
        crate::obligation::DepositPosition {
            j_tokens: 0,
            collateral,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation.borrows.set(
        pool.pool_address.clone(),
        crate::obligation::BorrowPosition { d_tokens, originally_borrowed: 0 },
    );
    obligation.positions_count = 2;

    cvlr_assert!(obligation.compute_max_healthy_debt_added_amount(&e, &mut prices, &pool) == Ok(0));
}

/// **A zero-open-LTV deposit's removal limit is `i128::MAX` or zero**, unless the calculation refuses; two deposits
/// of any size in two `seeded_pool`s, the other at 8 000 bps. For collateral that cannot value to zero,
/// `a_zero_scaled_asset_is_unbounded_at_any_collateral_floor` pins the unbounded answer.
#[rule]
pub fn a_zero_open_ltv_deposits_removal_limit_is_unbounded_or_zero() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let backing = seeded_pool(&e, 8000, 8500);
    let supply_only = seeded_pool(&e, 0, 0);
    cvlr_assume!(backing != supply_only);

    let mut obligation = Obligation::new(&e);
    for address in [backing.clone(), supply_only.clone()] {
        obligation.deposits.set(
            address,
            crate::obligation::DepositPosition {
                j_tokens: nondet(),
                collateral: nondet(),
                originally_deposited: 0,
                last_scarcity_withdraw_ts: 0,
            },
        );
    }

    let pool = crate::pool::Pool::try_get(&e, &supply_only).unwrap();
    match obligation.compute_max_healthy_collateral_removed_amount(&e, &mut prices, &pool) {
        Err(_) => cvlr_assert!(true),
        Ok(removable) => cvlr_assert!(removable == 0 || removable == i128::MAX),
    }
}

/// A 7-decimal `nondet_pool`, its token at its own address, at the given open LTV, an 8 500-bps close LTV and a
/// 100 % liability factor, the floor `PoolConfig::validate` allows, with non-negative share totals and a pinned price
/// in `1_000_000..=10^14`, high enough that 1 000 000 tokens of collateral cannot value to zero. A witness may pin
/// the drawn price.
fn seeded_priced_pool(
    e: &Env,
    open_ltv_bps: i128,
    pinned_price: Option<i128>,
) -> soroban_sdk::Address {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.token_decimals = 7;
    pool.config.health_config.open_ltv_bps = open_ltv_bps;
    pool.config.health_config.liability_factor_bps = BPS_FACTOR;
    pool.config.health_config.close_ltv_bps = 8500;
    cvlr_assume!(pool.total_j_tokens >= 0);
    cvlr_assume!(pool.total_d_tokens >= 0);

    let price: i128 = nondet();
    cvlr_assume!(1_000_000 <= price && price <= 100_000_000_000_000);
    if let Some(pinned) = pinned_price {
        cvlr_assume!(price == pinned);
    }
    crate::certora_spec::external::pin_price(e, &pool.token_address, price);
    storage::set_pool(e, &pool.pool_address, &pool);
    pool.pool_address
}

/// **Nothing in, exactly zero out — from both limits.** The solvency check runs before the zero-scalar shortcut,
/// so an empty position map never yields the unbounded answer, whatever the pool scales by.
#[rule]
pub fn an_empty_obligation_reads_the_same_zero_limit_whatever_the_pool_scales_by() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let mut pool = nondet_pool(&e);
    pool.config.health_config.open_ltv_bps = nondet();
    pool.config.health_config.liability_factor_bps = nondet();
    let obligation = Obligation::new(&e);

    cvlr_assert!(obligation.compute_max_healthy_debt_added_amount(&e, &mut prices, &pool) == Ok(0));
    cvlr_assert!(
        obligation.compute_max_healthy_collateral_removed_amount(&e, &mut prices, &pool) == Ok(0)
    );
}

/// **A zero-open-LTV asset's removal limit is `i128::MAX` at any non-negative floor**, `i128::MAX` included, for a
/// debt-free obligation whose one deposit, in a separate 7 000-bps `seeded_priced_pool`, holds 1 000 000 to
/// `i64::MAX` collateral tokens.
/// The shortcut returns before the floor is computed. Removal limit only: `validate` floors the liability factor at
/// 100 %, so no borrow is scaled out.
#[rule]
pub fn a_zero_scaled_asset_is_unbounded_at_any_collateral_floor() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let cents: i128 = nondet();
    cvlr_assume!(cents >= 0);
    storage::set_min_collateral_value_cents(&e, cents);

    let backing = seeded_priced_pool(&e, 7000, None);
    let entry = seeded_priced_pool(&e, 0, None);
    cvlr_assume!(backing != entry);

    let collateral: i128 = nondet();
    cvlr_assume!(1_000_000 <= collateral && collateral <= i64::MAX as i128);
    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(
        backing,
        crate::obligation::DepositPosition {
            j_tokens: 0,
            collateral,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation.positions_count = 1;

    let pool = crate::pool::Pool::try_get(&e, &entry).unwrap();
    cvlr_assert!(
        obligation.compute_max_healthy_collateral_removed_amount(&e, &mut prices, &pool)
            == Ok(i128::MAX)
    );
}

/// **The collateral floor is never read before the solvency check**: an obligation whose one deposit of 0 to
/// `i64::MAX` collateral tokens sits in a zero-open-LTV `seeded_priced_pool`, with one borrow within its 7 000-bps
/// pool's d-tokens, reads both limits as exactly zero at any non-negative floor, `i128::MAX` included.
#[rule]
pub fn a_scaled_out_collateral_position_reads_zero_at_any_collateral_floor() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let cents: i128 = nondet();
    cvlr_assume!(cents >= 0);
    storage::set_min_collateral_value_cents(&e, cents);

    let scaled_out = seeded_priced_pool(&e, 0, None);
    let entry = seeded_priced_pool(&e, 7000, None);
    cvlr_assume!(scaled_out != entry);
    let pool = crate::pool::Pool::try_get(&e, &entry).unwrap();

    let collateral: i128 = nondet();
    let d_tokens: i128 = nondet();
    cvlr_assume!(0 <= collateral && collateral <= i64::MAX as i128);
    cvlr_assume!(0 <= d_tokens && d_tokens <= pool.total_d_tokens);

    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(
        scaled_out,
        crate::obligation::DepositPosition {
            j_tokens: 0,
            collateral,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation
        .borrows
        .set(entry, crate::obligation::BorrowPosition { d_tokens, originally_borrowed: 0 });
    obligation.positions_count = 2;

    cvlr_assert!(obligation.compute_max_healthy_debt_added_amount(&e, &mut prices, &pool) == Ok(0));
    cvlr_assert!(
        obligation.compute_max_healthy_collateral_removed_amount(&e, &mut prices, &pool) == Ok(0)
    );
}

/// Reachability: a removal limit of `i128::MAX` on the seeding of
/// `a_zero_scaled_asset_is_unbounded_at_any_collateral_floor` at a zero floor, 1 000 000 tokens and the native
/// `witness_an_unbounded_removal_limit_is_reachable`'s prices, so that rule is not vacuous.
#[rule]
pub fn an_unbounded_removal_limit_is_reachable() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    storage::set_min_collateral_value_cents(&e, 0);

    let price = Some(10_000_000);
    let backing = seeded_priced_pool(&e, 7000, price);
    let entry = seeded_priced_pool(&e, 0, price);
    cvlr_assume!(backing != entry);

    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(
        backing,
        crate::obligation::DepositPosition {
            j_tokens: 0,
            collateral: 1_000_000,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation.positions_count = 1;

    let pool = crate::pool::Pool::try_get(&e, &entry).unwrap();
    let limit = obligation.compute_max_healthy_collateral_removed_amount(&e, &mut prices, &pool);

    cvlr_satisfy!(limit == Ok(i128::MAX));
}
