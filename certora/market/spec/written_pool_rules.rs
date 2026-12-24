//! Write-side rules of `farm_rules.rs`, `admin_gate_rules.rs` and `view_rules.rs` with `Pool::try_get` and
//! `Pool::set` summarized (`summaries::pool_try_get`, `summaries::pool_set`), so no rule decodes a pool: they read
//! the pool a step read and the pool it wrote, raw entries, or the queue. A rule comparing a queued config with a
//! pool calls `conversions::reset` first, so the config converts through its record.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Address, BytesN, Env, vec};

use crate::{
    certora_spec::{
        admin_gate_rules::{accrued_once_at_the_outgoing_curve, with_the_accrual_of},
        auth_model::is_auth,
        conversions,
        flash_borrow_rules::raw_pool_entry,
        spec_helpers::nondet_address,
        summaries::{LAST_POOL_READ, LAST_POOL_WRITE, any_pool},
    },
    constants::{MAX_UPDATE_IN_QUEUE_SECONDS, MIN_UPDATE_IN_QUEUE_SECONDS},
    contract::{Market as _, MarketContract},
    error::MCError,
    obligation::{BorrowPosition, DepositPosition, Obligation, ObligationKey},
    pool::{Pool, PoolConfig, PoolStatus},
    storage::{self, DataKey},
};

fn farm_id(e: &Env, tag: u8) -> BytesN<32> {
    BytesN::from_array(e, &[tag; 32])
}

/// An admin who has signed, in a market owned or not.
fn authorized_admin(e: &Env) {
    let admin = nondet_address(e);
    storage::set_admin(e, &admin);
    storage::set_is_owned(e, nondet());
    cvlr_assume!(is_auth(&admin));
}

fn forget_reads_and_writes() {
    unsafe {
        LAST_POOL_READ = None;
        LAST_POOL_WRITE = None;
    }
}

/// The pool the step read. Every caller's step reads a pool on each path that succeeds, so the record is
/// asserted present: a ghost lost after the entry point fails the rule rather than pruning it.
fn the_pool_read() -> Pool {
    let pool = unsafe { (*core::ptr::addr_of!(LAST_POOL_READ)).clone() };
    cvlr_assert!(pool.is_some());
    pool.unwrap()
}

/// The last pool the step wrote, the one the contract's own `Pool::set` would leave in storage.
fn the_last_write() -> Pool {
    let pool = unsafe { (*core::ptr::addr_of!(LAST_POOL_WRITE)).clone() };
    cvlr_assert!(pool.is_some());
    pool.unwrap()
}

/// The written pool is the expected one, farm ids compared by handle and the rest by `==`: a handle compare
/// avoids `obj_cmp` on ids the host never made.
fn written_as(written: Pool, expected: Pool) -> bool {
    let handles = |p: &Pool| {
        let handle = |f: &Option<BytesN<32>>| f.as_ref().map(|f| f.to_val().get_payload());
        (handle(&p.farm_supply), handle(&p.farm_debt))
    };
    handles(&written) == handles(&expected)
        && Pool { farm_supply: None, farm_debt: None, ..written }
            == Pool { farm_supply: None, farm_debt: None, ..expected }
}

/// A pool entry holding a bare value: on this build no step decodes it.
fn seeded_raw_pool_entry(e: &Env) -> (Address, Option<u64>) {
    let pool_address = nondet_address(e);
    let stored: u32 = nondet();
    e.storage().persistent().set(&DataKey::Pool(pool_address.clone()), &stored);
    let entry = raw_pool_entry(e, &pool_address);
    (pool_address, entry)
}

/// **Clearing a pool's farms writes the pool it read with both farms cleared** and every other
/// field as it read it.
#[rule]
pub fn clearing_a_pools_farms_writes_the_pool_it_read_without_its_farms() {
    let e = Env::default();
    authorized_admin(&e);
    forget_reads_and_writes();
    cvlr_assume!(MarketContract::clear_pool_farms(e.clone(), nondet_address(&e)).is_ok());

    let written = the_last_write();
    let read = the_pool_read();
    cvlr_assert!(written_as(written, Pool { farm_supply: None, farm_debt: None, ..read }));
}

/// **Setting a pool's supply farm writes the pool it read with that farm set** and nothing else.
#[rule]
pub fn setting_a_supply_farm_writes_the_pool_it_read_with_only_that_farm() {
    let e = Env::default();
    authorized_admin(&e);
    forget_reads_and_writes();
    let id = farm_id(&e, 1);
    cvlr_assume!(
        MarketContract::set_pool_supply_farm(e.clone(), nondet_address(&e), id.clone()).is_ok()
    );

    let written = the_last_write();
    let read = the_pool_read();
    cvlr_assert!(written_as(written, Pool { farm_supply: Some(id), ..read }));
}

/// **Setting a pool's debt farm writes the pool it read with that farm set** and nothing else.
#[rule]
pub fn setting_a_debt_farm_writes_the_pool_it_read_with_only_that_farm() {
    let e = Env::default();
    authorized_admin(&e);
    forget_reads_and_writes();
    let id = farm_id(&e, 2);
    cvlr_assume!(
        MarketContract::set_pool_debt_farm(e.clone(), nondet_address(&e), id.clone()).is_ok()
    );

    let written = the_last_write();
    let read = the_pool_read();
    cvlr_assert!(written_as(written, Pool { farm_debt: Some(id), ..read }));
}

/// **With no farms contract set, the admin's supply-farm setter succeeds exactly when it finds its pool.**
#[rule]
pub fn a_pool_farm_is_wired_with_no_farms_contract_set() {
    let e = Env::default();
    authorized_admin(&e);
    cvlr_assume!(storage::get_farms_contract(&e).is_none());
    forget_reads_and_writes();
    let outcome =
        MarketContract::set_pool_supply_farm(e.clone(), nondet_address(&e), farm_id(&e, 1));

    let found = unsafe { (*core::ptr::addr_of!(LAST_POOL_READ)).is_some() };
    cvlr_assert!(outcome.is_ok() == found);
}

/// **A stranger's refresh of an obligation's farms rewrites neither the pool it refreshes nor the obligation**:
/// both stored entries keep their very values, for an obligation with one deposit and one borrow in that pool.
#[rule]
pub fn a_permissionless_refresh_writes_no_pool_and_no_obligation() {
    let e = Env::default();
    storage::set_farms_contract(&e, &nondet_address(&e));
    let (pool_address, pool_before) = seeded_raw_pool_entry(&e);
    let user = nondet_address(&e);
    let key = ObligationKey::new(user.clone());
    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(
        pool_address.clone(),
        DepositPosition {
            j_tokens: nondet(),
            collateral: nondet(),
            originally_deposited: nondet(),
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation.borrows.set(
        pool_address.clone(),
        BorrowPosition { d_tokens: nondet(), originally_borrowed: nondet() },
    );
    obligation.positions_count = 2;
    storage::set_obligation(&e, &key, &obligation);
    let obligation_before = raw_obligation(&e, &key);

    let _ =
        MarketContract::refresh_farm_stakes(e.clone(), key.clone(), vec![&e, pool_address.clone()]);

    cvlr_assert!(raw_pool_entry(&e, &pool_address) == pool_before);
    cvlr_assert!(raw_obligation(&e, &key) == obligation_before);
}

fn raw_obligation(e: &Env, key: &ObligationKey) -> Option<u64> {
    e.storage()
        .persistent()
        .get::<DataKey, soroban_sdk::Val>(&DataKey::Obligation(key.clone()))
        .map(|v| v.get_payload())
}

/// **`get_global_state`, `get_market_queued_in_update` and `get_user_obligation` write no pool**: the stored
/// entry keeps its very value.
#[rule]
pub fn the_plain_readers_write_no_pool() {
    let e = Env::default();
    let (pool_address, before) = seeded_raw_pool_entry(&e);

    let _ = MarketContract::get_global_state(e.clone());
    let _ = MarketContract::get_market_queued_in_update(e.clone());
    let _ = MarketContract::get_user_obligation(e.clone(), ObligationKey::new(nondet_address(&e)));

    cvlr_assert!(raw_pool_entry(&e, &pool_address) == before);
}

/// An owned market whose admin has signed, with the pool-set delay given.
fn market_with_a_signing_admin(e: &Env, delay: u64) {
    let admin = nondet_address(e);
    storage::set_admin(e, &admin);
    storage::set_is_owned(e, true);
    storage::set_update_in_queue_period(e, delay);
    cvlr_assume!(is_auth(&admin));
}

/// **A ripe apply writes the pool it read with the queued config, and empties the queue**, the pool accrued once
/// at its outgoing config first, at a zero delay and any queued config. A seeded pool entry makes the create
/// branch refuse, so every successful apply read a pool. Its three parts (`a_ripe_apply`) prove it too.
#[rule]
pub fn a_ripe_apply_writes_the_pool_it_read_with_the_queued_config() {
    conversions::reset();
    let e = Env::default();
    market_with_a_signing_admin(&e, 0);
    let (address, _) = seeded_raw_pool_entry(&e);
    let queued = any_pool(&e).config;
    cvlr_assume!(storage::queue_in_pool_set(&e, &address, &queued).is_ok());
    forget_reads_and_writes();
    cvlr_assume!(MarketContract::apply_pool_set(e.clone(), address.clone()).is_ok());

    let (written, read) = (the_last_write(), the_pool_read());
    cvlr_assert!(accrued_once_at_the_outgoing_curve(&e, &read, &written));
    let expected = Pool { config: queued, ..with_the_accrual_of(&written, read) };
    cvlr_assert!(written_as(written, expected));
    cvlr_assert!(storage::get_queued_pool_set(&e, &address).is_none());
}

/// **A status write lands on the pool it read and carries into the queued set**, so a ripe apply cannot undo it,
/// for any flags, delay and queued config. Its two parts (`a_status_write`) prove it too.
#[rule]
pub fn a_status_write_lands_on_the_pool_it_read_and_carries_into_the_queue() {
    conversions::reset();
    let e = Env::default();
    market_with_a_signing_admin(&e, nondet());
    let address = nondet_address(&e);
    let queued = any_pool(&e).config;
    cvlr_assume!(storage::queue_in_pool_set(&e, &address, &queued).is_ok());
    let flags: u32 = nondet();
    forget_reads_and_writes();
    cvlr_assume!(MarketContract::update_pool_status(e.clone(), address.clone(), flags).is_ok());

    let written = the_last_write();
    let read = the_pool_read();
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

/// `a_ripe_apply_writes_the_pool_it_read_with_the_queued_config` up to its assertions: the pool's address, the set
/// queued, the pool written and the pool read. The three rules below assert one each, and together state it.
fn a_ripe_apply(e: &Env) -> (Address, PoolConfig, Pool, Pool) {
    market_with_a_signing_admin(e, 0);
    let (address, _) = seeded_raw_pool_entry(e);
    let queued = any_pool(e).config;
    cvlr_assume!(storage::queue_in_pool_set(e, &address, &queued).is_ok());
    forget_reads_and_writes();
    cvlr_assume!(MarketContract::apply_pool_set(e.clone(), address.clone()).is_ok());
    let (written, read) = (the_last_write(), the_pool_read());
    (address, queued, written, read)
}

/// **A ripe apply accrues the pool it read once at its outgoing config** before it writes it. Part 1 of 3 of
/// `a_ripe_apply_writes_the_pool_it_read_with_the_queued_config`.
#[rule]
pub fn a_ripe_apply_accrues_the_pool_it_read_once_at_its_outgoing_config() {
    conversions::reset();
    let e = Env::default();
    let (_, _, written, read) = a_ripe_apply(&e);
    cvlr_assert!(accrued_once_at_the_outgoing_curve(&e, &read, &written));
}

/// **A ripe apply writes the pool it read, accrued, with the queued config.** Part 2 of 3.
#[rule]
pub fn a_ripe_apply_writes_the_accrued_pool_it_read_with_the_queued_config() {
    conversions::reset();
    let e = Env::default();
    let (_, queued, written, read) = a_ripe_apply(&e);
    let expected = Pool { config: queued, ..with_the_accrual_of(&written, read) };
    cvlr_assert!(written_as(written, expected));
}

/// **A ripe apply empties the queue.** Part 3 of 3.
#[rule]
pub fn a_ripe_apply_empties_the_queue() {
    let e = Env::default();
    let (address, _, _, _) = a_ripe_apply(&e);
    cvlr_assert!(storage::get_queued_pool_set(&e, &address).is_none());
}

/// `a_status_write_lands_on_the_pool_it_read_and_carries_into_the_queue` up to its assertions: the pool's address,
/// the set queued, the flags written, the pool written and the pool read. The two rules below assert one each, and
/// together state it.
fn a_status_write(e: &Env) -> (Address, PoolConfig, u32, Pool, Pool) {
    market_with_a_signing_admin(e, nondet());
    let address = nondet_address(e);
    let queued = any_pool(e).config;
    cvlr_assume!(storage::queue_in_pool_set(e, &address, &queued).is_ok());
    let flags: u32 = nondet();
    forget_reads_and_writes();
    cvlr_assume!(MarketContract::update_pool_status(e.clone(), address.clone(), flags).is_ok());
    let written = the_last_write();
    let read = the_pool_read();
    (address, queued, flags, written, read)
}

/// **A status write lands on the pool it read.** Part 1 of 2 of
/// `a_status_write_lands_on_the_pool_it_read_and_carries_into_the_queue`.
#[rule]
pub fn a_status_write_lands_on_the_pool_it_read() {
    conversions::reset();
    let e = Env::default();
    let (_, _, flags, written, read) = a_status_write(&e);
    cvlr_assert!(written_as(
        written,
        Pool { config: PoolConfig { status: PoolStatus { flags }, ..read.config.clone() }, ..read }
    ));
}

/// **A status write carries into the queued set**, so a ripe apply cannot undo it. Part 2 of 2.
#[rule]
pub fn a_status_write_carries_into_the_queued_set() {
    conversions::reset();
    let e = Env::default();
    let (address, queued, flags, _, _) = a_status_write(&e);
    let status = PoolStatus { flags };
    cvlr_assert!(
        storage::get_queued_pool_set(&e, &address).map(|set| set.new_config)
            == Some(PoolConfig { status, ..queued })
    );
}

/// **Under a delay, a pool set queued in this ledger is refused with its own code**, and stays queued. The
/// refusal reads only the set's stamp, so the set queued is the default config. The delay and the ledger
/// time are bounded as in `admin_gate_rules::a_queued_pool_set_cannot_be_applied_in_the_ledger_it_was_queued`,
/// for the reason given there.
#[rule]
pub fn a_pool_set_is_refused_in_the_ledger_it_was_queued() {
    let e = Env::default();
    let delay: u64 = nondet();
    cvlr_assume!(MIN_UPDATE_IN_QUEUE_SECONDS <= delay && delay <= MAX_UPDATE_IN_QUEUE_SECONDS);
    cvlr_assume!(e.ledger().timestamp() <= u64::MAX - MAX_UPDATE_IN_QUEUE_SECONDS);
    market_with_a_signing_admin(&e, delay);
    let address = nondet_address(&e);
    cvlr_assume!(storage::queue_in_pool_set(&e, &address, &PoolConfig::default()).is_ok());

    cvlr_assert!(
        MarketContract::apply_pool_set(e.clone(), address.clone())
            == Err(MCError::PoolSetIsNotYetApplicable)
    );
    cvlr_assert!(storage::get_queued_pool_set(&e, &address).is_some());
}
