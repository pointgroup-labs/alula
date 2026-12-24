//! Rules of `view_rules.rs` and `differential_rules.rs` on the `certora-modular` build, each after
//! `modular_admin::reset`, restated whole or in parts over the summaries each names, and a farmed-pool companion of the
//! pool-data rule. A set of parts either fixes one choice its original draws to each value it admits or asserts one of
//! its claims each, so together they state the original.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Address, BytesN, Env, Map, TryFromVal, Val};

use crate::{
    certora_spec::{
        auth_model::is_auth,
        external::{pin_price, plan_fee_payouts},
        modular_admin::{
            config_check_answers_either_way, config_check_refuses, patch_frame_only, reset,
        },
        processor_steps::{POOL_FRESH, POOL_ONE, arm},
        spec_helpers::{nondet_address, nondet_pool},
        steps::fee_shares_by_case,
        view_rules::{
            pool_with_operation_fees, pool_with_take_rate_fees,
            redirecting_the_operation_fees_empties_the_bucket_first_when,
            shares_short_of_the_whole,
        },
    },
    contract::{Market as _, MarketContract},
    error::MCError,
    pool::Pool,
    storage,
};

/// `modular_admin_rules::priced_pool` with each farm id present or absent, a present one any handle.
fn priced_pool_with_any_farms(e: &Env) -> Address {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.token_decimals = 7;
    pool.last_accrual_timestamp = e.ledger().timestamp();
    // A havoc object handle.
    let farm = || {
        let handle: u64 = nondet();
        nondet::<bool>()
            .then(|| BytesN::try_from_val(e, &Val::from_payload((handle << 8) | 72)).unwrap())
    };
    pool.farm_supply = farm();
    pool.farm_debt = farm();

    let price: i128 = nondet();
    cvlr_assume!(0 < price && price <= i64::MAX as i128);
    pin_price(e, &pool.token_address, price);
    storage::set_pool(e, &pool.pool_address, &pool);

    pool.pool_address
}

/// **The pool data of a priced pool that may have farms embeds the pool `get_pool` returns, each farm id by its
/// presence** (`priced_pool_with_any_farms`). Companion of
/// `the_pool_data_embeds_the_pool_the_getter_returns_over_modular`, whose pools have none.
#[rule]
pub fn the_pool_data_of_a_farmed_pool_embeds_the_pool_its_farms_by_presence() {
    reset();
    let e = Env::default();
    let pool_address = priced_pool_with_any_farms(&e);

    let data = MarketContract::get_pool_data(e.clone(), pool_address.clone());
    let pool = MarketContract::get_pool(e.clone(), pool_address);

    if let Ok(data) = data {
        cvlr_assert!(pool.is_ok());
        let (mut embedded, mut pool) = (data.pool, pool.unwrap());
        cvlr_assert!(embedded.farm_supply.is_some() == pool.farm_supply.is_some());
        cvlr_assert!(embedded.farm_debt.is_some() == pool.farm_debt.is_some());
        (embedded.farm_supply, embedded.farm_debt) = (None, None);
        (pool.farm_supply, pool.farm_debt) = (None, None);
        cvlr_assert!(embedded == pool);
    }
}

/// The setter's patch is never read back (`modular_admin::patch_frame_only`), its config check answers either way for
/// fee maps of at most one entry (`modular_admin::config_check_answers_either_way`), and the outgoing share is paid by
/// case (`steps::fee_shares_by_case`).
fn redirect_modes() {
    patch_frame_only();
    config_check_answers_either_way();
    fee_shares_by_case(true);
}

/// **A successful redirection whose payout lands empties the bucket and stores the incoming map**: Part 1 of 2 of
/// `view_rules::redirecting_the_operation_fees_empties_the_bucket_first`, over `redirect_modes`.
#[rule]
pub fn redirecting_the_operation_fees_pays_a_receiving_beneficiary_the_whole_bucket_over_modular() {
    reset();
    redirect_modes();
    redirecting_the_operation_fees_empties_the_bucket_first_when(true);
}

/// **A successful redirection whose payout is refused keeps the bucket whole and stores the incoming map**: Part 2
/// of 2.
#[rule]
pub fn redirecting_the_operation_fees_keeps_a_refused_share_in_the_bucket_over_modular() {
    reset();
    redirect_modes();
    redirecting_the_operation_fees_empties_the_bucket_first_when(false);
}

/// The rule above asserting one of its two claims; the two parts together are exactly it.
fn a_refused_operation_fee_redirect_keeps(the_bucket: bool) {
    reset();
    redirect_modes();
    let e = Env::default();
    plan_fee_payouts(&e, false);
    let (admin, pool_address) = pool_with_operation_fees(&e);
    cvlr_assume!(is_auth(&admin));
    let standing = Pool::try_get(&e, &pool_address).unwrap().operation_fees_sum;
    cvlr_assume!(standing > 0);

    let mut incoming: Map<Address, u32> = Map::new(&e);
    incoming.set(nondet_address(&e), 10_000);
    cvlr_assume!(
        MarketContract::set_operation_fees_beneficiaries(
            e.clone(),
            pool_address.clone(),
            incoming.clone()
        )
        .is_ok()
    );

    let after = Pool::try_get(&e, &pool_address).unwrap();
    if the_bucket {
        cvlr_assert!(after.operation_fees_sum == standing);
    } else {
        cvlr_assert!(after.config.fee_config.operation_fee_beneficiaries == Some(incoming));
    }
}

/// **A successful redirection past a refused share keeps the bucket whole**: Part 1 of 2 of
/// `redirecting_the_operation_fees_keeps_a_refused_share_in_the_bucket_over_modular`.
#[rule]
pub fn redirecting_the_operation_fees_keeps_a_refused_share_whole_over_modular() {
    a_refused_operation_fee_redirect_keeps(true);
}

/// **A successful redirection past a refused share stores the incoming map**: Part 2 of 2.
#[rule]
pub fn redirecting_the_operation_fees_past_a_refused_share_stores_the_incoming_map_over_modular() {
    a_refused_operation_fee_redirect_keeps(false);
}

/// **An empty operation-fee map is refused with `InvalidLoanPoolConfig`, and the standing map survives**: Part 1 of 3
/// of `view_rules::operation_fee_shares_must_add_up_to_the_whole`. Each part runs over the check's proved refusal.
#[rule]
pub fn an_empty_operation_fee_map_is_refused_over_modular() {
    reset();
    operation_fee_shares_short_of_the_whole_are_refused_by_the_check(0);
}

/// Part 2 of 3: one beneficiary whose share is not 10 000 bps.
#[rule]
pub fn a_lone_operation_fee_share_short_of_the_whole_is_refused_over_modular() {
    reset();
    operation_fee_shares_short_of_the_whole_are_refused_by_the_check(1);
}

/// Part 3 of 3: two beneficiaries whose shares do not add up to 10 000 bps.
#[rule]
pub fn two_operation_fee_shares_short_of_the_whole_are_refused_over_modular() {
    reset();
    operation_fee_shares_short_of_the_whole_are_refused_by_the_check(2);
}

/// **An empty take-rate map is refused with `InvalidLoanPoolConfig`, and the standing map survives**: Part 1 of 3 of
/// `view_rules::take_rate_shares_must_add_up_to_the_whole`. Each part runs over the check's proved refusal.
#[rule]
pub fn an_empty_take_rate_map_is_refused_over_modular() {
    reset();
    take_rate_shares_short_of_the_whole_are_refused_by_the_check(0);
}

/// Part 2 of 3: one beneficiary whose share is not 10 000 bps.
#[rule]
pub fn a_lone_take_rate_share_short_of_the_whole_is_refused_over_modular() {
    reset();
    take_rate_shares_short_of_the_whole_are_refused_by_the_check(1);
}

/// Part 3 of 3: two beneficiaries whose shares do not add up to 10 000 bps.
#[rule]
pub fn two_take_rate_shares_short_of_the_whole_are_refused_over_modular() {
    reset();
    take_rate_shares_short_of_the_whole_are_refused_by_the_check(2);
}

/// `view_rules::operation_fee_shares_short_of_the_whole_are_refused`, the same body, with the config check summarized
/// as the refusal of the drawn map (`modular_admin::config_check_refuses`) and the outgoing share paid by case.
fn operation_fee_shares_short_of_the_whole_are_refused_by_the_check(entries: u32) {
    fee_shares_by_case(true);
    let e = Env::default();
    let (admin, pool_address) = pool_with_operation_fees(&e);
    cvlr_assume!(is_auth(&admin));

    let shares = shares_short_of_the_whole(&e, entries);
    config_check_refuses(&shares, false);

    let standing =
        Pool::try_get(&e, &pool_address).unwrap().config.fee_config.operation_fee_beneficiaries;
    let outcome =
        MarketContract::set_operation_fees_beneficiaries(e.clone(), pool_address.clone(), shares);

    cvlr_assert!(outcome == Err(MCError::InvalidLoanPoolConfig));
    cvlr_assert!(
        Pool::try_get(&e, &pool_address).unwrap().config.fee_config.operation_fee_beneficiaries
            == standing
    );
}

/// `view_rules::take_rate_shares_short_of_the_whole_are_refused`, the same body armed as above, plus the setter's
/// accrual of the stamped pool asserted a no-op (`processor_steps::POOL_FRESH`) and its one pool kept in one record
/// slot (`POOL_ONE`).
fn take_rate_shares_short_of_the_whole_are_refused_by_the_check(entries: u32) {
    arm(POOL_FRESH | POOL_ONE);
    fee_shares_by_case(true);
    let e = Env::default();
    let (admin, pool_address) = pool_with_take_rate_fees(&e);
    cvlr_assume!(is_auth(&admin));

    let shares = shares_short_of_the_whole(&e, entries);
    config_check_refuses(&shares, true);

    let standing =
        Pool::try_get(&e, &pool_address).unwrap().config.fee_config.take_rate_beneficiaries;
    let outcome =
        MarketContract::set_take_rate_fees_beneficiaries(e.clone(), pool_address.clone(), shares);

    cvlr_assert!(outcome == Err(MCError::InvalidLoanPoolConfig));
    cvlr_assert!(
        Pool::try_get(&e, &pool_address).unwrap().config.fee_config.take_rate_beneficiaries
            == standing
    );
}

/// An original rule of the prover build, the same body after `modular_admin::reset`, on this build.
macro_rules! over_modular {
    ($($name:ident => $original:path),* $(,)?) => {
        $(
            #[rule]
            pub fn $name() {
                reset();
                $original();
            }
        )*
    };
}

// The rates are read beside `get_apy`'s step, and the conversions are exact quotients on this build where their
// products fit, as at the rule's bounds.
over_modular! {
    the_advertised_share_rates_are_the_pools_own_price_of_a_bps_factor_share_over_modular => crate::certora_spec::differential_rules::the_advertised_share_rates_are_the_pools_own_price_of_a_bps_factor_share,
}

// The valuations reach the original loops, conversions and floor valuation, each entry valued by its exact
// step (`modular_views.rs`).
over_modular! {
    an_obligations_debt_value_is_its_only_borrow_valued_at_the_oracle_ceiling_over_modular => crate::certora_spec::differential_rules::an_obligations_debt_value_is_its_only_borrow_valued_at_the_oracle_ceiling,
    an_obligations_collateral_value_is_its_only_deposit_valued_at_the_oracle_floor_over_modular => crate::certora_spec::differential_rules::an_obligations_collateral_value_is_its_only_deposit_valued_at_the_oracle_floor,
    a_sole_borrower_owes_exactly_the_pools_own_debt_value_over_modular => crate::certora_spec::differential_rules::a_sole_borrower_owes_exactly_the_pools_own_debt_value,
    a_sole_depositor_holds_exactly_the_pools_own_collateral_value_over_modular => crate::certora_spec::differential_rules::a_sole_depositor_holds_exactly_the_pools_own_collateral_value,
}
