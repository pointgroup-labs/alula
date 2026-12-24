//! Native twins of the `certora-modular` build's admin, fee and view rules, witnesses and summary facts
//! (`modular_admin_rules.rs`). Natively the summarized functions are the originals, so each twin
//! runs the code its rule is about.
#![cfg(test)]

use market::{
    accrual::AccrualModel,
    constants::{
        BPS_FACTOR, DEFAULT_BAD_DEBT_LOCK_D, DEFAULT_MAX_POSITIONS, MAX_TOKEN_DECIMALS,
        MAX_UPDATE_IN_QUEUE_SECONDS, MIN_UPDATE_IN_QUEUE_SECONDS, POOL_STATUS_ALL_ENABLED,
    },
    contract::{MarketClient, MarketContractClient},
    error::MCError,
    interest_rate::{APY_SATURATING_APR_BPS, apy_bps},
    obligation::ObligationKey,
    pool::{Pool, PoolConfig, PoolFeeConfig, PoolStatus},
    processors::process_initialize_pool,
    storage::{self, QueuedPoolSet},
};
use soroban_sdk::{
    Address, BytesN, Env, IntoVal, TryFromVal, Val, map,
    testutils::{
        Address as _, Ledger as _,
        storage::{Instance as _, Persistent as _, Temporary as _},
    },
    token::TokenClient,
};

use crate::{
    DEFAULT_COLLATERAL_AMOUNT, DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture,
    certora_props_pool_accounting::{
        accrued_now, accrued_once_at_the_outgoing_curve, with_another_take_rate,
    },
    get_default_env, register_random_sac, setup_market_client,
};

const NOW: u64 = 1_000_000_000;

fn configs(e: &Env) -> [PoolConfig; 3] {
    let beneficiary = Address::generate(e);
    [
        PoolConfig::default(),
        PoolConfig { status: PoolStatus { flags: 0 }, ..Default::default() },
        PoolConfig {
            status: PoolStatus { flags: u32::MAX },
            fee_config: PoolFeeConfig {
                borrow_fee_bps: 7,
                take_rate_beneficiaries: Some(map![e, (beneficiary.clone(), 10_000u32)]),
                ..Default::default()
            },
            ..Default::default()
        },
    ]
}

fn held(e: &Env, pool_address: &Address) -> Option<(PoolConfig, u64)> {
    storage::get_queued_pool_set(e, pool_address)
        .map(|set| (set.new_config, set.queued_in_timestamp))
}

#[test]
fn prop_reading_a_queued_pool_set_leaves_its_entry_as_it_was() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    e.as_contract(&client.address, || {
        let (empty, full) = (Address::generate(&e), Address::generate(&e));
        storage::queue_in_pool_set(&e, &full, &configs(&e)[2]).unwrap();
        for address in [&empty, &full] {
            let first = held(&e, address);
            assert_eq!(held(&e, address), first);
        }
        assert!(held(&e, &full).is_some() && held(&e, &empty).is_none());
    });
}

#[test]
fn prop_queueing_a_pool_set_succeeds_exactly_into_an_empty_slot() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    e.ledger().with_mut(|li| li.timestamp = NOW);
    e.as_contract(&client.address, || {
        let (address, other) = (Address::generate(&e), Address::generate(&e));
        storage::queue_in_pool_set(&e, &other, &configs(&e)[1]).unwrap();
        let other_before = held(&e, &other);
        for config in configs(&e) {
            let before = held(&e, &address);
            let outcome = storage::queue_in_pool_set(&e, &address, &config);
            if before.is_some() {
                assert_eq!(outcome, Err(MCError::PoolAlreadyContainsQueuedPoolSet));
                assert_eq!(held(&e, &address), before);
            } else {
                assert_eq!(outcome, Ok(()));
                assert_eq!(held(&e, &address), Some((config, NOW)));
            }
            assert_eq!(held(&e, &other), other_before);
        }
    });
}

#[test]
fn prop_a_queued_pool_set_reads_back_as_the_config_at_the_ledger_time() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    e.as_contract(&client.address, || {
        for (i, config) in configs(&e).into_iter().enumerate() {
            e.ledger().with_mut(|li| li.timestamp = NOW + i as u64);
            let address = Address::generate(&e);
            storage::queue_in_pool_set(&e, &address, &config).unwrap();
            assert_eq!(held(&e, &address), Some((config, NOW + i as u64)));
        }
    });
}

#[test]
fn prop_a_patch_rewrites_the_queued_config_and_keeps_its_stamp() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    e.ledger().with_mut(|li| li.timestamp = NOW);
    e.as_contract(&client.address, || {
        let (address, other) = (Address::generate(&e), Address::generate(&e));
        storage::queue_in_pool_set(&e, &other, &configs(&e)[0]).unwrap();
        let other_before = held(&e, &other);
        for flags in [0u32, 5, u32::MAX] {
            assert!(!storage::patch_queued_pool_set(&e, &address, |q| q.status.flags = flags));
            assert_eq!(held(&e, &address), None);
        }
        storage::queue_in_pool_set(&e, &address, &configs(&e)[2]).unwrap();
        e.ledger().with_mut(|li| li.timestamp = NOW + 10);
        for flags in [0u32, 5, u32::MAX] {
            let (mut expected, stamp) = held(&e, &address).unwrap();
            expected.status.flags = flags;
            assert!(storage::patch_queued_pool_set(&e, &address, |q| q.status.flags = flags));
            assert_eq!(held(&e, &address), Some((expected, stamp)));
            assert_eq!(stamp, NOW);
        }
        assert_eq!(held(&e, &other), other_before);
    });
}

#[test]
fn prop_a_fee_map_patch_rewrites_only_that_map_and_keeps_the_stamp() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    e.ledger().with_mut(|li| li.timestamp = NOW);
    e.as_contract(&client.address, || {
        let address = Address::generate(&e);
        storage::queue_in_pool_set(&e, &address, &configs(&e)[2]).unwrap();
        for take_rate in [true, false] {
            for incoming in [None, Some(map![&e, (Address::generate(&e), 10_000u32)])] {
                let (mut expected, stamp) = held(&e, &address).unwrap();
                let carried = incoming.clone();
                assert!(storage::patch_queued_pool_set(&e, &address, |q| {
                    if take_rate {
                        q.fee_config.take_rate_beneficiaries = carried;
                    } else {
                        q.fee_config.operation_fee_beneficiaries = carried;
                    }
                }));
                if take_rate {
                    expected.fee_config.take_rate_beneficiaries = incoming;
                } else {
                    expected.fee_config.operation_fee_beneficiaries = incoming;
                }
                assert_eq!(held(&e, &address), Some((expected, stamp)));
            }
        }
    });
}

#[test]
fn prop_the_default_config_queued_reads_back_with_its_status_at_the_ledger_time() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    e.ledger().with_mut(|li| li.timestamp = NOW);
    e.as_contract(&client.address, || {
        let address = Address::generate(&e);
        storage::queue_in_pool_set(&e, &address, &PoolConfig::default()).unwrap();
        let flags = PoolConfig::default().status.flags;
        assert!(matches!(held(&e, &address), Some((c, t)) if c.status.flags == flags && t == NOW));
    });
}

#[test]
fn prop_a_stored_set_of_the_admin_shape_reads_back_with_its_status_and_stamp() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    e.as_contract(&client.address, || {
        for (flags, stamp) in [(0u32, 0u64), (5, NOW), (u32::MAX, u64::MAX)] {
            let mut config = PoolConfig { status: PoolStatus { flags }, ..Default::default() };
            config.fee_config.borrow_fee_bps = flags;
            config.health_config.open_ltv_bps = stamp as i128;
            let address = Address::generate(&e);
            let set = QueuedPoolSet { new_config: config, queued_in_timestamp: stamp };
            e.storage().persistent().set(&storage::DataKey::QueuedPoolSet(address.clone()), &set);
            assert!(
                matches!(held(&e, &address), Some((c, t)) if c.status.flags == flags && t == stamp)
            );
        }
    });
}

#[test]
fn prop_a_status_patch_of_the_queued_default_config_reads_back_with_the_flags_and_the_stamp() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    e.as_contract(&client.address, || {
        for (i, flags) in [0u32, 5, u32::MAX].into_iter().enumerate() {
            e.ledger().with_mut(|li| li.timestamp = NOW + i as u64);
            let address = Address::generate(&e);
            storage::queue_in_pool_set(&e, &address, &PoolConfig::default()).unwrap();
            assert!(storage::patch_queued_pool_set(&e, &address, |q| q.status.flags = flags));
            assert!(matches!(
                held(&e, &address),
                Some((c, t)) if c.status.flags == flags && t == NOW + i as u64
            ));
        }
    });
}

#[test]
fn prop_a_queued_pool_set_reads_back_stamped_with_the_ledger_time() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    e.as_contract(&client.address, || {
        for (i, config) in configs(&e).into_iter().enumerate() {
            e.ledger().with_mut(|li| li.timestamp = NOW + i as u64);
            let address = Address::generate(&e);
            storage::queue_in_pool_set(&e, &address, &config).unwrap();
            assert!(matches!(held(&e, &address), Some((_, t)) if t == NOW + i as u64));
        }
    });
}

/// Sets of `admin_gate_rules::nondet_queued_config`'s shape: status, borrow fee and open LTV varied.
fn admin_shaped_configs() -> [PoolConfig; 3] {
    [(POOL_STATUS_ALL_ENABLED, 0, 7_500), (0, 7, 0), (u32::MAX, u32::MAX, i128::MAX)].map(
        |(flags, fee, ltv)| {
            let mut config = PoolConfig { status: PoolStatus { flags }, ..Default::default() };
            config.fee_config.borrow_fee_bps = fee;
            config.health_config.open_ltv_bps = ltv;
            config
        },
    )
}

/// A set of the admin shape queued into an empty slot reads back as itself at the ledger time; backs
/// every `modular_admin_rules::a_queued_set_of_the_admin_shape_reads_back_*` rule.
fn a_queued_set_of_the_admin_shape_reads_back() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    e.as_contract(&client.address, || {
        for (i, config) in admin_shaped_configs().into_iter().enumerate() {
            e.ledger().with_mut(|li| li.timestamp = NOW + i as u64);
            let address = Address::generate(&e);
            storage::queue_in_pool_set(&e, &address, &config).unwrap();
            assert_eq!(held(&e, &address), Some((config, NOW + i as u64)));
        }
    });
}

#[test]
fn prop_a_queued_set_of_the_admin_shape_reads_back_stamped_with_the_ledger_time() {
    a_queued_set_of_the_admin_shape_reads_back();
}

#[test]
fn prop_a_queued_set_of_the_admin_shape_reads_back_its_base_rate_and_first_kink() {
    a_queued_set_of_the_admin_shape_reads_back();
}

#[test]
fn prop_a_queued_set_of_the_admin_shape_reads_back_its_second_kink_and_cap() {
    a_queued_set_of_the_admin_shape_reads_back();
}

#[test]
fn prop_a_queued_set_of_the_admin_shape_reads_back_its_health_limits() {
    a_queued_set_of_the_admin_shape_reads_back();
}

#[test]
fn prop_a_queued_set_of_the_admin_shape_reads_back_its_ltv_and_liquidation_terms() {
    a_queued_set_of_the_admin_shape_reads_back();
}

#[test]
fn prop_a_queued_set_of_the_admin_shape_reads_back_its_fee_rates() {
    a_queued_set_of_the_admin_shape_reads_back();
}

#[test]
fn prop_a_queued_set_of_the_admin_shape_reads_back_its_fee_maps() {
    a_queued_set_of_the_admin_shape_reads_back();
}

#[test]
fn prop_a_queued_set_of_the_admin_shape_reads_back_its_status_and_targets() {
    a_queued_set_of_the_admin_shape_reads_back();
}

/// `modular_admin_rules::a_read_back_of_a_stored_set_of_the_admin_shape_is_reachable`
#[test]
fn witness_a_read_back_of_a_stored_set_of_the_admin_shape_is_reachable() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    e.as_contract(&client.address, || {
        let address = Address::generate(&e);
        let set = QueuedPoolSet { new_config: PoolConfig::default(), queued_in_timestamp: NOW };
        e.storage().persistent().set(&storage::DataKey::QueuedPoolSet(address.clone()), &set);
        assert!(held(&e, &address).is_some());
    });
}

/// `modular_admin_rules::a_read_back_of_a_queued_set_of_the_admin_shape_is_reachable`
#[test]
fn witness_a_read_back_of_a_queued_set_of_the_admin_shape_is_reachable() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    e.as_contract(&client.address, || {
        let address = Address::generate(&e);
        assert!(storage::queue_in_pool_set(&e, &address, &PoolConfig::default()).is_ok());
        assert!(held(&e, &address).is_some());
    });
}

/// `modular_admin_rules::a_read_back_of_a_freshly_queued_set_is_reachable`
#[test]
fn witness_a_read_back_of_a_freshly_queued_set_is_reachable() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    e.as_contract(&client.address, || {
        let address = Address::generate(&e);
        assert!(storage::queue_in_pool_set(&e, &address, &PoolConfig::default()).is_ok());
        assert!(held(&e, &address).is_some());
    });
}

/// `modular_admin_rules::a_patch_of_an_empty_slot_is_reachable`
#[test]
fn witness_a_patch_of_an_empty_slot_is_reachable() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    e.as_contract(&client.address, || {
        let (address, other) = (Address::generate(&e), Address::generate(&e));
        storage::queue_in_pool_set(&e, &other, &configs(&e)[2]).unwrap();
        let other_before = held(&e, &other);
        assert!(!e.storage().persistent().has(&storage::DataKey::QueuedPoolSet(address.clone())));
        assert!(!storage::patch_queued_pool_set(&e, &address, |q| q.status.flags = 5));
        assert_eq!(held(&e, &other), other_before);
    });
}

#[test]
fn prop_removing_a_queued_pool_set_empties_its_slot_or_refuses_an_empty_one() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    e.as_contract(&client.address, || {
        let (address, other) = (Address::generate(&e), Address::generate(&e));
        storage::queue_in_pool_set(&e, &other, &configs(&e)[2]).unwrap();
        let other_before = held(&e, &other);
        assert_eq!(
            storage::remove_queued_pool_set(&e, &address),
            Err(MCError::PoolDoesNotHaveQueuedPoolSet)
        );
        storage::queue_in_pool_set(&e, &address, &configs(&e)[0]).unwrap();
        assert_eq!(storage::remove_queued_pool_set(&e, &address), Ok(()));
        assert_eq!(held(&e, &address), None);
        assert_eq!(held(&e, &other), other_before);
    });
}

#[test]
fn prop_creating_a_pool_writes_the_created_pool_and_lists_it_or_refuses_an_existing_one() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    e.ledger().with_mut(|li| li.timestamp = NOW);
    let token = register_random_sac(&e);
    e.as_contract(&client.address, || {
        let config = configs(&e)[2].clone();
        let listed = storage::get_all_pools(&e);
        assert_eq!(process_initialize_pool(&e, &token, &config), Ok(token.clone()));
        let pool = Pool::try_get(&e, &token).unwrap();
        let token_client = TokenClient::new(&e, &token);
        assert_eq!(pool.name, token_client.name());
        assert_eq!(pool.token_symbol, token_client.symbol());
        assert_eq!(pool.token_decimals, token_client.decimals());
        assert_eq!(
            (pool.pool_address.clone(), pool.token_address.clone()),
            (token.clone(), token.clone())
        );
        assert_eq!(pool.config, config);
        assert_eq!(
            (pool.total_available, pool.total_borrowed, pool.total_j_tokens, pool.total_d_tokens),
            (0, 0, 0, 0)
        );
        assert_eq!(
            (pool.total_collateral, pool.operation_fees_sum, pool.take_rate_fees_sum),
            (0, 0, 0)
        );
        assert_eq!((pool.borrow_apr_bps, pool.supply_apr_bps), (0, 0));
        assert_eq!(pool.last_accrual_timestamp, NOW);
        assert_eq!(pool.interest_rate_modifier_bps, BPS_FACTOR);
        assert_eq!((pool.farm_supply.clone(), pool.farm_debt.clone()), (None, None));
        assert_eq!((pool.bad_debt_lock_d, pool.bad_debt_request_count), (0, 0));
        let mut grown = listed;
        grown.push_back(token.clone());
        assert_eq!(storage::get_all_pools(&e), grown);

        let before = storage::get_all_pools(&e);
        assert_eq!(
            process_initialize_pool(&e, &token, &PoolConfig::default()),
            Err(MCError::InvalidInitialization)
        );
        assert_eq!(Pool::try_get(&e, &token).unwrap(), pool);
        assert_eq!(storage::get_all_pools(&e), before);
    });

    let wide = e.register(crate::initialize::ScaledToken, (MAX_TOKEN_DECIMALS + 1,));
    e.as_contract(&client.address, || {
        let before = storage::get_all_pools(&e);
        assert_eq!(
            process_initialize_pool(&e, &wide, &PoolConfig::default()),
            Err(MCError::TokenDecimalsUnsupported)
        );
        assert!(Pool::try_get(&e, &wide).is_err());
        assert_eq!(storage::get_all_pools(&e), before);
    });
}

#[test]
fn prop_creating_a_pool_refuses_a_token_past_38_decimals() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    for decimals in [7, MAX_TOKEN_DECIMALS, MAX_TOKEN_DECIMALS + 1, u32::MAX] {
        let token = e.register(crate::initialize::ScaledToken, (decimals,));
        e.as_contract(&client.address, || {
            match process_initialize_pool(&e, &token, &PoolConfig::default()) {
                Ok(_) => {
                    assert!(decimals <= MAX_TOKEN_DECIMALS, "a pool of {decimals} decimals");
                    assert_eq!(Pool::try_get(&e, &token).unwrap().token_decimals, decimals);
                }
                Err(code) => {
                    assert!(decimals > MAX_TOKEN_DECIMALS, "a token of {decimals} refused");
                    assert_eq!(code, MCError::TokenDecimalsUnsupported);
                }
            }
        });
    }
}

/// `error_branch_rules::a_pool_for_a_token_of_38_decimals_is_reachable`
#[test]
fn witness_a_pool_for_a_token_of_38_decimals_is_reachable() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    let token = e.register(crate::initialize::ScaledToken, (MAX_TOKEN_DECIMALS,));
    e.as_contract(&client.address, || {
        assert!(!storage::pool_exists(&e, &token));
        assert!(process_initialize_pool(&e, &token, &PoolConfig::default()).is_ok());
        assert_eq!(Pool::try_get(&e, &token).unwrap().token_decimals, MAX_TOKEN_DECIMALS);
    });
}

/// Configs the check accepts and one it refuses, their fee maps of at most one entry.
fn checked_configs(e: &Env) -> Vec<PoolConfig> {
    let mut checked = configs(e).to_vec();
    let mut refused = PoolConfig::default();
    refused.fee_config.borrow_fee_bps = BPS_FACTOR as u32;
    checked.push(refused);
    checked
}

#[test]
fn prop_the_pool_config_check_answers_ok_or_its_refusal() {
    let e = get_default_env();
    let mut refusals = 0;
    for config in checked_configs(&e) {
        for current in [None, Some(PoolConfig::default())] {
            let outcome = config.validate(current);
            assert!(matches!(outcome, Ok(()) | Err(MCError::InvalidLoanPoolConfig)));
            refusals += outcome.is_err() as u32;
        }
    }
    assert!(refusals > 0);
}

#[test]
fn prop_the_pool_config_check_writes_nothing() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    let unqueued = Address::generate(&e);
    let rest = || e.as_contract(&client.address, || the_rest_of_storage(&e, &unqueued));
    e.as_contract(&client.address, || {
        storage::queue_in_pool_set(&e, &Address::generate(&e), &PoolConfig::default()).unwrap();
    });
    let before = rest();
    e.as_contract(&client.address, || {
        for config in checked_configs(&e) {
            let _ = config.validate(Some(PoolConfig::default()));
        }
    });
    assert_eq!(rest(), before);
}

#[test]
fn prop_the_pool_config_check_refuses_fee_shares_short_of_the_whole() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    let (first, second) = (Address::generate(&e), Address::generate(&e));
    let mut short = vec![soroban_sdk::Map::new(&e)];
    for share in [0u32, 1, 9_999, 10_001, u32::MAX] {
        short.push(map![&e, (first.clone(), share)]);
    }
    // (u32::MAX, 10_001) wraps to exactly 10 000: refused only because the sum is checked.
    for (a, b) in [
        (0u32, 0u32),
        (5_000, 4_999),
        (5_000, 5_001),
        (10_000, 1),
        (u32::MAX, 1),
        (u32::MAX, 10_001),
    ] {
        short.push(map![&e, (first.clone(), a), (second.clone(), b)]);
    }
    let unqueued = Address::generate(&e);
    let rest = || e.as_contract(&client.address, || the_rest_of_storage(&e, &unqueued));
    e.as_contract(&client.address, || {
        storage::queue_in_pool_set(&e, &Address::generate(&e), &PoolConfig::default()).unwrap();
    });
    let before = rest();
    e.as_contract(&client.address, || {
        for config in checked_configs(&e) {
            for shares in &short {
                for take_rate in [true, false] {
                    let mut config = config.clone();
                    let fees = &mut config.fee_config;
                    if take_rate {
                        fees.take_rate_beneficiaries = Some(shares.clone());
                    } else {
                        fees.operation_fee_beneficiaries = Some(shares.clone());
                    }
                    assert_eq!(config.validate(None), Err(MCError::InvalidLoanPoolConfig));
                }
            }
        }
    });
    assert_eq!(rest(), before);
}

#[test]
fn prop_the_yields_fail_only_with_an_overflow_or_a_negative_rate_and_write_nothing() {
    let f = TestMarketFixture::new();
    let e = &f.e;
    let (mut zero_modifier_refused, mut computed) = (0, 0);
    e.as_contract(&f.contract_id, || {
        let base = Pool::try_get(e, &f.usdc_pool_address).unwrap();
        for modifier in [0i128, -1, -BPS_FACTOR, 1, BPS_FACTOR, i128::MAX] {
            for (available, borrowed) in
                [(0i128, 0i128), (1_000, 500), (i128::MAX, 1), (10, i128::MAX)]
            {
                let pool = Pool {
                    interest_rate_modifier_bps: modifier,
                    total_available: available,
                    total_borrowed: borrowed,
                    ..base.clone()
                };
                let stored = Pool::try_get(e, &f.usdc_pool_address).unwrap();
                let outcome = pool.get_apy(e);
                match outcome {
                    Ok(_) => computed += 1,
                    Err(MCError::OverOrUnderflow) => {}
                    Err(MCError::InvalidInputAmount) => {
                        assert_ne!(modifier, 0);
                        zero_modifier_refused += 1;
                    }
                    Err(other) => panic!("get_apy failed with {other:?}"),
                }
                assert_eq!(Pool::try_get(e, &f.usdc_pool_address).unwrap(), stored);
            }
        }
    });
    assert!(computed > 0, "no yields came out");
    assert!(zero_modifier_refused > 0, "no negative rate was refused");
}

/// A live pool created through the queue, returned by address (`certora_props_admin::applied_pool`).
fn applied_pool(e: &Env, client: &MarketClient, config: &PoolConfig) -> Address {
    let token = register_random_sac(e);
    client.queue_in_pool_set(&token, config);
    let delay = client.get_global_state().update_in_queue_period;
    e.ledger().with_mut(|li| li.timestamp += delay);
    client.apply_pool_set(&token);
    token
}

#[test]
fn prop_a_pool_set_queued_in_this_ledger_is_refused_early_or_as_an_overflow_over_modular() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    let pool_address = applied_pool(&e, &client, &PoolConfig::default());
    e.ledger().with_mut(|li| li.timestamp = NOW);
    let (mut early, mut overflow) = (0, 0);
    for delay in [1u64, 3_600, u64::MAX - NOW, u64::MAX - NOW + 1, u64::MAX] {
        e.as_contract(&client.address, || storage::set_update_in_queue_period(&e, delay));
        client.queue_in_pool_set(&pool_address, &PoolConfig::default());
        let expected = match NOW.checked_add(delay) {
            None => MCError::OverOrUnderflow,
            Some(_) => MCError::PoolSetIsNotYetApplicable,
        };
        let overflowed = expected == MCError::OverOrUnderflow;
        assert_eq!(client.try_apply_pool_set(&pool_address), Err(Ok(expected)), "delay {delay}");
        assert!(
            client.try_get_queued_pool_set(&pool_address).is_ok(),
            "a refused apply dropped the set"
        );
        if overflowed {
            overflow += 1;
        } else {
            early += 1;
        }
        client.cancel_pool_set(&pool_address);
    }
    assert!(early > 0 && overflow > 0, "only one refusal was reached");
}

#[test]
fn prop_a_queued_pool_set_lands_exactly_when_its_delay_has_elapsed_over_modular() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    let pool_address = applied_pool(&e, &client, &PoolConfig::default());
    e.ledger().with_mut(|li| li.timestamp = NOW);
    let (mut landed, mut early, mut overflow) = (0, 0, 0);
    for delay in [0u64, 1, 3_600, u64::MAX] {
        for stamp in [NOW, NOW - 1, NOW - 3_600, NOW + 1, 0, u64::MAX] {
            let queued = PoolConfig {
                fee_config: PoolFeeConfig { borrow_fee_bps: 5, ..Default::default() },
                ..Default::default()
            };
            e.as_contract(&client.address, || {
                storage::set_update_in_queue_period(&e, delay);
                e.storage().persistent().set(
                    &market::storage::DataKey::QueuedPoolSet(pool_address.clone()),
                    &QueuedPoolSet { new_config: queued.clone(), queued_in_timestamp: stamp },
                );
            });
            let expected = match stamp.checked_add(delay) {
                None => Err(MCError::OverOrUnderflow),
                Some(ripe) if NOW < ripe => Err(MCError::PoolSetIsNotYetApplicable),
                Some(_) => Ok(()),
            };
            let outcome =
                client.try_apply_pool_set(&pool_address).map(|_| ()).map_err(|err| err.unwrap());
            assert_eq!(outcome, expected, "stamp {stamp} delay {delay}");
            assert_eq!(client.try_get_queued_pool_set(&pool_address).is_ok(), expected.is_err());
            match expected {
                Ok(()) => landed += 1,
                Err(MCError::OverOrUnderflow) => overflow += 1,
                Err(_) => early += 1,
            }
        }
    }
    assert!(landed > 0 && early > 0 && overflow > 0, "a side of the timelock was not reached");
}

fn a_fee_map_written_while_a_set_is_queued_is_carried_into_it(take_rate: bool) {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    let pool_address = applied_pool(&e, &client, &PoolConfig::default());
    let queued = PoolConfig { status: PoolStatus { flags: 3 }, ..Default::default() };
    client.queue_in_pool_set(&pool_address, &queued);
    let stamp = client.get_queued_pool_set(&pool_address).queued_in_timestamp;
    e.ledger().with_mut(|li| li.timestamp += 1);
    let incoming = map![&e, (Address::generate(&e), 10_000u32)];
    let mut expected = queued.clone();
    if take_rate {
        client.set_take_rate_fees_beneficiaries(&pool_address, &incoming);
        expected.fee_config.take_rate_beneficiaries = Some(incoming);
    } else {
        client.set_operation_fees_beneficiaries(&pool_address, &incoming);
        expected.fee_config.operation_fee_beneficiaries = Some(incoming);
    }
    assert_eq!(
        client.get_queued_pool_set(&pool_address),
        QueuedPoolSet { new_config: expected, queued_in_timestamp: stamp }
    );
}

#[test]
fn prop_a_take_rate_map_written_while_a_set_is_queued_is_carried_into_it_over_modular() {
    a_fee_map_written_while_a_set_is_queued_is_carried_into_it(true);
}

#[test]
fn prop_an_operation_fee_map_written_while_a_set_is_queued_is_carried_into_it_over_modular() {
    a_fee_map_written_while_a_set_is_queued_is_carried_into_it(false);
}

#[test]
pub(crate) fn prop_an_apply_of_a_set_varying_status_fee_and_ltv_writes_the_pool_it_read() {
    let f = indebted_market();
    let pool_address = f.usdc_pool_address.clone();
    let delay = f.contract_client.get_global_state().update_in_queue_period;
    let read = f.contract_client.get_pool(&pool_address);
    let queued = with_another_take_rate(&configs(&f.e)[2]);
    f.contract_client.queue_in_pool_set(&pool_address, &queued);
    f.e.ledger().with_mut(|li| li.timestamp += delay);
    let expected = accrued_now(&f.e, &f.contract_id, &read);
    f.contract_client.apply_pool_set(&pool_address);
    let written = f.contract_client.get_pool(&pool_address);
    let now = f.e.ledger().timestamp();
    assert!(accrued_once_at_the_outgoing_curve(now, &read, &written));
    assert!(written.take_rate_fees_sum > read.take_rate_fees_sum, "nothing accrued");
    assert_eq!(written, Pool { config: queued, ..expected });
    assert!(f.contract_client.try_get_queued_pool_set(&pool_address).is_err());
}

#[test]
fn prop_a_status_write_lands_on_the_pool_it_read_and_carries_into_the_queue_over_modular() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    let full = MarketContractClient::new(&e, &client.address);
    let pool_address = applied_pool(&e, &client, &PoolConfig::default());
    let queued = configs(&e)[2].clone();
    client.queue_in_pool_set(&pool_address, &queued);
    for flags in [0u32, 5, u32::MAX] {
        let read = client.get_pool(&pool_address);
        full.update_pool_status(&pool_address, &flags);
        let mut config = read.config.clone();
        config.status = PoolStatus { flags };
        assert_eq!(client.get_pool(&pool_address), Pool { config, ..read });
        assert_eq!(
            client.get_queued_pool_set(&pool_address).new_config,
            PoolConfig { status: PoolStatus { flags }, ..queued.clone() }
        );
    }
}

#[test]
fn prop_setting_a_debt_farm_writes_the_pool_it_read_with_only_that_farm_over_modular() {
    let f = TestMarketFixture::new();
    let pool = &f.usdc_pool_address;
    for tag in [2u8, 3] {
        let read = f.contract_client.get_pool(pool);
        let id = BytesN::from_array(&f.e, &[tag; 32]);
        f.contract_client.set_pool_debt_farm(pool, &id);
        assert_eq!(f.contract_client.get_pool(pool), Pool { farm_debt: Some(id), ..read });
    }
}

#[test]
fn prop_an_apply_lands_the_queued_config_once_and_leaves_the_admin_over_modular() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    let delay = client.get_global_state().update_in_queue_period;
    let admin = client.get_global_state().admin;
    let pool_address = applied_pool(&e, &client, &PoolConfig::default());
    let queued = configs(&e)[2].clone();
    assert_ne!(client.get_pool(&pool_address).config, queued);
    client.queue_in_pool_set(&pool_address, &queued);
    e.ledger().with_mut(|li| li.timestamp += delay);
    client.apply_pool_set(&pool_address);
    assert_eq!(client.get_pool(&pool_address).config, queued);
    assert!(client.try_get_queued_pool_set(&pool_address).is_err());
    assert_eq!(client.get_global_state().admin, admin);
}

#[test]
fn prop_an_apply_with_nothing_queued_is_refused_and_moves_nothing_over_modular() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    let admin = client.get_global_state().admin;
    let pool_address = applied_pool(&e, &client, &configs(&e)[2]);
    let before = client.get_pool(&pool_address);
    assert_eq!(
        client.try_apply_pool_set(&pool_address),
        Err(Ok(MCError::PoolDoesNotHaveQueuedPoolSet))
    );
    assert_eq!(client.get_pool(&pool_address), before);
    assert_eq!(client.get_global_state().admin, admin);
}

#[test]
fn prop_an_apply_with_nothing_queued_is_refused_and_keeps_the_config_and_the_admin_over_modular() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    let admin = client.get_global_state().admin;
    let pool_address = applied_pool(&e, &client, &configs(&e)[2]);
    let before = client.get_pool(&pool_address).config;
    assert_eq!(
        client.try_apply_pool_set(&pool_address),
        Err(Ok(MCError::PoolDoesNotHaveQueuedPoolSet))
    );
    assert_eq!(client.get_pool(&pool_address).config, before);
    assert_eq!(client.get_global_state().admin, admin);
}

#[test]
fn prop_the_apy_of_a_rate_saturates_refuses_a_negative_rate_and_fails_otherwise_only_by_overflow() {
    let e = Env::default();
    let mut computed = 0;
    for apr_bps in [
        i128::MIN,
        -1,
        0,
        1,
        500,
        10_000,
        APY_SATURATING_APR_BPS - 1,
        APY_SATURATING_APR_BPS,
        i128::MAX,
    ] {
        let outcome = apy_bps(&AccrualModel::Compounded, &e, apr_bps);
        if apr_bps >= APY_SATURATING_APR_BPS {
            assert_eq!(outcome, Ok(u32::MAX));
        } else if apr_bps < 0 {
            assert_eq!(outcome, Err(MCError::InvalidInputAmount));
        } else {
            assert!(
                outcome.is_ok() || outcome == Err(MCError::OverOrUnderflow),
                "{apr_bps}: {outcome:?}"
            );
            computed += outcome.is_ok() as u32;
        }
    }
    assert!(computed > 0, "no APY came out of the compounding");
}

#[test]
fn prop_the_pool_data_embeds_the_pool_the_getter_returns_over_modular() {
    let f = TestMarketFixture::new();
    for pool in [&f.usdc_pool_address, &f.gold_pool_address, &f.btc_pool_address] {
        assert_eq!(f.contract_client.get_pool_data(pool).pool, f.contract_client.get_pool(pool));
    }
}

#[test]
fn prop_the_pool_data_reports_the_price_the_price_getter_reports_over_modular() {
    let f = TestMarketFixture::new();
    for pool in [&f.usdc_pool_address, &f.gold_pool_address, &f.btc_pool_address] {
        assert_eq!(
            f.contract_client.get_pool_data(pool).oracle_asset_price,
            f.contract_client.get_pool_asset_oracle_price(pool)
        );
    }
}

#[test]
fn prop_the_pool_data_advertises_no_more_available_than_the_raw_balance_over_modular() {
    let f = TestMarketFixture::new();
    let user = f.users[0].clone();
    f.usdc_sac.mint(&user, &1_000_000);
    f.contract_client.deposit(
        &market::obligation::ObligationKey::new(user),
        &f.usdc_pool_address,
        &1_000_000,
        &None,
    );
    for pool in [&f.usdc_pool_address, &f.gold_pool_address, &f.btc_pool_address] {
        let data = f.contract_client.get_pool_data(pool);
        assert!(data.total_available_adjusted <= data.pool.total_available);
    }
    assert!(f.contract_client.get_pool_data(&f.usdc_pool_address).pool.total_available > 0);
}

fn accounting(f: &TestMarketFixture, pool: &Address) -> [i128; 7] {
    let p = f.contract_client.get_pool(pool);
    [
        p.total_available,
        p.total_borrowed,
        p.total_j_tokens,
        p.total_d_tokens,
        p.total_collateral,
        p.take_rate_fees_sum,
        p.operation_fees_sum,
    ]
}

/// A market whose USDC pool carries a real debt and a year of interest unpersisted.
fn indebted_market<'a>() -> TestMarketFixture<'a> {
    let f = TestMarketFixture::new();
    let (lender, borrower) =
        (ObligationKey::new(f.users[0].clone()), ObligationKey::new(f.users[1].clone()));
    f.contract_client.deposit(
        &lender,
        &f.usdc_pool_address,
        &(100 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    f.contract_client.add_collateral(
        &borrower,
        &f.gold_pool_address,
        &(100 * DEFAULT_COLLATERAL_AMOUNT),
        &None,
    );
    f.contract_client.borrow(
        &borrower,
        &f.usdc_pool_address,
        &(10 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    f.pass_time(365 * 24 * 60 * 60);
    f
}

/// One admin call on `indebted_market`, checking the pool totals before and after (for an apply, that it
/// accrued once at the outgoing config), as
/// `certora_props_pool_accounting::prop_no_admin_configuration_call_moves_the_pool_accounting` does.
fn admin_call_moves_no_pool_accounting(which: u32) {
    let f = indebted_market();
    let pool = f.usdc_pool_address.clone();
    let delay = f.contract_client.get_global_state().update_in_queue_period;
    let before = accounting(&f, &pool);
    assert!(before[0] > 0 && before[1] > 0, "an empty pool would make the bound prove nothing");

    let queue_update = || {
        f.contract_client.queue_in_market_update(
            &DEFAULT_MAX_POSITIONS,
            &0,
            &DEFAULT_BAD_DEBT_LOCK_D,
        )
    };
    let queue_set = || {
        let config = f.contract_client.get_pool(&pool).config;
        f.contract_client.queue_in_pool_set(&pool, &config);
    };
    match which {
        0 => queue_update(),
        1 => {
            queue_update();
            f.contract_client.cancel_market_update();
        }
        2 => {
            queue_update();
            f.e.ledger().with_mut(|li| li.timestamp += delay);
            f.contract_client.apply_market_update();
        }
        3 => f.contract_client.update_market_status(&1),
        4 => f.contract_client.fund_update_market_status(&1),
        5 => queue_set(),
        6 => {
            queue_set();
            f.contract_client.cancel_pool_set(&pool);
        }
        7 => {
            let read = f.contract_client.get_pool(&pool);
            let queued = with_another_take_rate(&read.config);
            f.contract_client.queue_in_pool_set(&pool, &queued);
            f.e.ledger().with_mut(|li| li.timestamp += delay);
            f.contract_client.apply_pool_set(&pool);
            let written = f.contract_client.get_pool(&pool);
            let now = f.e.ledger().timestamp();
            assert!(accrued_once_at_the_outgoing_curve(now, &read, &written));
            assert!(written.take_rate_fees_sum > read.take_rate_fees_sum, "nothing accrued");
            return;
        }
        8 => f.full_contract_client.update_pool_status(&pool, &POOL_STATUS_ALL_ENABLED),
        9 => f.full_contract_client.propose_new_admin(&Address::generate(&f.e)),
        _ => {
            f.full_contract_client.propose_new_admin(&Address::generate(&f.e));
            f.full_contract_client.accept_proposed_admin();
        }
    }

    assert_eq!(accounting(&f, &pool), before, "call {which} moved a pool total");
}

#[test]
fn prop_queueing_a_market_update_moves_no_pool_accounting_over_modular() {
    admin_call_moves_no_pool_accounting(0);
}

#[test]
fn prop_canceling_a_market_update_moves_no_pool_accounting_over_modular() {
    admin_call_moves_no_pool_accounting(1);
}

#[test]
fn prop_applying_a_market_update_moves_no_pool_accounting_over_modular() {
    admin_call_moves_no_pool_accounting(2);
}

#[test]
fn prop_an_admin_status_update_moves_no_pool_accounting_over_modular() {
    admin_call_moves_no_pool_accounting(3);
}

#[test]
fn prop_a_fund_status_update_moves_no_pool_accounting_over_modular() {
    admin_call_moves_no_pool_accounting(4);
}

#[test]
fn prop_queueing_a_pool_set_moves_no_pool_accounting_over_modular() {
    admin_call_moves_no_pool_accounting(5);
}

#[test]
fn prop_canceling_a_pool_set_moves_no_pool_accounting_over_modular() {
    admin_call_moves_no_pool_accounting(6);
}

#[test]
fn prop_applying_a_pool_set_moves_the_pool_accounting_only_by_its_accrual_over_modular() {
    admin_call_moves_no_pool_accounting(7);
}

#[test]
fn prop_a_pool_status_update_moves_no_pool_accounting_over_modular() {
    admin_call_moves_no_pool_accounting(8);
}

#[test]
fn prop_proposing_an_admin_moves_no_pool_accounting_over_modular() {
    admin_call_moves_no_pool_accounting(9);
}

#[test]
fn prop_accepting_an_admin_moves_no_pool_accounting_over_modular() {
    admin_call_moves_no_pool_accounting(10);
}

/// Both fee buckets filled by a borrow and a year of interest, then one setter run, as
/// `certora_props_pool_accounting::prop_redirecting_a_pools_fees_never_moves_the_lenders_claim` does.
fn redirecting_a_pools_fees_never_moves_the_lenders_claim(take_rate: bool) {
    let mut config = PoolConfig::default();
    config.fee_config.borrow_fee_bps = 500;
    let f = TestMarketFixture::new_with_pool_config(config);
    let pool = f.usdc_pool_address.clone();
    let (lender, borrower) =
        (ObligationKey::new(f.users[0].clone()), ObligationKey::new(f.users[1].clone()));
    let incumbent = map![&f.e, (Address::generate(&f.e), 10_000u32)];
    f.contract_client.set_take_rate_fees_beneficiaries(&pool, &incumbent);
    f.contract_client.set_operation_fees_beneficiaries(&pool, &incumbent);
    f.contract_client.deposit(&lender, &pool, &(100 * DEFAULT_DEPOSIT_AMOUNT), &None);
    f.contract_client.add_collateral(
        &borrower,
        &f.gold_pool_address,
        &(100 * DEFAULT_COLLATERAL_AMOUNT),
        &None,
    );
    f.contract_client.borrow(&borrower, &pool, &(10 * DEFAULT_DEPOSIT_AMOUNT), &None);
    f.pass_time(365 * 24 * 60 * 60);
    f.contract_client.refresh_pool(&pool);
    let before = f.contract_client.get_pool(&pool);
    assert!(before.operation_fees_sum > 0 && before.take_rate_fees_sum > 0, "a bucket was empty");

    let incoming = map![&f.e, (Address::generate(&f.e), 10_000u32)];
    if take_rate {
        f.contract_client.set_take_rate_fees_beneficiaries(&pool, &incoming);
    } else {
        f.contract_client.set_operation_fees_beneficiaries(&pool, &incoming);
    }
    let after = f.contract_client.get_pool(&pool);
    assert_eq!(after.total_supply().unwrap(), before.total_supply().unwrap());
    assert_eq!(
        (after.total_j_tokens, after.total_d_tokens, after.total_collateral),
        (before.total_j_tokens, before.total_d_tokens, before.total_collateral)
    );
    assert!(after.operation_fees_sum <= before.operation_fees_sum);
}

#[test]
fn prop_redirecting_a_pools_take_rate_fees_never_moves_the_lenders_claim_over_modular() {
    redirecting_a_pools_fees_never_moves_the_lenders_claim(true);
}

#[test]
fn prop_redirecting_a_pools_operation_fees_never_moves_the_lenders_claim_over_modular() {
    redirecting_a_pools_fees_never_moves_the_lenders_claim(false);
}

#[test]
fn prop_the_market_data_of_a_two_pool_market_reports_both_pools() {
    let f = TestMarketFixture::new();
    let data = f.contract_client.get_market_data();
    assert_eq!(data.pools_data.len(), f.contract_client.get_all_pools().len());
    assert!(data.pools_data.len() >= 2, "a market of fewer than two pools proves little");
}

#[test]
fn prop_the_market_data_of_a_two_or_three_pool_market_reports_each_at_its_listed_address() {
    let f = TestMarketFixture::new();
    let (data, listed) = (f.contract_client.get_market_data(), f.contract_client.get_all_pools());
    assert_eq!(data.pools_data.len(), listed.len());
    for (index, address) in listed.iter().enumerate() {
        assert_eq!(data.pools_data.get(index as u32).unwrap().pool.pool_address, address);
    }
}

#[test]
fn prop_assembling_the_market_data_of_a_one_pool_market_moves_no_pool_total() {
    let f = TestMarketFixture::new();
    let (lender, borrower) =
        (ObligationKey::new(f.users[0].clone()), ObligationKey::new(f.users[1].clone()));
    f.contract_client.deposit(
        &lender,
        &f.usdc_pool_address,
        &(100 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    f.contract_client.add_collateral(
        &borrower,
        &f.gold_pool_address,
        &(100 * DEFAULT_COLLATERAL_AMOUNT),
        &None,
    );
    f.contract_client.borrow(
        &borrower,
        &f.usdc_pool_address,
        &(10 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    f.pass_time(365 * 24 * 60 * 60);
    let before = accounting(&f, &f.usdc_pool_address);
    let _ = f.contract_client.get_market_data();
    assert_eq!(accounting(&f, &f.usdc_pool_address), before);
}

/// A set queued under each bound of the stored delay and under 3 600 s, each refused in its own ledger and
/// kept queued; `seeded` creates the pool first.
fn a_set_queued_in_this_ledger_is_refused_at_each_bounded_delay(seeded: bool) {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    let pool_address = if seeded {
        applied_pool(&e, &client, &PoolConfig::default())
    } else {
        register_random_sac(&e)
    };
    e.ledger().with_mut(|li| li.timestamp = NOW);
    for delay in [MIN_UPDATE_IN_QUEUE_SECONDS, 3_600, MAX_UPDATE_IN_QUEUE_SECONDS] {
        e.as_contract(&client.address, || storage::set_update_in_queue_period(&e, delay));
        client.queue_in_pool_set(&pool_address, &PoolConfig::default());
        assert_eq!(
            client.try_apply_pool_set(&pool_address),
            Err(Ok(MCError::PoolSetIsNotYetApplicable)),
            "delay {delay}"
        );
        assert!(
            client.try_get_queued_pool_set(&pool_address).is_ok(),
            "a refused apply dropped the set"
        );
        client.cancel_pool_set(&pool_address);
    }
}

#[test]
fn prop_a_queued_pool_set_cannot_be_applied_in_the_ledger_it_was_queued_over_modular() {
    a_set_queued_in_this_ledger_is_refused_at_each_bounded_delay(true);
}

#[test]
fn prop_a_pool_set_is_refused_in_the_ledger_it_was_queued_over_modular() {
    a_set_queued_in_this_ledger_is_refused_at_each_bounded_delay(false);
}

/// **Only the four queued-set accessors name `DataKey::QueuedPoolSet`** in the market's top-level sources, as
/// `modular_admin::mark_raw_entry` assumes: the modular queue record replaces them and never decodes the entry.
#[test]
fn the_queued_pool_set_entry_is_reached_only_through_its_four_accessors() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../contracts/market/src");
    let accessors = [
        "queue_in_pool_set",
        "patch_queued_pool_set",
        "remove_queued_pool_set",
        "get_queued_pool_set",
    ];
    let mut reached = 0;
    for entry in std::fs::read_dir(&src).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|x| x != "rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let mut function = String::new();
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("pub fn ").or_else(|| line.strip_prefix("fn ")) {
                function = rest.split(['(', '<']).next().unwrap().to_string();
            }
            if !line.contains("QueuedPoolSet(") {
                continue;
            }
            let declaration =
                line.trim() == "QueuedPoolSet(Address)," || line.contains("=> (11u32");
            let in_accessor =
                path.ends_with("storage.rs") && accessors.contains(&function.as_str());
            assert!(declaration || in_accessor, "{}: {line}", path.display());
            reached += in_accessor as u32;
        }
    }
    assert!(reached >= 4, "the accessors were not found, so the check proves nothing");
}

/// Each writing queue operation in turn, over a market with a live pool, `check` read around the `checked`
/// ones: 0 queues, 1 patches, 2 removes, 3 refuses a removal.
fn a_queue_operation_leaves(checked: &[u8], check: impl Fn(&Env, &Address) -> Vec<String>) {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    let pool_address = applied_pool(&e, &client, &PoolConfig::default());
    let read = || e.as_contract(&client.address, || check(&e, &pool_address));
    for operation in 0..4u8 {
        let before = read();
        e.as_contract(&client.address, || match operation {
            0 => storage::queue_in_pool_set(&e, &pool_address, &configs(&e)[2]).unwrap(),
            1 => assert!(storage::patch_queued_pool_set(&e, &pool_address, |q| q.status.flags = 7)),
            2 => storage::remove_queued_pool_set(&e, &pool_address).unwrap(),
            _ => assert!(storage::remove_queued_pool_set(&e, &pool_address).is_err()),
        });
        if checked.contains(&operation) {
            assert_eq!(read(), before, "operation {operation}");
        }
    }
}

fn the_pools_own_entry(e: &Env, pool_address: &Address) -> Vec<String> {
    vec![format!("{:?}", Pool::try_get(e, pool_address).unwrap())]
}

#[test]
fn prop_queueing_a_set_leaves_the_pools_own_entry() {
    a_queue_operation_leaves(&[0], the_pools_own_entry);
}

#[test]
fn prop_patching_a_set_leaves_the_pools_own_entry() {
    a_queue_operation_leaves(&[1], the_pools_own_entry);
}

#[test]
fn prop_removing_a_set_leaves_the_pools_own_entry() {
    a_queue_operation_leaves(&[2, 3], the_pools_own_entry);
}

fn the_market_globals(e: &Env, _: &Address) -> Vec<String> {
    vec![
        format!("{:?}", storage::get_admin(e)),
        format!("{:?}", storage::get_market_status(e) as u32),
        format!("{:?}", storage::get_update_in_queue_period(e)),
        format!("{:?}", storage::get_is_owned(e)),
        format!("{:?}", storage::get_all_pools(e)),
    ]
}

#[test]
fn prop_queueing_a_set_leaves_the_market_globals() {
    a_queue_operation_leaves(&[0], the_market_globals);
}

#[test]
fn prop_patching_a_set_leaves_the_market_globals() {
    a_queue_operation_leaves(&[1], the_market_globals);
}

#[test]
fn prop_removing_a_set_leaves_the_market_globals() {
    a_queue_operation_leaves(&[2, 3], the_market_globals);
}

/// Every entry the contract holds but the operated pool's queued set, compared whole: stricter than the rule,
/// which reads the keys no other frame rule reads. Read it outside the frame under test, as `every_entry`.
fn the_rest_of_storage(e: &Env, pool_address: &Address) -> Vec<String> {
    let queued: Val = storage::DataKey::QueuedPoolSet(pool_address.clone()).into_val(e);
    let mut persistent = e.storage().persistent().all();
    persistent.remove(queued);
    // By XDR value: a host object's Debug is its handle, new on every read.
    let deep = |entries: soroban_sdk::Map<Val, Val>| {
        format!("{:?}", soroban_sdk::xdr::ScVal::try_from_val(e, &entries.to_val()).unwrap())
    };
    vec![deep(e.storage().instance().all()), deep(persistent), deep(e.storage().temporary().all())]
}

/// Every entry the contract holds, compared whole by XDR value. Read it outside the frame under test: an instance
/// write reaches storage only when its frame ends.
pub(crate) fn every_entry(e: &Env) -> Vec<String> {
    let deep = |entries: soroban_sdk::Map<Val, Val>| {
        format!("{:?}", soroban_sdk::xdr::ScVal::try_from_val(e, &entries.to_val()).unwrap())
    };
    let storage = e.storage();
    vec![
        deep(storage.instance().all()),
        deep(storage.persistent().all()),
        deep(storage.temporary().all()),
    ]
}

#[test]
fn prop_queueing_a_set_leaves_the_rest_of_storage() {
    a_queue_operation_leaves(&[0], the_rest_of_storage);
}

#[test]
fn prop_patching_a_set_leaves_the_rest_of_storage() {
    a_queue_operation_leaves(&[1], the_rest_of_storage);
}

/// **A fee-map patch writes no entry but the set it patches; on an empty slot it answers `false`
/// and queues nothing.** Either map.
#[test]
fn prop_a_fee_map_patch_writes_no_other_entry() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    let pool_address = applied_pool(&e, &client, &PoolConfig::default());
    let incoming = Some(map![&e, (Address::generate(&e), 10_000u32)]);
    let patch = |take_rate: bool| {
        let incoming = incoming.clone();
        e.as_contract(&client.address, || {
            storage::patch_queued_pool_set(&e, &pool_address, move |queued| {
                if take_rate {
                    queued.fee_config.take_rate_beneficiaries = incoming;
                } else {
                    queued.fee_config.operation_fee_beneficiaries = incoming;
                }
            })
        })
    };
    let rest = || e.as_contract(&client.address, || the_rest_of_storage(&e, &pool_address));
    for take_rate in [true, false] {
        let before = rest();
        assert!(!patch(take_rate), "a patch of an empty slot answered true");
        let queued = e.as_contract(&client.address, || held(&e, &pool_address));
        assert_eq!(queued, None, "a patch of an empty slot queued a set");
        assert_eq!(rest(), before);
    }
    e.as_contract(&client.address, || {
        storage::queue_in_pool_set(&e, &pool_address, &configs(&e)[2]).unwrap();
    });
    for take_rate in [true, false] {
        let before = rest();
        assert!(patch(take_rate));
        assert_eq!(rest(), before, "a fee-map patch wrote elsewhere");
    }
}

#[test]
fn prop_removing_a_set_leaves_the_rest_of_storage() {
    a_queue_operation_leaves(&[2, 3], the_rest_of_storage);
}
