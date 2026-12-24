//! The `certora-steps` build: pool and obligation storage as a record of this run, never encoded or decoded,
//! since encoding's buffers in linear memory defeat the prover's memory scalarization. A write lands in the record
//! and marks the raw entry; a read takes the record's value for an equal key, and the first read of a key no write
//! has touched answers as the raw entry's presence says, any value if present (a pool keyed by its own address),
//! recorded so later reads agree. Four pools and four obligations fit; a run that needs a fifth fails its rule. Over
//! that record it also summarizes the obligation's accrual, the valuations, the health sums and limit, and the fee
//! payout pass.

use cvlr::{asserts::*, nondet::*};
use insurance_fund_interface::InsuranceFundClient;
use soroban_sdk::{
    Address, Env, Map, String as SorobanString, TryFromVal, Val, Vec as SorobanVec,
    token::TokenClient,
};

use crate::{
    certora_spec::{
        external, health_terms, spec_helpers::nondet_address, summaries, summaries::any_pool,
    },
    constants::BPS_FACTOR,
    error::MCError,
    obligation::{Obligation, ObligationKey},
    oracle::{self, Prices},
    pool::Pool,
    storage::DataKey,
};

// A static the rule's own code writes starts arbitrary in the prover, whatever its initializer: each rule on
// this build that reaches one calls `reset` first. A slot's value is read only once its tag says it was filled.
const EMPTY: u32 = 0x0e11;
const FULL: u32 = 0x0f11;
static mut TAG_0: u32 = EMPTY;
static mut TAG_1: u32 = EMPTY;
static mut TAG_2: u32 = EMPTY;
static mut TAG_3: u32 = EMPTY;
static mut SLOT_0: Option<(Address, Option<Pool>)> = None;
static mut SLOT_1: Option<(Address, Option<Pool>)> = None;
static mut SLOT_2: Option<(Address, Option<Pool>)> = None;
static mut SLOT_3: Option<(Address, Option<Pool>)> = None;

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

/// Empties both records and clears the opt-in flags it names: nothing written yet in this run.
pub fn reset() {
    reset_obligations();
    fee_shares_by_case(false);
    memo_health_limit(false);
    health_terms::arm(false);
    summaries::arm_accrual_rates(false);
    // Zero-initialized statics read arbitrary on the prover: uncleared, a rule that never arms them may run them armed.
    unsafe { external::FUND_APPROVES_NOTHING_NEGATIVE = false };
    #[cfg(feature = "certora-modular")]
    {
        crate::certora_spec::processor_steps::arm(0);
        crate::certora_spec::modular_liquidation::arm(0);
    }
    tag!(TAG_0 = EMPTY);
    tag!(TAG_1 = EMPTY);
    tag!(TAG_2 = EMPTY);
    tag!(TAG_3 = EMPTY);
}

/// Set by the fee distribution and modular fee setter rules: `pay_fee_beneficiary` then takes the shares they pay
/// by case and any other within its proved bounds. `reset` clears it, so every other rule keeps the exact product.
pub static mut FEE_SHARES_BY_CASE: bool = false;

/// Whether `pay_fee_beneficiary` takes the shares by case for the rule that runs next.
pub fn fee_shares_by_case(by_case: bool) {
    unsafe { core::ptr::write_volatile(core::ptr::addr_of_mut!(FEE_SHARES_BY_CASE), by_case) };
}

type PSlot = Option<(Address, Option<Pool>)>;

fn read(tag: u32, slot: &PSlot, pool_address: &Address) -> Option<Option<Pool>> {
    match slot {
        Some((a, p)) if tag == FULL && a == pool_address => Some(p.clone()),
        _ => None,
    }
}

fn find(pool_address: &Address) -> Option<Option<Pool>> {
    if one_slot() {
        return read(tag!(TAG_0), at!(SLOT_0), pool_address);
    }
    if two_slots() {
        return read(tag!(TAG_0), at!(SLOT_0), pool_address)
            .or_else(|| read(tag!(TAG_1), at!(SLOT_1), pool_address));
    }
    read(tag!(TAG_0), at!(SLOT_0), pool_address)
        .or_else(|| read(tag!(TAG_1), at!(SLOT_1), pool_address))
        .or_else(|| read(tag!(TAG_2), at!(SLOT_2), pool_address))
        .or_else(|| read(tag!(TAG_3), at!(SLOT_3), pool_address))
}

fn takes(tag: u32, slot: &PSlot, pool_address: &Address) -> bool {
    tag != FULL || matches!(slot, Some((a, _)) if a == pool_address)
}

// Armed by `processor_steps::POOL_ONE`: the other slots stay as `reset` left them, unfilled.
#[inline(always)]
fn one_slot() -> bool {
    #[cfg(feature = "certora-modular")]
    if crate::certora_spec::processor_steps::armed(crate::certora_spec::processor_steps::POOL_ONE) {
        return true;
    }
    false
}

// Armed by `processor_steps::POOL_TWO`: the last two slots stay unfilled.
#[inline(always)]
fn two_slots() -> bool {
    #[cfg(feature = "certora-modular")]
    if crate::certora_spec::processor_steps::armed(crate::certora_spec::processor_steps::POOL_TWO) {
        return true;
    }
    false
}

// Armed by `processor_steps::RECORDED_READS`.
#[inline(always)]
fn reads_recorded() -> bool {
    #[cfg(feature = "certora-modular")]
    if crate::certora_spec::processor_steps::armed(
        crate::certora_spec::processor_steps::RECORDED_READS,
    ) {
        return true;
    }
    false
}

fn record(pool_address: &Address, value: Option<Pool>) {
    let entry = Some((pool_address.clone(), value));
    if one_slot() {
        cvlr_assert!(takes(tag!(TAG_0), at!(SLOT_0), pool_address));
        tag!(TAG_0 = FULL);
        *at!(SLOT_0) = entry;
        return;
    }
    if takes(tag!(TAG_0), at!(SLOT_0), pool_address) {
        tag!(TAG_0 = FULL);
        *at!(SLOT_0) = entry;
        return;
    }
    if two_slots() {
        cvlr_assert!(takes(tag!(TAG_1), at!(SLOT_1), pool_address));
        tag!(TAG_1 = FULL);
        *at!(SLOT_1) = entry;
        return;
    }
    if takes(tag!(TAG_1), at!(SLOT_1), pool_address) {
        tag!(TAG_1 = FULL);
        *at!(SLOT_1) = entry;
        return;
    }
    if takes(tag!(TAG_2), at!(SLOT_2), pool_address) {
        tag!(TAG_2 = FULL);
        *at!(SLOT_2) = entry;
        return;
    }
    if takes(tag!(TAG_3), at!(SLOT_3), pool_address) {
        tag!(TAG_3 = FULL);
        *at!(SLOT_3) = entry;
        return;
    }
    cvlr_assert!(false);
}

fn any_map<K, V>(e: &Env) -> Map<K, V>
where
    Map<K, V>: TryFromVal<Env, Val>,
{
    let handle: u64 = nondet();
    Map::try_from_val(e, &Val::from_payload((handle << 8) | 76)).ok().unwrap()
}

fn any_string(e: &Env) -> SorobanString {
    let handle: u64 = nondet();
    SorobanString::try_from_val(e, &Val::from_payload((handle << 8) | 73)).ok().unwrap()
}

/// Any pool storage could hold: `summaries::any_pool`.
pub fn any_stored_pool(e: &Env) -> Pool {
    let mut pool = any_pool(e);
    pool.name = any_string(e);
    pool.token_symbol = any_string(e);
    pool.config.fee_config.take_rate_beneficiaries = nondet::<bool>().then(|| any_map(e));
    pool.config.fee_config.operation_fee_beneficiaries = nondet::<bool>().then(|| any_map(e));
    pool.config.fee_config.referrers = nondet::<bool>().then(|| any_map(e));
    pool
}

// Writes since `count_writes`, for a rule about what a step writes: the record moves only by them. A
// summary that skips writes the original makes marks the count unknown.
static mut POOL_WRITES: u32 = 0;
static mut LAST_POOL_WRITE: Option<Address> = None;
static mut OBLIGATION_WRITES: u32 = 0;
static mut WRITES_UNKNOWN: u32 = EMPTY;

/// Starts counting writes.
pub fn count_writes() {
    tag!(POOL_WRITES = 0);
    tag!(OBLIGATION_WRITES = 0);
    tag!(WRITES_UNKNOWN = EMPTY);
}

/// Pool writes, the address of the last, and obligation writes and removals, since `count_writes`; any pool count
/// and address once a summary has marked them unknown.
pub fn writes() -> (u32, Option<Address>, u32) {
    if tag!(WRITES_UNKNOWN) != EMPTY {
        let e = Env::default();
        return (nondet(), nondet::<bool>().then(|| nondet_address(&e)), tag!(OBLIGATION_WRITES));
    }
    let last = if tag!(POOL_WRITES) == 0 { None } else { at!(LAST_POOL_WRITE).clone() };
    (tag!(POOL_WRITES), last, tag!(OBLIGATION_WRITES))
}

/// `storage::set_pool`: the record takes the pool, and the raw entry a fresh value, so raw presence stays
/// what the record says. Rules on this build decode no raw entry. Every write keys a pool by its own address,
/// as `Pool::set`, the one writer, does: the summaries below rely on it. It forgets the health limit's memo.
pub fn set_pool(e: &Env, pool_address: &Address, pool: &Pool) {
    cvlr_assert!(pool.pool_address == *pool_address);
    tag!(LIMIT_TAG = EMPTY);
    let count = tag!(POOL_WRITES);
    tag!(POOL_WRITES = count.wrapping_add(1));
    *at!(LAST_POOL_WRITE) = Some(pool_address.clone());
    record(pool_address, Some(pool.clone()));
    let fresh: SorobanVec<u32> = SorobanVec::new(e);
    e.storage().persistent().set(&DataKey::Pool(pool_address.clone()), &fresh);
}

/// `storage::get_pool`: the recorded value for an equal address, or else any pool keyed by its own address (assumed:
/// `Pool::set`, the one writer, keys it so), or none, recorded. Armed with `processor_steps::RECORDED_READS`, a read
/// the record cannot answer fails the rule there, which a full `POOL_ONE` or `POOL_TWO` record's write of the draw
/// does anyway.
pub fn get_pool(e: &Env, pool_address: &Address) -> Option<Pool> {
    if let Some(recorded) = find(pool_address) {
        return recorded;
    }
    if reads_recorded() {
        cvlr_assert!(false);
        return None;
    }
    let present = e.storage().persistent().has(&DataKey::Pool(pool_address.clone()));
    let drawn = present.then(|| any_stored_pool(e));
    // `Pool::set`, the one writer, keys a pool by its own address.
    let drawn = drawn.map(|mut pool| {
        pool.pool_address = pool_address.clone();
        pool
    });
    record(pool_address, drawn.clone());
    drawn
}

/// `storage::pool_exists`: whether the pool `get_pool` would answer exists.
pub fn pool_exists(e: &Env, pool_address: &Address) -> bool {
    get_pool(e, pool_address).is_some()
}

// Obligations the same way, removal included: an entry holding `None` was removed in this run.
static mut OTAG_0: u32 = EMPTY;
static mut OTAG_1: u32 = EMPTY;
static mut OTAG_2: u32 = EMPTY;
static mut OTAG_3: u32 = EMPTY;
static mut OSLOT_0: Option<(ObligationKey, Option<Obligation>)> = None;
static mut OSLOT_1: Option<(ObligationKey, Option<Obligation>)> = None;
static mut OSLOT_2: Option<(ObligationKey, Option<Obligation>)> = None;
static mut OSLOT_3: Option<(ObligationKey, Option<Obligation>)> = None;

type OSlot = Option<(ObligationKey, Option<Obligation>)>;

/// Empties the obligation record.
pub fn reset_obligations() {
    tag!(OTAG_0 = EMPTY);
    tag!(OTAG_1 = EMPTY);
    tag!(OTAG_2 = EMPTY);
    tag!(OTAG_3 = EMPTY);
}

fn oread(tag: u32, slot: &OSlot, key: &ObligationKey) -> Option<Option<Obligation>> {
    match slot {
        Some((k, o)) if tag == FULL && k == key => Some(o.clone()),
        _ => None,
    }
}

fn ofind(key: &ObligationKey) -> Option<Option<Obligation>> {
    if two_obligation_slots() {
        return oread(tag!(OTAG_0), at!(OSLOT_0), key)
            .or_else(|| oread(tag!(OTAG_1), at!(OSLOT_1), key));
    }
    oread(tag!(OTAG_0), at!(OSLOT_0), key)
        .or_else(|| oread(tag!(OTAG_1), at!(OSLOT_1), key))
        .or_else(|| oread(tag!(OTAG_2), at!(OSLOT_2), key))
        .or_else(|| oread(tag!(OTAG_3), at!(OSLOT_3), key))
}

fn otakes(tag: u32, slot: &OSlot, key: &ObligationKey) -> bool {
    tag != FULL || matches!(slot, Some((k, _)) if k == key)
}

// Armed by `processor_steps::OBLIGATION_TWO`: the last two slots stay unfilled.
#[inline(always)]
fn two_obligation_slots() -> bool {
    #[cfg(feature = "certora-modular")]
    if crate::certora_spec::processor_steps::armed(
        crate::certora_spec::processor_steps::OBLIGATION_TWO,
    ) {
        return true;
    }
    false
}

fn orecord(key: &ObligationKey, value: Option<Obligation>) {
    let entry = Some((key.clone(), value));
    if otakes(tag!(OTAG_0), at!(OSLOT_0), key) {
        tag!(OTAG_0 = FULL);
        *at!(OSLOT_0) = entry;
        return;
    }
    if two_obligation_slots() {
        cvlr_assert!(otakes(tag!(OTAG_1), at!(OSLOT_1), key));
        tag!(OTAG_1 = FULL);
        *at!(OSLOT_1) = entry;
        return;
    }
    if otakes(tag!(OTAG_1), at!(OSLOT_1), key) {
        tag!(OTAG_1 = FULL);
        *at!(OSLOT_1) = entry;
        return;
    }
    if otakes(tag!(OTAG_2), at!(OSLOT_2), key) {
        tag!(OTAG_2 = FULL);
        *at!(OSLOT_2) = entry;
        return;
    }
    if otakes(tag!(OTAG_3), at!(OSLOT_3), key) {
        tag!(OTAG_3 = FULL);
        *at!(OSLOT_3) = entry;
        return;
    }
    cvlr_assert!(false);
}

/// `storage::set_obligation`: the record takes the obligation, the raw entry a fresh value.
pub fn set_obligation(e: &Env, obligation_key: &ObligationKey, obligation: &Obligation) {
    let count = tag!(OBLIGATION_WRITES);
    tag!(OBLIGATION_WRITES = count.wrapping_add(1));
    orecord(obligation_key, Some(obligation.clone()));
    let fresh: SorobanVec<u32> = SorobanVec::new(e);
    e.storage().persistent().set(&DataKey::Obligation(obligation_key.clone()), &fresh);
}

/// `storage::get_obligation`: the recorded value for an equal key, or else any obligation or none, recorded.
pub fn get_obligation(e: &Env, obligation_key: &ObligationKey) -> Option<Obligation> {
    if let Some(recorded) = ofind(obligation_key) {
        return recorded;
    }
    let present = e.storage().persistent().has(&DataKey::Obligation(obligation_key.clone()));
    let drawn = present.then(|| any_stored_obligation(e));
    orecord(obligation_key, drawn.clone());
    drawn
}

/// Any obligation storage could hold: its maps any maps.
pub fn any_stored_obligation(e: &Env) -> Obligation {
    Obligation {
        deposits: any_map(e),
        borrows: any_map(e),
        positions_count: nondet(),
        insurance_fund_requests_ids: any_map(e),
    }
}

/// `storage::remove_obligation`: the record notes the removal, and the raw entry goes.
pub fn remove_obligation(e: &Env, obligation_key: &ObligationKey) {
    let count = tag!(OBLIGATION_WRITES);
    tag!(OBLIGATION_WRITES = count.wrapping_add(1));
    orecord(obligation_key, None);
    e.storage().persistent().remove(&DataKey::Obligation(obligation_key.clone()));
}

/// `Obligation::compute_asset_value_scaled_floor`: the price read as the code reads it, through the same map, then
/// an overflow or any value, except that it is at least zero for an amount and a scale of at least zero and a
/// positive price at 7 decimals, and zero for an amount or a scale of zero at any (`steps_fact_rules.rs`, at a price
/// the feed answered; a map entry is served unchecked, so the zero and the overflow refusal are assumed at any
/// other). Armed (`health_terms`), it does not refuse inside `valuation_box`, and it is at least one where
/// `past_a_unit` holds (`health_terms_fact_rules.rs`).
pub fn asset_value_scaled_floor(
    e: &Env,
    prices: &mut Prices,
    amount: i128,
    pool: &Pool,
    scalar_bps: i128,
) -> Result<i128, MCError> {
    asset_value_scaled(e, prices, amount, pool, scalar_bps, true)
}

/// `Obligation::compute_asset_value_scaled_ceil`: as the floor's, with the same facts but `past_a_unit`.
pub fn asset_value_scaled_ceil(
    e: &Env,
    prices: &mut Prices,
    amount: i128,
    pool: &Pool,
    scalar_bps: i128,
) -> Result<i128, MCError> {
    asset_value_scaled(e, prices, amount, pool, scalar_bps, false)
}

fn asset_value_scaled(
    e: &Env,
    prices: &mut Prices,
    amount: i128,
    pool: &Pool,
    scalar_bps: i128,
    floor: bool,
) -> Result<i128, MCError> {
    let price = oracle::get_asset_price(e, prices, &pool.token_address)?;
    let boxed = health_terms::armed()
        && health_terms::valuation_box(amount, price, pool.token_decimals, scalar_bps);
    if !boxed && nondet::<bool>() {
        return Err(MCError::OverOrUnderflow);
    }
    let value: i128 = nondet();
    if amount >= 0 && scalar_bps >= 0 && price > 0 && pool.token_decimals == 7 {
        cvlr_assume!(value >= 0);
    }
    if amount == 0 || scalar_bps == 0 {
        cvlr_assume!(value == 0);
    }
    if boxed && floor && health_terms::past_a_unit(amount, price, scalar_bps) {
        cvlr_assume!(value >= 1);
    }
    Ok(value)
}

/// `Obligation::accrue_interest`: each recorded pool the obligation names is accrued; it refuses only when a named
/// pool fails, or is not recorded and so may, with that pool's code, leaving any of the others unaccrued (the
/// loop's order is unknown here). The loop runs `accrue_interest_on_pool` once per borrow key and once per deposit
/// key; that step writes only its own pool (`accruing_one_pool_writes_only_that_pool`), and a pool in both maps is
/// stamped by its first accrual (`a_pool_accrual_moves_only_its_summarys_fields`), so its second succeeds and moves
/// nothing (`a_pool_accrual_at_its_stamp_succeeds_and_moves_nothing`).
/// A named pool not yet recorded stays so: its first read is then any stored pool, which takes in every accrual of it.
pub fn obligation_accrue_interest(obligation: &Obligation, e: &Env) -> Result<(), MCError> {
    // The original writes once per key of each map, unrecorded pools included.
    if !(obligation.borrows.is_empty() && obligation.deposits.is_empty()) {
        tag!(WRITES_UNKNOWN = FULL);
    }
    let mut accrual = Accrual { borrows: 0, deposits: 0, skipped: false, failure: None };
    // Each slot named at the call: the prover's memory scalarization cannot resolve a slot picked by a runtime index.
    accrual.visit_or_empty(true, obligation, e, tag!(TAG_0), at!(SLOT_0));
    accrual.visit_or_empty(1 < accrual_slots(), obligation, e, tag!(TAG_1), at!(SLOT_1));
    accrual.visit_or_empty(2 < accrual_slots(), obligation, e, tag!(TAG_2), at!(SLOT_2));
    accrual.visit_or_empty(3 < accrual_slots(), obligation, e, tag!(TAG_3), at!(SLOT_3));
    let unrecorded =
        accrual.borrows < obligation.borrows.len() || accrual.deposits < obligation.deposits.len();
    // Only may: the original reads an unrecorded pool as any stored pool, which can accrue.
    if unrecorded && nondet::<bool>() {
        accrual.failure = Some(match nondet::<u8>() {
            0 => MCError::PoolDoesNotExist,
            1 => MCError::InternalError,
            2 => MCError::InvalidInputAmount,
            3 => MCError::InvalidLoanPoolConfig,
            _ => MCError::OverOrUnderflow,
        });
    }
    match accrual.failure {
        Some(error) => Err(error),
        None => {
            cvlr_assume!(!accrual.skipped);
            Ok(())
        }
    }
}

struct Accrual {
    borrows: u32,
    deposits: u32,
    skipped: bool,
    failure: Option<MCError>,
}

impl Accrual {
    fn fail(&mut self, error: MCError) {
        if self.failure.is_none() || nondet::<bool>() {
            self.failure = Some(error);
        }
    }

    #[inline(always)]
    fn visit(&mut self, obligation: &Obligation, e: &Env, tag: u32, entry: &PSlot) {
        if tag != FULL {
            return;
        }
        let Some((pool_address, value)) = entry.clone() else { return };
        let borrowed = obligation.borrows.contains_key(pool_address.clone());
        let deposited = obligation.deposits.contains_key(pool_address.clone());
        if !(borrowed || deposited) {
            return;
        }
        self.borrows += borrowed as u32;
        self.deposits += deposited as u32;
        let Some(mut pool) = value else {
            self.fail(MCError::PoolDoesNotExist);
            return;
        };
        if nondet::<bool>() {
            self.skipped = true;
            return;
        }
        let stamp = pool.last_accrual_timestamp;
        match pool.accrue_interest(e) {
            // A pool stamped with this ledger accrues nothing, and writing it back leaves the record as it was.
            Ok(()) if pool.last_accrual_timestamp == stamp => {}
            Ok(()) => set_pool(e, &pool_address, &pool),
            Err(error) => self.fail(error),
        }
    }
}

/// Codes a health loop can stop with, assumed from its code: a missing pool, a share conversion, an overflow, a price.
fn any_health_code() -> MCError {
    match nondet::<u8>() {
        0 => MCError::InternalError,
        1 => MCError::OracleDoesNotKnowAssetPrice,
        2 => MCError::NonPositiveOraclePrice,
        3 => MCError::OracleStalePrice,
        _ => MCError::OverOrUnderflow,
    }
}

/// What a health loop's sum is known to be from the recorded pools its map names, each term's own fact
/// (`steps_fact_rules.rs`): zero for a pool scaled out. Any term may fail, so the loop may stop with any of its
/// codes, and does for a named pool recorded absent; a sum of zeros is zero. A named pool not yet recorded makes the
/// outcome arbitrary: its first read would be any pool. The positions are not decoded, so the sum gets no sign fact;
/// only the terms' sign would need them.
/// The prices map is left alone: a later read of a price the original would have stored asks the feed again, which
/// judges an answer alike (`a_price_from_the_feed_is_cached_only_after_it_is_validated`) and can repeat one
/// (`external::lastprice`) unless the rule moves the feed in between, as none on these builds does; only the count
/// of feed calls differs.
/// Armed (`health_terms`), each named recorded term is the loop's body, run: the sum, when every name is recorded
/// and present and no term is negative, is what `health_terms::Terms` makes of their answers. Its terms then read
/// their prices, perhaps one the loop, stopped by an earlier refusal, would not have; a refusal ends the
/// operation, which drops the map.
struct HealthSum {
    named: u32,
    count: u32,
    missing: bool,
    scaled_out: bool,
    terms: health_terms::Terms,
}

impl HealthSum {
    fn new() -> Self {
        Self {
            named: 0,
            count: 0,
            missing: false,
            scaled_out: true,
            terms: health_terms::Terms::default(),
        }
    }

    fn term(&mut self, pool: &Option<Pool>, scalar_bps: impl Fn(&Pool) -> i128) {
        self.named += 1;
        let Some(pool) = pool else {
            self.missing = true;
            return;
        };
        let scalar_bps = scalar_bps(pool);
        if pool.config.health_config.close_ltv_bps.is_positive() {
            self.count += 1;
        }
        if scalar_bps != 0 {
            self.scaled_out = false;
        }
    }

    fn finish(self, len: u32) -> Result<(i128, u32), MCError> {
        if self.named < len {
            return if nondet::<bool>() {
                Err(any_health_code())
            } else {
                Ok((nondet(), nondet()))
            };
        }
        if !self.missing
            && health_terms::armed()
            && let Some(outcome) = self.terms.outcome()
        {
            return outcome.map(|sum| (sum, self.count));
        }
        if self.missing || (self.named > 0 && nondet::<bool>()) {
            return Err(any_health_code());
        }
        let sum: i128 = nondet();
        if self.scaled_out {
            cvlr_assume!(sum == 0);
        }
        Ok((sum, self.count))
    }
}

fn collateral_sum(
    obligation: &Obligation,
    e: &Env,
    prices: &mut Prices,
    scalar_bps: impl Fn(&Pool) -> i128 + Copy,
) -> Result<(i128, u32), MCError> {
    let mut total = HealthSum::new();
    #[inline(always)]
    fn visit(
        total: &mut HealthSum,
        obligation: &Obligation,
        e: &Env,
        prices: &mut Prices,
        scalar_bps: impl Fn(&Pool) -> i128,
        tag: u32,
        entry: &PSlot,
    ) {
        if let (FULL, Some((pool_address, pool))) = (tag, entry)
            && obligation.deposits.contains_key(pool_address.clone())
        {
            if let Some(pool) = pool
                && health_terms::armed()
            {
                let scale = scalar_bps(pool);
                let term =
                    health_terms::collateral(e, prices, obligation, pool_address, pool, scale);
                total.terms.add(term);
            }
            total.term(pool, scalar_bps);
        }
    }
    // Unrolled by hand, each slot named (see `obligation_accrue_interest`): a loop would count against `loop_iter`.
    visit(&mut total, obligation, e, prices, scalar_bps, tag!(TAG_0), at!(SLOT_0));
    visit(&mut total, obligation, e, prices, scalar_bps, tag!(TAG_1), at!(SLOT_1));
    // A `POOL_ONE` or `POOL_TWO` record never fills its last two slots.
    if !(one_slot() || two_slots()) {
        visit(&mut total, obligation, e, prices, scalar_bps, tag!(TAG_2), at!(SLOT_2));
        visit(&mut total, obligation, e, prices, scalar_bps, tag!(TAG_3), at!(SLOT_3));
    }
    total.finish(obligation.deposits.len())
}

fn debt_sum(
    obligation: &Obligation,
    e: &Env,
    prices: &mut Prices,
    scalar_bps: impl Fn(&Pool) -> i128 + Copy,
) -> Result<i128, MCError> {
    let mut total = HealthSum::new();
    #[inline(always)]
    fn visit(
        total: &mut HealthSum,
        obligation: &Obligation,
        e: &Env,
        prices: &mut Prices,
        scalar_bps: impl Fn(&Pool) -> i128,
        tag: u32,
        entry: &PSlot,
    ) {
        if let (FULL, Some((pool_address, pool))) = (tag, entry)
            && obligation.borrows.contains_key(pool_address.clone())
        {
            if let Some(pool) = pool
                && health_terms::armed()
            {
                let scale = scalar_bps(pool);
                total.terms.add(health_terms::debt(
                    e,
                    prices,
                    obligation,
                    pool_address,
                    pool,
                    scale,
                ));
            }
            total.term(pool, scalar_bps);
        }
    }
    visit(&mut total, obligation, e, prices, scalar_bps, tag!(TAG_0), at!(SLOT_0));
    visit(&mut total, obligation, e, prices, scalar_bps, tag!(TAG_1), at!(SLOT_1));
    if !(one_slot() || two_slots()) {
        visit(&mut total, obligation, e, prices, scalar_bps, tag!(TAG_2), at!(SLOT_2));
        visit(&mut total, obligation, e, prices, scalar_bps, tag!(TAG_3), at!(SLOT_3));
    }
    total.finish(obligation.borrows.len()).map(|(sum, _)| sum)
}

fn unscaled(_: &Pool) -> i128 {
    BPS_FACTOR
}

/// `Obligation::compute_collateral_value`: `HealthSum` over the deposits, unscaled.
pub fn collateral_value(
    obligation: &Obligation,
    e: &Env,
    prices: &mut Prices,
) -> Result<i128, MCError> {
    collateral_sum(obligation, e, prices, unscaled).map(|(sum, _)| sum)
}

/// `Obligation::compute_collateral_value_scaled_w_close_ltvs`: `HealthSum` over the deposits.
pub fn collateral_value_w_close_ltvs(
    obligation: &Obligation,
    e: &Env,
    prices: &mut Prices,
) -> Result<(i128, u32), MCError> {
    let sum =
        collateral_sum(obligation, e, prices, |pool| pool.config.health_config.close_ltv_bps)?;
    *at!(CLOSE_COLLATERAL_NOTE) = Some(sum);
    Ok(sum)
}

/// `Obligation::compute_collateral_value_scaled_w_open_ltvs`: `HealthSum` over the deposits.
pub fn collateral_value_w_open_ltvs(
    obligation: &Obligation,
    e: &Env,
    prices: &mut Prices,
) -> Result<(i128, u32), MCError> {
    let sum = collateral_sum(obligation, e, prices, |pool| pool.config.health_config.open_ltv_bps)?;
    *at!(LAST_OPEN_COLLATERAL) = sum.0;
    Ok(sum)
}

/// `Obligation::compute_debt_value`: `HealthSum` over the borrows, unscaled; on the modular build its answer is
/// noted for a rule about the cover criterion.
pub fn debt_value(obligation: &Obligation, e: &Env, prices: &mut Prices) -> Result<i128, MCError> {
    let answer = debt_sum(obligation, e, prices, unscaled);
    #[cfg(feature = "certora-modular")]
    crate::certora_spec::modular_cover::note_debt_value(e, obligation, prices, &answer);
    answer
}

/// `Obligation::compute_debt_value_scaled_w_liability_factors`: `HealthSum` over the borrows.
pub fn debt_value_w_liability_factors(
    obligation: &Obligation,
    e: &Env,
    prices: &mut Prices,
) -> Result<i128, MCError> {
    let sum =
        debt_sum(obligation, e, prices, |pool| pool.config.health_config.liability_factor_bps)?;
    *at!(LAST_LIABILITY_DEBT) = sum;
    *at!(LIABILITY_DEBT_NOTE) = Some(sum);
    Ok(sum)
}

// What the liquidation gate's two sums and the health limit answered since `clear_health_notes`, for the
// rules about the gate and a borrower's withdrawal: statics start arbitrary, so those rules clear them first.
static mut CLOSE_COLLATERAL_NOTE: Option<(i128, u32)> = None;
static mut LIABILITY_DEBT_NOTE: Option<i128> = None;
static mut LIMIT_NOTE: Option<i128> = None;

/// Forgets the noted sums and limit.
pub fn clear_health_notes() {
    *at!(CLOSE_COLLATERAL_NOTE) = None;
    *at!(LIABILITY_DEBT_NOTE) = None;
    *at!(LIMIT_NOTE) = None;
}

/// The close-LTV collateral sum with its count, the liability-factor debt sum and the health limit, each the last
/// value answered since `clear_health_notes`.
pub fn health_notes() -> (Option<(i128, u32)>, Option<i128>, Option<i128>) {
    (*at!(CLOSE_COLLATERAL_NOTE), *at!(LIABILITY_DEBT_NOTE), *at!(LIMIT_NOTE))
}

// The last open-LTV collateral and liability debt the two steps above answered, for the health limit's fact
// rule: they are steps, so asking again would draw other values.
static mut LAST_OPEN_COLLATERAL: i128 = 0;
static mut LAST_LIABILITY_DEBT: i128 = 0;

/// The last open-LTV collateral and liability-factor debt values their steps answered: in a health limit, the two
/// it compared.
pub fn last_limit_sums() -> (i128, i128) {
    (*at!(LAST_OPEN_COLLATERAL), *at!(LAST_LIABILITY_DEBT))
}

/// `Obligation::compute_max_health_factor_decreasing_amount`: the open-LTV collateral and the liability-factor debt
/// as their steps answer them; zero when the collateral does not exceed the debt, else `i128::MAX` for an asset
/// scaled out, and otherwise, once the asset's price is read, `OracleDecimalsUnsupported` when the oracle's decimals,
/// read as the code reads them, exceed 38, as the floor refuses (`the_floor_refuses_exactly_past_38_oracle_decimals`),
/// else an overflow or any amount (`steps_fact_rules.rs`).
/// With `memo_health_limit` armed, an answer given on an empty price map to a question `limit_memo_shape` admits is
/// given again where `limit_memo_hit` finds the same question (`an_answered_health_limit_asked_again_answers_alike`),
/// so a memoized limit reads the oracle's `decimals()` alike, as that rule's `certora-oracle-model` build does and each
/// rule arming the memo models them (`DECIMALS_MODEL`, `modular_money_rules.rs`).
pub fn health_limit(
    obligation: &Obligation,
    e: &Env,
    prices: &mut Prices,
    pool: &Pool,
    scalar_bps: i128,
) -> Result<i128, MCError> {
    let memo = limit_memo_armed();
    if memo && let Some(limit) = limit_memo_hit(e, obligation, prices, pool, scalar_bps) {
        *at!(LIMIT_NOTE) = Some(limit);
        return Ok(limit);
    }
    let asked_fresh = memo && prices.is_empty() && limit_memo_shape(e, obligation);
    let limit = health_limit_step(obligation, e, prices, pool, scalar_bps)?;
    if asked_fresh {
        limit_memo_record(obligation, prices, pool, scalar_bps, limit);
    }
    Ok(limit)
}

fn health_limit_step(
    obligation: &Obligation,
    e: &Env,
    prices: &mut Prices,
    pool: &Pool,
    scalar_bps: i128,
) -> Result<i128, MCError> {
    let (collateral, _) = collateral_value_w_open_ltvs(obligation, e, prices)?;
    let debt = debt_value_w_liability_factors(obligation, e, prices)?;
    let limit = if collateral <= debt {
        0
    } else if scalar_bps == 0 {
        i128::MAX
    } else {
        oracle::get_asset_price(e, prices, &pool.token_address)?;
        if oracle::get_oracle_price_decimals(e) > 38 {
            return Err(MCError::OracleDecimalsUnsupported);
        }
        if nondet::<bool>() {
            return Err(MCError::OverOrUnderflow);
        }
        nondet()
    };
    *at!(LIMIT_NOTE) = Some(limit);
    Ok(limit)
}

// The health limit's memo, armed by a rule that reads a limit the operation reads again: the question it
// answered, by the handles of the obligation's two maps and of the price map it left, the pool's token,
// decimals and the scale, and its answer.
static mut LIMIT_ARMED: bool = false;
static mut LIMIT_TAG: u32 = EMPTY;
static mut LIMIT_KEY: (u64, u64, u32, i128, u64, i128) = (0, 0, 0, 0, 0, 0);
static mut LIMIT_TOKEN: Option<Address> = None;

/// Whether `health_limit` keeps its memo for the rule that runs next. `reset` disarms it.
pub fn memo_health_limit(on: bool) {
    unsafe { core::ptr::write_volatile(core::ptr::addr_of_mut!(LIMIT_ARMED), on) };
    tag!(LIMIT_TAG = EMPTY);
}

fn limit_memo_armed() -> bool {
    unsafe { core::ptr::read_volatile(core::ptr::addr_of!(LIMIT_ARMED)) }
}

/// The question `an_answered_health_limit_asked_again_answers_alike` (`memo_fact_rules.rs`) proves the limit
/// a function of: no borrow, at most one deposit, in a recorded pool, and a minimum collateral value of zero.
/// A pool not recorded may be written by a step that leaves it unrecorded, which no memo would see.
fn limit_memo_shape(e: &Env, obligation: &Obligation) -> bool {
    let deposit_recorded = match obligation.deposits.len() {
        0 => true,
        1 => obligation.deposits.keys().first().is_some_and(|address| find(&address).is_some()),
        _ => false,
    };
    obligation.borrows.is_empty() && deposit_recorded && min_collateral_value_is_zero(e)
}

fn min_collateral_value_is_zero(e: &Env) -> bool {
    e.storage().instance().get::<_, i128>(&DataKey::MinCollateralValueCents) == Some(0)
}

/// The handles of the obligation's two maps and of the price map: an equal handle is the same object.
fn limit_handles(obligation: &Obligation, prices: &Prices) -> (u64, u64, u64) {
    (
        obligation.deposits.as_val().get_payload(),
        obligation.borrows.as_val().get_payload(),
        prices.as_val().get_payload(),
    )
}

fn limit_memo_record(
    obligation: &Obligation,
    prices: &Prices,
    pool: &Pool,
    scalar_bps: i128,
    limit: i128,
) {
    let (deposits, borrows, map) = limit_handles(obligation, prices);
    *at!(LIMIT_KEY) = (deposits, borrows, pool.token_decimals, scalar_bps, map, limit);
    *at!(LIMIT_TOKEN) = Some(pool.token_address.clone());
    tag!(LIMIT_TAG = FULL);
}

/// The answer recorded for the same obligation maps, the price map the answered call left, the same token,
/// decimals and scale, with no pool written since and the minimum collateral value still zero.
fn limit_memo_hit(
    e: &Env,
    obligation: &Obligation,
    prices: &Prices,
    pool: &Pool,
    scalar_bps: i128,
) -> Option<i128> {
    if tag!(LIMIT_TAG) != FULL {
        return None;
    }
    let (deposits, borrows, map) = limit_handles(obligation, prices);
    let (d, b, decimals, scale, m, limit) = *at!(LIMIT_KEY);
    let same = (d, b, m) == (deposits, borrows, map)
        && (decimals, scale) == (pool.token_decimals, scalar_bps)
        && at!(LIMIT_TOKEN).as_ref() == Some(&pool.token_address);
    (same && min_collateral_value_is_zero(e)).then_some(limit)
}

/// A bucket whose product with any `u32` share fits `i128`.
pub const FEE_SHARE_BOUND: i128 = i128::MAX / u32::MAX as i128;

/// `processors::pay_fee_beneficiary`, one pass of a fee payout loop, answering what it pays and writing no pool and
/// no obligation. For a bucket in `0..=FEE_SHARE_BOUND` the amount is the floored share; with `FEE_SHARES_BY_CASE`
/// armed, that share at 0, 3333, 6667 and 10000 bps, and at any other share any amount from zero, at most the bucket
/// for a share within 100 %. Outside that range it is a refusal or any amount. A zero amount or a refused tolerant
/// transfer, asked through the code's own hook, pays nothing; else the code's transfer (its host call,
/// `external::transfer`), the fund's notice or none, and the amount: the notice's address test is a free choice.
/// The facts are `a_fee_payout_pass_*` and `a_fee_share_inside_the_share_bound_*` (`steps_fact_rules.rs`,
/// `fee_fact_rules.rs`).
#[allow(clippy::too_many_arguments)]
pub fn pay_fee_beneficiary(
    e: &Env,
    token_client: &TokenClient,
    market_addr: &Address,
    insurance_fund_addr: &Address,
    token_address: &Address,
    bucket: i128,
    tolerant: bool,
    beneficiary_address: Address,
    share_bps: u32,
) -> Result<i128, MCError> {
    let amount = if 0 <= bucket && bucket <= FEE_SHARE_BOUND {
        if unsafe { core::ptr::read_volatile(core::ptr::addr_of!(FEE_SHARES_BY_CASE)) } {
            fee_share_by_case(bucket, share_bps)
        } else {
            bucket.wrapping_mul(share_bps as i128) / BPS_FACTOR
        }
    } else {
        if nondet::<bool>() {
            return Err(MCError::OverOrUnderflow);
        }
        nondet()
    };
    if amount == 0 {
        return Ok(0);
    }
    if tolerant {
        if external::transfer_refused(token_client, market_addr, &beneficiary_address, &amount) {
            return Ok(0);
        }
    } else {
        external::transfer(token_client, market_addr, &beneficiary_address, &amount);
    }
    if nondet::<bool>() {
        let fund_client = InsuranceFundClient::new(e, insurance_fund_addr);
        if tolerant {
            external::try_add_reserves(&fund_client, token_address, &amount);
        } else {
            fund_client.add_reserves(token_address, &amount);
        }
    }
    Ok(amount)
}

// A share read from a map is no constant to the prover, so its product burdens every distribution rule; by case,
// the shares the fee rules pay are constants and any other takes the product's proved bounds (`fee_fact_rules.rs`).
fn fee_share_by_case(bucket: i128, share_bps: u32) -> i128 {
    match share_bps {
        0 => 0,
        10_000 => bucket,
        3_333 => fee_share_3333(bucket),
        6_667 => fee_share_6667(bucket),
        _ => {
            let amount: i128 = nondet();
            cvlr_assume!(0 <= amount);
            if share_bps as i128 <= BPS_FACTOR {
                cvlr_assume!(amount <= bucket);
            }
            amount
        }
    }
}

// Out of line, so no arm merges back into a product by the share.
#[inline(never)]
fn fee_share_3333(bucket: i128) -> i128 {
    bucket.wrapping_mul(3_333) / BPS_FACTOR
}

#[inline(never)]
fn fee_share_6667(bucket: i128) -> i128 {
    bucket.wrapping_mul(6_667) / BPS_FACTOR
}

impl Accrual {
    // A slot a rule armed out (`processor_steps::accrual_slots`) is asserted unfilled, where its visit returns at
    // once: its code then leaves the rule's program.
    #[inline(always)]
    fn visit_or_empty(
        &mut self,
        visit: bool,
        obligation: &Obligation,
        e: &Env,
        tag: u32,
        entry: &PSlot,
    ) {
        if !visit {
            cvlr_assert!(tag != FULL);
        } else if accrues_fresh_pools_only() {
            self.visit_fresh(obligation, e, tag, entry);
        } else {
            self.visit(obligation, e, tag, entry);
        }
    }

    // `visit` with the pool asserted stamped with this ledger, where its accrual moves nothing and its write-back
    // is skipped (`pool_accrue_interest`): only the accrual's code leaves the rule's program.
    #[inline(always)]
    fn visit_fresh(&mut self, obligation: &Obligation, e: &Env, tag: u32, entry: &PSlot) {
        if tag != FULL {
            return;
        }
        let Some((pool_address, value)) = entry else { return };
        let borrowed = obligation.borrows.contains_key(pool_address.clone());
        let deposited = obligation.deposits.contains_key(pool_address.clone());
        if !(borrowed || deposited) {
            return;
        }
        self.borrows += borrowed as u32;
        self.deposits += deposited as u32;
        let Some(pool) = value else {
            self.fail(MCError::PoolDoesNotExist);
            return;
        };
        if nondet::<bool>() {
            self.skipped = true;
            return;
        }
        cvlr_assert!(pool.last_accrual_timestamp == e.ledger().timestamp());
    }
}

/// The record slots the accrual step visits: all four, but on the modular build as a rule armed them.
#[cfg(not(feature = "certora-modular"))]
#[inline(always)]
fn accrual_slots() -> u32 {
    4
}

/// Whether the accrual step takes every pool it visits as stamped with this ledger: on the modular build, as a
/// rule armed it.
#[cfg(not(feature = "certora-modular"))]
#[inline(always)]
fn accrues_fresh_pools_only() -> bool {
    false
}

#[cfg(feature = "certora-modular")]
use crate::certora_spec::processor_steps::{accrual_slots, accrues_fresh_pools_only};
