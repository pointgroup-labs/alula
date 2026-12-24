//! The fee cap in `settle_bad_debt_request`, where the fund's answer decides how much of the
//! written-off debt comes back, stated on the original that the modular build wraps
//! (`modular_risk::settle_bad_debt_request`).

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{
    certora_spec::{
        spec_helpers::{nondet_address, nondet_pool},
        steps::reset,
    },
    obligation::{BorrowPosition, Obligation, ObligationKey},
    pool::Pool,
    storage,
};

/// **A settlement leaves the fee claim within the backing**: on a `nondet_pool` holding debt shares at any pending
/// request count and lock, settling one borrow's debt shares at any amount the fund returns stores a take-rate claim
/// no larger than the pool's cash plus its debt.
#[rule]
pub fn a_settlement_leaves_the_fee_claim_within_the_backing() {
    reset();
    let e = Env::default();
    let mut pool = nondet_pool(&e);
    pool.token_address = pool.pool_address.clone();
    pool.bad_debt_request_count = nondet();
    pool.bad_debt_lock_d = nondet();
    cvlr_assume!(pool.total_d_tokens > 0 && pool.total_d_tokens <= i64::MAX as i128);
    storage::set_pool(&e, &pool.pool_address, &pool);
    let address = pool.pool_address.clone();

    let d_tokens: i128 = nondet();
    cvlr_assume!(0 < d_tokens && d_tokens <= pool.total_d_tokens);
    let mut obligation = Obligation::new(&e);
    obligation.borrows.set(address.clone(), BorrowPosition { d_tokens, ..Default::default() });
    obligation.positions_count = 1;
    let key = ObligationKey::new(nondet_address(&e));
    obligation.set(&e, &key);

    let received: i128 = nondet();
    cvlr_assume!(
        crate::processors::original_settle_bad_debt_request(
            &e,
            &mut obligation,
            &mut pool,
            &address,
            received,
        )
        .is_ok()
    );

    let after = Pool::try_get(&e, &address).unwrap();
    cvlr_assert!(matches!(after.total_available.checked_add(after.total_borrowed),
            Some(backing) if after.take_rate_fees_sum <= backing));
}
