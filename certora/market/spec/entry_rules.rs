//! Money operations at processor level, on `seeded_market`'s pool or a second pool beside it, with amounts in
//! `1..=i64::MAX` unless a rule says otherwise. Processors move no tokens: they return transfers for the caller to
//! execute, and authorization is checked above them.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{
    obligation::{Obligation, ObligationKey},
    pool::Pool,
    processors::process_deposit,
    spec_helpers::{nondet_address, nondet_pool},
    storage::{self, DataKey, MarketStatus},
};

/// An `Active` market allowing 10 positions per obligation, with one `nondet_pool` accrued to now, its token address
/// its own, its supply-share total in `0..=i64::MAX`, its take-rate claim within its cash, no supply limit and no
/// deposit fee (the other fees default); the farms pointer and the key's obligation are arbitrary.
fn seeded_market(e: &Env) -> (ObligationKey, soroban_sdk::Address) {
    let (key, pool) = seeded_market_pool(e);
    (key, pool.pool_address)
}

/// `seeded_market`, handing back the pool it stored.
fn seeded_market_pool(e: &Env) -> (ObligationKey, Pool) {
    storage::set_market_status(e, &MarketStatus::Active);
    storage::set_max_positions(e, 10);

    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.config.health_config.supply_limit = 0;
    pool.config.fee_config.deposit_fee_bps = 0;
    pool.last_accrual_timestamp = e.ledger().timestamp();
    cvlr_assume!(pool.total_j_tokens >= 0 && pool.total_j_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.take_rate_fees_sum <= pool.total_available);
    storage::set_pool(e, &pool.pool_address, &pool);

    (ObligationKey::new(nondet_address(e)), pool)
}

/// Whether the totals `nondet_pool` draws are exactly these and its two fee sums nothing: a witness pinned to
/// its native run's values (`tests/src/certora_witnesses.rs`).
pub(crate) fn totals_are(
    pool: &Pool,
    available: i128,
    borrowed: i128,
    j_tokens: i128,
    d_tokens: i128,
    collateral: i128,
) -> bool {
    pool.total_available == available
        && pool.total_borrowed == borrowed
        && pool.total_j_tokens == j_tokens
        && pool.total_d_tokens == d_tokens
        && pool.total_collateral == collateral
        && pool.operation_fees_sum == 0
        && pool.take_rate_fees_sum == 0
}

/// **A deposit into a pool with shares never lowers its share rate.** Stated without division: the rate
/// `supply / shares` does not fall exactly when `supply_after * shares_before >= supply_before * shares_after`.
#[rule]
pub fn a_deposit_never_lowers_the_share_rate() {
    let e = Env::default();
    let (key, pool_address) = seeded_market(&e);

    let before = Pool::try_get(&e, &pool_address).unwrap();
    let (supply_before, shares_before) = (before.total_supply().unwrap(), before.total_j_tokens);
    cvlr_assume!(shares_before > 0);

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);

    cvlr_assume!(
        process_deposit(
            &e,
            &mut crate::oracle::Prices::new(&e),
            &key,
            &pool_address,
            amount,
            &None
        )
        .is_ok()
    );

    let after = Pool::try_get(&e, &pool_address).unwrap();
    let (supply_after, shares_after) = (after.total_supply().unwrap(), after.total_j_tokens);

    cvlr_assert!(shares_after >= shares_before);
    cvlr_assert!(products_at_least(supply_after, shares_before, supply_before, shares_after));
}

/// `a·b >= c·d` in `u128`: a supply past 2^64 times a share count passes `i128::MAX`, and a trap would drop the
/// state. A negative operand, or a right side past `u128::MAX`, is false.
fn products_at_least(a: i128, b: i128, c: i128, d: i128) -> bool {
    if a < 0 || b < 0 || c < 0 || d < 0 {
        return false;
    }
    let right = (c as u128).checked_mul(d as u128);
    right.is_some_and(|right| (a as u128).checked_mul(b as u128).is_none_or(|left| left >= right))
}

/// A deposit into a new position, in a pool with shares, credits only the depositor at a zero fee: its
/// shares land on the obligation it names, the total grows by that much, and it is booked at most at par.
#[rule]
pub fn a_deposit_credits_only_the_depositor() {
    let e = Env::default();
    let (key, pool_address) = seeded_market(&e);
    cvlr_assume!(!e.storage().persistent().has(&DataKey::Obligation(key.clone())));
    let shares_before = Pool::try_get(&e, &pool_address).unwrap().total_j_tokens;
    let amount: i128 = nondet();
    cvlr_assume!(shares_before > 0 && 0 < amount && amount <= i64::MAX as i128);

    cvlr_assume!(
        process_deposit(
            &e,
            &mut crate::oracle::Prices::new(&e),
            &key,
            &pool_address,
            amount,
            &None
        )
        .is_ok()
    );

    let shares_after = Pool::try_get(&e, &pool_address).unwrap().total_j_tokens;
    let obligation = Obligation::try_get(&e, &key).unwrap();
    let position = obligation.deposits.get(pool_address).unwrap();

    cvlr_assert!(position.j_tokens == shares_after - shares_before);
    cvlr_assert!(0 <= position.originally_deposited && position.originally_deposited <= amount);
}

/// A deposit is refused with `DepositForbiddenOnMarket` while the market is `DepositFrozen`, even into a pool
/// whose status bits allow it.
#[rule]
pub fn a_deposit_is_refused_on_a_frozen_market() {
    let e = Env::default();
    let (key, pool_address) = seeded_market(&e);
    storage::set_market_status(&e, &MarketStatus::DepositFrozen);

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);

    match process_deposit(
        &e,
        &mut crate::oracle::Prices::new(&e),
        &key,
        &pool_address,
        amount,
        &None,
    ) {
        Err(error) => cvlr_assert!(error == crate::error::MCError::DepositForbiddenOnMarket),
        Ok(_) => cvlr_assert!(false),
    }
}

/// Reachability: a deposit of 100 on a fresh key into a pool of 1 000 cash and 1 000 shares goes through, so
/// `a_deposit_never_lowers_the_share_rate` and `a_deposit_credits_only_the_depositor` are not vacuous. Its free
/// values are the native `witness_a_successful_deposit_is_reachable`'s, inside the seeding.
#[rule]
pub fn a_successful_deposit_is_reachable() {
    let e = Env::default();
    let (key, pool) = seeded_market_pool(&e);
    let pool_address = pool.pool_address.clone();
    cvlr_assume!(totals_are(&pool, 1_000, 0, 1_000, 0, 0));
    cvlr_assume!(!e.storage().persistent().has(&DataKey::Obligation(key.clone())));

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);
    cvlr_assume!(amount == 100);

    cvlr_satisfy!(
        process_deposit(
            &e,
            &mut crate::oracle::Prices::new(&e),
            &key,
            &pool_address,
            amount,
            &None
        )
        .is_ok()
    );
}

/// **A deposit into a new position too small to mint a share is refused**, and the pool's cash and share total stay
/// as they were. Once interest lifts the share rate above one, a dust amount floors to zero shares.
#[rule]
pub fn a_dust_deposit_is_refused_rather_than_kept() {
    let e = Env::default();
    let (key, pool_address) = seeded_market(&e);
    // A new position: a stored one borrowing from this pool is refused earlier, with its own code.
    cvlr_assume!(!e.storage().persistent().has(&DataKey::Obligation(key.clone())));

    let before = Pool::try_get(&e, &pool_address).unwrap();
    let (available_before, shares_before) = (before.total_available, before.total_j_tokens);
    let supply_before = before.total_supply().unwrap();
    cvlr_assume!(shares_before > 0);

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);
    // The case the rule is about: the conversion floors to nothing.
    cvlr_assume!(amount * shares_before < supply_before);

    match process_deposit(
        &e,
        &mut crate::oracle::Prices::new(&e),
        &key,
        &pool_address,
        amount,
        &None,
    ) {
        Err(error) => {
            cvlr_assert!(error == crate::error::MCError::NonPositiveSharesAmount);
            let after = Pool::try_get(&e, &pool_address).unwrap();
            cvlr_assert!(after.total_available == available_before);
            cvlr_assert!(after.total_j_tokens == shares_before);
        }
        Ok(_) => cvlr_assert!(false),
    }
}

/// Adds to the seeded market a pool that accepts collateral at a zero fee, its collateral total in `0..=i64::MAX`
/// and its take-rate claim within its cash, and returns its address.
fn seeded_collateral_pool(e: &Env) -> soroban_sdk::Address {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.config.fee_config.add_collateral_fee_bps = 0;
    pool.last_accrual_timestamp = e.ledger().timestamp();
    cvlr_assume!(pool.total_collateral >= 0 && pool.total_collateral <= i64::MAX as i128);
    cvlr_assume!(pool.take_rate_fees_sum <= pool.total_available);
    storage::set_pool(e, &pool.pool_address, &pool);
    pool.pool_address
}

/// **Plain collateral never touches the share rate**: adding it at a zero fee leaves the supply base and the
/// share count exactly as they were and grows the collateral total by the amount.
#[rule]
pub fn adding_collateral_leaves_the_share_rate_untouched() {
    let e = Env::default();
    let (key, _) = seeded_market(&e);
    let pool_address = seeded_collateral_pool(&e);

    let before = Pool::try_get(&e, &pool_address).unwrap();
    let (supply_before, shares_before, collateral_before) =
        (before.total_supply().unwrap(), before.total_j_tokens, before.total_collateral);

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);

    cvlr_assume!(
        crate::processors::process_add_collateral(
            &e,
            &mut crate::oracle::Prices::new(&e),
            &key,
            &pool_address,
            amount,
            &None
        )
        .is_ok()
    );

    let after = Pool::try_get(&e, &pool_address).unwrap();

    cvlr_assert!(after.total_supply().unwrap() == supply_before);
    cvlr_assert!(after.total_j_tokens == shares_before);
    cvlr_assert!(after.total_collateral == collateral_before + amount);
}

/// Collateral added to a new position lands on the named obligation in full, at a zero fee.
#[rule]
pub fn adding_collateral_credits_only_the_named_obligation() {
    let e = Env::default();
    let (key, _) = seeded_market(&e);
    let pool_address = seeded_collateral_pool(&e);
    cvlr_assume!(!e.storage().persistent().has(&DataKey::Obligation(key.clone())));
    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);

    cvlr_assume!(
        crate::processors::process_add_collateral(
            &e,
            &mut crate::oracle::Prices::new(&e),
            &key,
            &pool_address,
            amount,
            &None
        )
        .is_ok()
    );

    let position = Obligation::try_get(&e, &key).unwrap().deposits.get(pool_address).unwrap();

    cvlr_assert!(position.collateral == amount);
    cvlr_assert!(position.j_tokens == 0);
}

/// Collateral into a new position is refused with `OperationForbiddenOnPool` while the pool's status bits are
/// all clear.
#[rule]
pub fn adding_collateral_is_refused_when_the_pool_forbids_it() {
    let e = Env::default();
    let (key, _) = seeded_market(&e);
    cvlr_assume!(!e.storage().persistent().has(&DataKey::Obligation(key.clone())));
    let mut pool = nondet_pool(&e);
    pool.token_address = pool.pool_address.clone();
    pool.config.status.flags = 0;
    pool.last_accrual_timestamp = e.ledger().timestamp();
    storage::set_pool(&e, &pool.pool_address, &pool);

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);

    match crate::processors::process_add_collateral(
        &e,
        &mut crate::oracle::Prices::new(&e),
        &key,
        &pool.pool_address,
        amount,
        &None,
    ) {
        Err(error) => cvlr_assert!(error == crate::error::MCError::OperationForbiddenOnPool),
        Ok(_) => cvlr_assert!(false),
    }
}

/// **Repaying a borrower's one debt never lowers the share rate, and never raises the pool's debt or debt
/// shares.** A repayment returns liquidity and burns debt shares; it mints and burns no supply shares.
#[rule]
pub fn repaying_never_lowers_the_share_rate() {
    let e = Env::default();
    let (key, pool_address) = seeded_market(&e);

    // A borrower with a debt position in the pool.
    let mut obligation = Obligation::new(&e);
    let d_tokens: i128 = nondet();
    cvlr_assume!(0 < d_tokens && d_tokens <= i64::MAX as i128);
    obligation.borrows.set(
        pool_address.clone(),
        crate::obligation::BorrowPosition { d_tokens, originally_borrowed: d_tokens },
    );
    obligation.positions_count = 1;
    obligation.set(&e, &key);

    let before = Pool::try_get(&e, &pool_address).unwrap();
    let (supply_before, shares_before) = (before.total_supply().unwrap(), before.total_j_tokens);
    cvlr_assume!(before.total_d_tokens >= d_tokens);
    cvlr_assume!(before.total_borrowed > 0);

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);

    cvlr_assume!(crate::processors::process_repay(&e, &key, &pool_address, amount, &None).is_ok());

    let after = Pool::try_get(&e, &pool_address).unwrap();
    let (supply_after, shares_after) = (after.total_supply().unwrap(), after.total_j_tokens);

    cvlr_assert!(shares_after == shares_before);
    cvlr_assert!(products_at_least(supply_after, shares_before, supply_before, shares_after));
    cvlr_assert!(after.total_borrowed <= before.total_borrowed);
    cvlr_assert!(after.total_d_tokens <= before.total_d_tokens);
}

/// Repaying from an empty obligation is refused with `BorrowPositionDoesNotExist`, so a repayment cannot invent
/// a debt to settle.
#[rule]
pub fn repaying_without_a_debt_is_refused() {
    let e = Env::default();
    let (key, pool_address) = seeded_market(&e);
    Obligation::new(&e).set(&e, &key);

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);

    match crate::processors::process_repay(&e, &key, &pool_address, amount, &None) {
        Err(error) => cvlr_assert!(error == crate::error::MCError::BorrowPositionDoesNotExist),
        Ok(_) => cvlr_assert!(false),
    }
}

use crate::{
    constants::BPS_FACTOR,
    obligation::{BorrowPosition, DepositPosition},
    processors::{process_repay, process_simulate_withdraw, process_withdraw},
};

/// A borrower whose one debt is in `seeded_market`'s pool, with debt in the pool and its debt-share, collateral and
/// operation-fee totals in `0..=i64::MAX`; the repay fee is left free below 100 % so the fee side is exercised.
fn seeded_borrower(e: &Env) -> (ObligationKey, soroban_sdk::Address) {
    let (key, pool, _) = seeded_borrower_drawn(e);
    (key, pool.pool_address)
}

/// `seeded_borrower`, handing back the pool it stored and the borrower's debt shares.
fn seeded_borrower_drawn(e: &Env) -> (ObligationKey, Pool, i128) {
    let (key, pool_address) = seeded_market(e);

    let mut pool = Pool::try_get(e, &pool_address).unwrap();
    let repay_fee_bps: u32 = nondet();
    cvlr_assume!(repay_fee_bps < BPS_FACTOR as u32);
    pool.config.fee_config.repay_fee_bps = repay_fee_bps;
    cvlr_assume!(pool.total_borrowed > 0);
    cvlr_assume!(pool.total_d_tokens > 0 && pool.total_d_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.total_collateral >= 0 && pool.total_collateral <= i64::MAX as i128);
    cvlr_assume!(pool.operation_fees_sum >= 0 && pool.operation_fees_sum <= i64::MAX as i128);
    storage::set_pool(e, &pool.pool_address, &pool);

    let mut obligation = Obligation::new(e);
    let d_tokens: i128 = nondet();
    cvlr_assume!(0 < d_tokens && d_tokens <= pool.total_d_tokens);
    obligation
        .borrows
        .set(pool_address.clone(), BorrowPosition { d_tokens, originally_borrowed: d_tokens });
    obligation.positions_count = 1;
    obligation.set(e, &key);

    (key, pool, d_tokens)
}

/// The debt shares the obligation still carries in the pool, zero once the position is closed.
fn owed_shares(e: &Env, key: &ObligationKey, pool_address: &soroban_sdk::Address) -> i128 {
    Obligation::try_get(e, key)
        .map_or(0, |o| o.borrows.get(pool_address.clone()).map_or(0, |p| p.d_tokens))
}

/// **A repayment by `seeded_borrower`'s borrower moves exactly the debt it settles**: the pool's cash rises by what its
/// debt falls, the burned shares are the borrower's, the debt cleared is at most what was owed (all of it on a close),
/// the supply shares, collateral and take-rate claim stay put, and the debt per share does not rise.
#[rule]
pub fn a_repayment_moves_exactly_the_debt_it_settles() {
    let e = Env::default();
    let (key, pool_address) = seeded_borrower(&e);

    let before = Pool::try_get(&e, &pool_address).unwrap();
    let owed_before = owed_shares(&e, &key, &pool_address);
    let owed_debt = before.compute_tokens_from_d_tokens_ceil(&e, owed_before).unwrap();

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);

    cvlr_assume!(process_repay(&e, &key, &pool_address, amount, &None).is_ok());

    let after = Pool::try_get(&e, &pool_address).unwrap();
    let owed_after = owed_shares(&e, &key, &pool_address);

    cvlr_assert!(
        after.total_available - before.total_available
            == before.total_borrowed - after.total_borrowed
    );
    cvlr_assert!(before.total_d_tokens - after.total_d_tokens == owed_before - owed_after);
    let cleared = before.total_borrowed - after.total_borrowed;
    cvlr_assert!(cleared <= owed_debt);
    cvlr_assert!(owed_after != 0 || cleared == owed_debt);
    cvlr_assert!(products_at_least(
        before.total_borrowed,
        after.total_d_tokens,
        after.total_borrowed,
        before.total_d_tokens
    ));
    cvlr_assert!(after.total_j_tokens == before.total_j_tokens);
    cvlr_assert!(after.total_collateral == before.total_collateral);
    cvlr_assert!(after.take_rate_fees_sum == before.take_rate_fees_sum);
}

/// **An overpayment is handed back, not kept**: `seeded_borrower`'s borrower pays the whole amount and the market keeps
/// exactly what its books grew by; a closing repayment refunds the amount less the debt and its fee, a partial one
/// nothing.
#[rule]
pub fn an_overpaid_repayment_is_handed_back_not_kept() {
    let e = Env::default();
    let (key, pool_address) = seeded_borrower(&e);

    let before = Pool::try_get(&e, &pool_address).unwrap();
    let token = before.token_address.clone();
    let owed_debt =
        before.compute_tokens_from_d_tokens_ceil(&e, owed_shares(&e, &key, &pool_address)).unwrap();

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);

    let outcome = process_repay(&e, &key, &pool_address, amount, &None);
    cvlr_assume!(outcome.is_ok());
    let transfers = outcome.unwrap();
    let taken = transfers.user_transfers.get(token.clone()).unwrap_or(0);
    let refunded = transfers.market_transfers.get(token).unwrap_or(0);

    let after = Pool::try_get(&e, &pool_address).unwrap();

    let fees_booked = after.operation_fees_sum - before.operation_fees_sum;

    cvlr_assert!(taken == amount);
    cvlr_assert!(
        taken - refunded == (after.total_available - before.total_available) + fees_booked
    );
    if owed_shares(&e, &key, &pool_address) == 0 {
        cvlr_assert!(refunded == amount - owed_debt - fees_booked);
    } else {
        cvlr_assert!(refunded == 0);
    }
}

/// A lender holding shares and no debt in `seeded_market`'s pool, with no scarcity fee, a free withdrawal fee below
/// 100 % and share, debt-share, collateral and operation-fee totals in `0..=i64::MAX`. Its stamp may sit behind the
/// clock, so a simulation runs the accrual, which `nondet_pool`'s zero rate modifier leaves empty. No borrow position,
/// so nothing on these paths reaches the oracle.
fn seeded_lender(e: &Env) -> (ObligationKey, soroban_sdk::Address) {
    let (key, pool, _) = seeded_lender_drawn(e);
    (key, pool.pool_address)
}

/// `seeded_lender`, handing back the pool it stored and the lender's shares.
fn seeded_lender_drawn(e: &Env) -> (ObligationKey, Pool, i128) {
    let (key, pool_address) = seeded_market(e);

    let mut pool = Pool::try_get(e, &pool_address).unwrap();
    let withdraw_fee_bps: u32 = nondet();
    cvlr_assume!(withdraw_fee_bps < BPS_FACTOR as u32);
    pool.config.fee_config.withdraw_fee_bps = withdraw_fee_bps;
    pool.config.fee_config.withdraw_max_scarcity_fee_bps = 0;
    pool.last_accrual_timestamp = nondet();
    cvlr_assume!(pool.last_accrual_timestamp <= e.ledger().timestamp());
    cvlr_assume!(pool.total_j_tokens > 0 && pool.total_j_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.total_d_tokens >= 0 && pool.total_d_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.total_collateral >= 0 && pool.total_collateral <= i64::MAX as i128);
    cvlr_assume!(pool.operation_fees_sum >= 0 && pool.operation_fees_sum <= i64::MAX as i128);
    storage::set_pool(e, &pool.pool_address, &pool);

    let mut obligation = Obligation::new(e);
    let j_tokens: i128 = nondet();
    cvlr_assume!(0 < j_tokens && j_tokens <= pool.total_j_tokens);
    obligation.deposits.set(
        pool_address.clone(),
        DepositPosition {
            j_tokens,
            collateral: 0,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation.positions_count = 1;
    obligation.set(e, &key);

    (key, pool, j_tokens)
}

/// **Every refusal a simulation reports is the withdrawal's own, under the same code**, on `seeded_lender`'s pool with
/// any bad-debt lock and request count, at any amount, for an unknown key, an empty obligation or the lender with or
/// without an open cover request. One-sided: the withdrawal also writes, so it may refuse where the preview did not.
#[rule]
pub fn a_refused_simulation_names_the_gate_the_withdrawal_would_name() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let (lender, pool_address) = seeded_lender(&e);

    let mut pool = Pool::try_get(&e, &pool_address).unwrap();
    pool.bad_debt_request_count = nondet();
    pool.bad_debt_lock_d = nondet();
    storage::set_pool(&e, &pool_address, &pool);

    let shape: u32 = nondet();
    let key = match shape {
        0 => lender,
        1 => {
            let key = ObligationKey::new(nondet_address(&e));
            cvlr_assume!(storage::get_obligation(&e, &key).is_none());
            key
        }
        2 => {
            let key = ObligationKey::new(nondet_address(&e));
            Obligation::new(&e).set(&e, &key);
            key
        }
        _ => {
            let mut obligation = Obligation::try_get(&e, &lender).unwrap();
            obligation.insurance_fund_requests_ids.set((pool_address.clone(), nondet()), nondet());
            obligation.set(&e, &lender);
            lender
        }
    };

    let amount: i128 = nondet();

    let simulated = process_simulate_withdraw(&e, &key, &pool_address, amount, &None).err();
    let real = process_withdraw(&e, &mut prices, &key, &pool_address, amount, &None).err();

    cvlr_assert!(simulated.is_none() || simulated == real);
}

/// **When both succeed, a simulation reports exactly what the withdrawal then moves**: the shares, tokens, fee and
/// payout it quotes are the ones the real path takes, for `seeded_lender`'s lender. `before` is read after the
/// accrual the simulation persists, so both run on one pool.
#[rule]
pub fn a_simulated_withdrawal_reports_exactly_what_a_withdrawal_moves() {
    simulated_withdrawal_reports_what_it_moves(None);
}

/// The body of `a_simulated_withdrawal_reports_exactly_what_a_withdrawal_moves`; `Some(true)` keeps only
/// withdrawals of the whole deposit and `Some(false)` only partial ones, judged as the withdrawal judges: the amount
/// against the floor worth of the lender's shares in the accrued pool.
pub fn simulated_withdrawal_reports_what_it_moves(whole: Option<bool>) {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let (key, pool, j_tokens) = seeded_lender_drawn(&e);
    let pool_address = pool.pool_address;

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);

    let simulated = process_simulate_withdraw(&e, &key, &pool_address, amount, &None);
    cvlr_assume!(simulated.is_ok());
    let simulated = simulated.unwrap();

    let before = Pool::try_get(&e, &pool_address).unwrap();
    if let Some(whole) = whole {
        let all_deposit = before.compute_tokens_from_j_tokens_floor(&e, j_tokens);
        cvlr_assume!(matches!(all_deposit, Ok(all) if (amount >= all) == whole));
    }
    let outcome = process_withdraw(&e, &mut prices, &key, &pool_address, amount, &None);
    cvlr_assume!(outcome.is_ok());
    let paid = outcome.unwrap().market_transfers.get(before.token_address.clone()).unwrap_or(0);
    let after = Pool::try_get(&e, &pool_address).unwrap();

    cvlr_assert!(before.total_available - after.total_available == simulated.deposit_decrease);
    cvlr_assert!(before.total_j_tokens - after.total_j_tokens == simulated.j_tokens_to_burn);
    cvlr_assert!(
        after.operation_fees_sum - before.operation_fees_sum == simulated.operation_fees.fee_sum
    );
    cvlr_assert!(paid == simulated.withdrawer_to_receive);
}

/// **A successful simulation for `seeded_lender`'s lender stamps the pool now and leaves its cash, share counts,
/// collateral and operation fees as they were.** The accrual it runs is empty here, since `nondet_pool`'s rate
/// modifier is 0.
#[rule]
pub fn a_simulation_moves_only_the_accrual() {
    let e = Env::default();
    let (key, pool_address) = seeded_lender(&e);

    let before = Pool::try_get(&e, &pool_address).unwrap();

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);
    cvlr_assume!(process_simulate_withdraw(&e, &key, &pool_address, amount, &None).is_ok());

    let after = Pool::try_get(&e, &pool_address).unwrap();

    cvlr_assert!(after.total_available == before.total_available);
    cvlr_assert!(after.total_j_tokens == before.total_j_tokens);
    cvlr_assert!(after.total_d_tokens == before.total_d_tokens);
    cvlr_assert!(after.total_collateral == before.total_collateral);
    cvlr_assert!(after.operation_fees_sum == before.operation_fees_sum);
    cvlr_assert!(after.last_accrual_timestamp == e.ledger().timestamp());
}

/// Part 1 of 2 of `a_simulation_moves_only_the_accrual`: its first five asserts, on a refused simulation too,
/// where the quote is dead code.
#[rule]
pub fn a_simulation_moves_no_supply_side_total() {
    let e = Env::default();
    let (key, pool_address) = seeded_lender(&e);

    let before = Pool::try_get(&e, &pool_address).unwrap();

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);
    let _ = process_simulate_withdraw(&e, &key, &pool_address, amount, &None);

    let after = Pool::try_get(&e, &pool_address).unwrap();

    cvlr_assert!(after.total_available == before.total_available);
    cvlr_assert!(after.total_j_tokens == before.total_j_tokens);
    cvlr_assert!(after.total_d_tokens == before.total_d_tokens);
    cvlr_assert!(after.total_collateral == before.total_collateral);
    cvlr_assert!(after.operation_fees_sum == before.operation_fees_sum);
}

/// Part 2 of 2: its last assert, that a successful simulation leaves the pool accrued to the ledger's time.
#[rule]
pub fn a_successful_simulation_leaves_the_pool_accrued_to_now() {
    let e = Env::default();
    let (key, pool_address) = seeded_lender(&e);

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);
    cvlr_assume!(process_simulate_withdraw(&e, &key, &pool_address, amount, &None).is_ok());

    let after = Pool::try_get(&e, &pool_address).unwrap();

    cvlr_assert!(after.last_accrual_timestamp == e.ledger().timestamp());
}

/// Reachability: a repayment of 2 000 against a debt of 1 000 closes the borrow position outright, under the seeding
/// of `a_repayment_moves_exactly_the_debt_it_settles` and `an_overpaid_repayment_is_handed_back_not_kept`, so their
/// closing branches are not vacuous. Its free values are the native
/// `witness_a_repayment_that_clears_the_whole_debt_is_reachable`'s.
#[rule]
pub fn a_repayment_that_clears_the_whole_debt_is_reachable() {
    let e = Env::default();
    let (key, pool, d_tokens) = seeded_borrower_drawn(&e);
    let pool_address = pool.pool_address.clone();
    cvlr_assume!(totals_are(&pool, 0, 1_000, 0, 1_000, 0));
    cvlr_assume!(pool.config.fee_config.repay_fee_bps == 0 && d_tokens == 1_000);

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);
    cvlr_assume!(amount == 2_000);
    cvlr_assume!(process_repay(&e, &key, &pool_address, amount, &None).is_ok());

    cvlr_satisfy!(owed_shares(&e, &key, &pool_address) == 0);
}

/// Reachability: a simulation asking for `i128::MAX` previews a full exit, burning every share the lender holds. Its
/// free values, the pool stamped with this ledger among them, are the native
/// `witness_a_simulation_that_previews_a_full_exit_is_reachable`'s, so no accrual runs.
#[rule]
pub fn a_simulation_that_previews_a_full_exit_is_reachable() {
    let e = Env::default();
    let (key, pool, j_tokens) = seeded_lender_drawn(&e);
    let pool_address = pool.pool_address.clone();
    cvlr_assume!(totals_are(&pool, 1_000_000, 0, 1_000_000, 0, 0));
    cvlr_assume!(pool.config.fee_config.withdraw_fee_bps == 0 && j_tokens == 1_000_000);
    cvlr_assume!(pool.last_accrual_timestamp == e.ledger().timestamp());
    let held =
        Obligation::try_get(&e, &key).unwrap().deposits.get(pool_address.clone()).unwrap().j_tokens;

    let simulated = process_simulate_withdraw(&e, &key, &pool_address, i128::MAX, &None);

    cvlr_satisfy!(simulated.is_ok_and(|r| r.j_tokens_to_burn == held));
}
