//! Native twins of the lifecycle rules (`lifecycle_rules.rs`): code replacement, construction and the
//! admin hand-over. `upgrade` fails with one host code for a missing signature and for an unknown hash,
//! so its twins discriminate by which signer is present, not by the error code.
#![cfg(test)]

use market::{
    constants::{
        DEFAULT_BAD_DEBT_LOCK_D, DEFAULT_INSOLVENCY_LTV_BPS,
        DEFAULT_UPDATE_POOL_CONFIG_IN_QUEUE_SECONDS, MAX_BAD_DEBT_LOCK_D,
        MAX_COLLATERAL_VALUE_CENTS, MAX_INSOLVENCY_LTV_BPS, MAX_RESERVES,
        MAX_UPDATE_IN_QUEUE_SECONDS, MIN_INSOLVENCY_LTV_BPS, MIN_UPDATE_IN_QUEUE_SECONDS,
    },
    contract::{MarketClient, MarketContract, MarketContractClient},
    error::MCError,
    pool::PoolConfig,
    storage::{MarketInitParams, MarketStatus},
};
use soroban_sdk::{
    Address, BytesN, Env, IntoVal, InvokeError, String,
    testutils::{Address as _, Ledger, MockAuth, MockAuthInvoke},
};

use crate::{get_default_env, register_random_sac};

mod market_wasm {
    use soroban_sdk::contractimport;

    contractimport!(file = "../wasms/market.wasm");
}

/// A parameter set inside every bound `verify_market_params` enforces.
fn sound_params() -> MarketInitParams {
    MarketInitParams {
        max_positions: MAX_RESERVES,
        min_collateral_value_cents: 0,
        insolvency_ltv_bps: DEFAULT_INSOLVENCY_LTV_BPS,
        update_in_queue_period: DEFAULT_UPDATE_POOL_CONFIG_IN_QUEUE_SECONDS,
        is_owned: true,
        bad_debt_lock_d: DEFAULT_BAD_DEBT_LOCK_D,
    }
}

struct Deployed<'a> {
    id: Address,
    client: MarketClient<'a>,
    admin: Address,
    oracle: Address,
    insurance_fund: Address,
    deployer: Address,
}

fn deploy(e: &Env, params: MarketInitParams) -> Deployed<'static> {
    let (admin, oracle, insurance_fund, deployer) =
        (Address::generate(e), Address::generate(e), Address::generate(e), Address::generate(e));
    let id = e.register(
        MarketContract,
        (
            String::from_str(e, "lifecycle"),
            admin.clone(),
            oracle.clone(),
            insurance_fund.clone(),
            deployer.clone(),
            params,
        ),
    );
    let client = MarketClient::new(e, &id);
    Deployed { id, client, admin, oracle, insurance_fund, deployer }
}

/// Calls the constructor directly. Every refusal returns before the first storage write, so no
/// contract context is needed and the `MCError` is readable instead of a panic.
fn construct_only(e: &Env, params: MarketInitParams) -> Result<(), MCError> {
    MarketContract::__constructor(
        e.clone(),
        String::from_str(e, "lifecycle"),
        Address::generate(e),
        Address::generate(e),
        Address::generate(e),
        Address::generate(e),
        params,
    )
}

/// **Replacing the market's code needs both the deployer and the admin.**
#[test]
fn prop_a_code_replacement_needs_the_deployer_and_the_admin() {
    let e = get_default_env();
    let market = deploy(&e, sound_params());
    let hash: BytesN<32> = e.deployer().upload_contract_wasm(market_wasm::WASM);

    e.mock_auths(&[]);
    assert_eq!(
        market.client.try_update_market_status(&(MarketStatus::Frozen as u32)),
        Err(Err(InvokeError::Abort)),
        "the auth manager was not enforcing, so no refusal below proves anything"
    );
    assert!(
        market.client.try_upgrade(&hash).is_err(),
        "an unauthorized caller replaced the contract code"
    );

    let admin_invoke = MockAuthInvoke {
        contract: &market.id,
        fn_name: "upgrade",
        args: (hash.clone(),).into_val(&e),
        sub_invokes: &[],
    };
    assert!(
        market
            .client
            .mock_auths(&[MockAuth { address: &market.admin, invoke: &admin_invoke }])
            .try_upgrade(&hash)
            .is_err(),
        "the admin's signature alone replaced the contract code"
    );

    let deployer_invoke = MockAuthInvoke {
        contract: &market.id,
        fn_name: "upgrade",
        args: (hash.clone(),).into_val(&e),
        sub_invokes: &[],
    };
    assert!(
        market
            .client
            .mock_auths(&[MockAuth { address: &market.deployer, invoke: &deployer_invoke }])
            .try_upgrade(&hash)
            .is_err(),
        "the deployer's signature alone replaced the contract code"
    );

    market
        .client
        .mock_auths(&[
            MockAuth { address: &market.deployer, invoke: &deployer_invoke },
            MockAuth { address: &market.admin, invoke: &admin_invoke },
        ])
        .upgrade(&hash);
}

/// An unknown wasm hash under full authorization fails with the same code as a missing signature, so
/// the upgrade twin above discriminates by signer.
#[test]
fn an_upgrade_error_code_does_not_name_its_cause() {
    let e = get_default_env();
    let market = deploy(&e, sound_params());
    let real: BytesN<32> = e.deployer().upload_contract_wasm(market_wasm::WASM);
    let unknown = BytesN::from_array(&e, &[9u8; 32]);

    let refused_hash = market.client.try_upgrade(&unknown);
    e.mock_auths(&[]);
    let refused_auth = market.client.try_upgrade(&real);

    assert!(refused_hash.is_err() && refused_auth.is_err());
    assert_eq!(
        refused_hash, refused_auth,
        "the two causes are distinguishable by code after all, so this twin is stale"
    );
}

/// A position count, insolvency LTV, collateral value or bad-debt lock past its range is refused before the
/// first storage write. The queue period and a negative collateral value have twins of their own.
#[test]
fn prop_a_market_parameter_outside_its_bounds_is_refused() {
    let e = get_default_env();
    let out_of_range = [
        MarketInitParams { max_positions: 0, ..sound_params() },
        MarketInitParams { max_positions: 1, ..sound_params() },
        MarketInitParams { max_positions: MAX_RESERVES + 1, ..sound_params() },
        MarketInitParams { max_positions: u32::MAX, ..sound_params() },
        MarketInitParams { insolvency_ltv_bps: MIN_INSOLVENCY_LTV_BPS - 1, ..sound_params() },
        MarketInitParams { insolvency_ltv_bps: MAX_INSOLVENCY_LTV_BPS + 1, ..sound_params() },
        MarketInitParams {
            min_collateral_value_cents: MAX_COLLATERAL_VALUE_CENTS + 1,
            ..sound_params()
        },
        MarketInitParams { bad_debt_lock_d: MAX_BAD_DEBT_LOCK_D + 1, ..sound_params() },
        MarketInitParams { bad_debt_lock_d: u64::MAX, ..sound_params() },
    ];

    for params in out_of_range {
        assert_eq!(
            construct_only(&e, params.clone()),
            Err(MCError::InvalidMarketConfigOrUpdate),
            "the constructor accepted {params:?}"
        );
    }
}

/// A negative minimum collateral value is refused as `InvalidInputAmount`, a code the range check does not
/// use.
#[test]
fn prop_a_negative_minimum_collateral_value_is_refused_as_a_bad_amount() {
    let e = get_default_env();

    for min_collateral_value_cents in [-1, -10_000, i128::MIN] {
        assert_eq!(
            construct_only(&e, MarketInitParams { min_collateral_value_cents, ..sound_params() }),
            Err(MCError::InvalidInputAmount),
            "a negative minimum collateral value was refused by the wrong branch"
        );
    }
    assert_eq!(
        construct_only(
            &e,
            MarketInitParams {
                min_collateral_value_cents: MAX_COLLATERAL_VALUE_CENTS + 1,
                ..sound_params()
            }
        ),
        Err(MCError::InvalidMarketConfigOrUpdate),
        "both branches answer with the same code, so the one above proves nothing"
    );
}

/// **A sound parameter set is still accepted, at every boundary.** This keeps the refusals above from
/// passing a validator that refuses everything.
#[test]
fn prop_a_sound_parameter_set_is_still_accepted() {
    let e = get_default_env();
    let accepted = [
        MarketInitParams { is_owned: false, ..sound_params() },
        MarketInitParams { max_positions: 2, ..sound_params() },
        MarketInitParams { max_positions: MAX_RESERVES, ..sound_params() },
        MarketInitParams { insolvency_ltv_bps: MIN_INSOLVENCY_LTV_BPS, ..sound_params() },
        MarketInitParams { insolvency_ltv_bps: MAX_INSOLVENCY_LTV_BPS, ..sound_params() },
        MarketInitParams { min_collateral_value_cents: 0, ..sound_params() },
        MarketInitParams {
            min_collateral_value_cents: MAX_COLLATERAL_VALUE_CENTS,
            ..sound_params()
        },
        MarketInitParams { bad_debt_lock_d: 0, ..sound_params() },
        MarketInitParams { bad_debt_lock_d: MAX_BAD_DEBT_LOCK_D, ..sound_params() },
        MarketInitParams { update_in_queue_period: MIN_UPDATE_IN_QUEUE_SECONDS, ..sound_params() },
        MarketInitParams { update_in_queue_period: MAX_UPDATE_IN_QUEUE_SECONDS, ..sound_params() },
    ];

    for params in accepted {
        let state = deploy(&e, params.clone()).client.get_global_state();
        assert_eq!(state.max_positions, params.max_positions);
        assert_eq!(state.insolvency_ltv_bps, params.insolvency_ltv_bps);
        assert_eq!(state.bad_debt_lock_d, params.bad_debt_lock_d);
    }
}

/// **A queue period inside its bounds is stored verbatim**, at either bound and at the default.
#[test]
fn prop_the_queue_period_is_stored_verbatim_inside_its_bounds() {
    let e = get_default_env();

    for update_in_queue_period in [
        MIN_UPDATE_IN_QUEUE_SECONDS,
        DEFAULT_UPDATE_POOL_CONFIG_IN_QUEUE_SECONDS,
        MAX_UPDATE_IN_QUEUE_SECONDS,
    ] {
        let market = deploy(&e, MarketInitParams { update_in_queue_period, ..sound_params() });
        assert_eq!(
            market.client.get_global_state().update_in_queue_period,
            update_in_queue_period,
            "the constructor rewrote the queue period"
        );
    }
}

/// **A queue period outside its bounds is refused.**
#[test]
fn prop_a_queue_period_outside_its_bounds_is_refused() {
    let e = get_default_env();

    for update_in_queue_period in
        [0, 1, MIN_UPDATE_IN_QUEUE_SECONDS - 1, MAX_UPDATE_IN_QUEUE_SECONDS + 1, u64::MAX]
    {
        assert_eq!(
            construct_only(&e, MarketInitParams { update_in_queue_period, ..sound_params() }),
            Err(MCError::InvalidMarketConfigOrUpdate),
            "a queue period of {update_in_queue_period}s was accepted"
        );
    }
}

/// The scale gate answers with its own code, before anything is stored.
#[test]
fn a_feed_scaled_beyond_38_decimals_is_refused_at_construction() {
    let e = get_default_env();
    let oracle = e.register(crate::initialize::OverScaledOracle, ());

    let outcome = MarketContract::__constructor(
        e.clone(),
        String::from_str(&e, "lifecycle"),
        Address::generate(&e),
        oracle,
        Address::generate(&e),
        Address::generate(&e),
        sound_params(),
    );
    assert_eq!(outcome, Err(MCError::OracleUnusableAtConstruction));
}

/// The constructor stores the roles and parameters it was handed, and the status ownership implies.
#[test]
fn prop_the_constructor_stores_exactly_the_parameters_it_was_given() {
    let e = get_default_env();
    for is_owned in [true, false] {
        let params = MarketInitParams {
            max_positions: 7,
            min_collateral_value_cents: 1_234,
            insolvency_ltv_bps: 9_777,
            update_in_queue_period: 4_321,
            is_owned,
            bad_debt_lock_d: 99,
        };
        let market = deploy(&e, params.clone());

        let state = market.client.get_global_state();
        assert_eq!(state.admin, market.admin);
        assert_eq!(state.oracle, market.oracle);
        assert_eq!(state.insurance_fund, market.insurance_fund);
        assert_eq!(state.deployer, market.deployer);
        assert_eq!(state.max_positions, params.max_positions);
        assert_eq!(state.min_collateral_value_cents, params.min_collateral_value_cents);
        assert_eq!(state.insolvency_ltv_bps, params.insolvency_ltv_bps);
        assert_eq!(state.update_in_queue_period, params.update_in_queue_period);
        assert_eq!(state.bad_debt_lock_d, params.bad_debt_lock_d);
        assert_eq!(state.is_owned, params.is_owned);
        // The status is the one value the deployer does not choose: an owned market opens frozen.
        let status = if is_owned { MarketStatus::Frozen } else { MarketStatus::Active };
        assert_eq!(state.status, status as u32, "owned: {is_owned}");
    }
}

/// **A new market lists no pool and has no market update queued**; both getters can report the opposite.
#[test]
fn prop_constructing_a_market_neither_adds_a_pool_nor_queues_a_change() {
    let e = get_default_env();
    let market = deploy(&e, sound_params());

    assert_eq!(market.client.get_all_pools().len(), 0);
    assert_eq!(
        market.client.try_get_market_queued_in_update(),
        Err(Ok(MCError::MarketDoesNotHaveQueuedInConfigUpdate))
    );

    market.client.update_market_status(&(MarketStatus::Active as u32));
    let token = register_random_sac(&e);
    market.client.queue_in_pool_set(&token, &PoolConfig::default());
    market.client.queue_in_market_update(&3, &1, &DEFAULT_BAD_DEBT_LOCK_D);
    e.ledger().with_mut(|li| li.timestamp += DEFAULT_UPDATE_POOL_CONFIG_IN_QUEUE_SECONDS);
    market.client.apply_pool_set(&token);
    assert_eq!(
        market.client.get_all_pools().len(),
        1,
        "the pool list cannot report a pool at all, so reading it empty proves nothing"
    );
    assert!(
        market.client.try_get_market_queued_in_update().is_ok(),
        "the queue getter cannot report a queued update, so reading it empty proves nothing"
    );
}

/// **An admin hand-over moves the admin key**, not the oracle, the insurance fund, the deployer or the queue
/// period.
#[test]
fn prop_an_admin_handover_never_moves_the_immutable_roles() {
    let e = get_default_env();
    let market = deploy(&e, sound_params());
    let full = MarketContractClient::new(&e, &market.id);
    let successor = Address::generate(&e);

    full.propose_new_admin(&successor);
    full.accept_proposed_admin();

    let state = market.client.get_global_state();
    assert_eq!(state.admin, successor, "the hand-over did not happen, so nothing is being tested");
    assert_eq!(state.oracle, market.oracle);
    assert_eq!(state.insurance_fund, market.insurance_fund);
    assert_eq!(state.deployer, market.deployer);
    assert_eq!(
        state.update_in_queue_period,
        sound_params().update_in_queue_period,
        "the hand-over moved the timelock the constructor fixed"
    );
}
