//! Summaries of the `certora-modular` build that a rule arms for itself (`modular_liquidation::arm`): the cover step,
//! the modeled oracle `decimals()`, the minimum-collateral floor and the two cover criteria, and the notes rules read
//! of their calls. `modular_cover_rules.rs` proves each fact they name.

use cvlr::{asserts::*, nondet::*};
use insurance_fund_interface::InsuranceFundClient;
use soroban_sdk::{Address, Env, Error, Map, TryFromVal, Val, Vec};

use crate::{
    certora_spec::{
        modular_liquidation::{
            COVER_STEP, CRITERIA_FREE, CRITERIA_UNREACHED, CRITERION, CRITERION_REFUSES,
            DECIMALS_ANY, DECIMALS_MODEL, FLOOR_DRAWN, NO_DEPOSITS, NOTED_REFUSALS_ONLY,
            POSITION_DROPPED, POSITION_KEPT, is_armed,
        },
        modular_risk::{any_code, handle},
        steps::{any_stored_pool, writes},
    },
    error::MCError,
    obligation::{
        BorrowPosition, Obligation, ObligationKey, compute_min_collateral_threshold_scaled,
        compute_min_collateral_threshold_scaled_unsummarized,
    },
    oracle::{self, Prices},
    pool::Pool,
    processors::issue_cover_borrow_unsummarized,
    storage,
};

macro_rules! get {
    ($s:ident) => {
        unsafe { core::ptr::read_volatile(core::ptr::addr_of!($s)) }
    };
}

macro_rules! put {
    ($s:ident = $v:expr) => {
        unsafe { core::ptr::write_volatile(core::ptr::addr_of_mut!($s), $v) }
    };
}

/// Whether this rule armed the modeled `decimals()`, bounded or not.
pub fn decimals_modeled() -> bool {
    is_armed(DECIMALS_MODEL | DECIMALS_ANY)
}

/// The `certora-oracle-model` build's `get_oracle_price_decimals`: one answer per run, assumed at most 38 (the market
/// checks `MAX_ORACLE_PRICE_DECIMALS` only at construction), or any `u32` with `DECIMALS_ANY` armed.
pub fn modeled_decimals(e: &Env) -> u32 {
    let key = soroban_sdk::symbol_short!("CRTdec");
    let decimals: u32 = e.storage().instance().get(&key).unwrap_or_else(nondet::<u32>);
    if !is_armed(DECIMALS_ANY) {
        cvlr_assume!(decimals <= 38);
    }
    e.storage().instance().set(&key, &decimals);
    decimals
}

// The armed floor's one remembered answer; statics start arbitrary, so a stale slot is one more free draw.
static mut FLOOR_TAG: u32 = 0;
static mut FLOOR_CENTS: i128 = 0;
static mut FLOOR_DECIMALS: u32 = 0;
static mut FLOOR_OVERFLOW: u32 = 0;
static mut FLOOR_VALUE: i128 = 0;
const FLOOR_FULL: u32 = 0x0f11;

/// `compute_min_collateral_threshold_scaled`, armed by `FLOOR_DRAWN`: the stored cents and the oracle's
/// decimals read as the code reads them, then `OracleDecimalsUnsupported` past 38 decimals
/// (`the_floor_refuses_exactly_past_38_oracle_decimals`), else an overflow or any value, its last answer again for
/// equal cents and decimals. The original is a function of those two reads alone, whatever was written between
/// (`the_floor_is_a_function_of_its_cents_and_decimals_alone`); at the modeled decimals, at most 38, it refuses only
/// by overflow (`the_floor_answers_alike_for_one_cents_and_decimals_and_refuses_only_by_overflow`). Unarmed, the
/// original.
pub fn min_collateral_threshold(e: &Env) -> Result<i128, MCError> {
    if !is_armed(FLOOR_DRAWN) {
        return compute_min_collateral_threshold_scaled_unsummarized(e);
    }
    let cents = storage::get_min_collateral_value_cents(e);
    let decimals = oracle::get_oracle_price_decimals(e);
    if decimals > 38 {
        return Err(MCError::OracleDecimalsUnsupported);
    }
    if get!(FLOOR_TAG) != FLOOR_FULL
        || get!(FLOOR_CENTS) != cents
        || get!(FLOOR_DECIMALS) != decimals
    {
        put!(FLOOR_CENTS = cents);
        put!(FLOOR_DECIMALS = decimals);
        put!(FLOOR_OVERFLOW = nondet());
        put!(FLOOR_VALUE = nondet());
        put!(FLOOR_TAG = FLOOR_FULL);
    }
    if get!(FLOOR_OVERFLOW) != 0 { Err(MCError::OverOrUnderflow) } else { Ok(get!(FLOOR_VALUE)) }
}

// What the armed step was handed and what it left; read and written volatile, as `steps.rs` does its record.
static mut STEPS: u32 = 0;
static mut D_TOKENS: i128 = 0;
static mut FLOOR: i128 = 0;
static mut LOCK_DURATION: u64 = 0;
static mut NO_REQUEST: bool = false;
static mut QUEUED: bool = false;
static mut REQUESTS: u64 = 0;
static mut REQUESTS_EMPTY: bool = false;
static mut POOL: Option<Address> = None;
static mut FUND: Option<Address> = None;
static mut READ: Option<Pool> = None;
static mut WROTE: Option<Pool> = None;

/// Starts counting armed steps.
pub fn reset_cover_steps() {
    put!(STEPS = 0);
}

/// One armed step's record: its inputs, the pool stored under its address when it ran, and, if it answered, what it
/// left.
pub struct CoverStep {
    pub count: u32,
    pub pool_address: Option<Address>,
    pub d_tokens: i128,
    pub floor: i128,
    pub fund: Option<Address>,
    pub lock_duration: u64,
    pub no_request: bool,
    pub read: Option<Pool>,
    pub wrote: Option<Pool>,
    pub queued: bool,
    pub requests: u64,
    pub requests_empty: bool,
}

/// What the armed steps since `reset_cover_steps` recorded; the last one's, if more than one ran.
pub fn cover_steps() -> CoverStep {
    let (pool_address, fund, read, wrote) = unsafe {
        (
            (*core::ptr::addr_of!(POOL)).clone(),
            (*core::ptr::addr_of!(FUND)).clone(),
            (*core::ptr::addr_of!(READ)).clone(),
            (*core::ptr::addr_of!(WROTE)).clone(),
        )
    };
    CoverStep {
        count: get!(STEPS),
        pool_address,
        d_tokens: get!(D_TOKENS),
        floor: get!(FLOOR),
        fund,
        lock_duration: get!(LOCK_DURATION),
        no_request: get!(NO_REQUEST),
        read,
        wrote,
        queued: get!(QUEUED),
        requests: get!(REQUESTS),
        requests_empty: get!(REQUESTS_EMPTY),
    }
}

fn any_requests(e: &Env) -> Map<(Address, u64), u64> {
    let handle: u64 = nondet();
    Map::try_from_val(e, &Val::from_payload((handle << 8) | 76)).ok().unwrap()
}

/// `processors::issue_cover_borrow`, armed: a refusal `any_code` draws, writing nothing, or one pool written under
/// the step's own address, the obligation's request map any map, and the position queued for removal or not. No
/// obligation is written, and the obligation's positions and count stay as they were
/// (`a_cover_step_writes_only_its_own_pool_and_its_request_map`, proved for a step handed an empty removal list, the
/// first of its run, which the summary asserts; its one pool write, on an answer). Read from the code: the original
/// raises no code `any_code` lacks and refuses before it writes its pool, request map or removal list, its fund and
/// token calls write no market entry, and the processor reads the price map no more after its borrow loop, so the map
/// stays as it was. `POSITION_DROPPED` or `POSITION_KEPT` keeps only the runs that queue the position, or do not.
/// Unarmed, the original.
#[allow(clippy::too_many_arguments)]
pub fn issue_cover_borrow(
    e: &Env,
    obligation_key: ObligationKey,
    obligation: &mut Obligation,
    insurance_fund_client: &InsuranceFundClient,
    prices: &mut Prices,
    dust_value: i128,
    pool_address: Address,
    borrow_position: BorrowPosition,
    borrow_positions_to_remove: &mut Vec<Address>,
) -> Result<(), MCError> {
    if !is_armed(COVER_STEP) {
        return issue_cover_borrow_unsummarized(
            e,
            obligation_key,
            obligation,
            insurance_fund_client,
            prices,
            dust_value,
            pool_address,
            borrow_position,
            borrow_positions_to_remove,
        );
    }
    let count = get!(STEPS);
    cvlr_assert!(count == 0 && borrow_positions_to_remove.is_empty());
    put!(STEPS = count.wrapping_add(1));
    put!(D_TOKENS = borrow_position.d_tokens);
    put!(FLOOR = dust_value);
    put!(LOCK_DURATION = storage::get_bad_debt_lock_d(e));
    put!(NO_REQUEST = obligation.insurance_fund_requests_ids.is_empty());
    unsafe {
        *core::ptr::addr_of_mut!(POOL) = Some(pool_address.clone());
        *core::ptr::addr_of_mut!(FUND) = Some(insurance_fund_client.address.clone());
        *core::ptr::addr_of_mut!(READ) = storage::get_pool(e, &pool_address);
    }

    if nondet::<bool>() {
        return Err(any_code());
    }

    let mut pool = any_stored_pool(e);
    pool.pool_address = pool_address.clone();
    pool.set(e);
    unsafe { *core::ptr::addr_of_mut!(WROTE) = Some(pool) };

    obligation.insurance_fund_requests_ids = any_requests(e);
    put!(REQUESTS = handle(e, &obligation.insurance_fund_requests_ids));
    put!(REQUESTS_EMPTY = obligation.insurance_fund_requests_ids.is_empty());

    let queued = if is_armed(POSITION_DROPPED) {
        true
    } else if is_armed(POSITION_KEPT) {
        false
    } else {
        nondet()
    };
    if queued {
        borrow_positions_to_remove.push_back(pool_address);
    }
    put!(QUEUED = queued);
    Ok(())
}

// What the cover criterion's callees answered (`CRITERION`) and the criterion's own call (`CRITERION_REFUSES`),
// codes kept as the host's `Error`, which copies where `MCError` does not.
static mut DEBT: Option<Result<i128, Error>> = None;
static mut DEBT_CALLS: u32 = 0;
static mut DEBT_MAP: u64 = 0;
static mut DEBT_BORROWS: u64 = 0;
static mut TERMS: u32 = 0;
static mut TERM_POOL_0: Option<Address> = None;
static mut TERM_0: Option<Result<i128, Error>> = None;
static mut TERM_POOL_1: Option<Address> = None;
static mut TERM_1: Option<Result<i128, Error>> = None;
static mut CRITERION_CALLS: u32 = 0;
static mut CRITERION_CODE: Option<Error> = None;
static mut OBLIGATION_WRITES_BEFORE: u32 = 0;

/// Forgets every note of the criterion's. A rule that reads the notes calls this first.
pub fn reset_criterion() {
    put!(DEBT = None);
    put!(DEBT_CALLS = 0);
    put!(TERMS = 0);
    put!(TERM_0 = None);
    put!(TERM_1 = None);
    put!(CRITERION_CALLS = 0);
    put!(CRITERION_CODE = None);
    put!(OBLIGATION_WRITES_BEFORE = 0);
}

fn noted(answer: &Result<i128, MCError>) -> Result<i128, Error> {
    answer.as_ref().map(|value| *value).map_err(Error::from)
}

/// `Obligation::compute_debt_value`'s call on this build (`steps::debt_value`), noted for a rule that armed
/// `CRITERION`: counted, and the last one's answer, price map and obligation borrows.
pub fn note_debt_value(
    e: &Env,
    obligation: &Obligation,
    prices: &Prices,
    answer: &Result<i128, MCError>,
) {
    if is_armed(CRITERION) {
        put!(DEBT = Some(noted(answer)));
        let calls = get!(DEBT_CALLS);
        put!(DEBT_CALLS = calls.wrapping_add(1));
        put!(DEBT_MAP = handle(e, prices));
        put!(DEBT_BORROWS = handle(e, &obligation.borrows));
    }
}

/// The debt valuations noted since `reset_criterion`: how many, and the last one's price map and obligation
/// borrows, as `modular_risk::handle`s.
pub fn debt_valuations() -> (u32, u64, u64) {
    (get!(DEBT_CALLS), get!(DEBT_MAP), get!(DEBT_BORROWS))
}

/// `Obligation::compute_pool_collateral_value_scaled`, armed by `CRITERION`: a refusal `any_code` draws or any value,
/// noted with the pool it was asked for, the first two calls. It reads no entry and leaves the price map alone; the
/// original writes nothing (`the_criterion_term_writes_nothing`). Read from the code: the original raises no code
/// `any_code` lacks, and nothing reads the map after the criterion's terms, in the criterion or the rules arming it.
pub fn criterion_term(pool: &Pool) -> Result<i128, MCError> {
    let answer = if nondet::<bool>() { Err(any_code()) } else { Ok(nondet()) };
    let count = get!(TERMS);
    if count == 0 {
        unsafe { *core::ptr::addr_of_mut!(TERM_POOL_0) = Some(pool.pool_address.clone()) };
        put!(TERM_0 = Some(noted(&answer)));
    } else if count == 1 {
        unsafe { *core::ptr::addr_of_mut!(TERM_POOL_1) = Some(pool.pool_address.clone()) };
        put!(TERM_1 = Some(noted(&answer)));
    }
    put!(TERMS = count.wrapping_add(1));
    answer
}

/// What the criterion's callees answered since `reset_criterion`.
pub struct CriterionSeen {
    pub debt: Option<Result<i128, Error>>,
    pub terms: u32,
    term_pools: [Option<Address>; 2],
    term_answers: [Option<Result<i128, Error>>; 2],
}

impl CriterionSeen {
    /// The term asked for `pool`, if one of the first two was.
    pub fn term_for(&self, pool: &Address) -> Option<Result<i128, Error>> {
        if self.term_pools[0].as_ref() == Some(pool) && self.terms > 0 {
            return self.term_answers[0];
        }
        if self.term_pools[1].as_ref() == Some(pool) && self.terms > 1 {
            return self.term_answers[1];
        }
        None
    }
}

/// The criterion's callees' answers noted since `reset_criterion`.
pub fn criterion_seen() -> CriterionSeen {
    let term_pools = unsafe {
        [(*core::ptr::addr_of!(TERM_POOL_0)).clone(), (*core::ptr::addr_of!(TERM_POOL_1)).clone()]
    };
    CriterionSeen {
        debt: get!(DEBT),
        terms: get!(TERMS),
        term_pools,
        term_answers: [get!(TERM_0), get!(TERM_1)],
    }
}

/// `Obligation::require_insolvent`, armed by `CRITERION_REFUSES`: notes the call with the obligation writes made
/// before it, then returns either a noted refusal with a code `any_code` draws or the original. The original raises
/// no code `any_code` lacks, read from the code, and on `criterion_obligation` writes no pool and no obligation
/// (`the_cover_criterion_refuses_exactly_while_its_seizable_terms_cover_its_debt`). With `NOTED_REFUSALS_ONLY` the
/// original's runs end at the call and leave no code noted, which the one rule arming it assumes away
/// (`a_cover_answers_its_criterions_refusal_before_any_write_of_its_own`). Armed by `NO_DEPOSITS`, on an obligation it
/// asserts holds no deposits: the debt valuation and the admission its empty loop leaves
/// (`with_no_deposits_the_insolvency_criterion_passes`; the valuation is the original's one call,
/// `with_no_deposits_the_insolvency_criterion_is_its_one_debt_valuation`). Armed by `CRITERIA_FREE`, `criteria_free`.
/// Unarmed, the original.
pub fn require_insolvent(
    obligation: &Obligation,
    e: &Env,
    prices: &mut Prices,
) -> Result<(), MCError> {
    if is_armed(CRITERIA_FREE) {
        return criteria_free(obligation);
    }
    if is_armed(CRITERION_REFUSES) {
        let calls = get!(CRITERION_CALLS);
        put!(CRITERION_CALLS = calls.wrapping_add(1));
        put!(OBLIGATION_WRITES_BEFORE = writes().2);
        if nondet::<bool>() {
            let code = any_code();
            put!(CRITERION_CODE = Some(Error::from(&code)));
            return Err(code);
        }
        cvlr_assume!(!is_armed(NOTED_REFUSALS_ONLY));
    }
    if is_armed(NO_DEPOSITS) {
        cvlr_assert!(obligation.deposits.is_empty());
        let _ = obligation.compute_debt_value(e, prices);
        return Ok(());
    }
    obligation.require_insolvent_unsummarized(e, prices)
}

/// `Obligation::require_no_liquidatable_collateral_exists`. Armed by `NO_DEPOSITS`, on an obligation it asserts holds
/// no deposits: the floor read its empty loop leaves
/// (`with_no_deposits_the_collateral_criterion_answers_its_floor_read`). Armed by `CRITERIA_UNREACHED`, a call fails
/// the rule and ends the run, so the rule holds on the code ahead of the criteria alone, which is the original's.
/// Armed by `CRITERIA_FREE`, `criteria_free`. Unarmed, the original.
pub fn require_no_liquidatable_collateral(
    obligation: &Obligation,
    e: &Env,
    prices: &mut Prices,
) -> Result<(), MCError> {
    if is_armed(CRITERIA_FREE) {
        return criteria_free(obligation);
    }
    if is_armed(CRITERIA_UNREACHED) {
        cvlr_assert!(false);
        cvlr_assume!(false);
    }
    if is_armed(NO_DEPOSITS) {
        cvlr_assert!(obligation.deposits.is_empty());
        return compute_min_collateral_threshold_scaled(e).map(|_| ());
    }
    obligation.require_no_liquidatable_collateral_exists_unsummarized(e, prices)
}

/// Either cover criterion armed by `CRITERIA_FREE`: any refusal or a pass, reading and writing nothing, on an
/// obligation it asserts holds at most one deposit, the cover step armed. There the originals write no pool and no
/// obligation, proved with their per-pool terms free at the modeled decimals
/// (`the_cover_criteria_write_no_pool_and_no_obligation`). Read from the code: after them only the armed step, which
/// reads no price, could read the prices they cache, and a decimals, floor or pool value they would have drawn, the
/// next read draws instead.
fn criteria_free(obligation: &Obligation) -> Result<(), MCError> {
    cvlr_assert!(obligation.deposits.len() <= 1 && is_armed(COVER_STEP));
    if nondet::<bool>() { Err(any_code()) } else { Ok(()) }
}

/// The armed criterion's calls since `reset_criterion`: how many, the code of the last noted refusal (none if no call
/// took one), and the obligation writes made before the last call.
pub fn criterion_calls() -> (u32, Option<Error>, u32) {
    (get!(CRITERION_CALLS), get!(CRITERION_CODE), get!(OBLIGATION_WRITES_BEFORE))
}
