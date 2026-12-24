//! The permissionless keeper surface: what `Pool::accrue_interest`, which `refresh_pool` runs and saves, changes on
//! a pool, and what a refresh refuses. Anyone may call a refresh, which is safe because a successful accrual issues
//! and burns no shares and cannot lower the supply-share rate. The accrual rules run on `seeded_pool`, the pool
//! refresh rules on `pool_with_a_free_stamp`.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{
    constants::{BPS_FACTOR, MAX_IR_MODIFIER, MIN_IR_MODIFIER},
    pool::Pool,
    spec_helpers::nondet_pool,
    storage,
};

/// A stored pool last accrued no later than now, with share totals in `0..=i64::MAX`, a take-rate claim within its
/// cash or past it, and a rate modifier anywhere in the controller's band, not at `nondet_pool`'s 0, where no interest
/// accrues.
fn seeded_pool(e: &Env) -> soroban_sdk::Address {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.interest_rate_modifier_bps = nondet();
    cvlr_assume!(
        MIN_IR_MODIFIER <= pool.interest_rate_modifier_bps
            && pool.interest_rate_modifier_bps <= MAX_IR_MODIFIER
    );
    cvlr_assume!(pool.total_j_tokens >= 0 && pool.total_j_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.total_d_tokens >= 0 && pool.total_d_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.last_accrual_timestamp <= e.ledger().timestamp());
    storage::set_pool(e, &pool.pool_address, &pool);
    pool.pool_address
}

/// **A successful accrual issues and burns no shares, supply or debt.** Anyone may call a refresh, so it must not
/// touch who owns what.
#[rule]
pub fn a_refresh_issues_no_shares() {
    let e = Env::default();
    let address = seeded_pool(&e);
    let mut pool = Pool::try_get(&e, &address).unwrap();
    let (shares_before, d_before) = (pool.total_j_tokens, pool.total_d_tokens);

    cvlr_assume!(pool.accrue_interest(&e).is_ok());

    cvlr_assert!(pool.total_j_tokens == shares_before);
    cvlr_assert!(pool.total_d_tokens == d_before);
}

/// **A successful accrual never lowers the supply-share rate**, on a pool with supply shares: the shares stay and
/// the supply base does not fall, stated without the cross product, which interest can push past `i128`.
#[rule]
pub fn a_refresh_never_lowers_the_share_rate() {
    let e = Env::default();
    let address = seeded_pool(&e);
    let mut pool = Pool::try_get(&e, &address).unwrap();
    cvlr_assume!(pool.total_j_tokens > 0);
    let (supply_before, shares_before) = (pool.total_supply().unwrap(), pool.total_j_tokens);

    cvlr_assume!(pool.accrue_interest(&e).is_ok());

    cvlr_assert!(pool.total_j_tokens == shares_before);
    cvlr_assert!(pool.total_supply().unwrap() >= supply_before);
}

/// **A successful accrual never lowers the pool's total borrowed.**
#[rule]
pub fn a_refresh_never_reduces_a_debt() {
    let e = Env::default();
    let address = seeded_pool(&e);
    let mut pool = Pool::try_get(&e, &address).unwrap();
    let borrowed_before = pool.total_borrowed;

    cvlr_assume!(pool.accrue_interest(&e).is_ok());

    cvlr_assert!(pool.total_borrowed >= borrowed_before);
}

/// **A second successful accrual in the same ledger leaves total borrowed, take-rate fees and cash as they
/// were**, so an operation may accrue without caring whether a keeper ran first.
#[rule]
pub fn a_second_refresh_in_one_ledger_changes_nothing() {
    let e = Env::default();
    let address = seeded_pool(&e);
    let mut pool = Pool::try_get(&e, &address).unwrap();

    cvlr_assume!(pool.accrue_interest(&e).is_ok());
    let (borrowed, fees, available) =
        (pool.total_borrowed, pool.take_rate_fees_sum, pool.total_available);

    cvlr_assume!(pool.accrue_interest(&e).is_ok());

    cvlr_assert!(pool.total_borrowed == borrowed);
    cvlr_assert!(pool.take_rate_fees_sum == fees);
    cvlr_assert!(pool.total_available == available);
}

/// Reachability: an accrual one second past the seeded stamp of 0 grows total borrowed, so
/// `a_refresh_issues_no_shares`, `a_refresh_never_lowers_the_share_rate` and `a_refresh_never_reduces_a_debt` see
/// interest accrue. Its free values are pinned to those of the native `witness_an_accruing_refresh_is_reachable`,
/// where `bin_pow` takes no loop pass.
#[rule]
pub fn an_accruing_refresh_is_reachable() {
    let e = Env::default();
    let address = seeded_pool(&e);
    let mut pool = Pool::try_get(&e, &address).unwrap();
    cvlr_assume!(
        pool.total_available == 1_000_000_000
            && pool.total_borrowed == 500_000_000
            && pool.total_d_tokens == 500_000_000
            && pool.total_j_tokens == 1_500_000_000
            && pool.total_collateral == 0
            && pool.operation_fees_sum == 0
            && pool.take_rate_fees_sum == 0
            && pool.interest_rate_modifier_bps == BPS_FACTOR
    );
    cvlr_assume!(e.ledger().timestamp() == 1);
    cvlr_assume!(pool.total_borrowed > 0);
    cvlr_assume!(pool.last_accrual_timestamp < e.ledger().timestamp());
    let borrowed_before = pool.total_borrowed;

    cvlr_assume!(pool.accrue_interest(&e).is_ok());

    cvlr_satisfy!(pool.total_borrowed > borrowed_before);
}

use crate::{
    contract::{Market as _, MarketContract},
    error::MCError,
    obligation::{Obligation, ObligationKey},
    processors::process_refresh_obligation,
    spec_helpers::nondet_address,
};

/// A stored pool whose accrual stamp is free to sit either side of the ledger clock, with share totals in
/// `0..=i64::MAX`, a take-rate claim within its cash or past it, and `nondet_pool`'s rate modifier of 0, which accrues
/// no interest unless the accrual is summarized.
fn pool_with_a_free_stamp(e: &Env) -> soroban_sdk::Address {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.last_accrual_timestamp = nondet();
    cvlr_assume!(pool.total_j_tokens >= 0 && pool.total_j_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.total_d_tokens >= 0 && pool.total_d_tokens <= i64::MAX as i128);
    storage::set_pool(e, &pool.pool_address, &pool);
    pool.pool_address
}

/// **A refresh refuses an address with no stored pool, and refuses nothing else for that reason.** The
/// refusal is `PoolDoesNotExist`; the call is permissionless, so this lookup alone keeps a stranger's address
/// from the accrual.
#[rule]
pub fn a_refresh_of_an_unlisted_pool_is_refused() {
    let e = Env::default();
    let _listed = pool_with_a_free_stamp(&e);
    let address = nondet_address(&e);
    let unlisted = Pool::try_get(&e, &address).is_err();

    let outcome = MarketContract::refresh_pool(e.clone(), address);

    cvlr_assert!((outcome == Err(MCError::PoolDoesNotExist)) == unlisted);
}

/// **A refresh of a stored pool is refused with `InternalError` exactly when the ledger clock sits behind the
/// pool's stamp, and that refusal leaves the stamp in place**, so no arithmetic refusal can pose as it.
#[rule]
pub fn a_refresh_is_refused_when_the_ledger_clock_is_behind_the_pool() {
    let e = Env::default();
    let address = pool_with_a_free_stamp(&e);
    let stamp = Pool::try_get(&e, &address).unwrap().last_accrual_timestamp;

    let outcome = MarketContract::refresh_pool(e.clone(), address.clone());

    cvlr_assert!((outcome == Err(MCError::InternalError)) == (e.ledger().timestamp() < stamp));
    if outcome == Err(MCError::InternalError) {
        cvlr_assert!(Pool::try_get(&e, &address).unwrap().last_accrual_timestamp == stamp);
    }
}

/// **Refreshing an obligation the market does not hold is refused, and nothing else is refused for that
/// reason.** The refusal is `ObligationDoesNotExist`: the permissionless refresh creates no position, so a
/// stranger cannot reach the pool list through a key nobody owns.
#[rule]
pub fn refreshing_an_obligation_the_market_does_not_hold_is_refused() {
    let e = Env::default();
    Obligation::new(&e).set(&e, &ObligationKey::new(nondet_address(&e)));

    let key = ObligationKey::new(nondet_address(&e));
    let unheld = Obligation::try_get(&e, &key).is_err();

    let outcome = process_refresh_obligation(&e, key);

    cvlr_assert!((outcome == Err(MCError::ObligationDoesNotExist)) == unheld);
}
