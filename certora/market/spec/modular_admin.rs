//! The `certora-modular` build's summaries of the pool config check, the queued pool set's storage, pool creation and
//! the yields; `modular_admin_rules.rs` proves the facts they grant, except where a doc below says otherwise. Queued
//! pool sets live in a one-address record, as `steps.rs` keeps pools. A first read of an address the record does not
//! hold answers as the raw entry's presence says (any set if present) and is recorded so later reads agree; a
//! frame-only patch empties the record, and a run that needs a second address while one is held fails its rule.

use core::mem::MaybeUninit;

use cvlr::{asserts::*, nondet::*};
use soroban_sdk::{
    Address, Env, Map, String as SorobanString, Vec as SorobanVec, token::TokenClient,
};

use crate::{
    accrual::AccrualModel,
    certora_spec::{
        conversions,
        modular_admin_rules::{of_the_admin_shape, same_config},
        steps::{self, any_stored_pool},
    },
    constants::{BPS_FACTOR, MAX_TOKEN_DECIMALS},
    error::MCError,
    interest_rate::{APY_SATURATING_APR_BPS, AnnualPercentageYields},
    pool::{Pool, PoolConfig},
    storage::{DataKey, QueuedPoolSet},
};

const EMPTY: u32 = 0x0e11;
const FULL: u32 = 0x0f11;
const STATUS: u32 = 0x5711;
const STAMP: u32 = 0x5a11;
const SHAPE: u32 = 0x5b11;
// One slot: a tag, an address, whether a set is held there, the config and its stamp, each a static of its own.
static mut QTAG: u32 = EMPTY;
static mut QADDR: Option<Address> = None;
static mut QHELD: u32 = EMPTY;
static mut QSET: MaybeUninit<PoolConfig> = MaybeUninit::uninit();
static mut QSTAMP: u64 = 0;
static mut QFRAME: u32 = EMPTY;
// What the record keeps of a config: all of it (`EMPTY`, or `SHAPE` for the admin rules' shape alone), its
// status (`STATUS`) or nothing (`STAMP`). Each mode but `EMPTY` asserts the configs its facts cover.
static mut QKEEP: u32 = EMPTY;
// The record holds the default config the status mode queued, not yet patched: the one set a patch in that
// mode rewrites.
static mut QFRESH: u32 = EMPTY;
static mut CHECK_EITHER_WAY: u32 = EMPTY;
const REFUSES_TAKE_RATE: u32 = 0x7a11;
const REFUSES_OPERATION_FEES: u32 = 0x7b11;
static mut SHORT_SHARES: Option<Map<Address, u32>> = None;

macro_rules! at {
    ($s:ident) => {
        unsafe { &mut *core::ptr::addr_of_mut!($s) }
    };
}

macro_rules! tag {
    ($t:ident) => {
        unsafe { core::ptr::read_volatile(core::ptr::addr_of!($t)) }
    };
    ($t:ident = $v:expr) => {
        unsafe { core::ptr::write_volatile(core::ptr::addr_of_mut!($t), $v) }
    };
}

/// Empties the steps', conversion and queue records and clears this file's modes: nothing written yet in this run.
pub fn reset() {
    steps::reset();
    conversions::reset();
    tag!(QTAG = EMPTY);
    tag!(QFRAME = EMPTY);
    tag!(QKEEP = EMPTY);
    tag!(QFRESH = EMPTY);
    tag!(CHECK_EITHER_WAY = EMPTY);
}

/// From here on a pool config check answers `Ok` or `InvalidLoanPoolConfig` either way, for a config whose
/// fee maps hold at most one entry each: `the_pool_config_check_answers_ok_or_its_refusal` and
/// `the_pool_config_check_writes_nothing` cover that scope, which the summary asserts. That the check leaves an
/// obligation whose key `any_obligation_key` does not draw is assumed.
pub fn config_check_answers_either_way() {
    tag!(CHECK_EITHER_WAY = FULL);
}

/// From here on a pool config check refuses with `InvalidLoanPoolConfig`, for a config whose take-rate map (or,
/// `take_rate` false, operation-fee map) is `shares`, drawn by `view_rules::shares_short_of_the_whole`, its
/// other two maps of at most one entry, against no current config:
/// `the_pool_config_check_refuses_fee_shares_short_of_the_whole` covers that scope, which the summary asserts. That
/// the check leaves an obligation whose key `any_obligation_key` does not draw is assumed.
pub fn config_check_refuses(shares: &Map<Address, u32>, take_rate: bool) {
    *at!(SHORT_SHARES) = Some(shares.clone());
    tag!(CHECK_EITHER_WAY = if take_rate { REFUSES_TAKE_RATE } else { REFUSES_OPERATION_FEES });
}

/// At most one entry, or no map.
pub fn at_most_one_entry(map: &Option<Map<Address, u32>>) -> bool {
    map.as_ref().is_none_or(|map| map.len() <= 1)
}

/// `PoolConfig::validate`: the original, either answer in `config_check_answers_either_way`, or the refusal
/// in `config_check_refuses`.
pub fn validate_config(
    config: &PoolConfig,
    current_config: Option<PoolConfig>,
) -> Result<(), MCError> {
    if tag!(CHECK_EITHER_WAY) == FULL {
        let fees = &config.fee_config;
        cvlr_assert!(
            at_most_one_entry(&fees.take_rate_beneficiaries)
                && at_most_one_entry(&fees.operation_fee_beneficiaries)
                && at_most_one_entry(&fees.referrers)
        );
        return if nondet::<bool>() { Ok(()) } else { Err(MCError::InvalidLoanPoolConfig) };
    }
    let mode = tag!(CHECK_EITHER_WAY);
    if mode == REFUSES_TAKE_RATE || mode == REFUSES_OPERATION_FEES {
        let fees = &config.fee_config;
        let (short, other) = if mode == REFUSES_TAKE_RATE {
            (&fees.take_rate_beneficiaries, &fees.operation_fee_beneficiaries)
        } else {
            (&fees.operation_fee_beneficiaries, &fees.take_rate_beneficiaries)
        };
        cvlr_assert!(
            current_config.is_none()
                && *short == *at!(SHORT_SHARES)
                && at_most_one_entry(other)
                && at_most_one_entry(&fees.referrers)
        );
        return Err(MCError::InvalidLoanPoolConfig);
    }
    config.validate_unsummarized(current_config)
}

/// From here on a queued set reads back as any config with its status, at its stamp, for the default config alone; a
/// seeded set likewise, for the admin shape alone; the first patch over that queued default must write the status
/// alone and keeps it, and any other patch runs frame-only. Each scope is asserted. Each grant is part of the whole
/// mode's and rests on `a_queued_pool_set_reads_back_as_the_config_at_the_ledger_time` and
/// `a_patch_rewrites_the_queued_config_and_keeps_its_stamp`; the seed's, on
/// `a_stored_set_of_the_admin_shape_reads_back_with_its_status_and_stamp`.
pub fn queue_status_and_stamp_only() {
    tag!(QKEEP = STATUS);
}

/// From here on a queued set reads back as any config at its stamp, a seeded set likewise for the admin shape alone,
/// and a patch runs frame-only: a rule that runs after this relies only on the stamp's read-back
/// (`a_queued_pool_set_reads_back_stamped_with_the_ledger_time`; for a seed,
/// `a_stored_set_of_the_admin_shape_reads_back_with_its_status_and_stamp`) and the patches' frame facts.
pub fn queue_stamp_only() {
    tag!(QKEEP = STAMP);
}

/// From here on a queued set reads back whole, for the admin shape alone, as
/// `a_queued_pool_set_reads_back_as_the_config_at_the_ledger_time` states for any config; a patch runs frame-only and
/// no set is seeded.
pub fn queue_admin_shape_whole() {
    tag!(QKEEP = SHAPE);
}

/// Asserts a config queued in this run's mode is one its read-back facts cover.
fn queued_in_scope(config: &PoolConfig) {
    match tag!(QKEEP) {
        STATUS => cvlr_assert!(same_config(config, &PoolConfig::default())),
        SHAPE => cvlr_assert!(of_the_admin_shape(config)),
        _ => {}
    }
}

/// The config the record keeps of `config` in this run's mode, any config in place of what it drops.
fn kept(e: &Env, config: &PoolConfig) -> PoolConfig {
    match tag!(QKEEP) {
        STATUS => PoolConfig { status: config.status, ..any_stored_pool(e).config },
        STAMP => any_stored_pool(e).config,
        _ => config.clone(),
    }
}

/// From here on a patch keeps nothing of the queued set: its entry is then any entry or none and its answer
/// any, so a rule that runs after this relies only on the patch's frame facts (`patching_a_set_leaves_*` for a
/// status patch, `a_fee_map_patch_writes_no_other_entry` for a fee-map patch), none of its rewrite.
pub fn patch_frame_only() {
    tag!(QFRAME = FULL);
}

fn recorded(pool_address: &Address) -> bool {
    tag!(QTAG) == FULL && at!(QADDR).as_ref() == Some(pool_address)
}

fn qrecord(pool_address: &Address, value: Option<QueuedPoolSet>) {
    // A second address does not fit: the run fails its rule rather than lose a write.
    cvlr_assert!(tag!(QTAG) != FULL || recorded(pool_address));
    tag!(QTAG = FULL);
    *at!(QADDR) = Some(pool_address.clone());
    match value {
        Some(set) => {
            at!(QSET).write(set.new_config);
            tag!(QSTAMP = set.queued_in_timestamp);
            tag!(QHELD = FULL);
        }
        None => tag!(QHELD = EMPTY),
    }
}

// Every path builds its `Option<QueuedPoolSet>` in place, never by conversion from another layout.
fn lookup(e: &Env, pool_address: &Address) -> Option<QueuedPoolSet> {
    if recorded(pool_address) {
        if tag!(QHELD) != FULL {
            return None;
        }
        // Read only once `QHELD` says a config was written.
        let held = at!(QSET);
        let new_config = unsafe { held.assume_init_ref() }.clone();
        return Some(QueuedPoolSet { new_config, queued_in_timestamp: tag!(QSTAMP) });
    }
    let present = e.storage().persistent().has(&DataKey::QueuedPoolSet(pool_address.clone()));
    if !present {
        qrecord(pool_address, None);
        return None;
    }
    let drawn =
        QueuedPoolSet { new_config: any_stored_pool(e).config, queued_in_timestamp: nondet() };
    qrecord(pool_address, Some(QueuedPoolSet { new_config: drawn.new_config.clone(), ..drawn }));
    Some(drawn)
}

/// Seeds the record with a set stored at `stamp`, as storage holding it answers. In the status or stamp mode the seed
/// must be of the admin shape, which `a_stored_set_of_the_admin_shape_reads_back_with_its_status_and_stamp` reads back;
/// the admin-shape mode takes no seed; in the whole mode the rule must read it only after a fee-map patch, which is
/// `a_fee_map_patch_rewrites_only_that_map_and_keeps_the_stamp`'s own sequence (not asserted).
pub fn seed_queued_pool_set(e: &Env, pool_address: &Address, config: &PoolConfig, stamp: u64) {
    if tag!(QKEEP) != EMPTY {
        cvlr_assert!(tag!(QKEEP) != SHAPE && of_the_admin_shape(config));
    }
    tag!(QFRESH = EMPTY);
    mark_raw_entry(e, pool_address, true);
    let new_config = kept(e, config);
    qrecord(pool_address, Some(QueuedPoolSet { new_config, queued_in_timestamp: stamp }));
}

/// `storage::get_queued_pool_set`: the recorded set for an equal address, or else any set if the raw entry is
/// present and none if not, recorded. A read answers by presence and leaves the entry
/// (`reading_a_queued_pool_set_leaves_its_entry_as_it_was`); that the original decodes one entry alike each time is
/// assumed.
pub fn get_queued_pool_set(e: &Env, pool_address: &Address) -> Option<QueuedPoolSet> {
    lookup(e, pool_address)
}

/// `storage::queue_in_pool_set`: `PoolAlreadyContainsQueuedPoolSet` over a queued set, else the config
/// queued at the ledger's time (`queueing_a_pool_set_succeeds_exactly_into_an_empty_slot`,
/// `a_queued_pool_set_reads_back_as_the_config_at_the_ledger_time`), kept as this run's mode keeps it.
pub fn queue_in_pool_set(
    e: &Env,
    pool_address: &Address,
    config: &PoolConfig,
) -> Result<(), MCError> {
    if lookup(e, pool_address).is_some() {
        return Err(MCError::PoolAlreadyContainsQueuedPoolSet);
    }
    queued_in_scope(config);
    let fresh = if tag!(QKEEP) == STATUS { FULL } else { EMPTY };
    tag!(QFRESH = fresh);
    qrecord(
        pool_address,
        Some(QueuedPoolSet {
            new_config: kept(e, config),
            queued_in_timestamp: e.ledger().timestamp(),
        }),
    );
    mark_raw_entry(e, pool_address, true);
    Ok(())
}

/// `storage::patch_queued_pool_set`: `false` with nothing queued, else the queued config patched in place, its stamp
/// kept, which `a_patch_rewrites_the_queued_config_and_keeps_its_stamp`, `a_fee_map_patch_writes_no_other_entry` and
/// `a_fee_map_patch_rewrites_only_that_map_and_keeps_the_stamp` prove for the contract's three patches, its status
/// write and two fee-map writes. Under `patch_frame_only` every patch runs frame-only; outside the whole mode, so does
/// every patch but the status mode's first over its queued default, which must write the status alone and keeps it.
pub fn patch_queued_pool_set(
    e: &Env,
    pool_address: &Address,
    patch: impl FnOnce(&mut PoolConfig),
) -> bool {
    let fresh = tag!(QKEEP) == STATUS && tag!(QFRESH) == FULL && recorded(pool_address);
    if tag!(QFRAME) == FULL || (tag!(QKEEP) != EMPTY && !fresh) {
        tag!(QTAG = EMPTY);
        tag!(QFRESH = EMPTY);
        mark_raw_entry(e, pool_address, nondet());
        return nondet();
    }
    let Some(mut queued) = lookup(e, pool_address) else {
        return false;
    };
    if fresh {
        // The fact covers a status write alone: a patch that moves any other field fails here.
        let before = queued.new_config.clone();
        patch(&mut queued.new_config);
        let rest = PoolConfig { status: before.status, ..queued.new_config.clone() };
        cvlr_assert!(same_config(&rest, &before));
        tag!(QFRESH = EMPTY);
        queued.new_config = kept(e, &queued.new_config);
    } else {
        patch(&mut queued.new_config);
    }
    qrecord(pool_address, Some(queued));
    true
}

/// `storage::remove_queued_pool_set`: `PoolDoesNotHaveQueuedPoolSet` with nothing queued, else removed
/// (`removing_a_queued_pool_set_empties_its_slot_or_refuses_an_empty_one`).
pub fn remove_queued_pool_set(e: &Env, pool_address: &Address) -> Result<(), MCError> {
    if lookup(e, pool_address).is_none() {
        return Err(MCError::PoolDoesNotHaveQueuedPoolSet);
    }
    tag!(QFRESH = EMPTY);
    qrecord(pool_address, None);
    mark_raw_entry(e, pool_address, false);
    Ok(())
}

/// Keeps the raw entry's presence what the record says, as `steps::set_pool` does for pools: the original
/// writes and removes the entry, and a rule or a first read may ask whether it is there. Its value is never
/// decoded: the four accessors above, all summarized, are its only readers in the contract
/// (`the_queued_pool_set_entry_is_reached_only_through_its_four_accessors`, a test over the sources).
fn mark_raw_entry(e: &Env, pool_address: &Address, present: bool) {
    let key = DataKey::QueuedPoolSet(pool_address.clone());
    if present {
        let fresh: SorobanVec<u32> = SorobanVec::new(e);
        e.storage().persistent().set(&key, &fresh);
    } else {
        e.storage().persistent().remove(&key);
    }
}

/// The pool `process_initialize_pool` creates for `token_address` from `pool_config`, the ledger's time and what
/// the token answers for its name, symbol and decimals, every other field fixed.
pub fn created_pool(
    e: &Env,
    token_address: &Address,
    pool_config: &PoolConfig,
    (name, token_symbol, token_decimals): (SorobanString, SorobanString, u32),
) -> Pool {
    Pool {
        total_d_tokens: 0,
        total_j_tokens: 0,
        total_borrowed: 0,
        total_available: 0,
        total_collateral: 0,
        operation_fees_sum: 0,
        take_rate_fees_sum: 0,
        name,
        config: pool_config.clone(),
        pool_address: token_address.clone(),
        token_symbol,
        token_decimals,
        token_address: token_address.clone(),
        last_accrual_timestamp: e.ledger().timestamp(),
        borrow_apr_bps: 0,
        supply_apr_bps: 0,
        interest_rate_modifier_bps: BPS_FACTOR,
        farm_supply: None,
        farm_debt: None,
        bad_debt_lock_d: 0,
        bad_debt_request_count: 0,
    }
}

/// `processors::process_initialize_pool`: `InvalidInitialization` over an existing pool, else the token asked
/// its name, symbol and decimals as the code asks them, then `TokenDecimalsUnsupported` past `MAX_TOKEN_DECIMALS`,
/// writing nothing, or `created_pool` written and registered, its address returned
/// (`creating_a_pool_writes_the_created_pool_and_lists_it_or_refuses_an_existing_one`,
/// `creating_a_pool_refuses_a_token_past_38_decimals`). That the refusal reads the token's answer is read from the
/// code. Its event is a no-op on every prover build (`events::initialize_pool`).
pub fn initialize_pool(
    e: &Env,
    token_address: &Address,
    pool_config: &PoolConfig,
) -> Result<Address, MCError> {
    Pool::require_does_not_exist(e, token_address)?;
    let token_client = TokenClient::new(e, token_address);
    let answers = (token_client.name(), token_client.symbol(), token_client.decimals());
    if answers.2 > MAX_TOKEN_DECIMALS {
        return Err(MCError::TokenDecimalsUnsupported);
    }
    let pool = created_pool(e, token_address, pool_config, answers);
    pool.set(e);
    pool.register(e);
    Ok(token_address.clone())
}

/// `Pool::get_apy`: any two yields, or an overflow, or `InvalidInputAmount` on a pool whose rate modifier is
/// not zero (a zero modifier zeroes both rates, and only a negative rate is refused that way). The original
/// answers only so and writes no pool and no obligation, over the `apy_bps` summary
/// (`the_yields_fail_only_with_an_overflow_or_a_negative_rate_and_write_nothing`).
pub fn get_apy(pool: &Pool, _e: &Env) -> Result<AnnualPercentageYields, MCError> {
    if nondet::<bool>() {
        return Ok(AnnualPercentageYields { borrow_bps: nondet(), supply_bps: nondet() });
    }
    if pool.interest_rate_modifier_bps != 0 && nondet::<bool>() {
        return Err(MCError::InvalidInputAmount);
    }
    Err(MCError::OverOrUnderflow)
}

/// `interest_rate::apy_bps`: `u32::MAX` from the saturating APR up, `InvalidInputAmount` for a negative APR, and
/// otherwise any APY or an overflow; the original answers only so and writes no pool and no obligation
/// (`the_apy_of_a_rate_saturates_refuses_a_negative_rate_and_fails_otherwise_only_by_overflow`). It drops the year's
/// compounding.
pub fn apy_bps(_accrual_model: &AccrualModel, _e: &Env, apr_bps: i128) -> Result<u32, MCError> {
    if apr_bps >= APY_SATURATING_APR_BPS {
        return Ok(u32::MAX);
    }
    if apr_bps < 0 {
        return Err(MCError::InvalidInputAmount);
    }
    if nondet::<bool>() {
        return Err(MCError::OverOrUnderflow);
    }
    Ok(nondet())
}
