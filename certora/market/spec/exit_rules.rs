//! Withdrawal and collateral removal, on pools from `seeded_pool` and requests of at most `i64::MAX`, positive
//! unless a rule says otherwise, so never withdraw's `i128::MAX` branch. Withdraw reads a price only when the
//! obligation holds a borrow position.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Address, Env};

use crate::{
    certora_spec::entry_rules::totals_are,
    error::MCError,
    obligation::{BorrowPosition, DepositPosition, Obligation, ObligationKey},
    pool::Pool,
    processors::{process_remove_collateral, process_withdraw},
    spec_helpers::{nondet_address, nondet_pool},
    storage,
};

/// A `nondet_pool` accrued to now, with no bad-debt lock, its share, debt and collateral totals in `0..=i64::MAX`
/// and its supply at most `i64::MAX`.
fn seeded_pool(e: &Env) -> Pool {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.last_accrual_timestamp = e.ledger().timestamp();
    cvlr_assume!(pool.total_j_tokens >= 0 && pool.total_j_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.total_d_tokens >= 0 && pool.total_d_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.total_collateral >= 0 && pool.total_collateral <= i64::MAX as i128);
    cvlr_assume!(pool.total_supply().unwrap() <= i64::MAX as i128);
    storage::set_pool(e, &pool.pool_address, &pool);
    pool
}

/// Stores an obligation holding one deposit position and nothing else, its `originally_deposited` in `0..=i64::MAX`
/// and its scarcity stamp zero, so `borrow_exists()` is false and no price is read.
fn seeded_depositor(
    e: &Env,
    pool_address: &Address,
    j_tokens: i128,
    collateral: i128,
) -> ObligationKey {
    let key = ObligationKey::new(nondet_address(e));
    let originally_deposited: i128 = nondet();
    cvlr_assume!(originally_deposited >= 0 && originally_deposited <= i64::MAX as i128);

    let mut obligation = Obligation::new(e);
    obligation.deposits.set(
        pool_address.clone(),
        DepositPosition {
            j_tokens,
            collateral,
            originally_deposited,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation.positions_count = 1;
    obligation.set(e, &key);
    key
}

/// A positive share balance within the pool's share total, which sums the obligations' balances.
fn nondet_share_balance(pool: &Pool) -> i128 {
    let j_tokens: i128 = nondet();
    cvlr_assume!(0 < j_tokens && j_tokens <= pool.total_j_tokens);
    j_tokens
}

/// **A successful withdrawal by a debt-free, shares-only depositor adds no shares and, while shares remain, never
/// lowers the share rate.** Stated without division: `supply_after * shares_before >= supply_before * shares_after`.
#[rule]
pub fn a_withdrawal_never_lowers_the_share_rate() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = seeded_pool(&e);
    let j_tokens = nondet_share_balance(&pool);
    let key = seeded_depositor(&e, &pool.pool_address, j_tokens, 0);

    let (supply_before, shares_before) = (pool.total_supply().unwrap(), pool.total_j_tokens);

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);
    cvlr_assume!(
        process_withdraw(&e, &mut prices, &key, &pool.pool_address, amount, &None).is_ok()
    );

    let after = Pool::try_get(&e, &pool.pool_address).unwrap();
    let (supply_after, shares_after) = (after.total_supply().unwrap(), after.total_j_tokens);

    cvlr_assert!(shares_after <= shares_before);
    // In `u128`, so no product traps and drops its path: supplies are clamped at zero, a right side without shares
    // is at most zero, and a left side past `u128` only exceeds a right one that fits.
    let (left, right) = (
        (supply_after as u128).checked_mul(shares_before as u128),
        (supply_before as u128).checked_mul(shares_after as u128),
    );
    cvlr_assert!(
        shares_after <= 0 || right.is_some_and(|right| left.is_none_or(|left| left >= right))
    );
}

/// **A successful withdrawal by a debt-free, shares-only depositor takes from the pool's share total exactly the
/// shares the position loses**, and the pool's cash falls by at most the position's floor worth before it.
#[rule]
pub fn a_withdrawal_debits_only_the_withdrawer() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = seeded_pool(&e);
    let j_tokens = nondet_share_balance(&pool);
    let key = seeded_depositor(&e, &pool.pool_address, j_tokens, 0);

    let position_worth = pool.compute_tokens_from_j_tokens_floor(&e, j_tokens).unwrap();
    let (shares_before, available_before) = (pool.total_j_tokens, pool.total_available);

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);
    cvlr_assume!(
        process_withdraw(&e, &mut prices, &key, &pool.pool_address, amount, &None).is_ok()
    );

    let after = Pool::try_get(&e, &pool.pool_address).unwrap();
    // A fully withdrawn position is removed, and with it the obligation; either way what is left is
    // what the obligation still holds.
    let j_tokens_after = Obligation::try_get(&e, &key)
        .ok()
        .and_then(|obligation| obligation.deposits.get(pool.pool_address.clone()))
        .map_or(0, |position| position.j_tokens);

    cvlr_assert!(shares_before - after.total_j_tokens == j_tokens - j_tokens_after);
    cvlr_assert!(available_before - after.total_available <= position_worth);
}

/// **An empty obligation's withdrawal is refused with `DepositPositionDoesNotExist`**, and a shares-only depositor
/// in the pool never gets that code.
#[rule]
pub fn withdrawing_without_a_deposit_is_refused() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = seeded_pool(&e);

    let holds_a_position: i128 = nondet();
    let key = if holds_a_position == 0 {
        let key = ObligationKey::new(nondet_address(&e));
        Obligation::new(&e).set(&e, &key);
        key
    } else {
        seeded_depositor(&e, &pool.pool_address, nondet_share_balance(&pool), 0)
    };

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);

    match process_withdraw(&e, &mut prices, &key, &pool.pool_address, amount, &None) {
        Err(error) => {
            cvlr_assert!((error == MCError::DepositPositionDoesNotExist) == (holds_a_position == 0))
        }
        Ok(_) => cvlr_assert!(holds_a_position != 0),
    }
}

/// **The liquidity gate on the way out**: a debt-free, shares-only depositor's withdrawal that the position covers
/// but the pool cannot pay is refused with `NotEnoughPoolFunds`, and one the pool can pay never gets that code.
#[rule]
pub fn withdrawing_more_than_the_pool_can_pay_is_refused() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = seeded_pool(&e);
    let j_tokens = nondet_share_balance(&pool);
    let key = seeded_depositor(&e, &pool.pool_address, j_tokens, 0);

    let payable = pool.payable_available(&e).unwrap();
    let position_worth = pool.compute_tokens_from_j_tokens_floor(&e, j_tokens).unwrap();

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);
    // The position covers the amount, so the cap to the deposit leaves it whole and only the pool's liquidity can
    // refuse on size.
    cvlr_assume!(amount <= position_worth);

    match process_withdraw(&e, &mut prices, &key, &pool.pool_address, amount, &None) {
        Err(error) => {
            cvlr_assert!((error == MCError::NotEnoughPoolFunds) == (amount > payable))
        }
        Ok(_) => cvlr_assert!(amount <= payable),
    }
}

/// **A debt-free depositor holding no shares is refused with `NonPositiveSharesAmount`; one holding shares never
/// gets that code** when they are worthless or cover an amount the pool can pay, with the flash reservation within
/// the pool's cash. Withdrawing worthless shares burns them whole and leaves the pool's cash as it was.
#[rule]
pub fn a_withdrawal_that_would_burn_no_shares_is_refused() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = seeded_pool(&e);
    let reserved = storage::get_flash_reserved(&e, &pool.pool_address);
    cvlr_assume!(0 <= reserved && reserved <= pool.total_available);

    let j_tokens: i128 = nondet();
    cvlr_assume!(0 <= j_tokens && j_tokens <= pool.total_j_tokens);
    let collateral: i128 = nondet();
    cvlr_assume!(0 <= collateral && collateral <= pool.total_collateral);
    let key = seeded_depositor(&e, &pool.pool_address, j_tokens, collateral);

    let position_worth = pool.compute_tokens_from_j_tokens_floor(&e, j_tokens).unwrap();
    let payable = pool.payable_available(&e).unwrap();

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);
    // Either the position is worth nothing at all, or it covers the amount and the pool can pay it:
    // the other refusals are covered by their own rules and would mask this one.
    cvlr_assume!(position_worth == 0 || (amount <= position_worth && amount <= payable));

    match process_withdraw(&e, &mut prices, &key, &pool.pool_address, amount, &None) {
        Err(error) => cvlr_assert!((error == MCError::NonPositiveSharesAmount) == (j_tokens == 0)),
        Ok(_) => {
            cvlr_assert!(j_tokens > 0);
            if position_worth == 0 {
                let after = Pool::try_get(&e, &pool.pool_address).unwrap();
                cvlr_assert!(after.total_j_tokens == pool.total_j_tokens - j_tokens);
                cvlr_assert!(after.total_available == pool.total_available);
            }
        }
    }
}

/// **A debt-free depositor's refused withdrawal leaves the pool's cash, share, collateral and operation-fee totals,
/// and the position's shares and collateral, as they were**, for any request up to `i64::MAX`.
#[rule]
pub fn a_refused_withdrawal_leaves_the_pool_untouched() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = seeded_pool(&e);

    let j_tokens: i128 = nondet();
    cvlr_assume!(0 <= j_tokens && j_tokens <= pool.total_j_tokens);
    let collateral: i128 = nondet();
    cvlr_assume!(0 <= collateral && collateral <= pool.total_collateral);
    let key = seeded_depositor(&e, &pool.pool_address, j_tokens, collateral);

    let amount: i128 = nondet();
    cvlr_assume!(amount <= i64::MAX as i128);

    if process_withdraw(&e, &mut prices, &key, &pool.pool_address, amount, &None).is_err() {
        let after = Pool::try_get(&e, &pool.pool_address).unwrap();
        cvlr_assert!(after.total_available == pool.total_available);
        cvlr_assert!(after.total_j_tokens == pool.total_j_tokens);
        cvlr_assert!(after.total_collateral == pool.total_collateral);
        cvlr_assert!(after.operation_fees_sum == pool.operation_fees_sum);

        let position =
            Obligation::try_get(&e, &key).unwrap().deposits.get(pool.pool_address).unwrap();
        cvlr_assert!(position.j_tokens == j_tokens);
        cvlr_assert!(position.collateral == collateral);
    }
}

/// Reachability: a withdrawal succeeds, with the pool totals, share balance and amount of the native
/// `witness_a_successful_withdrawal_is_reachable`.
#[rule]
pub fn a_successful_withdrawal_is_reachable() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = seeded_pool(&e);
    cvlr_assume!(totals_are(&pool, 1_000_000, 0, 1_000_000, 0, 0));
    let j_tokens = nondet_share_balance(&pool);
    cvlr_assume!(j_tokens == 500_000);
    let key = seeded_depositor(&e, &pool.pool_address, j_tokens, 0);

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);
    cvlr_assume!(amount == 100_000);

    cvlr_satisfy!(
        process_withdraw(&e, &mut prices, &key, &pool.pool_address, amount, &None).is_ok()
    );
}

/// **Taking plain collateral back never touches the share rate**: a debt-free, collateral-only depositor's
/// successful removal leaves the pool's supply, share count and cash where they were.
#[rule]
pub fn removing_collateral_leaves_the_share_rate_untouched() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = seeded_pool(&e);

    let collateral: i128 = nondet();
    cvlr_assume!(0 < collateral && collateral <= pool.total_collateral);
    let key = seeded_depositor(&e, &pool.pool_address, 0, collateral);

    let (supply_before, shares_before) = (pool.total_supply().unwrap(), pool.total_j_tokens);

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);
    cvlr_assume!(
        process_remove_collateral(&e, &mut prices, &key, &pool.pool_address, amount, &None).is_ok()
    );

    let after = Pool::try_get(&e, &pool.pool_address).unwrap();
    cvlr_assert!(after.total_supply().unwrap() == supply_before);
    cvlr_assert!(after.total_j_tokens == shares_before);
    cvlr_assert!(after.total_available == pool.total_available);
}

/// **A debt-free, collateral-only depositor's successful removal takes from the pool's collateral total exactly
/// what the position loses**, and the position never grows.
#[rule]
pub fn removing_collateral_debits_only_the_named_obligation() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = seeded_pool(&e);

    let collateral: i128 = nondet();
    cvlr_assume!(0 < collateral && collateral <= pool.total_collateral);
    let key = seeded_depositor(&e, &pool.pool_address, 0, collateral);

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);
    cvlr_assume!(
        process_remove_collateral(&e, &mut prices, &key, &pool.pool_address, amount, &None).is_ok()
    );

    let after = Pool::try_get(&e, &pool.pool_address).unwrap();
    let collateral_after = Obligation::try_get(&e, &key)
        .ok()
        .and_then(|obligation| obligation.deposits.get(pool.pool_address.clone()))
        .map_or(0, |position| position.collateral);

    cvlr_assert!(pool.total_collateral - after.total_collateral == collateral - collateral_after);
    cvlr_assert!(collateral_after <= collateral);
}

/// **A debt-free, collateral-only depositor's request for more collateral than it holds is capped, not refused**: the
/// removal succeeds, takes exactly its balance and deletes the emptied obligation.
#[rule]
pub fn removing_more_collateral_than_is_held_is_capped_not_refused() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = seeded_pool(&e);

    let collateral: i128 = nondet();
    cvlr_assume!(0 < collateral && collateral <= pool.total_collateral);
    let key = seeded_depositor(&e, &pool.pool_address, 0, collateral);

    let amount: i128 = nondet();
    cvlr_assume!(collateral < amount && amount <= i64::MAX as i128);

    match process_remove_collateral(&e, &mut prices, &key, &pool.pool_address, amount, &None) {
        // No branch of the path can fail on these premises: the obligation and the pool are both
        // present, the amount is positive, and the decrease is capped at a balance the pool covers.
        Err(_) => cvlr_assert!(false),
        Ok(_) => {
            let after = Pool::try_get(&e, &pool.pool_address).unwrap();
            cvlr_assert!(pool.total_collateral - after.total_collateral == collateral);
            // The position held nothing else, so the obligation is gone with it.
            cvlr_assert!(Obligation::try_get(&e, &key).is_err());
        }
    }
}

/// **An empty obligation's collateral removal is refused with `DepositPositionDoesNotExist`**, and a
/// collateral-only depositor in the pool never gets that code.
#[rule]
pub fn removing_collateral_without_a_position_is_refused() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = seeded_pool(&e);

    let holds_a_position: i128 = nondet();
    let key = if holds_a_position == 0 {
        let key = ObligationKey::new(nondet_address(&e));
        Obligation::new(&e).set(&e, &key);
        key
    } else {
        let collateral: i128 = nondet();
        cvlr_assume!(0 < collateral && collateral <= pool.total_collateral);
        seeded_depositor(&e, &pool.pool_address, 0, collateral)
    };

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);

    match process_remove_collateral(&e, &mut prices, &key, &pool.pool_address, amount, &None) {
        Err(error) => {
            cvlr_assert!((error == MCError::DepositPositionDoesNotExist) == (holds_a_position == 0))
        }
        Ok(_) => cvlr_assert!(holds_a_position != 0),
    }
}

/// **A collateral-only depositor's refused collateral removal leaves the pool's collateral, cash, share and
/// operation-fee totals as they were**, for any request up to `i64::MAX`.
#[rule]
pub fn a_refused_collateral_removal_leaves_the_pool_untouched() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = seeded_pool(&e);

    let collateral: i128 = nondet();
    cvlr_assume!(0 <= collateral && collateral <= pool.total_collateral);
    let key = seeded_depositor(&e, &pool.pool_address, 0, collateral);

    let amount: i128 = nondet();
    cvlr_assume!(amount <= i64::MAX as i128);

    if process_remove_collateral(&e, &mut prices, &key, &pool.pool_address, amount, &None).is_err()
    {
        let after = Pool::try_get(&e, &pool.pool_address).unwrap();
        cvlr_assert!(after.total_collateral == pool.total_collateral);
        cvlr_assert!(after.total_available == pool.total_available);
        cvlr_assert!(after.total_j_tokens == pool.total_j_tokens);
        cvlr_assert!(after.operation_fees_sum == pool.operation_fees_sum);
    }
}

/// Reachability: a collateral removal succeeds, with the pool totals, collateral balance and amount of the native
/// `witness_a_successful_collateral_removal_is_reachable`.
#[rule]
pub fn a_successful_collateral_removal_is_reachable() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = seeded_pool(&e);
    cvlr_assume!(totals_are(&pool, 0, 0, 0, 0, 1_000));

    let collateral: i128 = nondet();
    cvlr_assume!(0 < collateral && collateral <= pool.total_collateral);
    cvlr_assume!(collateral == 400);
    let key = seeded_depositor(&e, &pool.pool_address, 0, collateral);

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);
    cvlr_assume!(amount == 100);

    cvlr_satisfy!(
        process_remove_collateral(&e, &mut prices, &key, &pool.pool_address, amount, &None).is_ok()
    );
}

/// A `seeded_pool` whose deposits are scaled out of the health computation (`open_ltv_bps` and `close_ltv_bps` both
/// 0), with a price pinned in `1..=i64::MAX`.
fn seeded_supply_only_pool(e: &Env) -> Pool {
    let mut pool = seeded_pool(e);
    pool.config.health_config.open_ltv_bps = 0;
    pool.config.health_config.close_ltv_bps = 0;
    cvlr_assume!(pool.token_decimals == 7);

    let price: i128 = nondet();
    cvlr_assume!(0 < price && price <= i64::MAX as i128);
    crate::certora_spec::external::pin_price(e, &pool.token_address, price);
    storage::set_pool(e, &pool.pool_address, &pool);
    pool
}

/// Stores an obligation holding a deposit in one pool and a borrow position in another, so the health branch
/// runs.
fn seeded_borrower(
    e: &Env,
    deposit_pool: &Address,
    borrow_pool: &Address,
    j_tokens: i128,
    collateral: i128,
    d_tokens: i128,
) -> ObligationKey {
    let key = ObligationKey::new(nondet_address(e));
    let mut obligation = Obligation::new(e);
    obligation.deposits.set(
        deposit_pool.clone(),
        DepositPosition {
            j_tokens,
            collateral,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation
        .borrows
        .set(borrow_pool.clone(), BorrowPosition { d_tokens, originally_borrowed: 0 });
    obligation.positions_count = 2;
    obligation.set(e, &key);
    key
}

/// **An obligation whose only deposit is shares at zero open LTV cannot withdraw them while it holds a borrow
/// position**, even one of zero debt shares: shares worth more than zero are refused with `UnhealthyOperation`. Both
/// pools are distinct `seeded_supply_only_pool`s, so the scaled collateral, and with it the health limit, is zero.
#[rule]
pub fn withdrawing_against_an_underwater_position_is_refused() {
    underwater_withdrawal_is_refused(None);
}

/// The body of `withdrawing_against_an_underwater_position_is_refused`; with `Some(owes)`, only its positions
/// owing debt shares exactly when `owes`, for the modular build's two parts of it (`modular_steps_rules.rs`).
pub(crate) fn underwater_withdrawal_is_refused(owes_debt_shares: Option<bool>) {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let deposit_pool = seeded_supply_only_pool(&e);
    let borrow_pool = seeded_supply_only_pool(&e);
    cvlr_assume!(deposit_pool.pool_address != borrow_pool.pool_address);

    let j_tokens = nondet_share_balance(&deposit_pool);
    let d_tokens: i128 = nondet();
    cvlr_assume!(0 <= d_tokens && d_tokens <= borrow_pool.total_d_tokens);
    if let Some(owes) = owes_debt_shares {
        cvlr_assume!((d_tokens > 0) == owes);
    }
    let key = seeded_borrower(
        &e,
        &deposit_pool.pool_address,
        &borrow_pool.pool_address,
        j_tokens,
        0,
        d_tokens,
    );

    let position_worth = deposit_pool.compute_tokens_from_j_tokens_floor(&e, j_tokens).unwrap();
    cvlr_assume!(position_worth > 0);

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);

    match process_withdraw(&e, &mut prices, &key, &deposit_pool.pool_address, amount, &None) {
        Err(error) => cvlr_assert!(error == MCError::UnhealthyOperation),
        Ok(_) => cvlr_assert!(false),
    }
}

/// **When an obligation's only deposit is plain collateral at zero open LTV and it holds a borrow position, both in
/// distinct `seeded_supply_only_pool`s, `remove_collateral` succeeds and removes nothing**: it caps the amount at the
/// health limit, zero here, pays out no token and no referrer fee, and leaves the pool's and the position's
/// collateral as they were.
#[rule]
pub fn removing_collateral_against_an_underwater_position_removes_nothing() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let deposit_pool = seeded_supply_only_pool(&e);
    let borrow_pool = seeded_supply_only_pool(&e);
    cvlr_assume!(deposit_pool.pool_address != borrow_pool.pool_address);

    let collateral: i128 = nondet();
    cvlr_assume!(0 < collateral && collateral <= deposit_pool.total_collateral);
    let d_tokens: i128 = nondet();
    cvlr_assume!(0 <= d_tokens && d_tokens <= borrow_pool.total_d_tokens);
    let key = seeded_borrower(
        &e,
        &deposit_pool.pool_address,
        &borrow_pool.pool_address,
        0,
        collateral,
        d_tokens,
    );

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);

    match process_remove_collateral(
        &e,
        &mut prices,
        &key,
        &deposit_pool.pool_address,
        amount,
        &None,
    ) {
        // Stated as a success rather than under an `if`, so the asymmetry with `withdraw` is the
        // claim and not an empty hypothesis.
        Err(_) => cvlr_assert!(false),
        Ok(transfers) => {
            cvlr_assert!(
                transfers.market_transfers.get(deposit_pool.token_address.clone()).unwrap_or(0)
                    == 0
            );
            cvlr_assert!(transfers.referrer_fee_transfers.is_empty());
            let after = Pool::try_get(&e, &deposit_pool.pool_address).unwrap();
            cvlr_assert!(after.total_collateral == deposit_pool.total_collateral);
            let position = Obligation::try_get(&e, &key)
                .unwrap()
                .deposits
                .get(deposit_pool.pool_address)
                .unwrap();
            cvlr_assert!(position.collateral == collateral);
        }
    }
}

/// Stores an obligation holding plain collateral in the pool it will be removed from, plain collateral in a
/// backing pool, and a borrow of zero debt shares. With the backing's scaled value above the debt's, the health
/// limit skips its zero branch, and the removal pool, at `open_ltv_bps == 0`, gets a limit of `i128::MAX`.
fn seeded_borrower_with_backing(
    e: &Env,
    remove_pool: &Address,
    backing_pool: &Address,
    borrow_pool: &Address,
    collateral: i128,
    backing: i128,
) -> ObligationKey {
    let key = ObligationKey::new(nondet_address(e));
    let mut obligation = Obligation::new(e);
    for (pool, amount) in [(remove_pool, collateral), (backing_pool, backing)] {
        obligation.deposits.set(
            pool.clone(),
            DepositPosition {
                j_tokens: 0,
                collateral: amount,
                originally_deposited: 0,
                last_scarcity_withdraw_ts: 0,
            },
        );
    }
    // Debt shares of zero still make `borrow_exists()` true, which is the branch under test, while
    // keeping the scaled debt below the backing so the health limit is not clamped to zero.
    obligation
        .borrows
        .set(borrow_pool.clone(), BorrowPosition { d_tokens: 0, originally_borrowed: 0 });
    obligation.positions_count = 3;
    obligation.set(e, &key);
    key
}

/// A `seeded_pool` at 80 % open and 90 % close LTV, with a price pinned in `1..=i64::MAX` that it hands back.
fn seeded_backing_pool(e: &Env) -> (Pool, i128) {
    let mut pool = seeded_pool(e);
    pool.config.health_config.open_ltv_bps = 8_000;
    pool.config.health_config.close_ltv_bps = 9_000;
    cvlr_assume!(pool.token_decimals == 7);

    let price: i128 = nondet();
    cvlr_assume!(0 < price && price <= i64::MAX as i128);
    crate::certora_spec::external::pin_price(e, &pool.token_address, price);
    storage::set_pool(e, &pool.pool_address, &pool);
    (pool, price)
}

/// **With a borrow of zero debt shares, the position's own balance still caps an over-ask**: removing more plain
/// collateral than held from a `seeded_supply_only_pool`, beside a `seeded_backing_pool` worth at least two value
/// units (`seeded_borrower_with_backing`) and a debt in a third `seeded_supply_only_pool`, succeeds and removes
/// exactly the balance.
#[rule]
pub fn removing_more_collateral_than_is_held_is_capped_even_with_a_borrow() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let remove_pool = seeded_supply_only_pool(&e);
    let (backing_pool, backing_price) = seeded_backing_pool(&e);
    let borrow_pool = seeded_supply_only_pool(&e);
    cvlr_assume!(remove_pool.pool_address != backing_pool.pool_address);
    cvlr_assume!(remove_pool.pool_address != borrow_pool.pool_address);
    cvlr_assume!(backing_pool.pool_address != borrow_pool.pool_address);
    storage::set_max_positions(&e, 4);

    let collateral: i128 = nondet();
    cvlr_assume!(0 < collateral && collateral <= remove_pool.total_collateral);
    let backing: i128 = nondet();
    cvlr_assume!(0 < backing && backing <= backing_pool.total_collateral);
    cvlr_assume!(backing * backing_price >= 2 * 10_000_000);
    let key = seeded_borrower_with_backing(
        &e,
        &remove_pool.pool_address,
        &backing_pool.pool_address,
        &borrow_pool.pool_address,
        collateral,
        backing,
    );

    let amount: i128 = nondet();
    cvlr_assume!(collateral < amount && amount <= i64::MAX as i128);

    match process_remove_collateral(&e, &mut prices, &key, &remove_pool.pool_address, amount, &None)
    {
        Err(_) => cvlr_assert!(false),
        Ok(_) => {
            let after = Pool::try_get(&e, &remove_pool.pool_address).unwrap();
            cvlr_assert!(remove_pool.total_collateral - after.total_collateral == collateral);
        }
    }
}

/// The body of `a_withdrawal_that_would_burn_no_shares_is_refused` on the positions that hold shares exactly when
/// `holds_shares`, its assertions as one value, for the modular build's two parts of it (`modular_steps_rules.rs`).
#[cfg(feature = "certora-modular")]
#[inline(always)]
pub(crate) fn a_burn_free_withdrawal_is_refused_for_it(holds_shares: bool) -> bool {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = seeded_pool(&e);
    let reserved = storage::get_flash_reserved(&e, &pool.pool_address);
    cvlr_assume!(0 <= reserved && reserved <= pool.total_available);

    let j_tokens: i128 = nondet();
    cvlr_assume!(0 <= j_tokens && j_tokens <= pool.total_j_tokens);
    cvlr_assume!((j_tokens > 0) == holds_shares);
    let collateral: i128 = nondet();
    cvlr_assume!(0 <= collateral && collateral <= pool.total_collateral);
    let key = seeded_depositor(&e, &pool.pool_address, j_tokens, collateral);

    let position_worth = pool.compute_tokens_from_j_tokens_floor(&e, j_tokens).unwrap();
    let payable = pool.payable_available(&e).unwrap();

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);
    cvlr_assume!(position_worth == 0 || (amount <= position_worth && amount <= payable));

    match process_withdraw(&e, &mut prices, &key, &pool.pool_address, amount, &None) {
        Err(error) => (error == MCError::NonPositiveSharesAmount) == (j_tokens == 0),
        Ok(_) => {
            j_tokens > 0
                && (position_worth != 0 || {
                    let after = Pool::try_get(&e, &pool.pool_address).unwrap();
                    after.total_j_tokens == pool.total_j_tokens - j_tokens
                        && after.total_available == pool.total_available
                })
        }
    }
}
