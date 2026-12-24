//! Admin calls: the market-update and pool-set timelocks, the market-update bounds, the status setters, the admin
//! hand-over, the fee-map setters, and what these calls leave of a pool's accounting.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::Env;

use crate::{
    certora_spec::{auth_model::is_auth, external::plan_fee_payouts},
    constants::{
        BPS_FACTOR, MAX_BAD_DEBT_LOCK_D, MAX_COLLATERAL_VALUE_CENTS, MAX_RESERVES,
        MAX_UPDATE_IN_QUEUE_SECONDS, MIN_BAD_DEBT_LOCK_D, MIN_COLLATERAL_VALUE_CENTS,
        MIN_UPDATE_IN_QUEUE_SECONDS,
    },
    contract::{Market as _, MarketContract},
    pool::{Pool, PoolConfig, PoolFeeConfig, PoolHealthConfig, PoolStatus},
    spec_helpers::{nondet_address, nondet_pool},
    storage::{self, DataKey, MarketStatus, MarketUpdate, QueuedPoolSet},
};

/// An owned market with a stored admin, an update delay of `delay` and no queued market update.
fn seeded_market(e: &Env, delay: u64) -> soroban_sdk::Address {
    let admin = nondet_address(e);
    storage::set_admin(e, &admin);
    storage::set_is_owned(e, true);
    storage::set_update_in_queue_period(e, delay);
    let _ = storage::remove_market_config_update(e);
    admin
}

/// A pool in storage, so `apply_pool_set` takes its update branch instead of creating a pool. Its rate modifier of
/// 0 (`nondet_pool`) accrues no interest unless the accrual is summarized.
fn seeded_pool(e: &Env) -> soroban_sdk::Address {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    storage::set_pool(e, &pool.pool_address, &pool);
    pool.pool_address
}

/// A config whose status, borrow fee and open LTV are arbitrary and the rest the default, so an apply that moved
/// only one of them cannot pass for one that wrote the whole config.
fn nondet_queued_config() -> PoolConfig {
    PoolConfig {
        status: PoolStatus { flags: nondet() },
        fee_config: PoolFeeConfig { borrow_fee_bps: nondet(), ..Default::default() },
        health_config: PoolHealthConfig { open_ltv_bps: nondet(), ..Default::default() },
        ..Default::default()
    }
}

/// What an apply, which accrues first, leaves of the pool it read: one accrual at the outgoing config, stamped
/// now, the take-rate bucket grown by exactly the outgoing rate's share of the debt growth, a non-negative debt
/// never shrunk, and no other total moved. How much interest accrues is `pool_accrual_rules.rs`' claim;
/// `summaries::pool_accrue_interest` keeps each of these facts.
pub(crate) fn accrued_once_at_the_outgoing_curve(e: &Env, read: &Pool, written: &Pool) -> bool {
    let share = written.total_borrowed.checked_sub(read.total_borrowed).and_then(|growth| {
        growth.fixed_mul_floor(read.config.fee_config.take_rate_bps as i128, BPS_FACTOR)
    });
    written.last_accrual_timestamp == e.ledger().timestamp()
        && (read.total_borrowed < 0 || written.total_borrowed >= read.total_borrowed)
        && share.and_then(|share| read.take_rate_fees_sum.checked_add(share))
            == Some(written.take_rate_fees_sum)
        && written.total_available == read.total_available
        && written.total_j_tokens == read.total_j_tokens
        && written.total_d_tokens == read.total_d_tokens
        && written.total_collateral == read.total_collateral
        && written.operation_fees_sum == read.operation_fees_sum
}

/// `read` with the six fields an accrual writes taken from `written`.
#[cfg(any(feature = "certora-summaries", feature = "certora-modular"))]
pub(crate) fn with_the_accrual_of(written: &Pool, read: Pool) -> Pool {
    Pool {
        total_borrowed: written.total_borrowed,
        take_rate_fees_sum: written.take_rate_fees_sum,
        borrow_apr_bps: written.borrow_apr_bps,
        supply_apr_bps: written.supply_apr_bps,
        last_accrual_timestamp: written.last_accrual_timestamp,
        interest_rate_modifier_bps: written.interest_rate_modifier_bps,
        ..read
    }
}

/// Every code a pool's accrual refuses with: those of `summaries::pool_accrue_interest`
/// (`summary_rules::a_pool_accrual_fails_only_with_its_summarys_codes`).
pub(crate) fn is_accrual_refusal(code: &MCError) -> bool {
    matches!(
        code,
        MCError::InternalError
            | MCError::InvalidInputAmount
            | MCError::InvalidLoanPoolConfig
            | MCError::OverOrUnderflow
    )
}

/// Queues a pool set stamped at `queued_in_timestamp`, which `storage::queue_in_pool_set` would stamp now.
fn queue_pool_set_stamped(
    e: &Env,
    pool_address: &soroban_sdk::Address,
    new_config: PoolConfig,
    queued_in_timestamp: u64,
) {
    e.storage().persistent().set(
        &DataKey::QueuedPoolSet(pool_address.clone()),
        &QueuedPoolSet { new_config, queued_in_timestamp },
    );
}

/// **A non-zero delay refuses an apply in the ledger the market update was queued in**, and the update stays
/// queued.
#[rule]
pub fn a_queued_market_update_cannot_be_applied_in_the_ledger_it_was_queued() {
    let e = Env::default();
    let delay: u64 = nondet();
    cvlr_assume!(delay > 0);
    seeded_market(&e, delay);

    cvlr_assume!(storage::queue_in_market_config_update(&e, MAX_RESERVES, 0, 0).is_ok());

    cvlr_assert!(MarketContract::apply_market_update(e.clone()).is_err());
    cvlr_assert!(storage::get_market_config_update(&e).is_some());
}

/// **An apply succeeds and empties the market-update queue exactly once the delay has elapsed**, at any stamp and
/// any delay: before that it is refused with `MarketConfigUpdateIsNotYetApplicable` and the update stays queued,
/// and a stamp plus delay past `u64::MAX` is refused with `OverOrUnderflow`.
#[rule]
pub fn a_queued_market_update_lands_exactly_when_its_delay_has_elapsed() {
    let e = Env::default();
    let delay: u64 = nondet();
    seeded_market(&e, delay);
    let queued_in_timestamp: u64 = nondet();
    e.storage().instance().set(
        &DataKey::MarketConfigUpdate,
        &MarketUpdate {
            new_max_positions: MAX_RESERVES,
            new_min_collateral_value_cents: 0,
            new_bad_debt_lock_d: 0,
            queued_in_timestamp,
        },
    );

    let expected = match queued_in_timestamp.checked_add(delay) {
        None => Err(MCError::OverOrUnderflow),
        Some(ripe_at) if e.ledger().timestamp() < ripe_at => {
            Err(MCError::MarketConfigUpdateIsNotYetApplicable)
        }
        Some(_) => Ok(()),
    };

    cvlr_assert!(MarketContract::apply_market_update(e.clone()) == expected);
    cvlr_assert!(storage::get_market_config_update(&e).is_some() == expected.is_err());
}

/// An apply with an empty queue is refused and leaves the three live market settings as they were.
#[rule]
pub fn applying_with_nothing_queued_is_refused() {
    let e = Env::default();
    seeded_market(&e, 0);
    let (max_positions, min_collateral_value_cents, bad_debt_lock_d): (u32, i128, u64) =
        (storage::get_max_positions(&e), nondet(), nondet());
    storage::set_min_collateral_value_cents(&e, min_collateral_value_cents);
    storage::set_bad_debt_lock_d(&e, bad_debt_lock_d);

    cvlr_assert!(MarketContract::apply_market_update(e.clone()).is_err());
    cvlr_assert!(storage::get_max_positions(&e) == max_positions);
    cvlr_assert!(storage::get_min_collateral_value_cents(&e) == min_collateral_value_cents);
    cvlr_assert!(storage::get_bad_debt_lock_d(&e) == bad_debt_lock_d);
}

/// A successful cancel empties the slot: a later apply and a second cancel are both refused.
#[rule]
pub fn canceling_a_market_update_leaves_nothing_to_apply() {
    let e = Env::default();
    seeded_market(&e, 0);
    cvlr_assume!(storage::queue_in_market_config_update(&e, MAX_RESERVES, 0, 0).is_ok());

    cvlr_assume!(MarketContract::cancel_market_update(e.clone()).is_ok());

    cvlr_assert!(storage::get_market_config_update(&e).is_none());
    cvlr_assert!(MarketContract::apply_market_update(e.clone()).is_err());
    cvlr_assert!(MarketContract::cancel_market_update(e.clone()).is_err());
}

/// A successful cancel leaves the admin and the three live market settings as they were, at a live minimum
/// collateral value of 7 and lock of 11 against a queued update of 123 and 99.
#[rule]
pub fn canceling_a_market_update_leaves_the_live_config_untouched() {
    let e = Env::default();
    let admin = seeded_market(&e, 0);
    let (max_positions, min_collateral_value_cents, bad_debt_lock_d) =
        (storage::get_max_positions(&e), 7i128, 11u64);
    storage::set_min_collateral_value_cents(&e, min_collateral_value_cents);
    storage::set_bad_debt_lock_d(&e, bad_debt_lock_d);
    cvlr_assume!(storage::queue_in_market_config_update(&e, MAX_RESERVES, 123, 99).is_ok());

    cvlr_assume!(MarketContract::cancel_market_update(e.clone()).is_ok());

    cvlr_assert!(storage::get_max_positions(&e) == max_positions);
    cvlr_assert!(storage::get_min_collateral_value_cents(&e) == min_collateral_value_cents);
    cvlr_assert!(storage::get_bad_debt_lock_d(&e) == bad_debt_lock_d);
    cvlr_assert!(storage::get_admin(&e) == admin);
}

/// The queue slot is exclusive: with an update pending, a second queue is refused and the pending update keeps its
/// minimum collateral value.
#[rule]
pub fn a_queued_market_update_cannot_be_replaced_without_canceling() {
    let e = Env::default();
    seeded_market(&e, 0);
    cvlr_assume!(storage::queue_in_market_config_update(&e, MAX_RESERVES, 1, 0).is_ok());

    let (max_positions, min_collateral_value_cents, bad_debt_lock_d) =
        (nondet(), nondet(), nondet());
    cvlr_assert!(
        MarketContract::queue_in_market_update(
            e.clone(),
            max_positions,
            min_collateral_value_cents,
            bad_debt_lock_d
        )
        .is_err()
    );
    cvlr_assert!(
        storage::get_market_config_update(&e).unwrap().new_min_collateral_value_cents == 1
    );
}

/// **On an owned market with an empty queue, the authorized admin's market update is refused exactly outside its
/// bounds**, with its code, and queued as given inside them.
#[rule]
pub fn a_market_update_outside_its_bounds_is_refused() {
    let e = Env::default();
    let admin = seeded_market(&e, 0);
    cvlr_assume!(is_auth(&admin));

    let (max_positions, min_collateral_value_cents, bad_debt_lock_d): (u32, i128, u64) =
        (nondet(), nondet(), nondet());
    let in_bounds = (2..=MAX_RESERVES).contains(&max_positions)
        && (MIN_COLLATERAL_VALUE_CENTS..=MAX_COLLATERAL_VALUE_CENTS)
            .contains(&min_collateral_value_cents)
        && (MIN_BAD_DEBT_LOCK_D..=MAX_BAD_DEBT_LOCK_D).contains(&bad_debt_lock_d);
    let expected = if in_bounds {
        Ok(())
    } else if min_collateral_value_cents < 0 {
        Err(MCError::InvalidInputAmount)
    } else {
        Err(MCError::InvalidMarketConfigOrUpdate)
    };

    cvlr_assert!(
        MarketContract::queue_in_market_update(
            e.clone(),
            max_positions,
            min_collateral_value_cents,
            bad_debt_lock_d
        ) == expected
    );
    cvlr_assert!(
        storage::get_market_config_update(&e).map(|update| (
            update.new_max_positions,
            update.new_min_collateral_value_cents,
            update.new_bad_debt_lock_d
        )) == in_bounds.then_some((max_positions, min_collateral_value_cents, bad_debt_lock_d))
    );
}

/// Both market-status setters refuse a status word above 6, the last one `MarketStatus` decodes.
#[rule]
pub fn an_out_of_range_market_status_is_refused() {
    let e = Env::default();
    seeded_market(&e, 0);

    let new_status: u32 = nondet();
    cvlr_assume!(new_status > 6);

    cvlr_assert!(MarketContract::update_market_status(e.clone(), new_status).is_err());
    cvlr_assert!(MarketContract::fund_update_market_status(e.clone(), new_status).is_err());
}

/// The insurance fund can neither set nor lift an admin-protected status: `fund_update_market_status` is refused
/// whenever the stored or the requested status is admin-protected.
#[rule]
pub fn the_insurance_fund_cannot_move_an_admin_protected_status() {
    let e = Env::default();
    seeded_market(&e, 0);
    storage::set_insurance_fund(&e, &nondet_address(&e));

    let (old_status, new_status): (u32, u32) = (nondet(), nondet());
    cvlr_assume!(old_status <= 6 && new_status <= 6);
    let old = MarketStatus::try_from(old_status).unwrap();
    cvlr_assume!(
        old.is_admin_protected()
            || MarketStatus::try_from(new_status).unwrap().is_admin_protected()
    );
    storage::set_market_status(&e, &old);

    cvlr_assert!(MarketContract::fund_update_market_status(e.clone(), new_status).is_err());
}

/// **With no nominee stored, `accept_proposed_admin` is refused and the admin stays.**
#[rule]
pub fn a_nominee_that_was_never_proposed_cannot_take_the_market() {
    let e = Env::default();
    let admin = seeded_market(&e, 0);
    storage::remove_proposed_admin(&e);

    cvlr_assert!(MarketContract::accept_proposed_admin(e.clone()).is_err());
    cvlr_assert!(storage::get_admin(&e) == admin);
}

/// Proposing again replaces the nominee: after two proposals, a successful accept installs the second and clears
/// the slot.
#[rule]
pub fn proposing_a_new_nominee_replaces_the_old_one() {
    let e = Env::default();
    seeded_market(&e, 0);
    let (first, second) = (nondet_address(&e), nondet_address(&e));
    cvlr_assume!(first != second);

    cvlr_assume!(MarketContract::propose_new_admin(e.clone(), first.clone()).is_ok());
    cvlr_assume!(MarketContract::propose_new_admin(e.clone(), second.clone()).is_ok());
    cvlr_assume!(MarketContract::accept_proposed_admin(e.clone()).is_ok());

    cvlr_assert!(storage::get_admin(&e) == second);
    cvlr_assert!(storage::get_proposed_admin(&e).is_none());
}

/// A successful apply at a zero delay writes the three queued values and leaves the admin, oracle, fund, status,
/// delay, ownership and insolvency LTV as they were.
#[rule]
pub fn applying_a_market_update_writes_exactly_the_queued_values() {
    let e = Env::default();
    let admin = seeded_market(&e, 0);
    let insolvency_ltv_bps: i128 = nondet();
    storage::set_insolvency_ltv_bps(&e, insolvency_ltv_bps);
    let (oracle, insurance_fund) = (nondet_address(&e), nondet_address(&e));
    storage::set_oracle(&e, &oracle);
    storage::set_insurance_fund(&e, &insurance_fund);
    let status_index: u32 = nondet();
    cvlr_assume!(status_index <= 6);
    storage::set_market_status(&e, &MarketStatus::try_from(status_index).unwrap());

    let (max_positions, min_collateral_value_cents, bad_debt_lock_d): (u32, i128, u64) =
        (nondet(), nondet(), nondet());
    cvlr_assume!(
        storage::queue_in_market_config_update(
            &e,
            max_positions,
            min_collateral_value_cents,
            bad_debt_lock_d
        )
        .is_ok()
    );

    cvlr_assume!(MarketContract::apply_market_update(e.clone()).is_ok());

    cvlr_assert!(storage::get_max_positions(&e) == max_positions);
    cvlr_assert!(storage::get_min_collateral_value_cents(&e) == min_collateral_value_cents);
    cvlr_assert!(storage::get_bad_debt_lock_d(&e) == bad_debt_lock_d);
    cvlr_assert!(storage::get_insolvency_ltv_bps(&e) == insolvency_ltv_bps);
    cvlr_assert!(storage::get_admin(&e) == admin);
    cvlr_assert!(storage::get_oracle(&e) == oracle);
    cvlr_assert!(storage::get_insurance_fund(&e) == insurance_fund);
    cvlr_assert!(storage::get_market_status(&e) as u32 == status_index);
    cvlr_assert!(storage::get_update_in_queue_period(&e) == 0);
    cvlr_assert!(storage::get_is_owned(&e));
    cvlr_assert!(storage::get_market_config_update(&e).is_none());
}

/// **A successful apply on an existing pool writes the queued config verbatim and empties the queue**, for a config
/// of any status word, borrow fee and open LTV. `apply_pool_set` takes no signature; a later freeze survives through
/// the carry (`a_status_written_after_the_queue_survives_the_apply`).
#[rule]
pub fn applying_a_pool_set_writes_the_queued_config_verbatim() {
    let e = Env::default();
    seeded_market(&e, 0);
    let address = seeded_pool(&e);

    let queued = nondet_queued_config();
    cvlr_assume!(storage::queue_in_pool_set(&e, &address, &queued).is_ok());

    cvlr_assume!(MarketContract::apply_pool_set(e.clone(), address.clone()).is_ok());

    cvlr_assert!(Pool::try_get(&e, &address).unwrap().config == queued);
    cvlr_assert!(storage::get_queued_pool_set(&e, &address).is_none());
}

/// **A stored market status reads back as written.** A control on the prover build's encoding: the SDK
/// decodes an enum through `symbol_index_in_strs`, which the prover leaves unimplemented.
#[rule]
pub fn a_stored_market_status_reads_back_as_written() {
    let e = Env::default();
    let index: u32 = nondet();
    cvlr_assume!(index <= 6);
    let written = MarketStatus::try_from(index).unwrap();
    storage::set_market_status(&e, &written);
    let read = storage::get_market_status(&e);

    use MarketStatus::*;
    cvlr_assert!(matches!(
        (written, read),
        (Active, Active)
            | (BorrowFrozen, BorrowFrozen)
            | (BorrowFrozenByAdmin, BorrowFrozenByAdmin)
            | (DepositFrozen, DepositFrozen)
            | (DepositFrozenByAdmin, DepositFrozenByAdmin)
            | (Frozen, Frozen)
            | (FrozenByAdmin, FrozenByAdmin)
    ));
}

/// **A status word written after a default config is queued survives its apply**: the write is carried into the
/// queued set.
#[rule]
pub fn a_status_written_after_the_queue_survives_the_apply() {
    let e = Env::default();
    seeded_market(&e, 0);
    let address = seeded_pool(&e);
    cvlr_assume!(storage::queue_in_pool_set(&e, &address, &PoolConfig::default()).is_ok());

    let flags: u32 = nondet();
    cvlr_assume!(MarketContract::update_pool_status(e.clone(), address.clone(), flags).is_ok());
    cvlr_assume!(MarketContract::apply_pool_set(e.clone(), address.clone()).is_ok());

    cvlr_assert!(Pool::try_get(&e, &address).unwrap().config.status.flags == flags);
}

/// **Either setter's fee map, written while a set is queued, is carried into that set, and nothing else in it
/// moves**: with `applying_a_pool_set_writes_the_queued_config_verbatim`, a ripe apply cannot revert the
/// redirection, and the kept stamp restarts no delay. On a pool from `seeded_pool_owing_fees`, a set from
/// `nondet_queued_config` at any stamp and a one-beneficiary incoming map.
#[rule]
pub fn a_fee_map_written_while_a_set_is_queued_is_carried_into_it() {
    let e = Env::default();
    let address = seeded_pool_owing_fees(&e);
    let queued = nondet_queued_config();
    let stamp: u64 = nondet();
    queue_pool_set_stamped(&e, &address, queued.clone(), stamp);

    let mut incoming: soroban_sdk::Map<soroban_sdk::Address, u32> = soroban_sdk::Map::new(&e);
    incoming.set(nondet_address(&e), 10_000);
    let mut expected = queued;
    let take_rate: bool = nondet();
    let outcome = if take_rate {
        expected.fee_config.take_rate_beneficiaries = Some(incoming.clone());
        MarketContract::set_take_rate_fees_beneficiaries(e.clone(), address.clone(), incoming)
    } else {
        expected.fee_config.operation_fee_beneficiaries = Some(incoming.clone());
        MarketContract::set_operation_fees_beneficiaries(e.clone(), address.clone(), incoming)
    };
    cvlr_assume!(outcome.is_ok());

    cvlr_assert!(
        storage::get_queued_pool_set(&e, &address)
            == Some(QueuedPoolSet { new_config: expected, queued_in_timestamp: stamp })
    );
}

/// Reachability: an apply raises the live maximum positions from 2 to `MAX_RESERVES`.
#[rule]
pub fn a_market_update_that_lands_is_reachable() {
    let e = Env::default();
    seeded_market(&e, 0);
    storage::set_max_positions(&e, 2);
    cvlr_assume!(storage::queue_in_market_config_update(&e, MAX_RESERVES, 0, 0).is_ok());

    cvlr_assume!(MarketContract::apply_market_update(e.clone()).is_ok());

    cvlr_satisfy!(storage::get_max_positions(&e) == MAX_RESERVES);
}

/// **Of the eleven successful admin calls checked here, only `apply_pool_set` may move a pool's seven totals**, and
/// only by one accrual at the outgoing config (`accrued_once_at_the_outgoing_curve`); `seeded_pool` earns interest
/// only on the summarized `_over_steps` rerun. The market-update, market-status and pool-set-queue calls run on
/// fixed arguments; the fee-map setters are `redirecting_a_pools_fees_never_moves_the_lenders_claim`'s.
#[rule]
pub fn no_admin_configuration_call_moves_the_pool_accounting() {
    let e = Env::default();
    let _ = seeded_market(&e, 0);
    storage::set_insurance_fund(&e, &nondet_address(&e));
    storage::set_market_status(&e, &MarketStatus::Active);
    let address = seeded_pool(&e);

    let before = Pool::try_get(&e, &address).unwrap();

    let which: u32 = nondet();
    cvlr_assume!(which <= 10);
    let outcome = match which {
        0 => MarketContract::queue_in_market_update(e.clone(), MAX_RESERVES, 0, 0),
        1 => {
            cvlr_assume!(storage::queue_in_market_config_update(&e, MAX_RESERVES, 0, 0).is_ok());
            MarketContract::cancel_market_update(e.clone())
        }
        2 => {
            cvlr_assume!(storage::queue_in_market_config_update(&e, MAX_RESERVES, 0, 0).is_ok());
            MarketContract::apply_market_update(e.clone())
        }
        3 => MarketContract::update_market_status(e.clone(), 1),
        4 => MarketContract::fund_update_market_status(e.clone(), 1),
        5 => MarketContract::queue_in_pool_set(e.clone(), address.clone(), before.config.clone()),
        6 => {
            cvlr_assume!(storage::queue_in_pool_set(&e, &address, &before.config).is_ok());
            MarketContract::cancel_pool_set(e.clone(), address.clone())
        }
        7 => {
            let queued = with_a_take_rate(&before.config, nondet());
            cvlr_assume!(storage::queue_in_pool_set(&e, &address, &queued).is_ok());
            MarketContract::apply_pool_set(e.clone(), address.clone())
        }
        8 => MarketContract::update_pool_status(e.clone(), address.clone(), nondet()),
        9 => MarketContract::propose_new_admin(e.clone(), nondet_address(&e)),
        _ => {
            storage::set_proposed_admin(&e, &nondet_address(&e));
            MarketContract::accept_proposed_admin(e.clone())
        }
    };
    cvlr_assume!(outcome.is_ok());

    let after = Pool::try_get(&e, &address).unwrap();

    if which == 7 {
        cvlr_assert!(accrued_once_at_the_outgoing_curve(&e, &before, &after));
        return;
    }
    cvlr_assert!(after.total_available == before.total_available);
    cvlr_assert!(after.total_borrowed == before.total_borrowed);
    cvlr_assert!(after.total_j_tokens == before.total_j_tokens);
    cvlr_assert!(after.total_d_tokens == before.total_d_tokens);
    cvlr_assert!(after.total_collateral == before.total_collateral);
    cvlr_assert!(after.take_rate_fees_sum == before.take_rate_fees_sum);
    cvlr_assert!(after.operation_fees_sum == before.operation_fees_sum);
}

/// `config` with the take rate `take_rate_bps`, so an accrual that grows the debt at the incoming config shows in the
/// bucket.
pub(crate) fn with_a_take_rate(config: &PoolConfig, take_rate_bps: u32) -> PoolConfig {
    PoolConfig {
        fee_config: PoolFeeConfig { take_rate_bps, ..config.fee_config.clone() },
        ..config.clone()
    }
}

/// A pool on a `seeded_market`, accrued to now at `nondet_pool`'s rate modifier of 0, its cash, debt and fee buckets
/// in `0..=i64::MAX` with the take-rate bucket within cash, and each fee map naming one incumbent at 10 000 bps. The
/// insurance fund is seeded because both setters route through the distributor.
fn seeded_pool_owing_fees(e: &Env) -> soroban_sdk::Address {
    let _ = seeded_market(e, 0);
    storage::set_insurance_fund(e, &nondet_address(e));

    let mut pool = with_money_in_low_words(nondet_pool(e));
    pool.token_address = pool.pool_address.clone();
    pool.last_accrual_timestamp = e.ledger().timestamp();
    cvlr_assume!(pool.operation_fees_sum >= 0 && pool.operation_fees_sum <= i64::MAX as i128);
    cvlr_assume!(pool.take_rate_fees_sum <= pool.total_available);

    let mut incumbent: soroban_sdk::Map<soroban_sdk::Address, u32> = soroban_sdk::Map::new(e);
    incumbent.set(nondet_address(e), 10_000);
    pool.config.fee_config.take_rate_beneficiaries = Some(incumbent.clone());
    pool.config.fee_config.operation_fee_beneficiaries = Some(incumbent);
    storage::set_pool(e, &pool.pool_address, &pool);

    pool.pool_address
}

/// `pool` with its cash, debt and both fee buckets redrawn in `0..=i64::MAX`, the range `nondet_pool` and the
/// fee seeds already bound them to, with their high words a constant zero.
pub(crate) fn with_money_in_low_words(mut pool: Pool) -> Pool {
    let low = || (nondet::<u64>() >> 1) as i128;
    (pool.total_available, pool.total_borrowed, pool.take_rate_fees_sum, pool.operation_fees_sum) =
        (low(), low(), low(), low());
    pool
}

/// **Redirecting either fee map leaves the lenders' claim as it was**: the pool's supply, share, debt-share and
/// collateral totals stay put and its operation fees never grow. On a pool from `seeded_pool_owing_fees`, with a
/// one-beneficiary incoming map.
#[rule]
pub fn redirecting_a_pools_fees_never_moves_the_lenders_claim() {
    let e = Env::default();
    let address = seeded_pool_owing_fees(&e);
    let before = Pool::try_get(&e, &address).unwrap();
    let supply_before = before.total_supply().unwrap();

    let mut incoming: soroban_sdk::Map<soroban_sdk::Address, u32> = soroban_sdk::Map::new(&e);
    incoming.set(nondet_address(&e), 10_000);

    let take_rate: bool = nondet();
    let outcome = if take_rate {
        MarketContract::set_take_rate_fees_beneficiaries(e.clone(), address.clone(), incoming)
    } else {
        MarketContract::set_operation_fees_beneficiaries(e.clone(), address.clone(), incoming)
    };
    cvlr_assume!(outcome.is_ok());

    let after = Pool::try_get(&e, &address).unwrap();

    cvlr_assert!(after.total_supply().unwrap() == supply_before);
    cvlr_assert!(after.total_j_tokens == before.total_j_tokens);
    cvlr_assert!(after.total_d_tokens == before.total_d_tokens);
    cvlr_assert!(after.total_collateral == before.total_collateral);
    cvlr_assert!(after.operation_fees_sum <= before.operation_fees_sum);
}

/// **Redirecting the take-rate fees of a pool stamped before this ledger accrues the pool to now and, with every
/// payout received, leaves no take-rate fee it could pay**: the bucket is empty or at least the pool's cash, on a
/// `seeded_pool_owing_fees` whose incumbent takes the whole bucket. Interest accrues only on the summarized
/// `_over_steps` and `_over_modular` reruns, where the bucket shows the setter stores its accrual before it pays.
#[rule]
pub fn redirecting_the_take_rate_settles_the_accrual_before_it_pays() {
    let e = Env::default();
    let received: bool = nondet();
    plan_fee_payouts(&e, received);
    let address = seeded_pool_owing_fees(&e);
    let mut pool = Pool::try_get(&e, &address).unwrap();
    let stamp: u64 = nondet();
    cvlr_assume!(stamp < e.ledger().timestamp());
    pool.last_accrual_timestamp = stamp;
    storage::set_pool(&e, &address, &pool);

    let mut incoming: soroban_sdk::Map<soroban_sdk::Address, u32> = soroban_sdk::Map::new(&e);
    incoming.set(nondet_address(&e), 10_000);
    cvlr_assume!(
        MarketContract::set_take_rate_fees_beneficiaries(e.clone(), address.clone(), incoming)
            .is_ok()
    );

    let after = Pool::try_get(&e, &address).unwrap();
    cvlr_assert!(after.last_accrual_timestamp == e.ledger().timestamp());
    cvlr_assert!(
        !received
            || after.take_rate_fees_sum == 0
            || after.take_rate_fees_sum >= after.total_available
    );
}

/// Reachability: redirecting the take-rate fees of a pool accrued to this ledger empties a positive bucket.
#[rule]
pub fn a_fee_redirection_that_empties_a_bucket_is_reachable() {
    let e = Env::default();
    let address = seeded_pool_owing_fees(&e);
    cvlr_assume!(Pool::try_get(&e, &address).unwrap().take_rate_fees_sum > 0);

    let mut incoming: soroban_sdk::Map<soroban_sdk::Address, u32> = soroban_sdk::Map::new(&e);
    incoming.set(nondet_address(&e), 10_000);
    cvlr_assume!(
        MarketContract::set_take_rate_fees_beneficiaries(e.clone(), address.clone(), incoming)
            .is_ok()
    );

    cvlr_satisfy!(Pool::try_get(&e, &address).unwrap().take_rate_fees_sum == 0);
}

use crate::{
    constants::{
        POOL_STATUS_ADD_COLLATERAL_ENABLED, POOL_STATUS_BORROW_ENABLED,
        POOL_STATUS_DEPOSIT_ENABLED, POOL_STATUS_FLASH_LOAN_ENABLED,
    },
    error::MCError,
};

/// **On an owned market, the admin's `update_pool_status` stores any word verbatim on an existing pool**, and two
/// words that differ only in the 28 bits above the four gates decide the deposit, borrow, add-collateral and
/// flash-loan gates alike.
#[rule]
pub fn a_pool_status_word_is_stored_verbatim_and_its_unknown_bits_decide_nothing() {
    let e = Env::default();
    seeded_market(&e, 0);
    let address = seeded_pool(&e);

    let flags: u32 = nondet();
    cvlr_assert!(MarketContract::update_pool_status(e.clone(), address.clone(), flags).is_ok());
    let wide = Pool::try_get(&e, &address).unwrap();

    let known = flags
        & (POOL_STATUS_DEPOSIT_ENABLED
            | POOL_STATUS_BORROW_ENABLED
            | POOL_STATUS_ADD_COLLATERAL_ENABLED
            | POOL_STATUS_FLASH_LOAN_ENABLED);
    cvlr_assert!(MarketContract::update_pool_status(e.clone(), address.clone(), known).is_ok());
    let narrow = Pool::try_get(&e, &address).unwrap();

    cvlr_assert!(wide.config.status.flags == flags && narrow.config.status.flags == known);
    cvlr_assert!(
        wide.require_deposit_enabled().is_ok() == narrow.require_deposit_enabled().is_ok()
    );
    cvlr_assert!(wide.require_borrow_enabled().is_ok() == narrow.require_borrow_enabled().is_ok());
    cvlr_assert!(
        wide.require_add_collateral_enabled().is_ok()
            == narrow.require_add_collateral_enabled().is_ok()
    );
    cvlr_assert!(
        wide.require_flash_loan_enabled().is_ok() == narrow.require_flash_loan_enabled().is_ok()
    );
}

/// **`apply_pool_set`, which takes no signature, lands a queued config on an existing pool once**: a successful
/// apply writes it, and a repeat is refused with `PoolDoesNotHaveQueuedPoolSet`, leaving the config and the admin as
/// they were. The config is a `nondet_queued_config`.
#[rule]
pub fn an_apply_replays_the_admins_queued_config_exactly_once() {
    let e = Env::default();
    let admin = seeded_market(&e, 0);
    let address = seeded_pool(&e);

    let queued = nondet_queued_config();
    cvlr_assume!(Pool::try_get(&e, &address).unwrap().config != queued);
    cvlr_assume!(storage::queue_in_pool_set(&e, &address, &queued).is_ok());

    cvlr_assume!(MarketContract::apply_pool_set(e.clone(), address.clone()).is_ok());
    let landed = Pool::try_get(&e, &address).unwrap().config;
    cvlr_assert!(landed == queued);

    cvlr_assert!(
        MarketContract::apply_pool_set(e.clone(), address.clone())
            == Err(MCError::PoolDoesNotHaveQueuedPoolSet)
    );
    cvlr_assert!(Pool::try_get(&e, &address).unwrap().config == landed);
    cvlr_assert!(storage::get_admin(&e) == admin);
}

/// Reachability: an apply replaces a live config of non-zero status with a queued default of status 0. The ledger
/// time is the seeded pool's stamp, as in the native `witness_a_pool_set_a_stranger_can_apply_is_reachable`, so
/// the apply accrues nothing.
#[rule]
pub fn a_pool_set_a_stranger_can_apply_is_reachable() {
    let e = Env::default();
    seeded_market(&e, 0);
    let address = seeded_pool(&e);
    cvlr_assume!(e.ledger().timestamp() == 0);

    let queued = PoolConfig { status: PoolStatus { flags: 0 }, ..Default::default() };
    cvlr_assume!(Pool::try_get(&e, &address).unwrap().config.status.flags != 0);
    cvlr_assume!(storage::queue_in_pool_set(&e, &address, &queued).is_ok());

    cvlr_satisfy!(
        MarketContract::apply_pool_set(e.clone(), address.clone()).is_ok()
            && Pool::try_get(&e, &address).unwrap().config == queued
    );
}

/// **An apply in the ledger a pool set was queued is refused with `PoolSetIsNotYetApplicable`, and the set stays
/// queued**, at a delay inside the bounds it is stored with
/// (`lifecycle_rules::the_queue_period_is_stored_verbatim_inside_its_bounds`,
/// `lifecycle_rules::a_queue_period_outside_its_bounds_is_refused`) and a ledger time at least the longest delay
/// short of `u64::MAX`, assumed of the clock. `a_queued_pool_set_lands_exactly_when_its_delay_has_elapsed` covers
/// any stamp and delay.
#[rule]
pub fn a_queued_pool_set_cannot_be_applied_in_the_ledger_it_was_queued() {
    let e = Env::default();
    let delay: u64 = nondet();
    cvlr_assume!(MIN_UPDATE_IN_QUEUE_SECONDS <= delay && delay <= MAX_UPDATE_IN_QUEUE_SECONDS);
    cvlr_assume!(e.ledger().timestamp() <= u64::MAX - MAX_UPDATE_IN_QUEUE_SECONDS);
    seeded_market(&e, delay);
    let address = seeded_pool(&e);
    let queued = Pool::try_get(&e, &address).unwrap().config;

    cvlr_assume!(storage::queue_in_pool_set(&e, &address, &queued).is_ok());

    cvlr_assert!(
        MarketContract::apply_pool_set(e.clone(), address.clone())
            == Err(MCError::PoolSetIsNotYetApplicable)
    );
    cvlr_assert!(storage::get_queued_pool_set(&e, &address).is_some());
}

/// **An apply on an existing pool succeeds and consumes the queued set exactly once its delay has elapsed**, at
/// any stamp and delay, unless its accrual refuses, which a pool stamped this ledger never does. Before, it is
/// refused with `PoolSetIsNotYetApplicable` and the set stays queued; a stamp plus delay past `u64::MAX` is
/// refused with `OverOrUnderflow`.
#[rule]
pub fn a_queued_pool_set_lands_exactly_when_its_delay_has_elapsed() {
    let e = Env::default();
    let delay: u64 = nondet();
    seeded_market(&e, delay);
    let address = seeded_pool(&e);
    let queued_in_timestamp: u64 = nondet();
    queue_pool_set_stamped(&e, &address, nondet_queued_config(), queued_in_timestamp);
    let stamped_now =
        Pool::try_get(&e, &address).unwrap().last_accrual_timestamp == e.ledger().timestamp();

    let outcome = MarketContract::apply_pool_set(e.clone(), address.clone());

    match queued_in_timestamp.checked_add(delay) {
        None => cvlr_assert!(outcome == Err(MCError::OverOrUnderflow)),
        Some(ripe_at) if e.ledger().timestamp() < ripe_at => {
            cvlr_assert!(outcome == Err(MCError::PoolSetIsNotYetApplicable))
        }
        Some(_) => cvlr_assert!(
            outcome.is_ok() || (!stamped_now && outcome.as_ref().is_err_and(is_accrual_refusal))
        ),
    }
    cvlr_assert!(storage::get_queued_pool_set(&e, &address).is_some() == outcome.is_err());
}
