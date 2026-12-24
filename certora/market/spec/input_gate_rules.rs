//! Input gates that run before any pool read or provider call.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Address, BytesN, Env, TryFromVal, Val, Vec, vec};

use crate::{
    error::MCError,
    obligation::ObligationKey,
    processors::{process_liquidate, process_swap_exact, process_swap_for_exact},
    spec_helpers::nondet_address,
};

/// A key for `user`, plain or carrying an arbitrary seed: a batch passes its own seeded key.
fn nondet_key(e: &Env, user: Address) -> ObligationKey {
    if nondet::<bool>() {
        return ObligationKey::new(user);
    }
    let handle: u64 = nondet();
    ObligationKey::new_with_seed(
        user,
        BytesN::try_from_val(e, &Val::from_payload((handle << 8) | 72)).unwrap(),
    )
}

/// **A liquidator may not name one pool twice, and may not liquidate itself**, its own obligation under any seeds
/// included: a positive repayment at a non-negative minimum is refused with `InvalidLiquidationInputs`.
#[rule]
pub fn liquidating_with_one_pool_twice_or_oneself_is_refused() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let liquidator = nondet_address(&e);
    let borrower = nondet_address(&e);
    let borrow_pool = nondet_address(&e);
    let collateral_pool = nondet_address(&e);

    let repay_amount: i128 = nondet();
    let min_demanded: i128 = nondet();
    cvlr_assume!(repay_amount > 0 && min_demanded >= 0);
    // The malformed case, either half of it.
    cvlr_assume!(borrow_pool == collateral_pool || liquidator == borrower);

    let key = nondet_key(&e, borrower);
    match process_liquidate(
        &e,
        &mut prices,
        &nondet_key(&e, liquidator),
        &key,
        &borrow_pool,
        &collateral_pool,
        repay_amount,
        min_demanded,
    ) {
        Err(error) => cvlr_assert!(error == MCError::InvalidLiquidationInputs),
        Ok(_) => cvlr_assert!(false),
    }
}

/// **A non-positive repayment is refused with `InvalidInputAmount` before any other check**, at a zero minimum
/// and plain keys.
#[rule]
pub fn liquidating_for_a_non_positive_amount_is_refused() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let liquidator = nondet_address(&e);
    let borrower = nondet_address(&e);
    let borrow_pool = nondet_address(&e);
    let collateral_pool = nondet_address(&e);

    let repay_amount: i128 = nondet();
    cvlr_assume!(repay_amount <= 0);

    let key = ObligationKey::new(borrower);
    match process_liquidate(
        &e,
        &mut prices,
        &ObligationKey::new(liquidator.clone()),
        &key,
        &borrow_pool,
        &collateral_pool,
        repay_amount,
        0,
    ) {
        Err(error) => cvlr_assert!(error == MCError::InvalidInputAmount),
        Ok(_) => cvlr_assert!(false),
    }
}

/// **A swap path of fewer than two tokens, or of two or three that ends where it started, is refused with
/// `InvalidSwap` before the provider is called**, at a non-negative amount and bound.
#[rule]
pub fn a_malformed_swap_path_is_refused() {
    let e = Env::default();
    let provider = nondet_address(&e);
    let user = nondet_address(&e);
    let token = nondet_address(&e);

    let amount: i128 = nondet();
    let bound: i128 = nondet();
    cvlr_assume!(amount >= 0 && bound >= 0);

    let via = nondet_address(&e);
    cvlr_assume!(via != token);

    let which: u32 = nondet();
    cvlr_assume!(which < 4);
    let path: Vec<soroban_sdk::Address> = match which {
        0 => vec![&e],                                    // empty
        1 => vec![&e, token.clone()],                     // one hop
        2 => vec![&e, token.clone(), token.clone()],      // ends where it started
        _ => vec![&e, token.clone(), via, token.clone()], // ends where it started, via another
    };

    match process_swap_exact(&e, &provider, &user, &path, amount, bound) {
        Err(error) => cvlr_assert!(error == MCError::InvalidSwap),
        Ok(_) => cvlr_assert!(false),
    }
}

/// **The swap-for-exact-output helper refuses with `InvalidSwap` a path ending where it started**, directly or
/// through another hop, at a non-negative amount and bound.
#[rule]
pub fn a_malformed_swap_path_is_refused_for_exact_output() {
    let e = Env::default();
    let provider = nondet_address(&e);
    let user = nondet_address(&e);
    let token = nondet_address(&e);
    let via = nondet_address(&e);
    cvlr_assume!(via != token);

    let bound: i128 = nondet();
    let amount: i128 = nondet();
    cvlr_assume!(bound >= 0 && amount >= 0);

    let path: Vec<soroban_sdk::Address> = if nondet::<bool>() {
        vec![&e, token.clone(), token.clone()]
    } else {
        vec![&e, token.clone(), via, token.clone()]
    };

    match process_swap_for_exact(&e, &provider, &user, &path, bound, amount) {
        Err(error) => cvlr_assert!(error == MCError::InvalidSwap),
        Ok(_) => cvlr_assert!(false),
    }
}

/// **A negative swap amount or bound is refused as an invalid input, on either helper**, whichever of
/// the two is negative, before the provider is called; the path is two distinct tokens.
#[rule]
pub fn a_negative_swap_amount_is_refused() {
    let e = Env::default();
    let provider = nondet_address(&e);
    let user = nondet_address(&e);
    let (first, second) = (nondet_address(&e), nondet_address(&e));
    cvlr_assume!(first != second);
    let path = vec![&e, first, second];

    let (amount, bound): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(amount < 0 || bound < 0);

    let exact = process_swap_exact(&e, &provider, &user, &path, amount, bound);
    let for_exact = process_swap_for_exact(&e, &provider, &user, &path, bound, amount);

    cvlr_assert!(exact == Err(MCError::InvalidInputAmount));
    cvlr_assert!(for_exact == Err(MCError::InvalidInputAmount));
}
