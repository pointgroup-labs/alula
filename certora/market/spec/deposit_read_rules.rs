//! The deposit refusals of `entry_rules.rs` and `limit_rules.rs`, stated over the pool the step read
//! (`Pool::try_get` summarized to any pool) instead of a pool stored and decoded back. Every deposit is of
//! `1..=i64::MAX`. The read pool is open for deposits, free of a bad-debt lock and stamped with this ledger, so its
//! accrual is the summary's no-op (`a_pool_accrual_at_its_stamp_succeeds_and_moves_nothing`).

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Address, Env};

use crate::{
    certora_spec::{
        flash_borrow_rules::raw_pool_entry, spec_helpers::nondet_address, summaries::LAST_POOL_READ,
    },
    error::MCError,
    obligation::{BorrowPosition, Obligation, ObligationKey},
    pool::Pool,
    processors::process_deposit,
    request::RequestTransfers,
    storage::{self, DataKey, MarketStatus},
};

fn amount() -> i128 {
    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);
    amount
}

fn deposit<'a>(
    e: &'a Env,
    key: &ObligationKey,
    pool_address: &Address,
    amount: i128,
) -> Result<RequestTransfers<'a>, MCError> {
    unsafe { LAST_POOL_READ = None };
    process_deposit(e, &mut crate::oracle::Prices::new(e), key, pool_address, amount, &None)
}

/// The pool the step read, open for deposits, free of a bad-debt lock and stamped with this ledger.
fn the_open_pool_read(e: &Env) -> Pool {
    let pool = unsafe { (*core::ptr::addr_of!(LAST_POOL_READ)).clone() };
    cvlr_assume!(pool.is_some());
    let pool = pool.unwrap();
    cvlr_assume!(
        pool.require_deposit_enabled().is_ok() && pool.require_bad_debt_unlocked(e).is_ok()
    );
    cvlr_assume!(pool.last_accrual_timestamp == e.ledger().timestamp());
    pool
}

/// A key with no obligation stored, so the step starts from a fresh one.
fn fresh_key(e: &Env) -> ObligationKey {
    let key = ObligationKey::new(nondet_address(e));
    cvlr_assume!(!e.storage().persistent().has(&DataKey::Obligation(key.clone())));
    key
}

fn refused_with(outcome: &Result<RequestTransfers<'_>, MCError>, want: MCError) -> bool {
    matches!(outcome, Err(error) if *error == want)
}

/// **A deposit is refused for the market while the market forbids deposits**, whatever pool it names: under every
/// status but `Active`, `BorrowFrozen` and `BorrowFrozenByAdmin`.
#[rule]
pub fn a_deposit_is_refused_while_the_market_forbids_deposits() {
    let e = Env::default();
    let status = MarketStatus::try_from(nondet::<u32>());
    cvlr_assume!(status.is_ok());
    let status = status.unwrap();
    cvlr_assume!(!matches!(
        status,
        MarketStatus::Active | MarketStatus::BorrowFrozen | MarketStatus::BorrowFrozenByAdmin
    ));
    storage::set_market_status(&e, &status);

    let key = ObligationKey::new(nondet_address(&e));
    let outcome = deposit(&e, &key, &nondet_address(&e), amount());

    cvlr_assert!(refused_with(&outcome, MCError::DepositForbiddenOnMarket));
}

/// **The supply cap refuses a fresh key's deposit exactly when the deposit exceeds the room a nonzero cap leaves over
/// the read pool's supply and plain collateral**, `cap - (supply + collateral)`: a zero cap is no cap, a deposit
/// filling the room passes it, and a room that overflows, the supply's own sum included, refuses with
/// `OverOrUnderflow`.
#[rule]
pub fn the_supply_cap_counts_a_deposit_against_the_pool_it_read() {
    let e = Env::default();
    storage::set_market_status(&e, &MarketStatus::Active);
    let amount = amount();
    let outcome = deposit(&e, &fresh_key(&e), &nondet_address(&e), amount);
    let pool = the_open_pool_read(&e);

    let limit = pool.config.health_config.supply_limit;
    let room = pool
        .total_supply()
        .ok()
        .and_then(|supply| supply.checked_add(pool.total_collateral))
        .and_then(|held| limit.checked_sub(held));
    let over = matches!(room, Some(room) if amount > room);
    cvlr_assert!(refused_with(&outcome, MCError::PoolSupplyLimitExceeded) == (limit != 0 && over));
    if limit != 0 && room.is_none() {
        cvlr_assert!(refused_with(&outcome, MCError::OverOrUnderflow));
    }
}

/// **A pool that lends to an obligation refuses its deposits with `BorrowPositionForAssetExists`, and a debt
/// elsewhere never draws that code**: the obligation holds one zero-share borrow entry and the read pool is
/// uncapped.
#[rule]
pub fn a_pool_lending_to_an_obligation_refuses_its_deposits_whatever_pool_it_read() {
    let e = Env::default();
    storage::set_market_status(&e, &MarketStatus::Active);
    let pool_address = nondet_address(&e);
    let borrows_here: bool = nondet();
    let debt_pool = if borrows_here { pool_address.clone() } else { nondet_address(&e) };
    cvlr_assume!(borrows_here || debt_pool != pool_address);
    let key = ObligationKey::new(nondet_address(&e));
    let mut obligation = Obligation::new(&e);
    obligation.borrows.set(debt_pool, BorrowPosition { d_tokens: 0, originally_borrowed: 0 });
    obligation.positions_count = 1;
    obligation.set(&e, &key);

    let outcome = deposit(&e, &key, &pool_address, amount());
    let pool = the_open_pool_read(&e);
    cvlr_assume!(pool.config.health_config.supply_limit == 0);

    cvlr_assert!(refused_with(&outcome, MCError::BorrowPositionForAssetExists) == borrows_here);
}

/// **A deposit too small to buy a share is refused, not kept**: when a fresh obligation's deposit step finds no
/// share to issue (`NonPositiveSharesAmount`), the deposit is refused with that code and leaves its pool's stored
/// entry as it was. The read pool is uncapped.
#[rule]
pub fn a_deposit_buying_no_share_is_refused_and_writes_no_pool() {
    let e = Env::default();
    storage::set_market_status(&e, &MarketStatus::Active);
    let pool_address = nondet_address(&e);
    let stored: u32 = nondet();
    e.storage().persistent().set(&DataKey::Pool(pool_address.clone()), &stored);
    let before = raw_pool_entry(&e, &pool_address);

    let amount = amount();
    let outcome = deposit(&e, &fresh_key(&e), &pool_address, amount);
    let pool = the_open_pool_read(&e);
    // A pool is stored under its own address (`Pool::set` keys it by the field).
    cvlr_assume!(pool.pool_address == pool_address);
    cvlr_assume!(pool.config.health_config.supply_limit == 0);
    cvlr_assume!(matches!(
        Obligation::new(&e).deposit(&e, &pool, amount, &None),
        Err(MCError::NonPositiveSharesAmount)
    ));

    cvlr_assert!(refused_with(&outcome, MCError::NonPositiveSharesAmount));
    cvlr_assert!(raw_pool_entry(&e, &pool_address) == before);
}

/// The helpers above, for the two parts of `a_deposit_buying_no_share_is_refused_and_writes_no_pool` that
/// `modular_steps_rules.rs` runs on the modular build.
#[cfg(feature = "certora-modular")]
pub(crate) mod helpers {
    use soroban_sdk::{Address, Env};

    use crate::{error::MCError, obligation::ObligationKey, pool::Pool, request::RequestTransfers};

    pub(crate) fn amount() -> i128 {
        super::amount()
    }

    pub(crate) fn deposit<'a>(
        e: &'a Env,
        key: &ObligationKey,
        pool_address: &Address,
        amount: i128,
    ) -> Result<RequestTransfers<'a>, MCError> {
        super::deposit(e, key, pool_address, amount)
    }

    pub(crate) fn the_open_pool_read(e: &Env) -> Pool {
        super::the_open_pool_read(e)
    }

    pub(crate) fn fresh_key(e: &Env) -> ObligationKey {
        super::fresh_key(e)
    }

    pub(crate) fn refused_with(
        outcome: &Result<RequestTransfers<'_>, MCError>,
        want: MCError,
    ) -> bool {
        super::refused_with(outcome, want)
    }
}
