//! Authorization: who may move funds or change config. Rules assert `is_auth` after the call because
//! `require_auth` traps rather than returning.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Address, Env, Map, Vec};

use crate::{
    certora_spec::auth_model::is_auth,
    contract::{Market as _, MarketContract},
    obligation::ObligationKey,
    pool::PoolConfig,
    request::{Request, StandardRequest},
    spec_helpers::{nondet_address, nondet_pool},
    storage::{self},
};

/// The admin the market stores.
fn seeded_admin(e: &Env) -> Address {
    let admin = nondet_address(e);
    storage::set_admin(e, &admin);
    storage::set_is_owned(e, nondet());
    admin
}

/// A pool in storage, returned by address, so each pool argument names one. No rule here reads it: each gate runs
/// first, and the entry build reads no pool (`refusals.rs`).
fn seeded_pool(e: &Env) -> Address {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.last_accrual_timestamp = e.ledger().timestamp();
    storage::set_pool(e, &pool.pool_address, &pool);
    pool.pool_address
}

/// **Only the admin can set the market status through `update_market_status`.** The status word gates deposits
/// and borrows for every user at once.
#[rule]
pub fn only_the_admin_can_change_the_market_status() {
    let e = Env::default();
    let admin = seeded_admin(&e);

    let new_status: u32 = nondet();
    let _ = MarketContract::update_market_status(e.clone(), new_status);

    cvlr_assert!(is_auth(&admin));
}

/// **The insurance fund's status switch answers to the fund, not to the admin.** `fund_update_market_status`
/// writes the same status word, gated on the stored fund address.
#[rule]
pub fn only_the_insurance_fund_can_use_the_fund_status_switch() {
    let e = Env::default();
    let admin = seeded_admin(&e);
    let fund = nondet_address(&e);
    storage::set_insurance_fund(&e, &fund);
    cvlr_assume!(fund != admin);

    let new_status: u32 = nondet();
    let _ = MarketContract::fund_update_market_status(e.clone(), new_status);

    cvlr_assert!(is_auth(&fund));
}

/// **Only the admin can queue a market update.** `apply_market_update` takes no signature, so the queue alone
/// decides `max_positions`, `min_collateral_value_cents` and the bad-debt lock.
#[rule]
pub fn only_the_admin_can_queue_a_market_update() {
    let e = Env::default();
    let admin = seeded_admin(&e);

    let (max_positions, min_collateral_value_cents, bad_debt_lock_d) =
        (nondet(), nondet(), nondet());
    let _ = MarketContract::queue_in_market_update(
        e.clone(),
        max_positions,
        min_collateral_value_cents,
        bad_debt_lock_d,
    );

    cvlr_assert!(is_auth(&admin));
}

/// **Only the admin can withdraw a queued market update.**
#[rule]
pub fn only_the_admin_can_cancel_a_market_update() {
    let e = Env::default();
    let admin = seeded_admin(&e);

    let _ = MarketContract::cancel_market_update(e.clone());

    cvlr_assert!(is_auth(&admin));
}

/// **Only the admin can queue a pool configuration**, here the default one; the gate runs before the config is
/// read. `apply_pool_set` takes no signature, so the queue is the whole decision.
#[rule]
pub fn only_the_admin_can_queue_a_pool_configuration() {
    let e = Env::default();
    let admin = seeded_admin(&e);
    let pool_address = nondet_address(&e);

    let _ = MarketContract::queue_in_pool_set(e.clone(), pool_address, PoolConfig::default());

    cvlr_assert!(is_auth(&admin));
}

/// **Only the admin can withdraw a queued pool configuration.** Nothing runs before the gate.
#[rule]
pub fn only_the_admin_can_cancel_a_pool_configuration() {
    let e = Env::default();
    let admin = seeded_admin(&e);
    let pool_address = nondet_address(&e);

    let _ = MarketContract::cancel_pool_set(e.clone(), pool_address);

    cvlr_assert!(is_auth(&admin));
}

/// **Only the admin can change a pool's status bits**, the four per-pool kill switches whose reads
/// `gate_rules.rs` proves.
#[rule]
pub fn only_the_admin_can_change_a_pool_status() {
    let e = Env::default();
    let admin = seeded_admin(&e);
    let pool_address = seeded_pool(&e);

    let new_flags: u32 = nondet();
    let _ = MarketContract::update_pool_status(e.clone(), pool_address, new_flags);

    cvlr_assert!(is_auth(&admin));
}

/// **Only the admin can nominate a successor.** With the rule below, nomination needs the sitting admin and
/// acceptance the nominee.
#[rule]
pub fn only_the_admin_can_propose_a_successor() {
    let e = Env::default();
    let admin = seeded_admin(&e);
    let new_admin = nondet_address(&e);

    let _ = MarketContract::propose_new_admin(e.clone(), new_admin);

    cvlr_assert!(is_auth(&admin));
}

/// **Only the nominee can take the market**, the one call that overwrites the admin key; every admin rule here
/// rests on it.
#[rule]
pub fn only_the_nominee_can_take_the_market() {
    let e = Env::default();
    let _ = seeded_admin(&e);
    let nominee = nondet_address(&e);
    storage::set_proposed_admin(&e, &nominee);

    let _ = MarketContract::accept_proposed_admin(e.clone());

    cvlr_assert!(is_auth(&nominee));
}

/// **Only the admin can point the market at a farms contract.** The market calls that address on most money
/// paths.
#[rule]
pub fn only_the_admin_can_point_the_market_at_a_farm() {
    let e = Env::default();
    let admin = seeded_admin(&e);
    let farms_contract = nondet_address(&e);

    let _ = MarketContract::set_farms_contract(e.clone(), farms_contract);

    cvlr_assert!(is_auth(&admin));
}

/// **Only the admin can redirect a pool's take-rate fees**, here to an empty map; the gate runs before the map is
/// read.
#[rule]
pub fn only_the_admin_can_redirect_the_take_rate_fees() {
    let e = Env::default();
    let admin = seeded_admin(&e);
    let pool_address = seeded_pool(&e);

    let _ = MarketContract::set_take_rate_fees_beneficiaries(e.clone(), pool_address, Map::new(&e));

    cvlr_assert!(is_auth(&admin));
}

/// **Only the obligation's owner can withdraw from it.** `withdraw` burns the obligation's supply shares and
/// pays the owner.
#[rule]
pub fn only_the_owner_can_withdraw_from_an_obligation() {
    let e = Env::default();
    let owner = nondet_address(&e);
    let pool_address = seeded_pool(&e);

    let amount: i128 = nondet();
    let _ = MarketContract::withdraw(
        e.clone(),
        ObligationKey::new(owner.clone()),
        pool_address,
        amount,
        None,
    );

    cvlr_assert!(is_auth(&owner));
}

/// **Only the obligation's owner can draw a new debt against it**: borrowing spends its collateral headroom.
#[rule]
pub fn only_the_borrower_can_draw_a_new_debt() {
    let e = Env::default();
    let owner = nondet_address(&e);
    let pool_address = seeded_pool(&e);

    let amount: i128 = nondet();
    let _ = MarketContract::borrow(
        e.clone(),
        ObligationKey::new(owner.clone()),
        pool_address,
        amount,
        None,
    );

    cvlr_assert!(is_auth(&owner));
}

/// **Only the obligation's owner can pull its collateral out.** Nothing runs before the gate.
#[rule]
pub fn only_the_owner_can_remove_their_collateral() {
    let e = Env::default();
    let owner = nondet_address(&e);
    let pool_address = seeded_pool(&e);

    let amount: i128 = nondet();
    let _ = MarketContract::remove_collateral(
        e.clone(),
        ObligationKey::new(owner.clone()),
        pool_address,
        amount,
        None,
    );

    cvlr_assert!(is_auth(&owner));
}

/// **A deposit is credited to the obligation that signed for it.** The token contract gates the transfer; the
/// market's gate stops a third party from naming an obligation it does not own as the deposit's destination.
#[rule]
pub fn only_the_depositor_can_deposit_into_an_obligation() {
    let e = Env::default();
    let owner = nondet_address(&e);
    let pool_address = seeded_pool(&e);

    let amount: i128 = nondet();
    let _ = MarketContract::deposit(
        e.clone(),
        ObligationKey::new(owner.clone()),
        pool_address,
        amount,
        None,
    );

    cvlr_assert!(is_auth(&owner));
}

/// **Collateral is credited to the obligation that signed for it.**
#[rule]
pub fn only_the_owner_can_add_collateral_to_an_obligation() {
    let e = Env::default();
    let owner = nondet_address(&e);
    let pool_address = seeded_pool(&e);

    let amount: i128 = nondet();
    let _ = MarketContract::add_collateral(
        e.clone(),
        ObligationKey::new(owner.clone()),
        pool_address,
        amount,
        None,
    );

    cvlr_assert!(is_auth(&owner));
}

/// **Only the obligation's owner can repay its debt.** The owner also pays, so `repay` admits no third-party
/// repayment.
#[rule]
pub fn only_the_obligation_owner_can_repay_its_debt() {
    let e = Env::default();
    let owner = nondet_address(&e);
    let pool_address = seeded_pool(&e);

    let amount: i128 = nondet();
    let _ = MarketContract::repay(
        e.clone(),
        ObligationKey::new(owner.clone()),
        pool_address,
        amount,
        None,
    );

    cvlr_assert!(is_auth(&owner));
}

/// **A liquidation requires the liquidator's signature.** The borrower does not sign; the health gate
/// (`liquidation_rules.rs`) stands in for consent. No pool is seeded: the entry build reads none (`refusals.rs`).
#[rule]
pub fn only_the_liquidator_can_fund_a_liquidation() {
    let e = Env::default();
    let liquidator = nondet_address(&e);
    let borrower = nondet_address(&e);
    let borrow_pool = nondet_address(&e);
    let collateral_pool = nondet_address(&e);

    let (repay_amount, min_demanded_collateral_amount) = (nondet(), nondet());
    let _ = MarketContract::liquidate(
        e.clone(),
        liquidator.clone(),
        ObligationKey::new(borrower),
        borrow_pool,
        collateral_pool,
        repay_amount,
        min_demanded_collateral_amount,
    );

    cvlr_assert!(is_auth(&liquidator));
}

/// **A flash loan is taken only in the name of a caller that signed for it.** The caller-named receiver gets the
/// loan and repays it with the fee; `caller` reaches it as the initiator.
#[rule]
pub fn only_the_named_caller_can_take_a_flash_loan() {
    let e = Env::default();
    let caller = nondet_address(&e);
    let receiver = nondet_address(&e);
    let pool_address = seeded_pool(&e);

    let amount: i128 = nondet();
    let _ = MarketContract::flash_loan(e.clone(), receiver, caller.clone(), pool_address, amount);

    cvlr_assert!(is_auth(&caller));
}

fn any_standard_request(e: &Env) -> Request {
    let leg = StandardRequest { amount: nondet(), pool_address: nondet_address(e) };
    match nondet::<u32>() % 6 {
        0 => Request::Deposit(leg),
        1 => Request::Borrow(leg),
        2 => Request::Withdraw(leg),
        3 => Request::Repay(leg),
        4 => Request::AddCollateral(leg),
        _ => Request::RemoveCollateral(leg),
    }
}

/// **A batch of up to three standard requests runs only under its obligation owner's authorization.** The entry
/// point authorizes before any request runs, so this gate covers a batch's withdraw, borrow and remove-collateral
/// legs.
#[rule]
pub fn only_the_obligation_owner_can_submit_a_batch() {
    let e = Env::default();
    let owner = nondet_address(&e);

    // Zero to three requests, each one of the six position kinds, built without a loop. A gate keyed to a batch's
    // size or contents skips one of these; one keyed to four or more requests is out of reach.
    let size = nondet::<u32>() % 4;
    let mut requests = Vec::new(&e);
    if size > 0 {
        requests.push_back(any_standard_request(&e));
    }
    if size > 1 {
        requests.push_back(any_standard_request(&e));
    }
    if size > 2 {
        requests.push_back(any_standard_request(&e));
    }
    let _ = MarketContract::submit_requests_batch(
        e.clone(),
        ObligationKey::new(owner.clone()),
        requests,
        None,
    );

    cvlr_assert!(is_auth(&owner));
}

/// Reachability: an authorized admin's `update_market_status` succeeds and stores the new word.
#[rule]
pub fn an_authorized_status_change_is_reachable() {
    let e = Env::default();
    let admin = seeded_admin(&e);
    cvlr_assume!(is_auth(&admin));

    let new_status: u32 = nondet();
    cvlr_satisfy!(
        MarketContract::update_market_status(e.clone(), new_status).is_ok()
            && storage::get_market_status(&e) as u32 == new_status
    );
}

/// Reachability: an authorized nominee's `accept_proposed_admin` succeeds and makes it the admin.
#[rule]
pub fn an_authorized_takeover_is_reachable() {
    let e = Env::default();
    let _ = seeded_admin(&e);
    let nominee = nondet_address(&e);
    storage::set_proposed_admin(&e, &nominee);
    cvlr_assume!(is_auth(&nominee));

    cvlr_satisfy!(
        MarketContract::accept_proposed_admin(e.clone()).is_ok()
            && storage::get_admin(&e) == nominee
    );
}

/// Reachability: an authorized owner's `withdraw` gets past the gate. The amount is zero, as in the native
/// `witness_an_authorized_withdrawal_gets_past_the_gate`: the code refuses it just after the gate.
#[rule]
pub fn an_authorized_withdrawal_gets_past_the_gate() {
    let e = Env::default();
    let owner = nondet_address(&e);
    let pool_address = seeded_pool(&e);
    cvlr_assume!(is_auth(&owner));

    let amount: i128 = nondet();
    cvlr_assume!(amount == 0);
    let outcome =
        MarketContract::withdraw(e.clone(), ObligationKey::new(owner), pool_address, amount, None);

    cvlr_satisfy!(outcome.is_err());
}
