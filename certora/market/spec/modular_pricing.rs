//! `Obligation::require_priced_if_borrowing` as a summary armed by `PRICE_GATE_REFUSES`, for the rules of
//! `modular_pricing_rules.rs` that a supply-side processor answers its pricing gate's refusal before writing an
//! obligation. Unarmed, as in every other rule of the modular build, it is the code.

use cvlr::nondet::*;
use soroban_sdk::{Env, Error};

use crate::{
    certora_spec::{
        modular_liquidation::{PRICE_GATE_REFUSES, is_armed},
        modular_risk::any_code,
        steps::writes,
    },
    error::MCError,
    obligation::Obligation,
    oracle::Prices,
    pool::Pool,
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

static mut GATE_CALLS: u32 = 0;
static mut GATE_CODE: Option<Error> = None;
static mut POOL_WRITES_BEFORE: u32 = 0;
static mut OBLIGATION_WRITES_BEFORE: u32 = 0;
static mut BORROWS: bool = false;
static mut MAP_EMPTY: bool = false;

/// Forgets every note of the gate's. A rule arming `PRICE_GATE_REFUSES` calls this first.
pub fn reset_pricing_gate() {
    put!(GATE_CALLS = 0);
    put!(GATE_CODE = None);
    put!(POOL_WRITES_BEFORE = 0);
    put!(OBLIGATION_WRITES_BEFORE = 0);
    put!(BORROWS = false);
    put!(MAP_EMPTY = false);
}

/// `Obligation::require_priced_if_borrowing`, armed by `PRICE_GATE_REFUSES`: notes the call with the pool and
/// obligation writes made before it, whether its obligation borrows and whether its map is empty, then returns either
/// a noted refusal with any code or the original. The refusal covers each of the original's, which write nothing
/// (`the_pricing_gate_reads_only_its_borrow_flag_token_and_map_and_writes_nothing`,
/// `the_pricing_gate_leaves_every_market_entry_as_it_was`; every event is a no-op on the `certora` builds) and leave an
/// empty map empty: the read token uncached (`a_price_from_the_feed_is_cached_only_after_it_is_validated`) and no other
/// (`a_refused_price_read_leaves_the_cache_as_it_was`). Unarmed, the original.
pub fn require_priced_if_borrowing(
    obligation: &Obligation,
    e: &Env,
    prices: &mut Prices,
    pool: &Pool,
) -> Result<(), MCError> {
    if is_armed(PRICE_GATE_REFUSES) {
        let calls = get!(GATE_CALLS);
        put!(GATE_CALLS = calls.wrapping_add(1));
        let (pool_writes, _, obligation_writes) = writes();
        put!(POOL_WRITES_BEFORE = pool_writes);
        put!(OBLIGATION_WRITES_BEFORE = obligation_writes);
        put!(BORROWS = obligation.borrow_exists());
        put!(MAP_EMPTY = prices.is_empty());
        if nondet::<bool>() {
            let code = any_code();
            put!(GATE_CODE = Some(Error::from(&code)));
            return Err(code);
        }
    }
    obligation.require_priced_if_borrowing_unsummarized(e, prices, pool)
}

/// The armed gate's calls since `reset_pricing_gate`.
pub struct GateCalls {
    pub calls: u32,
    /// The last noted refusal's code; `None` while no call refused through the summary.
    pub code: Option<Error>,
    pub pool_writes_before: u32,
    pub obligation_writes_before: u32,
    /// Whether the last call's obligation borrowed, and whether the price map it was handed was empty.
    pub borrows: bool,
    pub map_empty: bool,
}

/// What the armed gate noted since `reset_pricing_gate`.
pub fn pricing_gate_calls() -> GateCalls {
    GateCalls {
        calls: get!(GATE_CALLS),
        code: get!(GATE_CODE),
        pool_writes_before: get!(POOL_WRITES_BEFORE),
        obligation_writes_before: get!(OBLIGATION_WRITES_BEFORE),
        borrows: get!(BORROWS),
        map_empty: get!(MAP_EMPTY),
    }
}
