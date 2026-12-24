//! Contract lifecycle: the constructor that fixes the immutable parameters, the admin hand-over, and `upgrade`.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Address, BytesN, Env, String as SorobanString};

use crate::{
    certora_spec::{auth_model::is_auth, external::plan_decimals},
    constants::{
        MAX_BAD_DEBT_LOCK_D, MAX_COLLATERAL_VALUE_CENTS, MAX_INSOLVENCY_LTV_BPS,
        MAX_ORACLE_PRICE_DECIMALS, MAX_RESERVES, MAX_UPDATE_IN_QUEUE_SECONDS, MIN_BAD_DEBT_LOCK_D,
        MIN_COLLATERAL_VALUE_CENTS, MIN_INSOLVENCY_LTV_BPS, MIN_UPDATE_IN_QUEUE_SECONDS,
    },
    contract::{Market as _, MarketContract},
    error::MCError,
    spec_helpers::nondet_address,
    storage::{self, MarketInitParams, MarketStatus},
};

/// A fixed, owned parameter set inside every bound `verify_market_params` enforces, the queue period left to the
/// caller.
fn sound_params(update_in_queue_period: u64) -> MarketInitParams {
    MarketInitParams {
        max_positions: MAX_RESERVES,
        min_collateral_value_cents: MIN_COLLATERAL_VALUE_CENTS,
        insolvency_ltv_bps: MIN_INSOLVENCY_LTV_BPS,
        update_in_queue_period,
        is_owned: true,
        bad_debt_lock_d: MIN_BAD_DEBT_LOCK_D,
    }
}

/// A parameter set drawn anywhere inside the bounds `verify_market_params` enforces, owned or not.
fn nondet_sound_params() -> MarketInitParams {
    let params = MarketInitParams {
        max_positions: nondet(),
        min_collateral_value_cents: nondet(),
        insolvency_ltv_bps: nondet(),
        update_in_queue_period: nondet(),
        is_owned: nondet(),
        bad_debt_lock_d: nondet(),
    };
    cvlr_assume!(2 <= params.max_positions && params.max_positions <= MAX_RESERVES);
    cvlr_assume!(
        MIN_COLLATERAL_VALUE_CENTS <= params.min_collateral_value_cents
            && params.min_collateral_value_cents <= MAX_COLLATERAL_VALUE_CENTS
    );
    cvlr_assume!(
        MIN_INSOLVENCY_LTV_BPS <= params.insolvency_ltv_bps
            && params.insolvency_ltv_bps <= MAX_INSOLVENCY_LTV_BPS
    );
    cvlr_assume!(
        MIN_UPDATE_IN_QUEUE_SECONDS <= params.update_in_queue_period
            && params.update_in_queue_period <= MAX_UPDATE_IN_QUEUE_SECONDS
    );
    // `MIN_BAD_DEBT_LOCK_D` is 0, and an unsigned `0 <=` is refused by clippy.
    cvlr_assume!((MIN_BAD_DEBT_LOCK_D..=MAX_BAD_DEBT_LOCK_D).contains(&params.bad_debt_lock_d));
    params
}

/// Runs the constructor with the four roles in argument order: admin, oracle, insurance fund, deployer.
fn construct(e: &Env, roles: &[Address; 4], params: MarketInitParams) -> Result<(), MCError> {
    MarketContract::__constructor(
        e.clone(),
        SorobanString::from_bytes(e, b"M"),
        roles[0].clone(),
        roles[1].clone(),
        roles[2].clone(),
        roles[3].clone(),
        params,
    )
}

fn nondet_roles(e: &Env) -> [Address; 4] {
    [nondet_address(e), nondet_address(e), nondet_address(e), nondet_address(e)]
}

/// **Replacing the market's code needs both the deployer and the admin**, shown for an all-zero hash: the deployer,
/// which can replace its own code, cannot replace the market's alone. `set_deployer`'s one caller is the constructor.
#[rule]
pub fn a_code_replacement_needs_the_deployer_and_the_admin() {
    let e = Env::default();
    let deployer = nondet_address(&e);
    let admin = nondet_address(&e);
    storage::set_deployer(&e, &deployer);
    storage::set_admin(&e, &admin);

    MarketContract::upgrade(e.clone(), BytesN::from_array(&e, &[0u8; 32]));

    cvlr_assert!(is_auth(&deployer));
    cvlr_assert!(is_auth(&admin));
}

/// **A position count, insolvency LTV, collateral floor or bad-debt lock outside its `verify_market_params` bound
/// fails construction with `InvalidMarketConfigOrUpdate`**, at a non-negative collateral floor.
#[rule]
pub fn a_market_parameter_outside_its_bounds_is_refused() {
    let e = Env::default();
    let (max_positions, insolvency_ltv_bps, min_collateral_value_cents, bad_debt_lock_d): (
        u32,
        i128,
        i128,
        u64,
    ) = (nondet(), nondet(), nondet(), nondet());
    cvlr_assume!(min_collateral_value_cents >= 0);
    cvlr_assume!(
        !(2..=MAX_RESERVES).contains(&max_positions)
            || !(MIN_INSOLVENCY_LTV_BPS..=MAX_INSOLVENCY_LTV_BPS).contains(&insolvency_ltv_bps)
            || !(MIN_COLLATERAL_VALUE_CENTS..=MAX_COLLATERAL_VALUE_CENTS)
                .contains(&min_collateral_value_cents)
            || !(MIN_BAD_DEBT_LOCK_D..=MAX_BAD_DEBT_LOCK_D).contains(&bad_debt_lock_d)
    );

    let params = MarketInitParams {
        max_positions,
        min_collateral_value_cents,
        insolvency_ltv_bps,
        update_in_queue_period: nondet(),
        is_owned: nondet(),
        bad_debt_lock_d,
    };
    cvlr_assert!(
        construct(&e, &nondet_roles(&e), params) == Err(MCError::InvalidMarketConfigOrUpdate)
    );
}

/// **A negative minimum collateral value is refused with `InvalidInputAmount`**, the code of `require_nonnegative`,
/// not the range check's, with the rest of `sound_params` at any queue period.
#[rule]
pub fn a_negative_minimum_collateral_value_is_refused_as_a_bad_amount() {
    let e = Env::default();
    let min_collateral_value_cents: i128 = nondet();
    cvlr_assume!(min_collateral_value_cents < 0);

    let params = MarketInitParams { min_collateral_value_cents, ..sound_params(nondet()) };
    cvlr_assert!(construct(&e, &nondet_roles(&e), params) == Err(MCError::InvalidInputAmount));
}

/// **A sound parameter set is accepted, anywhere inside its bounds**, so the refusals above do not pass a
/// validator that refuses everything or tightens a bound. The feed's answer is planned, so the scale gate refuses
/// only a reported scale that is too wide.
#[rule]
pub fn a_sound_parameter_set_is_still_accepted() {
    let e = Env::default();
    let decimals: Option<u32> = if nondet() { None } else { Some(nondet()) };
    plan_decimals(&e, decimals);
    let outcome = construct(&e, &nondet_roles(&e), nondet_sound_params());
    match decimals {
        Some(d) if d > MAX_ORACLE_PRICE_DECIMALS => {
            cvlr_assert!(outcome == Err(MCError::OracleUnusableAtConstruction))
        }
        _ => cvlr_assert!(outcome.is_ok()),
    }
}

/// **The queue period is stored verbatim, and only inside its bounds**, the rest at `sound_params`. No setter
/// exists outside the constructor, so the bounds hold for the market's whole life.
#[rule]
pub fn the_queue_period_is_stored_verbatim_inside_its_bounds() {
    let e = Env::default();
    let update_in_queue_period: u64 = nondet();

    cvlr_assume!(construct(&e, &nondet_roles(&e), sound_params(update_in_queue_period)).is_ok());

    let stored = storage::get_update_in_queue_period(&e);
    cvlr_assert!(stored == update_in_queue_period);
    cvlr_assert!((MIN_UPDATE_IN_QUEUE_SECONDS..=MAX_UPDATE_IN_QUEUE_SECONDS).contains(&stored));
}

/// **A queue period outside its bounds is refused with `InvalidMarketConfigOrUpdate`**, the rest at `sound_params`.
/// Zero would leave no timelock, and `u64::MAX` would overflow every apply so that no queued change could land.
#[rule]
pub fn a_queue_period_outside_its_bounds_is_refused() {
    let e = Env::default();
    let update_in_queue_period: u64 = nondet();
    cvlr_assume!(
        !(MIN_UPDATE_IN_QUEUE_SECONDS..=MAX_UPDATE_IN_QUEUE_SECONDS)
            .contains(&update_in_queue_period)
    );

    cvlr_assert!(
        construct(&e, &nondet_roles(&e), sound_params(update_in_queue_period))
            == Err(MCError::InvalidMarketConfigOrUpdate)
    );
}

/// **A successful constructor stores the four roles and six parameters it was handed, and the status ownership
/// implies**: an owned market opens `Frozen`, an unowned one `Active`.
#[rule]
pub fn the_constructor_stores_exactly_the_parameters_it_was_given() {
    let e = Env::default();
    let roles = nondet_roles(&e);
    let params = nondet_sound_params();

    cvlr_assume!(construct(&e, &roles, params.clone()).is_ok());

    cvlr_assert!(storage::get_admin(&e) == roles[0]);
    cvlr_assert!(storage::get_oracle(&e) == roles[1]);
    cvlr_assert!(storage::get_insurance_fund(&e) == roles[2]);
    cvlr_assert!(storage::get_deployer(&e) == roles[3]);
    cvlr_assert!(storage::get_max_positions(&e) == params.max_positions);
    cvlr_assert!(storage::get_insolvency_ltv_bps(&e) == params.insolvency_ltv_bps);
    cvlr_assert!(storage::get_min_collateral_value_cents(&e) == params.min_collateral_value_cents);
    cvlr_assert!(storage::get_bad_debt_lock_d(&e) == params.bad_debt_lock_d);
    cvlr_assert!(storage::get_update_in_queue_period(&e) == params.update_in_queue_period);
    cvlr_assert!(storage::get_is_owned(&e) == params.is_owned);
    let status = if params.is_owned { MarketStatus::Frozen } else { MarketStatus::Active };
    cvlr_assert!(storage::get_market_status(&e) as u32 == status as u32);
}

/// **A successful construction at `sound_params` neither adds a pool nor queues a change**: whatever the pool
/// list and the market update queue held before, they hold after.
#[rule]
pub fn constructing_a_market_neither_adds_a_pool_nor_queues_a_change() {
    let e = Env::default();
    // Raw stored bits, not decoded objects: two decodes of one entry need not compare equal here.
    let raw = |e: &Env, key: &storage::DataKey, persistent: bool| {
        let read: Option<soroban_sdk::Val> = if persistent {
            e.storage().persistent().get(key)
        } else {
            e.storage().instance().get(key)
        };
        read.map(|v| v.get_payload())
    };
    let pools_before = raw(&e, &storage::DataKey::AllPools, true);
    let queued_before = raw(&e, &storage::DataKey::MarketConfigUpdate, false);
    let pool_count = storage::get_all_pools(&e).len();

    cvlr_assume!(construct(&e, &nondet_roles(&e), sound_params(nondet())).is_ok());

    cvlr_assert!(raw(&e, &storage::DataKey::AllPools, true) == pools_before);
    cvlr_assert!(storage::get_all_pools(&e).len() == pool_count);
    cvlr_assert!(raw(&e, &storage::DataKey::MarketConfigUpdate, false) == queued_before);
}

/// **A successful admin hand-over installs the successor and leaves the oracle, insurance fund, deployer and
/// queue period as constructed.** None of the four has a setter outside the constructor.
#[rule]
pub fn an_admin_handover_never_moves_the_immutable_roles() {
    let e = Env::default();
    let roles = nondet_roles(&e);
    let params = sound_params(nondet());
    cvlr_assume!(construct(&e, &roles, params.clone()).is_ok());

    let successor = nondet_address(&e);
    cvlr_assume!(MarketContract::propose_new_admin(e.clone(), successor.clone()).is_ok());
    cvlr_assume!(MarketContract::accept_proposed_admin(e.clone()).is_ok());

    cvlr_assert!(storage::get_admin(&e) == successor);
    cvlr_assert!(storage::get_oracle(&e) == roles[1]);
    cvlr_assert!(storage::get_insurance_fund(&e) == roles[2]);
    cvlr_assert!(storage::get_deployer(&e) == roles[3]);
    cvlr_assert!(storage::get_update_in_queue_period(&e) == params.update_in_queue_period);
}

/// Reachability: a constructed market at the shortest timelock, so
/// `the_queue_period_is_stored_verbatim_inside_its_bounds` is not vacuous.
#[rule]
pub fn a_market_at_the_shortest_timelock_is_reachable() {
    let e = Env::default();
    let update_in_queue_period: u64 = nondet();

    cvlr_assume!(construct(&e, &nondet_roles(&e), sound_params(update_in_queue_period)).is_ok());

    cvlr_satisfy!(storage::get_update_in_queue_period(&e) == MIN_UPDATE_IN_QUEUE_SECONDS);
}
