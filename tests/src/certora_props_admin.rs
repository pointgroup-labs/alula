//! Native twins of the admin gate rules (`admin_gate_rules.rs`) and of their write-side forms over the pool
//! a step read and wrote (`written_pool_rules.rs`).
#![cfg(test)]

use market::{
    constants::{
        DEFAULT_BAD_DEBT_LOCK_D, MAX_BAD_DEBT_LOCK_D, MAX_COLLATERAL_VALUE_CENTS, MAX_RESERVES,
        MAX_UPDATE_IN_QUEUE_SECONDS, MIN_UPDATE_IN_QUEUE_SECONDS, POOL_STATUS_ALL_ENABLED,
    },
    contract::{MarketClient, MarketContractClient},
    error::MCError,
    pool::{PoolConfig, PoolFeeConfig, PoolStatus},
    storage::{DataKey, GlobalState, MarketStatus, MarketUpdate, QueuedPoolSet},
};
use soroban_sdk::{
    Address, Env, map,
    testutils::{Address as _, Ledger},
};

use crate::{get_default_env, register_random_sac, setup_market_client};

/// A live pool created through the queue, returned by address.
fn applied_pool(e: &Env, client: &MarketClient, config: &PoolConfig) -> Address {
    let token = register_random_sac(e);
    client.queue_in_pool_set(&token, config);
    let delay = client.get_global_state().update_in_queue_period;
    e.ledger().with_mut(|li| li.timestamp += delay);
    client.apply_pool_set(&token);
    token
}

#[test]
fn prop_a_queued_market_update_cannot_be_applied_in_the_ledger_it_was_queued() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    let delay = client.get_global_state().update_in_queue_period;
    assert!(delay > 0, "the market under test has no delay, so nothing would be blocked");

    client.queue_in_market_update(&MAX_RESERVES, &10, &DEFAULT_BAD_DEBT_LOCK_D);
    assert!(client.try_get_market_queued_in_update().is_ok(), "nothing was queued");

    assert_eq!(
        client.try_apply_market_update(),
        Err(Ok(MCError::MarketConfigUpdateIsNotYetApplicable))
    );
    e.ledger().with_mut(|li| li.timestamp += delay - 1);
    assert_eq!(
        client.try_apply_market_update(),
        Err(Ok(MCError::MarketConfigUpdateIsNotYetApplicable))
    );
    assert!(client.try_get_market_queued_in_update().is_ok(), "a refused apply dropped the queue");

    e.ledger().with_mut(|li| li.timestamp += 1);
    client.apply_market_update();
    assert_eq!(client.get_global_state().max_positions, MAX_RESERVES);
}

/// The outcome an apply must have at `now` for a set stamped `queued_at` under `delay`.
fn timelock_outcome(queued_at: u64, delay: u64, now: u64, early: MCError) -> Result<(), MCError> {
    match queued_at.checked_add(delay) {
        None => Err(MCError::OverOrUnderflow),
        Some(ripe_at) if now < ripe_at => Err(early),
        Some(_) => Ok(()),
    }
}

/// Stamps worth trying under `delay`: one second either side of ripe, the ledger itself, the future,
/// and the stamp at which the sum overflows.
fn stamps(now: u64, delay: u64) -> Vec<u64> {
    let mut out = vec![now, now + 1, u64::MAX];
    if let Some(ripe) = now.checked_sub(delay) {
        out.extend([ripe, ripe + 1]);
        out.extend(ripe.checked_sub(1));
    }
    out
}

const NOW: u64 = 1_000_000_000;

#[test]
fn prop_a_queued_market_update_lands_exactly_when_its_delay_has_elapsed() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    e.ledger().with_mut(|li| li.timestamp = NOW);
    let (mut landed, mut early) = (0, 0);
    for delay in [0u64, 1, 3_600, u64::MAX] {
        for queued_in_timestamp in stamps(NOW, delay) {
            e.as_contract(&client.address, || {
                market::storage::set_update_in_queue_period(&e, delay);
                e.storage().instance().set(
                    &DataKey::MarketConfigUpdate,
                    &MarketUpdate {
                        new_max_positions: MAX_RESERVES,
                        new_min_collateral_value_cents: 0,
                        new_bad_debt_lock_d: 0,
                        queued_in_timestamp,
                    },
                );
            });
            let expected = timelock_outcome(
                queued_in_timestamp,
                delay,
                NOW,
                MCError::MarketConfigUpdateIsNotYetApplicable,
            );
            let outcome = client.try_apply_market_update().map(|_| ()).map_err(|err| err.unwrap());
            assert_eq!(outcome, expected, "stamp {queued_in_timestamp} delay {delay}");
            assert_eq!(client.try_get_market_queued_in_update().is_ok(), expected.is_err());
            match expected {
                Ok(()) => landed += 1,
                Err(MCError::MarketConfigUpdateIsNotYetApplicable) => early += 1,
                Err(_) => {}
            }
        }
    }
    assert!(landed > 0 && early > 0, "only one side of the timelock was reached");
}

#[test]
fn prop_a_queued_pool_set_lands_exactly_when_its_delay_has_elapsed() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    let pool_address = applied_pool(&e, &client, &PoolConfig::default());
    e.ledger().with_mut(|li| li.timestamp = NOW);
    let queued = PoolConfig {
        fee_config: PoolFeeConfig { borrow_fee_bps: 5, ..Default::default() },
        ..Default::default()
    };
    let (mut landed, mut early) = (0, 0);
    for delay in [0u64, 1, 3_600, u64::MAX] {
        for queued_in_timestamp in stamps(NOW, delay) {
            e.as_contract(&client.address, || {
                market::storage::set_update_in_queue_period(&e, delay);
                e.storage().persistent().set(
                    &DataKey::QueuedPoolSet(pool_address.clone()),
                    &QueuedPoolSet { new_config: queued.clone(), queued_in_timestamp },
                );
            });
            let expected = timelock_outcome(
                queued_in_timestamp,
                delay,
                NOW,
                MCError::PoolSetIsNotYetApplicable,
            );
            let outcome =
                client.try_apply_pool_set(&pool_address).map(|_| ()).map_err(|err| err.unwrap());
            assert_eq!(outcome, expected, "stamp {queued_in_timestamp} delay {delay}");
            assert_eq!(client.try_get_queued_pool_set(&pool_address).is_ok(), expected.is_err());
            match expected {
                Ok(()) => landed += 1,
                Err(MCError::PoolSetIsNotYetApplicable) => early += 1,
                Err(_) => {}
            }
        }
    }
    assert!(landed > 0 && early > 0, "only one side of the timelock was reached");
}

/// **A fee map written while a set is queued is carried into that set, stamp kept**, and the ripe apply
/// then lands it rather than reverting it.
#[test]
fn prop_a_fee_map_written_while_a_set_is_queued_is_carried_into_it() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    let delay = client.get_global_state().update_in_queue_period;
    let pool_address = applied_pool(&e, &client, &PoolConfig::default());

    for take_rate in [true, false] {
        let queued = PoolConfig {
            fee_config: PoolFeeConfig { borrow_fee_bps: 5, ..Default::default() },
            ..Default::default()
        };
        client.queue_in_pool_set(&pool_address, &queued);
        let stamp = client.get_queued_pool_set(&pool_address).queued_in_timestamp;
        // A later ledger, so a carry that restamped the set would show.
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
            QueuedPoolSet { new_config: expected.clone(), queued_in_timestamp: stamp },
            "take_rate {take_rate}: the queued set did not carry the new map"
        );
        e.ledger().with_mut(|li| li.timestamp += delay);
        client.apply_pool_set(&pool_address);
        assert_eq!(client.get_pool(&pool_address).config, expected, "the apply reverted the map");
    }
}

#[test]
fn prop_applying_with_nothing_queued_is_refused() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    assert!(client.try_get_market_queued_in_update().is_err(), "the queue was not empty");
    let before = client.get_global_state();

    assert_eq!(
        client.try_apply_market_update(),
        Err(Ok(MCError::MarketDoesNotHaveQueuedInConfigUpdate))
    );
    let token = register_random_sac(&e);
    assert_eq!(client.try_apply_pool_set(&token), Err(Ok(MCError::PoolDoesNotHaveQueuedPoolSet)));

    assert_eq!(client.get_global_state(), before);
    assert_eq!(client.get_all_pools().len(), 0);
}

#[test]
fn prop_canceling_a_market_update_leaves_nothing_to_apply() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    let delay = client.get_global_state().update_in_queue_period;

    client.queue_in_market_update(&MAX_RESERVES, &10, &0);
    assert!(client.try_get_market_queued_in_update().is_ok(), "nothing was queued to cancel");
    client.cancel_market_update();

    assert_eq!(
        client.try_get_market_queued_in_update(),
        Err(Ok(MCError::MarketDoesNotHaveQueuedInConfigUpdate))
    );
    e.ledger().with_mut(|li| li.timestamp += delay + 1);
    assert_eq!(
        client.try_apply_market_update(),
        Err(Ok(MCError::MarketDoesNotHaveQueuedInConfigUpdate))
    );
    assert_eq!(
        client.try_cancel_market_update(),
        Err(Ok(MCError::MarketDoesNotHaveQueuedInConfigUpdate))
    );
}

#[test]
fn prop_canceling_a_market_update_leaves_the_live_config_untouched() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    let before = client.get_global_state();

    const QUEUED_MAX_POSITIONS: u32 = MAX_RESERVES - 1;
    const QUEUED_CENTS: i128 = 123;
    const QUEUED_LOCK: u64 = 99;
    assert!(
        before.max_positions != QUEUED_MAX_POSITIONS
            && before.min_collateral_value_cents != QUEUED_CENTS
            && before.bad_debt_lock_d != QUEUED_LOCK,
        "the queued values already matched the live ones"
    );

    client.queue_in_market_update(&QUEUED_MAX_POSITIONS, &QUEUED_CENTS, &QUEUED_LOCK);
    client.cancel_market_update();

    assert_eq!(client.get_global_state(), before);
}

#[test]
fn prop_a_queued_market_update_cannot_be_replaced_without_canceling() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);

    client.queue_in_market_update(&MAX_RESERVES, &1, &0);
    assert_eq!(
        client.try_queue_in_market_update(&MAX_RESERVES, &2, &0),
        Err(Ok(MCError::MarketAlreadyContainsQueuedInConfigUpdate))
    );
    assert_eq!(client.get_market_queued_in_update().new_min_collateral_value_cents, 1);

    let token = register_random_sac(&e);
    client.queue_in_pool_set(&token, &PoolConfig::default());
    assert_eq!(
        client.try_queue_in_pool_set(&token, &PoolConfig::default()),
        Err(Ok(MCError::PoolAlreadyContainsQueuedPoolSet))
    );
}

#[test]
fn prop_a_market_update_outside_its_bounds_is_refused() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);

    for max_positions in [0u32, 1, MAX_RESERVES + 1] {
        assert_eq!(
            client.try_queue_in_market_update(&max_positions, &0, &0),
            Err(Ok(MCError::InvalidMarketConfigOrUpdate)),
            "max_positions {max_positions} was accepted"
        );
    }
    assert_eq!(
        client.try_queue_in_market_update(&MAX_RESERVES, &-1, &0),
        Err(Ok(MCError::InvalidInputAmount))
    );
    assert_eq!(
        client.try_queue_in_market_update(&MAX_RESERVES, &(MAX_COLLATERAL_VALUE_CENTS + 1), &0),
        Err(Ok(MCError::InvalidMarketConfigOrUpdate))
    );
    assert_eq!(
        client.try_queue_in_market_update(&MAX_RESERVES, &0, &(MAX_BAD_DEBT_LOCK_D + 1)),
        Err(Ok(MCError::InvalidMarketConfigOrUpdate))
    );
    assert!(
        client.try_get_market_queued_in_update().is_err(),
        "a refused update reached the queue"
    );

    // The gate is not simply shut: two positions with the largest cents and lock are accepted.
    client.queue_in_market_update(&2, &MAX_COLLATERAL_VALUE_CENTS, &MAX_BAD_DEBT_LOCK_D);
    assert_eq!(client.get_market_queued_in_update().new_max_positions, 2);
}

#[test]
fn prop_an_out_of_range_market_status_is_refused() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);

    for status in [7u32, 8, u32::MAX] {
        assert_eq!(
            client.try_update_market_status(&status),
            Err(Ok(MCError::InvalidMarketConfigOrUpdate)),
            "status {status} was accepted"
        );
        assert_eq!(
            client.try_fund_update_market_status(&status),
            Err(Ok(MCError::InvalidMarketConfigOrUpdate))
        );
    }

    for status in 0u32..=6 {
        client.update_market_status(&status);
        assert_eq!(client.get_global_state().status, status);
    }
}

#[test]
fn prop_the_insurance_fund_cannot_move_an_admin_protected_status() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);

    for status in [2u32, 4, 6] {
        client.update_market_status(&0);
        assert_eq!(
            client.try_fund_update_market_status(&status),
            Err(Ok(MCError::InvalidMarketConfigOrUpdate)),
            "the fund reached protected status {status}"
        );

        client.update_market_status(&status);
        assert_eq!(
            client.try_fund_update_market_status(&0),
            Err(Ok(MCError::InvalidMarketConfigOrUpdate)),
            "the fund lifted protected status {status}"
        );
        assert_eq!(client.get_global_state().status, status);
    }

    // The fund's switch still works between unprotected statuses.
    client.update_market_status(&0);
    client.fund_update_market_status(&1);
    assert_eq!(client.get_global_state().status, 1);
}

#[test]
fn prop_a_nominee_that_was_never_proposed_cannot_take_the_market() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    let full = MarketContractClient::new(&e, &client.address);
    let admin = client.get_global_state().admin;

    assert_eq!(
        full.try_accept_proposed_admin(),
        Err(Ok(MCError::InvalidMarketConfigOrUpdate)),
        "an empty nomination was accepted"
    );
    assert_eq!(client.get_global_state().admin, admin);

    // Accepting is not simply broken: a real nomination still transfers the market.
    let nominee = Address::generate(&e);
    full.propose_new_admin(&nominee);
    full.accept_proposed_admin();
    assert_eq!(client.get_global_state().admin, nominee);
    assert_eq!(full.try_accept_proposed_admin(), Err(Ok(MCError::InvalidMarketConfigOrUpdate)));
}

#[test]
fn prop_proposing_a_new_nominee_replaces_the_old_one() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    let full = MarketContractClient::new(&e, &client.address);
    let admin = client.get_global_state().admin;

    let (first, second) = (Address::generate(&e), Address::generate(&e));
    assert_ne!(first, second);
    full.propose_new_admin(&first);
    full.propose_new_admin(&second);
    full.accept_proposed_admin();

    let now = client.get_global_state().admin;
    assert_eq!(now, second);
    assert_ne!(now, first, "the replaced nominee took the market");
    assert_ne!(now, admin, "the hand-over never happened");
}

#[test]
fn prop_applying_a_market_update_writes_exactly_the_queued_values() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    let before = client.get_global_state();

    client.queue_in_market_update(&7, &123, &99);
    let queued = client.get_market_queued_in_update();
    assert!(
        queued.new_max_positions != before.max_positions
            && queued.new_min_collateral_value_cents != before.min_collateral_value_cents
            && queued.new_bad_debt_lock_d != before.bad_debt_lock_d,
        "the queued values already matched the live ones"
    );

    e.ledger().with_mut(|li| li.timestamp += before.update_in_queue_period);
    client.apply_market_update();

    assert_eq!(
        client.get_global_state(),
        GlobalState {
            max_positions: queued.new_max_positions,
            min_collateral_value_cents: queued.new_min_collateral_value_cents,
            bad_debt_lock_d: queued.new_bad_debt_lock_d,
            ..before
        },
        "the apply wrote something other than the queued values"
    );
    assert!(client.try_get_market_queued_in_update().is_err(), "the applied update stayed queued");
}

#[test]
fn prop_applying_a_pool_set_writes_the_queued_config_verbatim() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    let delay = client.get_global_state().update_in_queue_period;
    let pool_address = applied_pool(&e, &client, &PoolConfig::default());

    let queued = PoolConfig {
        fee_config: PoolFeeConfig { borrow_fee_bps: 5, ..Default::default() },
        status: PoolStatus { flags: 0 },
        ..Default::default()
    };
    assert_ne!(
        client.get_pool(&pool_address).config,
        queued,
        "the pool already held the queued config"
    );
    client.queue_in_pool_set(&pool_address, &queued);

    e.ledger().with_mut(|li| li.timestamp += delay);
    client.apply_pool_set(&pool_address);

    assert_eq!(client.get_pool(&pool_address).config, queued);
    assert_eq!(
        client.try_get_queued_pool_set(&pool_address),
        Err(Ok(MCError::PoolDoesNotHaveQueuedPoolSet))
    );
}

/// The real storage round trip the prover build's index encoding stands in for.
#[test]
fn prop_a_stored_market_status_reads_back_as_written() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    for index in 0u32..=6 {
        let written = MarketStatus::try_from(index).unwrap();
        let read = e.as_contract(&client.address, || {
            market::storage::set_market_status(&e, &written);
            market::storage::get_market_status(&e)
        });
        use MarketStatus::*;
        assert!(
            matches!(
                (written, read),
                (Active, Active)
                    | (BorrowFrozen, BorrowFrozen)
                    | (BorrowFrozenByAdmin, BorrowFrozenByAdmin)
                    | (DepositFrozen, DepositFrozen)
                    | (DepositFrozenByAdmin, DepositFrozenByAdmin)
                    | (Frozen, Frozen)
                    | (FrozenByAdmin, FrozenByAdmin)
            ),
            "index {index} read back as another status"
        );
    }
}

/// **A status written after the queue survives the apply.**
#[test]
fn prop_a_status_written_after_the_queue_survives_the_apply() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    let full = MarketContractClient::new(&e, &client.address);
    let delay = client.get_global_state().update_in_queue_period;
    let pool_address = applied_pool(&e, &client, &PoolConfig::default());
    assert_eq!(client.get_pool(&pool_address).config.status.flags, POOL_STATUS_ALL_ENABLED);

    let queued = PoolConfig {
        fee_config: PoolFeeConfig { borrow_fee_bps: 5, ..Default::default() },
        ..Default::default()
    };
    client.queue_in_pool_set(&pool_address, &queued);

    full.update_pool_status(&pool_address, &0);
    e.ledger().with_mut(|li| li.timestamp += delay);
    client.apply_pool_set(&pool_address);

    let applied = client.get_pool(&pool_address).config;
    assert_eq!(applied.status, PoolStatus { flags: 0 }, "the apply undid the freeze");
    assert_eq!(applied, PoolConfig { status: PoolStatus { flags: 0 }, ..queued });
}

/// **A queued pool set is refused with `PoolSetIsNotYetApplicable` until its delay elapses**: up to one
/// second short of the default delay, and in its own ledger under either bound and at the latest stamp.
#[test]
fn prop_a_queued_pool_set_cannot_be_applied_in_the_ledger_it_was_queued() {
    let e = get_default_env();
    let client = setup_market_client(&e, true);
    let delay = client.get_global_state().update_in_queue_period;
    assert!(delay > 0, "the market under test has no delay, so nothing would be blocked");

    let pool = register_random_sac(&e);
    client.queue_in_pool_set(&pool, &PoolConfig::default());
    assert!(client.try_get_queued_pool_set(&pool).is_ok(), "nothing was queued");

    assert_eq!(client.try_apply_pool_set(&pool), Err(Ok(MCError::PoolSetIsNotYetApplicable)));
    e.ledger().with_mut(|li| li.timestamp += delay - 1);
    assert_eq!(client.try_apply_pool_set(&pool), Err(Ok(MCError::PoolSetIsNotYetApplicable)));
    assert!(client.try_get_queued_pool_set(&pool).is_ok(), "a refused apply dropped the queue");

    e.ledger().with_mut(|li| li.timestamp += 1);
    assert!(
        client.try_apply_pool_set(&pool).is_ok(),
        "the delay elapsed and the apply still failed"
    );

    // The rule's bounds: each end of the stored delay, refused with its own code in the ledger the set was queued.
    for bounded in [MIN_UPDATE_IN_QUEUE_SECONDS, MAX_UPDATE_IN_QUEUE_SECONDS] {
        e.as_contract(&client.address, || market::storage::set_update_in_queue_period(&e, bounded));
        let pool = register_random_sac(&e);
        client.queue_in_pool_set(&pool, &PoolConfig::default());
        assert_eq!(
            client.try_apply_pool_set(&pool),
            Err(Ok(MCError::PoolSetIsNotYetApplicable)),
            "delay {bounded}"
        );
    }
    // The latest ledger time the rule admits: the stamp plus the longest delay is exactly `u64::MAX`.
    e.ledger().with_mut(|li| li.timestamp = u64::MAX - MAX_UPDATE_IN_QUEUE_SECONDS);
    let pool = register_random_sac(&e);
    client.queue_in_pool_set(&pool, &PoolConfig::default());
    assert_eq!(client.try_apply_pool_set(&pool), Err(Ok(MCError::PoolSetIsNotYetApplicable)));
}

// Twins of `written_pool_rules.rs`: natively the read pool is the stored one and the written one is what
// the next read finds.
#[test]
fn prop_a_ripe_apply_writes_the_pool_it_read_with_the_queued_config() {
    prop_applying_a_pool_set_writes_the_queued_config_verbatim();
    // The pool it read, accrued once at its outgoing config.
    crate::certora_props_modular_admin::prop_an_apply_of_a_set_varying_status_fee_and_ltv_writes_the_pool_it_read();
}

#[test]
fn prop_a_status_write_lands_on_the_pool_it_read_and_carries_into_the_queue() {
    prop_a_status_written_after_the_queue_survives_the_apply();
}

// Each part of the two rules above reruns its whole rule's twin, which checks every part. The last test, a
// `written_pool_rules.rs` rule of its own, reruns the admin-gate twin of the same refusal.
#[test]
fn prop_a_ripe_apply_accrues_the_pool_it_read_once_at_its_outgoing_config() {
    prop_a_ripe_apply_writes_the_pool_it_read_with_the_queued_config();
}

#[test]
fn prop_a_ripe_apply_writes_the_accrued_pool_it_read_with_the_queued_config() {
    prop_a_ripe_apply_writes_the_pool_it_read_with_the_queued_config();
}

#[test]
fn prop_a_ripe_apply_empties_the_queue() {
    prop_a_ripe_apply_writes_the_pool_it_read_with_the_queued_config();
}

#[test]
fn prop_a_status_write_lands_on_the_pool_it_read() {
    prop_a_status_write_lands_on_the_pool_it_read_and_carries_into_the_queue();
}

#[test]
fn prop_a_status_write_carries_into_the_queued_set() {
    prop_a_status_write_lands_on_the_pool_it_read_and_carries_into_the_queue();
}

#[test]
fn prop_a_pool_set_is_refused_in_the_ledger_it_was_queued() {
    prop_a_queued_pool_set_cannot_be_applied_in_the_ledger_it_was_queued();
}
