//! Rules of the `certora-modular` build for admin, fees, views and witnesses, and the proofs of `modular_admin.rs`'s
//! facts.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Address, BytesN, Env, IntoVal, Map, TryFromVal, Val, Vec as SorobanVec};

use crate::{
    accrual::AccrualModel,
    certora_spec::{
        admin_gate_rules::{
            accrued_once_at_the_outgoing_curve, is_accrual_refusal, with_a_take_rate,
            with_money_in_low_words, with_the_accrual_of,
        },
        auth_model::is_auth,
        conversions,
        modular_admin::{
            at_most_one_entry, config_check_answers_either_way, created_pool, patch_frame_only,
            queue_admin_shape_whole, queue_stamp_only, queue_status_and_stamp_only, reset,
            seed_queued_pool_set,
        },
        modular_liquidation::{CACHED_PRICES, arm},
        processor_steps::{self, POOL_FRESH},
        spec_helpers::{nondet_address, nondet_pool},
        steps::{self, any_stored_pool},
        view_rules::{any_entry_count, is_a_market_data_refusal, shares_short_of_the_whole},
    },
    constants::{
        MAX_RESERVES, MAX_TOKEN_DECIMALS, MAX_UPDATE_IN_QUEUE_SECONDS, MIN_UPDATE_IN_QUEUE_SECONDS,
    },
    contract::{Market as _, MarketContract, market_data_pass},
    error::MCError,
    interest_rate::{APY_SATURATING_APR_BPS, apy_bps_unsummarized},
    interest_rate_model::InterestRateModel,
    misc::PoolData,
    obligation::ObligationKey,
    pool::{Pool, PoolConfig, PoolFeeConfig, PoolHealthConfig, PoolStatus},
    processors::process_initialize_pool_unsummarized,
    storage::{
        self, DataKey, MarketStatus, QueuedPoolSet, get_queued_pool_set_unsummarized,
        patch_queued_pool_set_unsummarized, queue_in_pool_set_unsummarized,
        remove_queued_pool_set_unsummarized,
    },
};

/// The queued set storage holds for `pool_address`, as the kept original reads it.
fn held(e: &Env, pool_address: &Address) -> Option<(PoolConfig, u64)> {
    get_queued_pool_set_unsummarized(e, pool_address)
        .map(|set| (set.new_config, set.queued_in_timestamp))
}

/// Storage holds `config` queued at `stamp`.
fn holds(held: Option<(PoolConfig, u64)>, config: &PoolConfig, stamp: u64) -> bool {
    matches!(held, Some((ref c, t)) if t == stamp && same_config(c, config))
}

/// The raw entry under a key, compared by handle: equal handles are the very value, never decoded.
fn raw(e: &Env, key: &DataKey) -> Option<u64> {
    e.storage().persistent().get::<DataKey, Val>(key).map(|v| v.get_payload())
}

fn queued_key(pool_address: &Address) -> DataKey {
    DataKey::QueuedPoolSet(pool_address.clone())
}

/// A second address, and the raw entries under its queued-set key and its pool key, to show an operation
/// on the first leaves them.
fn bystander(e: &Env, pool_address: &Address) -> (Address, Option<u64>, Option<u64>) {
    let other = nondet_address(e);
    cvlr_assume!(other != *pool_address);
    let pool_key = DataKey::Pool(other.clone());
    (other.clone(), raw(e, &queued_key(&other)), raw(e, &pool_key))
}

fn untouched(e: &Env, (other, queued, pool): (Address, Option<u64>, Option<u64>)) -> bool {
    raw(e, &queued_key(&other)) == queued && raw(e, &DataKey::Pool(other)) == pool
}

fn raw_instance(e: &Env, key: &DataKey) -> Option<u64> {
    e.storage().instance().get::<DataKey, Val>(key).map(|v| v.get_payload())
}

/// One of the three writing queue operations on `pool_address`, the original's: 0 queues any config, 1 patches the
/// status word as `update_pool_status` does, else removes.
fn queue_operation(e: &Env, pool_address: &Address, operation: u8) {
    let config = any_stored_pool(e).config;
    let flags: u32 = nondet();
    match operation {
        0 => {
            let _ = queue_in_pool_set_unsummarized(e, pool_address, &config);
        }
        1 => {
            let _ = patch_queued_pool_set_unsummarized(e, pool_address, |queued| {
                queued.status.flags = flags;
            });
        }
        _ => {
            let _ = remove_queued_pool_set_unsummarized(e, pool_address);
        }
    }
}

/// `operation` on any address's queued set leaves what `observe` reads.
fn a_queue_operation_leaves<T: PartialEq>(operation: u8, observe: impl Fn(&Env, &Address) -> T) {
    reset();
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let before = observe(&e, &pool_address);
    queue_operation(&e, &pool_address, operation);
    cvlr_assert!(observe(&e, &pool_address) == before);
}

fn the_pools_own_entry(e: &Env, pool_address: &Address) -> Option<u64> {
    raw(e, &DataKey::Pool(pool_address.clone()))
}

/// The market globals' raw entries.
type Globals = (Option<u64>, Option<u64>, Option<u64>, Option<u64>, Option<u64>);

/// The admin, the market status, the queue delay, the ownership and the pool list, by raw entry.
fn the_market_globals(e: &Env, _: &Address) -> Globals {
    (
        raw_instance(e, &DataKey::Admin),
        raw_instance(e, &DataKey::MarketStatus),
        raw_instance(e, &DataKey::UpdateInQueuePeriod),
        raw_instance(e, &DataKey::IsOwned),
        raw(e, &DataKey::AllPools),
    )
}

type Six = (Option<u64>, Option<u64>, Option<u64>, Option<u64>, Option<u64>, Option<u64>);

/// The entries no other frame rule reads: the remaining instance keys, the pool's flash reservation and
/// `obligation`. With the own-entry, globals and other-pool rules this covers every kind of key the market stores
/// (`Accrual` and `GlobalState` are never stored), but no other pool's flash reservation.
fn the_rest(
    e: &Env,
    pool_address: &Address,
    obligation: &DataKey,
) -> (Six, Six, Option<u64>, Option<u64>) {
    (
        (
            raw_instance(e, &DataKey::Name),
            raw_instance(e, &DataKey::Oracle),
            raw_instance(e, &DataKey::DeployerHost),
            raw_instance(e, &DataKey::MaxPositions),
            raw_instance(e, &DataKey::FarmsContract),
            raw_instance(e, &DataKey::InsuranceFund),
        ),
        (
            raw_instance(e, &DataKey::InsolvencyLtvBps),
            raw_instance(e, &DataKey::EarnObligationSeed),
            raw_instance(e, &DataKey::MinCollateralValueCents),
            raw_instance(e, &DataKey::MarketConfigUpdate),
            raw_instance(e, &DataKey::ProposedAdmin),
            raw_instance(e, &DataKey::BadDebtLockDuration),
        ),
        raw_instance(e, &DataKey::FlashReserved(pool_address.clone())),
        raw(e, obligation),
    )
}

/// An obligation's key: any user, with no seed or a seed of one byte repeated.
fn any_obligation_key(e: &Env) -> DataKey {
    let seed =
        if nondet::<bool>() { None } else { Some(BytesN::from_array(e, &[nondet::<u8>(); 32])) };
    DataKey::Obligation(ObligationKey { user: nondet_address(e), seed })
}

/// `operation` on any address's queued set leaves every entry `the_rest` reads.
fn a_queue_operation_leaves_the_rest(operation: u8) {
    reset();
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let obligation = any_obligation_key(&e);
    let before = the_rest(&e, &pool_address, &obligation);
    queue_operation(&e, &pool_address, operation);
    cvlr_assert!(the_rest(&e, &pool_address, &obligation) == before);
}

/// **Queueing a set leaves every entry `the_rest` reads as it was.**
#[rule]
pub fn queueing_a_set_leaves_the_rest_of_storage() {
    a_queue_operation_leaves_the_rest(0);
}

/// **A status patch of a queued set leaves every entry `the_rest` reads as it was.**
#[rule]
pub fn patching_a_set_leaves_the_rest_of_storage() {
    a_queue_operation_leaves_the_rest(1);
}

/// **Removing a queued set leaves every entry `the_rest` reads as it was.**
#[rule]
pub fn removing_a_set_leaves_the_rest_of_storage() {
    a_queue_operation_leaves_the_rest(2);
}

/// **Queueing a set leaves the pool's own entry as it was.**
#[rule]
pub fn queueing_a_set_leaves_the_pools_own_entry() {
    a_queue_operation_leaves(0, the_pools_own_entry);
}

/// **A status patch of a queued set leaves the pool's own entry as it was.**
#[rule]
pub fn patching_a_set_leaves_the_pools_own_entry() {
    a_queue_operation_leaves(1, the_pools_own_entry);
}

/// **Removing a queued set leaves the pool's own entry as it was.**
#[rule]
pub fn removing_a_set_leaves_the_pools_own_entry() {
    a_queue_operation_leaves(2, the_pools_own_entry);
}

/// **Queueing a set leaves the market globals as they were.**
#[rule]
pub fn queueing_a_set_leaves_the_market_globals() {
    a_queue_operation_leaves(0, the_market_globals);
}

/// **A status patch of a queued set leaves the market globals as they were.**
#[rule]
pub fn patching_a_set_leaves_the_market_globals() {
    a_queue_operation_leaves(1, the_market_globals);
}

/// **Removing a queued set leaves the market globals as they were.**
#[rule]
pub fn removing_a_set_leaves_the_market_globals() {
    a_queue_operation_leaves(2, the_market_globals);
}

/// Storage holding a set queued at any stamp, written as the original writes one.
fn stored_set(e: &Env, pool_address: &Address) -> (PoolConfig, u64) {
    let (config, stamp): (PoolConfig, u64) = (any_stored_pool(e).config, nondet());
    let set = QueuedPoolSet { new_config: config.clone(), queued_in_timestamp: stamp };
    e.storage().persistent().set(&queued_key(pool_address), &set);
    (config, stamp)
}

/// **Reading a queued set answers by its raw entry's presence and leaves that entry the very value it was**, and
/// another address's set and pool entries as they were. With decoding a function of that value, a second read answers
/// as the first, which is what the record's reads assume.
#[rule]
pub fn reading_a_queued_pool_set_leaves_its_entry_as_it_was() {
    reset();
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let before = raw(&e, &queued_key(&pool_address));
    let others = bystander(&e, &pool_address);
    let read = get_queued_pool_set_unsummarized(&e, &pool_address);
    cvlr_assert!(read.is_some() == before.is_some());
    cvlr_assert!(raw(&e, &queued_key(&pool_address)) == before);
    cvlr_assert!(untouched(&e, others));
}

/// **Queueing over a queued set is refused and leaves its entry as it was; into an empty slot it succeeds**,
/// and no other address's set or pool entry moves.
#[rule]
pub fn queueing_a_pool_set_succeeds_exactly_into_an_empty_slot() {
    reset();
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let config = any_stored_pool(&e).config;
    let before = raw(&e, &queued_key(&pool_address));
    let others = bystander(&e, &pool_address);

    let outcome = queue_in_pool_set_unsummarized(&e, &pool_address, &config);

    if before.is_some() {
        cvlr_assert!(outcome == Err(MCError::PoolAlreadyContainsQueuedPoolSet));
        cvlr_assert!(raw(&e, &queued_key(&pool_address)) == before);
    } else {
        cvlr_assert!(outcome.is_ok());
    }
    cvlr_assert!(untouched(&e, others));
}

/// **A set queued into an empty slot reads back as the config stamped with the ledger's time.**
#[rule]
pub fn a_queued_pool_set_reads_back_as_the_config_at_the_ledger_time() {
    reset();
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let config = any_stored_pool(&e).config;
    cvlr_assume!(queue_in_pool_set_unsummarized(&e, &pool_address, &config).is_ok());
    cvlr_assert!(holds(held(&e, &pool_address), &config, e.ledger().timestamp()));
}

/// Storage holding a set queued into its empty slot at the ledger's time, as the original queues one.
fn queued_set(e: &Env, pool_address: &Address) -> (PoolConfig, u64) {
    let config = any_stored_pool(e).config;
    cvlr_assume!(queue_in_pool_set_unsummarized(e, pool_address, &config).is_ok());
    (config, e.ledger().timestamp())
}

/// **A patch of an empty slot answers `false` and queues nothing; of a queued set it rewrites the config in
/// place and keeps the stamp**, patched as `update_pool_status` does, the set stored at any stamp or queued
/// into the empty slot. No other address's set or pool entry moves.
#[rule]
pub fn a_patch_rewrites_the_queued_config_and_keeps_its_stamp() {
    reset();
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let flags: u32 = nondet();
    let others = bystander(&e, &pool_address);
    let empty = raw(&e, &queued_key(&pool_address)).is_none();

    if empty && nondet::<bool>() {
        let patched = patch_queued_pool_set_unsummarized(&e, &pool_address, |queued| {
            queued.status.flags = flags;
        });
        cvlr_assert!(!patched);
        cvlr_assert!(raw(&e, &queued_key(&pool_address)).is_none());
    } else {
        // A queue then a status write, as `update_pool_status` meets it, needs no premise linking a queued
        // set to a stored one.
        let (config, stamp) = if empty && nondet::<bool>() {
            queued_set(&e, &pool_address)
        } else {
            stored_set(&e, &pool_address)
        };
        let patched = patch_queued_pool_set_unsummarized(&e, &pool_address, |queued| {
            queued.status.flags = flags;
        });
        cvlr_assert!(patched);
        let mut expected = config;
        expected.status.flags = flags;
        cvlr_assert!(holds(held(&e, &pool_address), &expected, stamp));
    }
    cvlr_assert!(untouched(&e, others));
}

/// **A fee-map patch rewrites only that map of a set stored at any stamp and keeps the stamp**, either map, as the
/// two fee setters patch.
#[rule]
pub fn a_fee_map_patch_rewrites_only_that_map_and_keeps_the_stamp() {
    reset();
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let incoming = any_stored_pool(&e).config.fee_config.referrers;
    let take_rate: bool = nondet();
    let others = bystander(&e, &pool_address);
    let (config, stamp) = stored_set(&e, &pool_address);

    let carried = incoming.clone();
    let patched = patch_queued_pool_set_unsummarized(&e, &pool_address, |queued| {
        if take_rate {
            queued.fee_config.take_rate_beneficiaries = carried;
        } else {
            queued.fee_config.operation_fee_beneficiaries = carried;
        }
    });

    cvlr_assert!(patched);
    let mut expected = config;
    if take_rate {
        expected.fee_config.take_rate_beneficiaries = incoming;
    } else {
        expected.fee_config.operation_fee_beneficiaries = incoming;
    }
    cvlr_assert!(holds(held(&e, &pool_address), &expected, stamp));
    cvlr_assert!(untouched(&e, others));
}

// The facts below narrow the read-backs above to the default config, the admin shape or the stamp. A seed in a
// narrowed mode rests on the stored set's read-back, which stores the very entry it stands for.

/// **The default config queued into an empty slot reads back with its status, stamped with the ledger's
/// time.**
#[rule]
pub fn the_default_config_queued_reads_back_with_its_status_at_the_ledger_time() {
    reset();
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let config = PoolConfig::default();
    cvlr_assume!(queue_in_pool_set_unsummarized(&e, &pool_address, &config).is_ok());
    cvlr_assert!(matches!(held(&e, &pool_address), Some((c, t))
        if c.status.flags == config.status.flags && t == e.ledger().timestamp()));
}

/// **A set of `nondet_queued_config`'s shape stored at any stamp reads back with its status and that stamp**:
/// what `seed_queued_pool_set` stands for in a narrowed mode.
#[rule]
pub fn a_stored_set_of_the_admin_shape_reads_back_with_its_status_and_stamp() {
    reset();
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let (config, stamp) = (nondet_queued_config(), nondet::<u64>());
    let set = QueuedPoolSet { new_config: config.clone(), queued_in_timestamp: stamp };
    e.storage().persistent().set(&queued_key(&pool_address), &set);
    cvlr_assert!(matches!(held(&e, &pool_address), Some((c, t))
        if c.status.flags == config.status.flags && t == stamp));
}

/// **The default config queued into an empty slot, then patched with a status word as `update_pool_status`
/// patches it, reads back with that word, stamped with the ledger's time.**
#[rule]
pub fn a_status_patch_of_the_queued_default_config_reads_back_with_the_flags_and_the_stamp() {
    reset();
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let flags: u32 = nondet();
    cvlr_assume!(queue_in_pool_set_unsummarized(&e, &pool_address, &PoolConfig::default()).is_ok());

    let patched = patch_queued_pool_set_unsummarized(&e, &pool_address, |queued| {
        queued.status.flags = flags;
    });

    cvlr_assert!(patched);
    cvlr_assert!(matches!(held(&e, &pool_address), Some((c, t))
        if c.status.flags == flags && t == e.ledger().timestamp()));
}

/// **A set queued into an empty slot reads back stamped with the ledger's time**, whatever its config: what
/// a rule in `queue_stamp_only` relies on.
#[rule]
pub fn a_queued_pool_set_reads_back_stamped_with_the_ledger_time() {
    reset();
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let config = any_stored_pool(&e).config;
    cvlr_assume!(queue_in_pool_set_unsummarized(&e, &pool_address, &config).is_ok());
    cvlr_assert!(matches!(held(&e, &pool_address), Some((_, t)) if t == e.ledger().timestamp()));
}

/// A set of `nondet_queued_config`'s shape queued into an empty slot, read back. The parts below each assert one
/// `part` of `holds` and conjoin to it, as their groups split `same_config`'s terms each once: the whole read-back at
/// that shape.
fn a_queued_set_of_the_admin_shape_reads_back(
    part: impl Fn(&PoolConfig, u64, &PoolConfig, u64) -> bool,
) {
    reset();
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let config = nondet_queued_config();
    cvlr_assume!(queue_in_pool_set_unsummarized(&e, &pool_address, &config).is_ok());
    let read = held(&e, &pool_address);
    cvlr_assert!(matches!(read, Some((ref c, t)) if part(c, t, &config, e.ledger().timestamp())));
}

/// **A set of the admin shape queued into an empty slot reads back stamped with the ledger's time.**
#[rule]
pub fn a_queued_set_of_the_admin_shape_reads_back_stamped_with_the_ledger_time() {
    a_queued_set_of_the_admin_shape_reads_back(|_, t, _, now| t == now);
}

/// **A set of the admin shape queued into an empty slot reads back with its curve's base rate and first
/// kink.**
#[rule]
pub fn a_queued_set_of_the_admin_shape_reads_back_its_base_rate_and_first_kink() {
    a_queued_set_of_the_admin_shape_reads_back(|c, _, d, _| same_base_and_first_kink(c, d));
}

/// **A set of the admin shape queued into an empty slot reads back with its curve's second kink and cap.**
#[rule]
pub fn a_queued_set_of_the_admin_shape_reads_back_its_second_kink_and_cap() {
    a_queued_set_of_the_admin_shape_reads_back(|c, _, d, _| same_second_kink_and_cap(c, d));
}

/// **A set of the admin shape queued into an empty slot reads back with its supply, utilization and
/// scarcity limits.**
#[rule]
pub fn a_queued_set_of_the_admin_shape_reads_back_its_health_limits() {
    a_queued_set_of_the_admin_shape_reads_back(|c, _, d, _| same_health_limits(c, d));
}

/// **A set of the admin shape queued into an empty slot reads back with its LTV and liquidation terms.**
#[rule]
pub fn a_queued_set_of_the_admin_shape_reads_back_its_ltv_and_liquidation_terms() {
    a_queued_set_of_the_admin_shape_reads_back(|c, _, d, _| same_ltv_and_liquidation_terms(c, d));
}

/// **A set of the admin shape queued into an empty slot reads back with its fee rates.**
#[rule]
pub fn a_queued_set_of_the_admin_shape_reads_back_its_fee_rates() {
    a_queued_set_of_the_admin_shape_reads_back(|c, _, d, _| same_fee_rates(c, d));
}

/// **A set of the admin shape queued into an empty slot reads back with its fee maps.**
#[rule]
pub fn a_queued_set_of_the_admin_shape_reads_back_its_fee_maps() {
    a_queued_set_of_the_admin_shape_reads_back(|c, _, d, _| same_fee_maps(c, d));
}

/// **A set of the admin shape queued into an empty slot reads back with its status word and targets.**
#[rule]
pub fn a_queued_set_of_the_admin_shape_reads_back_its_status_and_targets() {
    a_queued_set_of_the_admin_shape_reads_back(|c, _, d, _| same_status_and_targets(c, d));
}

// Each witness below is a fact's body with its asserts dropped and its inputs pinned, so a trace of one is a trace of
// the fact. Each runs the five conversions' originals, so no summary is on its path and a trace is a run of the code.

/// The five conversion records run their originals from here on.
fn with_the_original_conversions() {
    conversions::health::run_the_original();
    conversions::curve::run_the_original();
    conversions::fees::run_the_original();
    conversions::config::run_the_original();
    conversions::pool_data::run_the_original();
}

/// Reachability: a read finds a set after the default config is queued into an empty slot, so
/// `a_queued_pool_set_reads_back_as_the_config_at_the_ledger_time` is not vacuous.
#[rule]
pub fn a_read_back_of_a_freshly_queued_set_is_reachable() {
    reset();
    with_the_original_conversions();
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let config = any_stored_pool(&e).config;
    cvlr_assume!(same_config(&config, &PoolConfig::default()));
    cvlr_assume!(queue_in_pool_set_unsummarized(&e, &pool_address, &config).is_ok());
    cvlr_satisfy!(held(&e, &pool_address).is_some());
}

/// Reachability: a read finds a set after the default config is stored at some stamp, so
/// `a_stored_set_of_the_admin_shape_reads_back_with_its_status_and_stamp` is not vacuous.
#[rule]
pub fn a_read_back_of_a_stored_set_of_the_admin_shape_is_reachable() {
    reset();
    with_the_original_conversions();
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let (config, stamp) = (nondet_queued_config(), nondet::<u64>());
    cvlr_assume!(same_config(&config, &PoolConfig::default()));
    let set = QueuedPoolSet { new_config: config.clone(), queued_in_timestamp: stamp };
    e.storage().persistent().set(&queued_key(&pool_address), &set);
    cvlr_satisfy!(held(&e, &pool_address).is_some());
}

/// Reachability: a read finds a set after the default config, drawn as the admin shape, is queued into an empty
/// slot, so the admin-shape read-back parts (`a_queued_set_of_the_admin_shape_reads_back`) are not vacuous.
#[rule]
pub fn a_read_back_of_a_queued_set_of_the_admin_shape_is_reachable() {
    reset();
    with_the_original_conversions();
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let config = nondet_queued_config();
    cvlr_assume!(same_config(&config, &PoolConfig::default()));
    cvlr_assume!(queue_in_pool_set_unsummarized(&e, &pool_address, &config).is_ok());
    cvlr_satisfy!(held(&e, &pool_address).is_some());
}

/// Reachability: a patch of an empty slot answers `false` with a bystander's set and pool entries as they were, so
/// the empty-slot branch of `a_patch_rewrites_the_queued_config_and_keeps_its_stamp` is not vacuous.
#[rule]
pub fn a_patch_of_an_empty_slot_is_reachable() {
    reset();
    with_the_original_conversions();
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let flags: u32 = nondet();
    let others = bystander(&e, &pool_address);
    cvlr_assume!(raw(&e, &queued_key(&pool_address)).is_none());
    let patched = patch_queued_pool_set_unsummarized(&e, &pool_address, |queued| {
        queued.status.flags = flags;
    });
    cvlr_satisfy!(!patched && untouched(&e, others));
}

/// **A removal empties a queued slot; with nothing queued it is refused**, and no other address's set or pool
/// entry moves.
#[rule]
pub fn removing_a_queued_pool_set_empties_its_slot_or_refuses_an_empty_one() {
    reset();
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let before = raw(&e, &queued_key(&pool_address));
    let others = bystander(&e, &pool_address);

    let outcome = remove_queued_pool_set_unsummarized(&e, &pool_address);

    if before.is_some() {
        cvlr_assert!(outcome.is_ok());
    } else {
        cvlr_assert!(outcome == Err(MCError::PoolDoesNotHaveQueuedPoolSet));
    }
    cvlr_assert!(raw(&e, &queued_key(&pool_address)).is_none());
    cvlr_assert!(untouched(&e, others));
}

/// **Creating a pool over an existing one is refused, writes no pool and leaves the list; otherwise it either refuses
/// with `TokenDecimalsUnsupported`, writing no pool and leaving the list, or succeeds, writes one pool,
/// `created_pool` but for the token's name, symbol and decimals, which are not checked against the token, and
/// appends its address to the list.**
#[rule]
pub fn creating_a_pool_writes_the_created_pool_and_lists_it_or_refuses_an_existing_one() {
    reset();
    let e = Env::default();
    let token = nondet_address(&e);
    let config = any_stored_pool(&e).config;
    let existed = storage::pool_exists(&e, &token);
    let listed = raw(&e, &DataKey::AllPools);
    let count = storage::get_all_pools(&e).len();
    steps::count_writes();

    let outcome = process_initialize_pool_unsummarized(&e, &token, &config);

    let (pool_writes, last_write, _) = steps::writes();
    if existed {
        cvlr_assert!(outcome == Err(MCError::InvalidInitialization));
        cvlr_assert!(pool_writes == 0);
        cvlr_assert!(raw(&e, &DataKey::AllPools) == listed);
    } else if outcome == Err(MCError::TokenDecimalsUnsupported) {
        cvlr_assert!(pool_writes == 0);
        cvlr_assert!(raw(&e, &DataKey::AllPools) == listed);
    } else {
        cvlr_assert!(outcome == Ok(token.clone()));
        cvlr_assert!(pool_writes == 1 && last_write == Some(token.clone()));
        let pool = Pool::try_get(&e, &token).unwrap();
        let answers = (pool.name.clone(), pool.token_symbol.clone(), pool.token_decimals);
        let expected = created_pool(&e, &token, &config, answers);
        cvlr_assert!(pool == expected);
        // The address is pushed once, at the end: what `storage::register_pool` does, which the summary calls.
        let after = storage::get_all_pools(&e);
        cvlr_assert!(after.len() == count + 1 && after.get(count) == Some(token));
    }
}

/// **Creating a pool for a token past 38 decimals is refused with `TokenDecimalsUnsupported`**: for a token with no
/// pool, creation either stores a pool of at most `MAX_TOKEN_DECIMALS` decimals or refuses with that code. That the
/// stored decimals are the token's answer is read from the code.
#[rule]
pub fn creating_a_pool_refuses_a_token_past_38_decimals() {
    reset();
    let e = Env::default();
    let token = nondet_address(&e);
    cvlr_assume!(!storage::pool_exists(&e, &token));
    let config = any_stored_pool(&e).config;

    match process_initialize_pool_unsummarized(&e, &token, &config) {
        Ok(_) => {
            cvlr_assert!(Pool::try_get(&e, &token).unwrap().token_decimals <= MAX_TOKEN_DECIMALS)
        }
        Err(code) => cvlr_assert!(code == MCError::TokenDecimalsUnsupported),
    }
}

/// An original rule of the prover build, the same body after `modular_admin::reset` and the modes named after `;`,
/// if any, on this build.
macro_rules! over_modular {
    ($($name:ident => $original:path $(; $mode:ident)*),* $(,)?) => {
        $(
            #[rule]
            pub fn $name() {
                reset();
                $($mode();)*
                $original();
            }
        )*
    };
}

over_modular! {
    // It queues a set of the admin shape and reads it back whole.
    applying_a_pool_set_writes_the_queued_config_verbatim_over_modular => crate::certora_spec::admin_gate_rules::applying_a_pool_set_writes_the_queued_config_verbatim; queue_admin_shape_whole,
    // It observes the applied status alone.
    a_status_written_after_the_queue_survives_the_apply_over_modular => crate::certora_spec::admin_gate_rules::a_status_written_after_the_queue_survives_the_apply; queue_status_and_stamp_only,
    // It never reads the queued set back.
    a_pool_status_word_is_stored_verbatim_and_its_unknown_bits_decide_nothing_over_modular => crate::certora_spec::admin_gate_rules::a_pool_status_word_is_stored_verbatim_and_its_unknown_bits_decide_nothing; patch_frame_only,
    // The apply refuses before it reads the config.
    a_queued_pool_set_cannot_be_applied_in_the_ledger_it_was_queued_over_modular => crate::certora_spec::admin_gate_rules::a_queued_pool_set_cannot_be_applied_in_the_ledger_it_was_queued; queue_stamp_only,
    each_farm_setter_writes_only_its_own_field_over_modular => crate::certora_spec::farm_rules::each_farm_setter_writes_only_its_own_field,
    // The setter's patch is never read back here, and the setter is assumed to succeed.
    redirecting_the_take_rate_settles_the_accrual_before_it_pays_over_modular => crate::certora_spec::admin_gate_rules::redirecting_the_take_rate_settles_the_accrual_before_it_pays; patch_frame_only; config_check_answers_either_way,
    // It asserts only the admin's signature, taken before the check; the default config holds no fee map.
    only_the_admin_can_queue_a_pool_configuration_over_modular => crate::certora_spec::auth_rules::only_the_admin_can_queue_a_pool_configuration; config_check_answers_either_way,
}

/// An owned market whose admin is known, with the pool-set delay given (`admin_gate_rules::seeded_market`).
fn seeded_market(e: &Env, delay: u64) -> Address {
    let admin = nondet_address(e);
    storage::set_admin(e, &admin);
    storage::set_is_owned(e, true);
    storage::set_update_in_queue_period(e, delay);
    let _ = storage::remove_market_config_update(e);
    admin
}

/// A pool in storage, so an apply takes its update branch (`admin_gate_rules::seeded_pool`).
fn seeded_pool(e: &Env) -> Address {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    storage::set_pool(e, &pool.pool_address, &pool);
    pool.pool_address
}

/// `config` has `nondet_queued_config`'s shape: its status, borrow fee and open LTV any, the rest the default.
pub(crate) fn of_the_admin_shape(config: &PoolConfig) -> bool {
    let default = PoolConfig::default();
    let mut shaped = config.clone();
    shaped.status = default.status;
    shaped.fee_config.borrow_fee_bps = default.fee_config.borrow_fee_bps;
    shaped.health_config.open_ltv_bps = default.health_config.open_ltv_bps;
    same_config(&shaped, &default)
}

/// `admin_gate_rules::nondet_queued_config`: status, borrow fee and open LTV arbitrary.
fn nondet_queued_config() -> PoolConfig {
    PoolConfig {
        status: PoolStatus { flags: nondet() },
        fee_config: PoolFeeConfig { borrow_fee_bps: nondet(), ..Default::default() },
        health_config: PoolHealthConfig { open_ltv_bps: nondet(), ..Default::default() },
        ..Default::default()
    }
}

/// **A queued pool set is applied exactly once its delay has elapsed**: a stamp plus delay past `u64` is refused as an
/// overflow, an early apply as not yet applicable, and a ripe one succeeds or, on a pool not accrued this ledger,
/// refuses with an accrual code; the set stays queued exactly when refused. The `admin_gate_rules` rule reads only the
/// stamp, which the record keeps (`a_stored_set_of_the_admin_shape_reads_back_with_its_status_and_stamp`).
#[rule]
pub fn a_queued_pool_set_lands_exactly_when_its_delay_has_elapsed_over_modular() {
    reset();
    queue_stamp_only();
    let e = Env::default();
    let delay: u64 = nondet();
    seeded_market(&e, delay);
    let address = seeded_pool(&e);
    let queued_in_timestamp: u64 = nondet();
    seed_queued_pool_set(&e, &address, &nondet_queued_config(), queued_in_timestamp);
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

/// `admin_gate_rules::seeded_pool_owing_fees`: a pool accrued now, its money and fee buckets in `0..=i64::MAX`, the
/// take-rate bucket within the cash, one beneficiary at 10 000 bps in each map.
fn seeded_pool_owing_fees(e: &Env) -> Address {
    let _ = seeded_market(e, 0);
    storage::set_insurance_fund(e, &nondet_address(e));

    let mut pool = with_money_in_low_words(nondet_pool(e));
    pool.token_address = pool.pool_address.clone();
    pool.last_accrual_timestamp = e.ledger().timestamp();
    cvlr_assume!(pool.operation_fees_sum >= 0 && pool.operation_fees_sum <= i64::MAX as i128);
    cvlr_assume!(pool.take_rate_fees_sum <= pool.total_available);

    let mut incumbent: Map<Address, u32> = Map::new(e);
    incumbent.set(nondet_address(e), 10_000);
    pool.config.fee_config.take_rate_beneficiaries = Some(incumbent.clone());
    pool.config.fee_config.operation_fee_beneficiaries = Some(incumbent);
    storage::set_pool(e, &pool.pool_address, &pool);

    pool.pool_address
}

/// `admin_gate_rules::a_fee_map_written_while_a_set_is_queued_is_carried_into_it` for one setter: a one-beneficiary
/// map, a set of the admin shape seeded at any stamp, the setter assumed to succeed. The original draws the setter,
/// so it is the conjunction of the two rules below.
fn a_fee_map_written_while_a_set_is_queued_is_carried_into_it(take_rate: bool) {
    reset();
    // The take-rate setter accrues the seeded pool, stamped now: asserted a no-op (`POOL_FRESH`).
    if take_rate {
        processor_steps::arm(POOL_FRESH);
    }
    // The setter is assumed to succeed, and every fee map here holds at most one entry.
    config_check_answers_either_way();
    // Both parts pay their one share by case.
    steps::fee_shares_by_case(true);
    let e = Env::default();
    let address = seeded_pool_owing_fees(&e);
    let queued = nondet_queued_config();
    let stamp: u64 = nondet();
    seed_queued_pool_set(&e, &address, &queued, stamp);

    let mut incoming: Map<Address, u32> = Map::new(&e);
    incoming.set(nondet_address(&e), 10_000);
    let mut expected = queued;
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

/// **A take-rate map written while a set is queued is carried into it, nothing else in it moving.**
#[rule]
pub fn a_take_rate_map_written_while_a_set_is_queued_is_carried_into_it_over_modular() {
    a_fee_map_written_while_a_set_is_queued_is_carried_into_it(true);
}

/// **An operation-fee map written while a set is queued is carried into it, nothing else in it moving.**
#[rule]
pub fn an_operation_fee_map_written_while_a_set_is_queued_is_carried_into_it_over_modular() {
    a_fee_map_written_while_a_set_is_queued_is_carried_into_it(false);
}

/// `admin_gate_rules::redirecting_a_pools_fees_never_moves_the_lenders_claim` for one setter and a one-beneficiary
/// map, the setter assumed to succeed, asserting what it unwraps; the original draws the setter, so it is the
/// conjunction of the two rules below.
fn redirecting_a_pools_fees_never_moves_the_lenders_claim(take_rate: bool) {
    reset();
    // The take-rate setter accrues the seeded pool, stamped now: asserted a no-op (`POOL_FRESH`).
    if take_rate {
        processor_steps::arm(POOL_FRESH);
    }
    // The setter's patch is never read back here: rest on its frame facts alone.
    patch_frame_only();
    // The setter is assumed to succeed: its config check may answer either way.
    config_check_answers_either_way();
    // Both parts pay their one share by case.
    steps::fee_shares_by_case(true);
    let e = Env::default();
    let address = seeded_pool_owing_fees(&e);
    let before = Pool::try_get(&e, &address);
    let mut incoming: Map<Address, u32> = Map::new(&e);
    incoming.set(nondet_address(&e), 10_000);
    let outcome = if take_rate {
        MarketContract::set_take_rate_fees_beneficiaries(e.clone(), address.clone(), incoming)
    } else {
        MarketContract::set_operation_fees_beneficiaries(e.clone(), address.clone(), incoming)
    };
    cvlr_assume!(outcome.is_ok());
    let after = Pool::try_get(&e, &address);
    cvlr_assert!(before.is_ok() && after.is_ok());
    if let (Ok(before), Ok(after)) = (before, after) {
        let supply_before = before.total_supply();
        cvlr_assert!(supply_before.is_ok() && after.total_supply() == supply_before);
        cvlr_assert!(after.total_j_tokens == before.total_j_tokens);
        cvlr_assert!(after.total_d_tokens == before.total_d_tokens);
        cvlr_assert!(after.total_collateral == before.total_collateral);
        cvlr_assert!(after.operation_fees_sum <= before.operation_fees_sum);
    }
}

/// **Redirecting a pool's take-rate fees never moves the lenders' claim.**
#[rule]
pub fn redirecting_a_pools_take_rate_fees_never_moves_the_lenders_claim_over_modular() {
    redirecting_a_pools_fees_never_moves_the_lenders_claim(true);
}

/// **Redirecting a pool's operation fees never moves the lenders' claim.**
#[rule]
pub fn redirecting_a_pools_operation_fees_never_moves_the_lenders_claim_over_modular() {
    redirecting_a_pools_fees_never_moves_the_lenders_claim(false);
}

/// A config whose three fee maps hold at most one entry each, every other field any: the scope
/// `modular_admin::validate_config` asserts in `config_check_answers_either_way`.
fn a_config_with_small_fee_maps(e: &Env) -> PoolConfig {
    let config = any_stored_pool(e).config;
    let fees = &config.fee_config;
    cvlr_assume!(
        at_most_one_entry(&fees.take_rate_beneficiaries)
            && at_most_one_entry(&fees.operation_fee_beneficiaries)
            && at_most_one_entry(&fees.referrers)
    );
    config
}

/// **The pool config check answers `Ok` or `InvalidLoanPoolConfig`**, for a config whose fee maps hold at
/// most one entry each, against any current config or none.
#[rule]
pub fn the_pool_config_check_answers_ok_or_its_refusal() {
    reset();
    let e = Env::default();
    let config = a_config_with_small_fee_maps(&e);
    let current = nondet::<bool>().then(|| any_stored_pool(&e).config);
    let outcome = config.validate_unsummarized(current);
    cvlr_assert!(matches!(outcome, Ok(()) | Err(MCError::InvalidLoanPoolConfig)));
}

/// Any one of the entries `the_rest`, `the_market_globals`, the pool's own entry and its queued set read,
/// in the storage they read it from: its key encoded once, and whether it is an instance entry.
fn any_market_entry(e: &Env, pool_address: &Address, obligation: &DataKey) -> (Val, bool) {
    market_entry(e, pool_address, obligation, nondet())
}

/// `any_market_entry`'s entry `which`, the queued set from 20 up.
fn market_entry(e: &Env, pool_address: &Address, obligation: &DataKey, which: u8) -> (Val, bool) {
    let pool = || pool_address.clone();
    let (key, instance) = match which {
        0 => (DataKey::Name, true),
        1 => (DataKey::Oracle, true),
        2 => (DataKey::DeployerHost, true),
        3 => (DataKey::MaxPositions, true),
        4 => (DataKey::FarmsContract, true),
        5 => (DataKey::InsuranceFund, true),
        6 => (DataKey::InsolvencyLtvBps, true),
        7 => (DataKey::EarnObligationSeed, true),
        8 => (DataKey::MinCollateralValueCents, true),
        9 => (DataKey::MarketConfigUpdate, true),
        10 => (DataKey::ProposedAdmin, true),
        11 => (DataKey::BadDebtLockDuration, true),
        12 => (DataKey::FlashReserved(pool()), true),
        13 => return (obligation.into_val(e), false),
        14 => (DataKey::Admin, true),
        15 => (DataKey::MarketStatus, true),
        16 => (DataKey::UpdateInQueuePeriod, true),
        17 => (DataKey::IsOwned, true),
        18 => (DataKey::AllPools, false),
        19 => (DataKey::Pool(pool()), false),
        _ => (queued_key(pool_address), false),
    };
    (key.into_val(e), instance)
}

/// `any_market_entry` of any pool address and an obligation `any_obligation_key` draws: with the record's write
/// counts (`steps::writes`), a frame rule on it covers every entry the market stores.
pub(crate) fn any_entry(e: &Env) -> (Val, bool) {
    any_market_entry(e, &nondet_address(e), &any_obligation_key(e))
}

#[inline(always)]
pub(crate) fn entry_at(e: &Env, (key, instance): &(Val, bool)) -> Option<u64> {
    let held = if *instance {
        e.storage().instance().get::<Val, Val>(key)
    } else {
        e.storage().persistent().get::<Val, Val>(key)
    };
    held.map(|v| v.get_payload())
}

/// **The pool config check leaves every entry the market uses as it was**, for any pool and an obligation
/// `any_obligation_key` draws, and a config whose fee maps hold at most one entry each. A run checks one of the 21
/// entries, drawn, so the rule covers them all.
#[rule]
pub fn the_pool_config_check_writes_nothing() {
    reset();
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let obligation = any_obligation_key(&e);
    let entry = any_market_entry(&e, &pool_address, &obligation);
    let before = entry_at(&e, &entry);
    let config = a_config_with_small_fee_maps(&e);
    let current = nondet::<bool>().then_some(any_stored_pool(&e).config);
    let _ = config.validate_unsummarized(current);
    cvlr_assert!(entry_at(&e, &entry) == before);
}

/// **The pool config check refuses a fee map whose shares miss 10 000 bps, and leaves every entry as it was**, the fact
/// `modular_admin::config_check_refuses` grants: either map, of at most two entries as
/// `view_rules::shares_short_of_the_whole` draws them, the other two of at most one entry, every other field any,
/// against no current config, and the entries drawn one per run as above.
#[rule]
pub fn the_pool_config_check_refuses_fee_shares_short_of_the_whole() {
    reset();
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let obligation = any_obligation_key(&e);
    let entry = any_market_entry(&e, &pool_address, &obligation);
    let before = entry_at(&e, &entry);
    let mut config = a_config_with_small_fee_maps(&e);
    let shares = Some(shares_short_of_the_whole(&e, any_entry_count()));
    if nondet::<bool>() {
        config.fee_config.take_rate_beneficiaries = shares;
    } else {
        config.fee_config.operation_fee_beneficiaries = shares;
    }

    cvlr_assert!(config.validate_unsummarized(None) == Err(MCError::InvalidLoanPoolConfig));
    cvlr_assert!(entry_at(&e, &entry) == before);
}

/// **A fee-map patch leaves every entry but the set it patches as it was, and of an empty slot answers `false` and
/// queues nothing**, for either map and the entries of the config check above, drawn one per run. With
/// `a_fee_map_patch_rewrites_only_that_map_and_keeps_the_stamp`, the patch's whole frame.
#[rule]
pub fn a_fee_map_patch_writes_no_other_entry() {
    reset();
    let e = Env::default();
    let pool_address = nondet_address(&e);
    let incoming = any_stored_pool(&e).config.fee_config.referrers;
    let take_rate: bool = nondet();
    let (address, obligation, which) = (nondet_address(&e), any_obligation_key(&e), nondet::<u8>());
    cvlr_assume!(which < 20 || address != pool_address);
    let entry = market_entry(&e, &address, &obligation, which);
    let before = entry_at(&e, &entry);
    let empty = raw(&e, &queued_key(&pool_address)).is_none();

    let patched = patch_queued_pool_set_unsummarized(&e, &pool_address, |queued| {
        if take_rate {
            queued.fee_config.take_rate_beneficiaries = incoming;
        } else {
            queued.fee_config.operation_fee_beneficiaries = incoming;
        }
    });

    cvlr_assert!(entry_at(&e, &entry) == before);
    if empty {
        cvlr_assert!(!patched);
        cvlr_assert!(raw(&e, &queued_key(&pool_address)).is_none());
    }
}

/// **The yields fail only with an overflow, or with `InvalidInputAmount` on a pool whose rate modifier is
/// not zero, and write no pool and no obligation.** Over the `apy_bps` summary.
#[rule]
pub fn the_yields_fail_only_with_an_overflow_or_a_negative_rate_and_write_nothing() {
    reset();
    let e = Env::default();
    let pool = any_stored_pool(&e);
    steps::count_writes();

    let outcome = pool.get_apy_unsummarized(&e);

    let (pool_writes, _, obligation_writes) = steps::writes();
    cvlr_assert!(pool_writes == 0 && obligation_writes == 0);
    cvlr_assert!(match outcome {
        Ok(_) | Err(MCError::OverOrUnderflow) => true,
        Err(MCError::InvalidInputAmount) => pool.interest_rate_modifier_bps != 0,
        Err(_) => false,
    });
}

over_modular! {
    distributing_fees_leaves_the_lenders_claim_alone_over_modular => crate::certora_spec::fee_rules::distributing_fees_leaves_the_lenders_claim_alone,
    distributing_fees_never_grows_a_bucket_over_modular => crate::certora_spec::fee_rules::distributing_fees_never_grows_a_bucket,
    redirecting_the_operation_fees_empties_the_bucket_first_over_modular => crate::certora_spec::view_rules::redirecting_the_operation_fees_empties_the_bucket_first,
    operation_fee_shares_must_add_up_to_the_whole_over_modular => crate::certora_spec::view_rules::operation_fee_shares_must_add_up_to_the_whole,
    take_rate_shares_must_add_up_to_the_whole_over_modular => crate::certora_spec::view_rules::take_rate_shares_must_add_up_to_the_whole,
}

/// `written_pool_rules::market_with_a_signing_admin`: an owned market whose admin has signed.
fn market_with_a_signing_admin(e: &Env, delay: u64) {
    let admin = nondet_address(e);
    storage::set_admin(e, &admin);
    storage::set_is_owned(e, true);
    storage::set_update_in_queue_period(e, delay);
    cvlr_assume!(is_auth(&admin));
}

/// Two configs are the same, field by field: wide and narrow numbers by `^` and `|`, the cooldown and the maps by `==`.
pub(crate) fn same_config(a: &PoolConfig, b: &PoolConfig) -> bool {
    let (InterestRateModel::Kinked(x), InterestRateModel::Kinked(y)) =
        (a.interest_rate_model, b.interest_rate_model);
    let (f, g) = (&a.fee_config, &b.fee_config);
    let (h, k) = (&a.health_config, &b.health_config);
    let wide = (x.base_apr_bps ^ y.base_apr_bps)
        | (x.kink1_ur_bps ^ y.kink1_ur_bps)
        | (x.kink1_apr_bps ^ y.kink1_apr_bps)
        | (x.kink2_ur_bps ^ y.kink2_ur_bps)
        | (x.kink2_apr_bps ^ y.kink2_apr_bps)
        | (x.max_apr_bps ^ y.max_apr_bps)
        | (h.supply_limit ^ k.supply_limit)
        | (h.utilization_ratio_limit_bps ^ k.utilization_ratio_limit_bps)
        | (h.withdraw_scarcity_limit_bps ^ k.withdraw_scarcity_limit_bps)
        | (h.open_ltv_bps ^ k.open_ltv_bps)
        | (h.close_ltv_bps ^ k.close_ltv_bps)
        | (h.liability_factor_bps ^ k.liability_factor_bps)
        | (h.liquidation_close_factor_bps ^ k.liquidation_close_factor_bps)
        | (h.max_liquidation_incentive_bps ^ k.max_liquidation_incentive_bps)
        | (a.target_utilization_ratio_bps ^ b.target_utilization_ratio_bps);
    let narrow = (a.status.flags ^ b.status.flags)
        | (f.borrow_fee_bps ^ g.borrow_fee_bps)
        | (f.flash_loan_fee_bps ^ g.flash_loan_fee_bps)
        | (f.deposit_fee_bps ^ g.deposit_fee_bps)
        | (f.withdraw_fee_bps ^ g.withdraw_fee_bps)
        | (f.withdraw_max_scarcity_fee_bps ^ g.withdraw_max_scarcity_fee_bps)
        | (f.add_collateral_fee_bps ^ g.add_collateral_fee_bps)
        | (f.remove_collateral_fee_bps ^ g.remove_collateral_fee_bps)
        | (f.repay_fee_bps ^ g.repay_fee_bps)
        | (f.take_rate_bps ^ g.take_rate_bps)
        | (a.ir_reactivity_constant ^ b.ir_reactivity_constant);
    wide == 0
        && narrow == 0
        && h.withdraw_scarcity_cooldown_s == k.withdraw_scarcity_cooldown_s
        && f.take_rate_beneficiaries == g.take_rate_beneficiaries
        && f.operation_fee_beneficiaries == g.operation_fee_beneficiaries
        && f.referrers == g.referrers
}

// The seven groups below split `same_config`'s terms between them, each term once, so they conjoin to it.
fn same_base_and_first_kink(a: &PoolConfig, b: &PoolConfig) -> bool {
    let (InterestRateModel::Kinked(x), InterestRateModel::Kinked(y)) =
        (a.interest_rate_model, b.interest_rate_model);
    ((x.base_apr_bps ^ y.base_apr_bps)
        | (x.kink1_ur_bps ^ y.kink1_ur_bps)
        | (x.kink1_apr_bps ^ y.kink1_apr_bps))
        == 0
}

fn same_second_kink_and_cap(a: &PoolConfig, b: &PoolConfig) -> bool {
    let (InterestRateModel::Kinked(x), InterestRateModel::Kinked(y)) =
        (a.interest_rate_model, b.interest_rate_model);
    ((x.kink2_ur_bps ^ y.kink2_ur_bps)
        | (x.kink2_apr_bps ^ y.kink2_apr_bps)
        | (x.max_apr_bps ^ y.max_apr_bps))
        == 0
}

fn same_health_limits(a: &PoolConfig, b: &PoolConfig) -> bool {
    let (h, k) = (&a.health_config, &b.health_config);
    ((h.supply_limit ^ k.supply_limit)
        | (h.utilization_ratio_limit_bps ^ k.utilization_ratio_limit_bps)
        | (h.withdraw_scarcity_limit_bps ^ k.withdraw_scarcity_limit_bps))
        == 0
        && h.withdraw_scarcity_cooldown_s == k.withdraw_scarcity_cooldown_s
}

fn same_ltv_and_liquidation_terms(a: &PoolConfig, b: &PoolConfig) -> bool {
    let (h, k) = (&a.health_config, &b.health_config);
    ((h.open_ltv_bps ^ k.open_ltv_bps)
        | (h.close_ltv_bps ^ k.close_ltv_bps)
        | (h.liability_factor_bps ^ k.liability_factor_bps)
        | (h.liquidation_close_factor_bps ^ k.liquidation_close_factor_bps)
        | (h.max_liquidation_incentive_bps ^ k.max_liquidation_incentive_bps))
        == 0
}

fn same_fee_rates(a: &PoolConfig, b: &PoolConfig) -> bool {
    let (f, g) = (&a.fee_config, &b.fee_config);
    ((f.borrow_fee_bps ^ g.borrow_fee_bps)
        | (f.flash_loan_fee_bps ^ g.flash_loan_fee_bps)
        | (f.deposit_fee_bps ^ g.deposit_fee_bps)
        | (f.withdraw_fee_bps ^ g.withdraw_fee_bps)
        | (f.withdraw_max_scarcity_fee_bps ^ g.withdraw_max_scarcity_fee_bps)
        | (f.add_collateral_fee_bps ^ g.add_collateral_fee_bps)
        | (f.remove_collateral_fee_bps ^ g.remove_collateral_fee_bps)
        | (f.repay_fee_bps ^ g.repay_fee_bps)
        | (f.take_rate_bps ^ g.take_rate_bps))
        == 0
}

fn same_fee_maps(a: &PoolConfig, b: &PoolConfig) -> bool {
    let (f, g) = (&a.fee_config, &b.fee_config);
    f.take_rate_beneficiaries == g.take_rate_beneficiaries
        && f.operation_fee_beneficiaries == g.operation_fee_beneficiaries
        && f.referrers == g.referrers
}

fn same_status_and_targets(a: &PoolConfig, b: &PoolConfig) -> bool {
    ((a.status.flags ^ b.status.flags) | (a.ir_reactivity_constant ^ b.ir_reactivity_constant)) == 0
        && (a.target_utilization_ratio_bps ^ b.target_utilization_ratio_bps) == 0
}

/// The written pool is the expected one, farm ids included, the config by `same_config`.
fn written_as(written: Pool, expected: Pool) -> bool {
    same_config(&written.config, &expected.config) && same_but_config(&written, &expected)
}

/// Two pools agree on every field but the config: the totals, rates, modifier and fee sums by `^` and `|`, the rest
/// by `==`.
fn same_but_config(a: &Pool, b: &Pool) -> bool {
    a.pool_address == b.pool_address
        && a.token_address == b.token_address
        && a.token_symbol == b.token_symbol
        && a.token_decimals == b.token_decimals
        && a.name == b.name
        && ((a.total_borrowed ^ b.total_borrowed)
            | (a.total_d_tokens ^ b.total_d_tokens)
            | (a.total_j_tokens ^ b.total_j_tokens)
            | (a.total_available ^ b.total_available)
            | (a.total_collateral ^ b.total_collateral)
            | (a.borrow_apr_bps ^ b.borrow_apr_bps)
            | (a.supply_apr_bps ^ b.supply_apr_bps)
            | (a.operation_fees_sum ^ b.operation_fees_sum)
            | (a.take_rate_fees_sum ^ b.take_rate_fees_sum)
            | (a.interest_rate_modifier_bps ^ b.interest_rate_modifier_bps))
            == 0
        && a.last_accrual_timestamp == b.last_accrual_timestamp
        && a.bad_debt_lock_d == b.bad_debt_lock_d
        && a.bad_debt_request_count == b.bad_debt_request_count
        && a.farm_supply == b.farm_supply
        && a.farm_debt == b.farm_debt
}

/// A stored pool: any pool storage holds, read once so the step reads the same.
fn any_listed_pool(e: &Env) -> (Address, Pool) {
    let address = nondet_address(e);
    let pool = Pool::try_get(e, &address);
    cvlr_assume!(pool.is_ok());
    (address, pool.unwrap())
}

/// **An apply that succeeds writes the pool it read with the queued config, and empties the queue**, at zero delay,
/// for `admin_gate_rules`'s set (status, borrow fee and open LTV any, the rest default): its totals move only as one
/// accrual at the outgoing config moves them (`accrued_once_at_the_outgoing_curve`), its rates and modifier unchecked.
/// Narrower than `written_pool_rules::a_ripe_apply_writes_the_pool_it_read_with_the_queued_config` (any config).
#[rule]
pub fn an_apply_of_a_set_varying_status_fee_and_ltv_writes_the_pool_it_read() {
    reset();
    let e = Env::default();
    market_with_a_signing_admin(&e, 0);
    let (address, read) = any_listed_pool(&e);
    let queued = nondet_queued_config();
    cvlr_assume!(storage::queue_in_pool_set(&e, &address, &queued).is_ok());
    cvlr_assume!(MarketContract::apply_pool_set(e.clone(), address.clone()).is_ok());

    let written = Pool::try_get(&e, &address).unwrap();
    cvlr_assert!(accrued_once_at_the_outgoing_curve(&e, &read, &written));
    let expected = Pool { config: queued, ..with_the_accrual_of(&written, read) };
    cvlr_assert!(written_as(written, expected));
    cvlr_assert!(storage::get_queued_pool_set(&e, &address).is_none());
}

/// **A status write that succeeds lands on the pool it read and carries into the queued set**:
/// `written_pool_rules`'s rule over the record.
#[rule]
pub fn a_status_write_lands_on_the_pool_it_read_and_carries_into_the_queue_over_modular() {
    reset();
    let e = Env::default();
    market_with_a_signing_admin(&e, nondet());
    let (address, read) = any_listed_pool(&e);
    let queued = any_stored_pool(&e).config;
    cvlr_assume!(storage::queue_in_pool_set(&e, &address, &queued).is_ok());
    let flags: u32 = nondet();
    cvlr_assume!(MarketContract::update_pool_status(e.clone(), address.clone(), flags).is_ok());

    let written = Pool::try_get(&e, &address).unwrap();
    let status = PoolStatus { flags };
    cvlr_assert!(written_as(
        written,
        Pool { config: PoolConfig { status: PoolStatus { flags }, ..read.config.clone() }, ..read }
    ));
    cvlr_assert!(
        storage::get_queued_pool_set(&e, &address).map(|set| set.new_config)
            == Some(PoolConfig { status, ..queued })
    );
}

/// **Under any delay above zero, a pool set queued in this ledger is refused, and stays queued**: with its
/// own code, or with an overflow where the ledger's time plus the delay passes `u64`. The unbounded statement
/// beside `a_queued_pool_set_cannot_be_applied_in_the_ledger_it_was_queued` and
/// `a_pool_set_is_refused_in_the_ledger_it_was_queued`, which bound the delay and the ledger time as
/// `a_reachable_delay` does.
#[rule]
pub fn a_pool_set_queued_in_this_ledger_is_refused_early_or_as_an_overflow_over_modular() {
    reset();
    queue_stamp_only();
    let e = Env::default();
    let delay: u64 = nondet();
    cvlr_assume!(delay > 0);
    market_with_a_signing_admin(&e, delay);
    let address = seeded_pool(&e);
    let queued = Pool::try_get(&e, &address).unwrap().config;
    cvlr_assume!(storage::queue_in_pool_set(&e, &address, &queued).is_ok());

    let expected = if e.ledger().timestamp().checked_add(delay).is_none() {
        Err(MCError::OverOrUnderflow)
    } else {
        Err(MCError::PoolSetIsNotYetApplicable)
    };
    cvlr_assert!(MarketContract::apply_pool_set(e.clone(), address.clone()) == expected);
    cvlr_assert!(storage::get_queued_pool_set(&e, &address).is_some());
}

/// **Setting a pool's debt farm to one fixed id, when it succeeds, writes the pool it read with only that farm
/// changed**: `written_pool_rules`'s rule over the steps' pool record.
#[rule]
pub fn setting_a_debt_farm_writes_the_pool_it_read_with_only_that_farm_over_modular() {
    reset();
    let e = Env::default();
    let admin = nondet_address(&e);
    storage::set_admin(&e, &admin);
    storage::set_is_owned(&e, nondet());
    cvlr_assume!(is_auth(&admin));
    let (address, read) = any_listed_pool(&e);
    let id = BytesN::from_array(&e, &[2; 32]);
    cvlr_assume!(
        MarketContract::set_pool_debt_farm(e.clone(), address.clone(), id.clone()).is_ok()
    );

    let written = Pool::try_get(&e, &address).unwrap();
    cvlr_assert!(written_as(written, Pool { farm_debt: Some(id), ..read }));
}

/// **An apply that succeeds lands exactly the queued config, empties the queue and leaves the admin**, for a set of
/// the admin shape that differs from the pool's: the first half of
/// `admin_gate_rules::an_apply_replays_the_admins_queued_config_exactly_once`. The second half,
/// `an_apply_with_nothing_queued_is_refused_and_keeps_the_config_and_the_admin_over_modular`, starts where this ends.
#[rule]
pub fn an_apply_lands_the_queued_config_once_and_leaves_the_admin_over_modular() {
    reset();
    queue_admin_shape_whole();
    let e = Env::default();
    let admin = seeded_market(&e, 0);
    let address = seeded_pool(&e);
    let queued = nondet_queued_config();
    cvlr_assume!(!same_config(&Pool::try_get(&e, &address).unwrap().config, &queued));
    cvlr_assume!(storage::queue_in_pool_set(&e, &address, &queued).is_ok());

    cvlr_assume!(MarketContract::apply_pool_set(e.clone(), address.clone()).is_ok());

    cvlr_assert!(same_config(&Pool::try_get(&e, &address).unwrap().config, &queued));
    cvlr_assert!(storage::get_queued_pool_set(&e, &address).is_none());
    cvlr_assert!(storage::get_admin(&e) == admin);
}

/// **An apply with nothing queued is refused with `PoolDoesNotHaveQueuedPoolSet` and moves neither the pool
/// nor the admin**, on an owned market seeded with its admin and a zero delay; the rule below is the second half of
/// `an_apply_replays_the_admins_queued_config_exactly_once`.
#[rule]
pub fn an_apply_with_nothing_queued_is_refused_and_moves_nothing_over_modular() {
    reset();
    let e = Env::default();
    let admin = seeded_market(&e, 0);
    let (address, before) = any_listed_pool(&e);
    cvlr_assume!(storage::get_queued_pool_set(&e, &address).is_none());

    cvlr_assert!(
        MarketContract::apply_pool_set(e.clone(), address.clone())
            == Err(MCError::PoolDoesNotHaveQueuedPoolSet)
    );
    cvlr_assert!(written_as(Pool::try_get(&e, &address).unwrap(), before));
    cvlr_assert!(storage::get_admin(&e) == admin);
}

/// **An apply with nothing queued is refused with `PoolDoesNotHaveQueuedPoolSet` and leaves the pool's config and the
/// admin**: the second half of `an_apply_replays_the_admins_queued_config_exactly_once` as it states it. The rule
/// above compares the whole pool, on a seeded market.
#[rule]
pub fn an_apply_with_nothing_queued_is_refused_and_keeps_the_config_and_the_admin_over_modular() {
    reset();
    let e = Env::default();
    // Only the admin is seeded, so any state the first half ends in is a start.
    let admin = nondet_address(&e);
    storage::set_admin(&e, &admin);
    let (address, before) = any_listed_pool(&e);
    cvlr_assume!(storage::get_queued_pool_set(&e, &address).is_none());

    cvlr_assert!(
        MarketContract::apply_pool_set(e.clone(), address.clone())
            == Err(MCError::PoolDoesNotHaveQueuedPoolSet)
    );
    cvlr_assert!(same_config(&Pool::try_get(&e, &address).unwrap().config, &before.config));
    cvlr_assert!(storage::get_admin(&e) == admin);
}

/// **A year's APY is `u32::MAX` from the saturating APR up, refuses a negative APR with
/// `InvalidInputAmount`, and otherwise comes out or overflows**, writing no pool and no obligation.
#[rule]
pub fn the_apy_of_a_rate_saturates_refuses_a_negative_rate_and_fails_otherwise_only_by_overflow() {
    reset();
    let e = Env::default();
    let apr_bps: i128 = nondet();
    steps::count_writes();

    let outcome = apy_bps_unsummarized(&AccrualModel::Compounded, &e, apr_bps);

    let (pool_writes, _, obligation_writes) = steps::writes();
    cvlr_assert!(pool_writes == 0 && obligation_writes == 0);
    cvlr_assert!(if apr_bps >= APY_SATURATING_APR_BPS {
        outcome == Ok(u32::MAX)
    } else if apr_bps < 0 {
        outcome == Err(MCError::InvalidInputAmount)
    } else {
        outcome.is_ok() || outcome == Err(MCError::OverOrUnderflow)
    });
}

/// `view_rules::priced_pool`: a stored pool as `nondet_pool` draws it, accrued this ledger, whose asset carries a
/// pinned price in `1..=i64::MAX`.
fn priced_pool(e: &Env) -> (Address, i128) {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.token_decimals = 7;
    pool.last_accrual_timestamp = e.ledger().timestamp();

    let price: i128 = nondet();
    cvlr_assume!(0 < price && price <= i64::MAX as i128);
    crate::certora_spec::external::pin_price(e, &pool.token_address, price);
    storage::set_pool(e, &pool.pool_address, &pool);

    (pool.pool_address, price)
}

/// **The pool data embeds the pool `get_pool` returns**: an assert of
/// `view_rules::the_pool_data_getter_agrees_with_the_pool_and_the_price_it_reports`, on pools without farms as
/// `nondet_pool` draws them; a farm id's handle does not survive `get_pool_data`'s move, so
/// `the_pool_data_of_a_farmed_pool_embeds_the_pool_its_farms_by_presence` covers pools with farms.
#[rule]
pub fn the_pool_data_embeds_the_pool_the_getter_returns_over_modular() {
    reset();
    let e = Env::default();
    let (pool_address, _) = priced_pool(&e);

    let data = MarketContract::get_pool_data(e.clone(), pool_address.clone());
    let pool = MarketContract::get_pool(e.clone(), pool_address);

    if let Ok(data) = data {
        cvlr_assert!(pool == Ok(data.pool));
    }
}

/// **The pool data of a `priced_pool` reports the price the price getter reports.**
#[rule]
pub fn the_pool_data_reports_the_price_the_price_getter_reports_over_modular() {
    reset();
    let e = Env::default();
    let (pool_address, _) = priced_pool(&e);

    let data = MarketContract::get_pool_data(e.clone(), pool_address.clone());
    let price = MarketContract::get_pool_asset_oracle_price(e.clone(), pool_address);

    if let Ok(data) = data {
        cvlr_assert!(price == Ok(data.oracle_asset_price));
    }
}

/// **The pool data of a `priced_pool` never advertises more available than the pool's `total_available`.**
#[rule]
pub fn the_pool_data_advertises_no_more_available_than_the_raw_balance_over_modular() {
    reset();
    let e = Env::default();
    let (pool_address, _) = priced_pool(&e);

    if let Ok(data) = MarketContract::get_pool_data(e.clone(), pool_address) {
        cvlr_assert!(data.total_available_adjusted <= data.pool.total_available);
    }
}

/// `admin_gate_rules::no_admin_configuration_call_moves_the_pool_accounting` for the one call `which` names, with the
/// arguments below and assumed to succeed, comparing `seeded_pool`'s seven totals; the original draws `which`, so it
/// is the conjunction of the eleven rules below.
fn no_admin_call_moves_the_pool_accounting(which: u32) {
    reset();
    if which == 8 {
        // A status update's patch is never read back here: rest on its frame facts alone.
        patch_frame_only();
    }
    if which == 7 {
        // The apply observes the queued set's stamp alone: the config it writes is never read here.
        queue_stamp_only();
    }
    if which == 5 {
        // The queueing is assumed to succeed: its config check may answer either way.
        config_check_answers_either_way();
    }
    let e = Env::default();
    let _ = seeded_market(&e, 0);
    storage::set_insurance_fund(&e, &nondet_address(&e));
    storage::set_market_status(&e, &MarketStatus::Active);
    let address = seeded_pool(&e);

    let before = Pool::try_get(&e, &address).unwrap();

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

/// **Queueing a market update moves none of the pool's totals.**
#[rule]
pub fn queueing_a_market_update_moves_no_pool_accounting_over_modular() {
    no_admin_call_moves_the_pool_accounting(0);
}

/// **Canceling a market update moves none of the pool's totals.**
#[rule]
pub fn canceling_a_market_update_moves_no_pool_accounting_over_modular() {
    no_admin_call_moves_the_pool_accounting(1);
}

/// **Applying a market update moves none of the pool's totals.**
#[rule]
pub fn applying_a_market_update_moves_no_pool_accounting_over_modular() {
    no_admin_call_moves_the_pool_accounting(2);
}

/// **The admin's market status update moves none of the pool's totals.**
#[rule]
pub fn an_admin_status_update_moves_no_pool_accounting_over_modular() {
    no_admin_call_moves_the_pool_accounting(3);
}

/// **The insurance fund's market status update moves none of the pool's totals.**
#[rule]
pub fn a_fund_status_update_moves_no_pool_accounting_over_modular() {
    no_admin_call_moves_the_pool_accounting(4);
}

/// **Queueing a pool set moves none of the pool's totals.**
#[rule]
pub fn queueing_a_pool_set_moves_no_pool_accounting_over_modular() {
    no_admin_call_moves_the_pool_accounting(5);
}

/// **Canceling a pool set moves none of the pool's totals.**
#[rule]
pub fn canceling_a_pool_set_moves_no_pool_accounting_over_modular() {
    no_admin_call_moves_the_pool_accounting(6);
}

/// **Applying a pool set moves the pool's totals only as one accrual at the outgoing config moves them**, against a
/// set whose take rate may differ, so an accrual at the incoming one shows in the bucket.
#[rule]
pub fn applying_a_pool_set_moves_the_pool_accounting_only_by_its_accrual_over_modular() {
    no_admin_call_moves_the_pool_accounting(7);
}

/// **A pool status update moves none of the pool's totals.**
#[rule]
pub fn a_pool_status_update_moves_no_pool_accounting_over_modular() {
    no_admin_call_moves_the_pool_accounting(8);
}

/// **Proposing an admin moves none of the pool's totals.**
#[rule]
pub fn proposing_an_admin_moves_no_pool_accounting_over_modular() {
    no_admin_call_moves_the_pool_accounting(9);
}

/// **Accepting the proposed admin moves none of the pool's totals.**
#[rule]
pub fn accepting_an_admin_moves_no_pool_accounting_over_modular() {
    no_admin_call_moves_the_pool_accounting(10);
}

/// `view_rules::seeded_market_globals`: every global `process_get_global_state` reads, and a pool list
/// holding only what the rule registers. The originals leave the list as storage had it, so other pools may precede
/// their own; the rules below are scoped to a market listing exactly theirs, and are not the originals.
fn seeded_market_globals(e: &Env) {
    storage::set_name(e, &soroban_sdk::String::from_bytes(e, b"M"));
    storage::set_admin(e, &nondet_address(e));
    storage::set_oracle(e, &nondet_address(e));
    storage::set_deployer(e, &nondet_address(e));
    storage::set_insurance_fund(e, &nondet_address(e));
    storage::set_market_status(e, &MarketStatus::Active);
    storage::set_is_owned(e, true);
    storage::set_max_positions(e, 4);
    storage::set_min_collateral_value_cents(e, 0);
    storage::set_insolvency_ltv_bps(e, 9_500);
    storage::set_update_in_queue_period(e, 0);
    storage::set_bad_debt_lock_d(e, 0);
    e.storage().persistent().remove(&DataKey::AllPools);
}

/// **The market data of a market listing exactly two `priced_pool`s holds two entries, or the call overflows.** Scoped:
/// `view_rules::the_market_data_reports_every_pool_the_market_lists` admits pools listed before.
#[rule]
pub fn the_market_data_of_a_two_pool_market_reports_both_pools() {
    reset();
    let e = Env::default();
    seeded_market_globals(&e);
    let (first, _) = priced_pool(&e);
    let (second, _) = priced_pool(&e);
    cvlr_assume!(first != second);
    storage::register_pool(&e, &first);
    storage::register_pool(&e, &second);

    match MarketContract::get_market_data(e.clone()) {
        Ok(data) => cvlr_assert!(data.pools_data.len() == storage::get_all_pools(&e).len()),
        Err(error) => cvlr_assert!(error == MCError::OverOrUnderflow),
    }
}

/// **The market data of a market listing exactly two or three `priced_pool`s reports each at its listed address, or
/// the call overflows.**
/// Scoped: `view_rules::the_market_data_reports_each_pool_at_the_address_it_is_listed_under` admits pools
/// listed before.
#[rule]
pub fn the_market_data_of_a_two_or_three_pool_market_reports_each_at_its_listed_address() {
    reset();
    let e = Env::default();
    seeded_market_globals(&e);
    let (first, _) = priced_pool(&e);
    let (second, _) = priced_pool(&e);
    cvlr_assume!(first != second);
    storage::register_pool(&e, &first);
    storage::register_pool(&e, &second);
    if nondet::<bool>() {
        let (third, _) = priced_pool(&e);
        cvlr_assume!(third != first && third != second);
        storage::register_pool(&e, &third);
    }

    let listed = storage::get_all_pools(&e);
    let index: u32 = nondet();
    cvlr_assume!(index < listed.len());
    match MarketContract::get_market_data(e.clone()) {
        Ok(data) => {
            cvlr_assert!(data.pools_data.len() == listed.len());
            cvlr_assert!(
                data.pools_data.get(index).unwrap().pool.pool_address == listed.get(index).unwrap()
            );
        }
        Err(error) => cvlr_assert!(error == MCError::OverOrUnderflow),
    }
}

/// **Assembling the market data of a market listing exactly one `priced_pool` moves none of its totals.** Scoped:
/// `view_rules::assembling_the_market_data_moves_no_pool_total` admits pools listed before.
#[rule]
pub fn assembling_the_market_data_of_a_one_pool_market_moves_no_pool_total() {
    reset();
    // One price read, and the claim is the pool's totals alone.
    arm(CACHED_PRICES);
    let e = Env::default();
    seeded_market_globals(&e);
    let (pool_address, _) = priced_pool(&e);
    storage::register_pool(&e, &pool_address);

    let before = Pool::try_get(&e, &pool_address).unwrap();
    let _ = MarketContract::get_market_data(e.clone());
    let after = Pool::try_get(&e, &pool_address).unwrap();

    cvlr_assert!(after.total_available == before.total_available);
    cvlr_assert!(after.total_borrowed == before.total_borrowed);
    cvlr_assert!(after.total_j_tokens == before.total_j_tokens);
    cvlr_assert!(after.total_d_tokens == before.total_d_tokens);
    cvlr_assert!(after.total_collateral == before.total_collateral);
    cvlr_assert!(after.take_rate_fees_sum == before.take_rate_fees_sum);
    cvlr_assert!(after.operation_fees_sum == before.operation_fees_sum);
}

/// Any vector of pool data a pass may meet, of any length: a havoc vector handle. Its tag is added, the same value as
/// `|` on a zero low byte.
fn any_pools_data(e: &Env) -> SorobanVec<PoolData> {
    let handle: u64 = nondet();
    SorobanVec::try_from_val(e, &Val::from_payload((handle << 8) + 75)).ok().unwrap()
}

// The rules below, through `the_market_data_of_a_market_listing_no_pool_reports_none_and_writes_nothing`, are the
// step of `get_market_data` over a list of any length, whose loop no bound unrolls, and its base: `view_rules`' three
// market-data rules follow by induction on them. A pass reads one price, and no claim needs two reads to agree.

/// **A market-data pass appends one entry for the pool address it was given, or refuses**: with
/// `InternalError` only for a pool with no stored entry, otherwise with a code of
/// `view_rules::is_a_market_data_refusal`.
#[rule]
pub fn a_market_data_pass_appends_its_pools_data_or_refuses_with_a_view_code() {
    reset();
    arm(CACHED_PRICES);
    let e = Env::default();
    let address = nondet_address(&e);
    let mut pools_data = any_pools_data(&e);
    let count = pools_data.len();
    let stored = storage::pool_exists(&e, &address);

    match market_data_pass(&e, &address, &mut pools_data) {
        Ok(()) => {
            cvlr_assert!(pools_data.len() as u64 == count as u64 + 1);
            cvlr_assert!(
                matches!(pools_data.try_get(count), Ok(Some(data)) if data.pool.pool_address == address)
            );
        }
        Err(MCError::InternalError) => cvlr_assert!(!stored),
        Err(error) => cvlr_assert!(is_a_market_data_refusal(error)),
    }
}

/// Part 1 of 3 of `a_market_data_pass_appends_its_pools_data_or_refuses_with_a_view_code`, by its answer: a pass
/// that answers appends one entry for the pool address it was given.
#[rule]
pub fn a_market_data_pass_that_answers_appends_its_pools_data() {
    reset();
    arm(CACHED_PRICES);
    let e = Env::default();
    let address = nondet_address(&e);
    let mut pools_data = any_pools_data(&e);
    let count = pools_data.len();

    let outcome = market_data_pass(&e, &address, &mut pools_data);
    cvlr_assume!(outcome.is_ok());
    cvlr_assert!(pools_data.len() as u64 == count as u64 + 1);
    cvlr_assert!(
        matches!(pools_data.try_get(count), Ok(Some(data)) if data.pool.pool_address == address)
    );
}

/// Part 1 of 3 of `a_market_data_pass_that_answers_appends_its_pools_data`, by its assertion: the vector grows
/// by one.
#[rule]
pub fn a_market_data_pass_that_answers_grows_its_vector_by_one() {
    reset();
    arm(CACHED_PRICES);
    let e = Env::default();
    let address = nondet_address(&e);
    let mut pools_data = any_pools_data(&e);
    let count = pools_data.len();

    let outcome = market_data_pass(&e, &address, &mut pools_data);
    cvlr_assume!(outcome.is_ok());
    cvlr_assert!(pools_data.len() as u64 == count as u64 + 1);
}

/// Part 2 of 3: on an empty vector, the entry it appends is for the pool address it was given.
#[rule]
pub fn a_market_data_pass_that_answers_onto_an_empty_vector_reports_its_pool() {
    reset();
    arm(CACHED_PRICES);
    let e = Env::default();
    let address = nondet_address(&e);
    let mut pools_data = any_pools_data(&e);
    let count = pools_data.len();
    cvlr_assume!(count == 0);

    let outcome = market_data_pass(&e, &address, &mut pools_data);
    cvlr_assume!(outcome.is_ok());
    cvlr_assert!(
        matches!(pools_data.try_get(count), Ok(Some(data)) if data.pool.pool_address == address)
    );
}

/// Part 3 of 3: on a vector holding entries, the entry it appends is for the pool address it was given.
#[rule]
pub fn a_market_data_pass_that_answers_onto_a_filled_vector_reports_its_pool() {
    reset();
    arm(CACHED_PRICES);
    let e = Env::default();
    let address = nondet_address(&e);
    let mut pools_data = any_pools_data(&e);
    let count = pools_data.len();
    cvlr_assume!(count > 0);

    let outcome = market_data_pass(&e, &address, &mut pools_data);
    cvlr_assume!(outcome.is_ok());
    cvlr_assert!(
        matches!(pools_data.try_get(count), Ok(Some(data)) if data.pool.pool_address == address)
    );
}

/// The two parts above in parts of their own, by the two branches of `get_pool_data`'s share rates: whether the
/// pool the pass reads holds supply shares (`total_j_tokens != 0`, the floor rate's division) and debt shares
/// (`total_d_tokens != 0`, the ceiling rate's). A pass that answers read a stored pool, and the rule's own read
/// before it is the one the pass reads (the record answers it), so the four choices cover every answering pass.
fn a_market_data_pass_that_answers_reports_its_pool_for_shares(
    filled: bool,
    supply_shares: bool,
    debt_shares: bool,
) {
    reset();
    arm(CACHED_PRICES);
    let e = Env::default();
    let address = nondet_address(&e);
    let mut pools_data = any_pools_data(&e);
    let count = pools_data.len();
    if filled {
        cvlr_assume!(count > 0);
    } else {
        cvlr_assume!(count == 0);
    }
    let Ok(stored) = Pool::try_get(&e, &address) else {
        cvlr_assume!(false);
        return;
    };
    cvlr_assume!((stored.total_j_tokens != 0) == supply_shares);
    cvlr_assume!((stored.total_d_tokens != 0) == debt_shares);

    let outcome = market_data_pass(&e, &address, &mut pools_data);
    cvlr_assume!(outcome.is_ok());
    cvlr_assert!(
        matches!(pools_data.try_get(count), Ok(Some(data)) if data.pool.pool_address == address)
    );
}

/// Part 1 of 4 of `a_market_data_pass_that_answers_onto_an_empty_vector_reports_its_pool`: a pool with neither
/// supply nor debt shares.
#[rule]
pub fn a_market_data_pass_that_answers_onto_an_empty_vector_reports_a_pool_without_shares() {
    a_market_data_pass_that_answers_reports_its_pool_for_shares(false, false, false);
}

/// Part 2 of 4: a pool with supply shares and no debt shares.
#[rule]
pub fn a_market_data_pass_that_answers_onto_an_empty_vector_reports_a_pool_with_supply_shares_only()
{
    a_market_data_pass_that_answers_reports_its_pool_for_shares(false, true, false);
}

/// Part 3 of 4: a pool with debt shares and no supply shares.
#[rule]
pub fn a_market_data_pass_that_answers_onto_an_empty_vector_reports_a_pool_with_debt_shares_only() {
    a_market_data_pass_that_answers_reports_its_pool_for_shares(false, false, true);
}

/// Part 4 of 4: a pool with both.
#[rule]
pub fn a_market_data_pass_that_answers_onto_an_empty_vector_reports_a_pool_with_both_shares() {
    a_market_data_pass_that_answers_reports_its_pool_for_shares(false, true, true);
}

/// Part 1 of 4 of `a_market_data_pass_that_answers_onto_a_filled_vector_reports_its_pool`: a pool with neither
/// supply nor debt shares.
#[rule]
pub fn a_market_data_pass_that_answers_onto_a_filled_vector_reports_a_pool_without_shares() {
    a_market_data_pass_that_answers_reports_its_pool_for_shares(true, false, false);
}

/// Part 2 of 4: a pool with supply shares and no debt shares.
#[rule]
pub fn a_market_data_pass_that_answers_onto_a_filled_vector_reports_a_pool_with_supply_shares_only()
{
    a_market_data_pass_that_answers_reports_its_pool_for_shares(true, true, false);
}

/// Part 3 of 4: a pool with debt shares and no supply shares.
#[rule]
pub fn a_market_data_pass_that_answers_onto_a_filled_vector_reports_a_pool_with_debt_shares_only() {
    a_market_data_pass_that_answers_reports_its_pool_for_shares(true, false, true);
}

/// Part 4 of 4: a pool with both.
#[rule]
pub fn a_market_data_pass_that_answers_onto_a_filled_vector_reports_a_pool_with_both_shares() {
    a_market_data_pass_that_answers_reports_its_pool_for_shares(true, true, true);
}

/// Part 2 of 3 of `a_market_data_pass_appends_its_pools_data_or_refuses_with_a_view_code`: a pass refused with
/// `InternalError` was given a pool with no stored entry.
#[rule]
pub fn a_market_data_pass_refused_with_an_internal_error_was_given_no_stored_pool() {
    reset();
    arm(CACHED_PRICES);
    let e = Env::default();
    let address = nondet_address(&e);
    let mut pools_data = any_pools_data(&e);
    let stored = storage::pool_exists(&e, &address);

    let outcome = market_data_pass(&e, &address, &mut pools_data);
    cvlr_assume!(outcome == Err(MCError::InternalError));
    cvlr_assert!(!stored);
}

/// Part 3 of 3: any other refusal is a code of `view_rules::is_a_market_data_refusal`.
#[rule]
pub fn a_market_data_pass_refused_otherwise_refuses_with_a_view_code() {
    reset();
    arm(CACHED_PRICES);
    let e = Env::default();
    let address = nondet_address(&e);
    let mut pools_data = any_pools_data(&e);

    let Err(error) = market_data_pass(&e, &address, &mut pools_data) else {
        cvlr_assume!(false);
        return;
    };
    cvlr_assume!(error != MCError::InternalError);
    cvlr_assert!(is_a_market_data_refusal(error));
}

/// The slot's raw entry, undecoded, as a plain word.
#[inline(always)]
fn raw_slot(pools_data: &SorobanVec<PoolData>, index: u32) -> u64 {
    pools_data.to_vals().get_unchecked(index).get_payload()
}

/// **A market-data pass that answers leaves every slot before its push holding what it held**, read raw:
/// the vector step of `a_market_data_pass_keeps_the_pools_data_before_it`, with no decode on its path.
#[rule]
pub fn a_market_data_pass_that_answers_keeps_every_slot_before_its_push() {
    reset();
    arm(CACHED_PRICES);
    let e = Env::default();
    let address = nondet_address(&e);
    let mut pools_data = any_pools_data(&e);
    let index: u32 = nondet();
    cvlr_assume!(index < pools_data.len());
    let slot = raw_slot(&pools_data, index);

    if market_data_pass(&e, &address, &mut pools_data).is_ok() {
        cvlr_assert!(index < pools_data.len());
        cvlr_assert!(raw_slot(&pools_data, index) == slot);
    }
}

/// **A market-data pass that answers keeps every entry before it**, by its pool address, assuming the slot
/// read-back above. The loop's vector holds only entries a pass appended, so each reads back as pool data. The two
/// reads run the original conversions (a summarized decode of a handle no encode wrote answers afresh); the pass
/// between them runs over the records as its parts do.
#[rule]
pub fn a_market_data_pass_keeps_the_pools_data_before_it() {
    reset();
    arm(CACHED_PRICES);
    with_the_original_conversions();
    let e = Env::default();
    let address = nondet_address(&e);
    let mut pools_data = any_pools_data(&e);
    let index: u32 = nondet();
    cvlr_assume!(index < pools_data.len());
    let Ok(Some(kept)) = pools_data.try_get(index) else {
        cvlr_assume!(false);
        return;
    };
    let slot = raw_slot(&pools_data, index);

    conversions::reset();
    let answered = market_data_pass(&e, &address, &mut pools_data).is_ok();
    with_the_original_conversions();
    if answered {
        cvlr_assume!(index < pools_data.len());
        cvlr_assume!(raw_slot(&pools_data, index) == slot);
        cvlr_assert!(
            matches!(pools_data.try_get(index), Ok(Some(data)) if data.pool.pool_address == kept.pool.pool_address)
        );
    }
}

/// **A market-data pass writes no pool and leaves the pool list**, whether it answers or refuses.
#[rule]
pub fn a_market_data_pass_writes_no_pool_and_leaves_the_pool_list() {
    reset();
    arm(CACHED_PRICES);
    let e = Env::default();
    let address = nondet_address(&e);
    let mut pools_data = any_pools_data(&e);
    let listed = raw(&e, &DataKey::AllPools);
    steps::count_writes();

    let _ = market_data_pass(&e, &address, &mut pools_data);

    let (pool_writes, _, _) = steps::writes();
    cvlr_assert!(pool_writes == 0);
    cvlr_assert!(raw(&e, &DataKey::AllPools) == listed);
}

/// **Over a market listing no pool, the market data answers, reports no pool, writes no pool and leaves the list
/// absent**: the code around `get_market_data`'s loop, which, read from the code, reads neither the list again nor a
/// pool entry.
#[rule]
pub fn the_market_data_of_a_market_listing_no_pool_reports_none_and_writes_nothing() {
    reset();
    let e = Env::default();
    seeded_market_globals(&e);
    steps::count_writes();

    let outcome = MarketContract::get_market_data(e.clone());

    let (pool_writes, _, _) = steps::writes();
    cvlr_assert!(matches!(outcome, Ok(ref data) if data.pools_data.is_empty()));
    cvlr_assert!(pool_writes == 0);
    cvlr_assert!(raw(&e, &DataKey::AllPools).is_none());
}

/// A delay inside the bounds `update_in_queue_period` is stored within
/// (`lifecycle_rules::the_queue_period_is_stored_verbatim_inside_its_bounds`,
/// `a_queue_period_outside_its_bounds_is_refused`), and a ledger time at least the longest delay short of
/// `u64::MAX`, assumed of the ledger clock, not proved (Unix time ≈ 1.8e9 s, `u64::MAX` ≈ 1.8e19). Together they keep
/// `stamp + delay` inside `u64`.
fn a_reachable_delay(e: &Env) -> u64 {
    let delay: u64 = nondet();
    cvlr_assume!(MIN_UPDATE_IN_QUEUE_SECONDS <= delay && delay <= MAX_UPDATE_IN_QUEUE_SECONDS);
    cvlr_assume!(e.ledger().timestamp() <= u64::MAX - MAX_UPDATE_IN_QUEUE_SECONDS);
    delay
}

/// **Under a delay `a_reachable_delay` draws, a pool set queued in this ledger is refused with its own code**, and
/// stays queued: `written_pool_rules`'s rule, the same body over the record (that module is not on this build).
#[rule]
pub fn a_pool_set_is_refused_in_the_ledger_it_was_queued_over_modular() {
    reset();
    queue_stamp_only();
    let e = Env::default();
    let delay = a_reachable_delay(&e);
    market_with_a_signing_admin(&e, delay);
    let address = nondet_address(&e);
    cvlr_assume!(storage::queue_in_pool_set(&e, &address, &PoolConfig::default()).is_ok());

    cvlr_assert!(
        MarketContract::apply_pool_set(e.clone(), address.clone())
            == Err(MCError::PoolSetIsNotYetApplicable)
    );
    cvlr_assert!(storage::get_queued_pool_set(&e, &address).is_some());
}
