//! The dust write-off and the fee-claim cap of `process_issue_cover_bad_debt`: a debt worth no more than a
//! positive minimum-collateral floor is written off on the spot instead of locking its pool behind a fund request,
//! and after a write-off the pool's take-rate claim is cut back to its cash plus the debt still owed.
//!
//! **Crosses the modeled oracle `decimals()` read**: the floor scales `min_collateral_value_cents` by the
//! oracle's decimals, so the three rules that run the processor run on the modeled build: one `decimals()` answer
//! per run, assumed at most 38, which assumes away the floor's refusal of more.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Address, Env};

use crate::{
    certora_spec::{
        external::{pin_price, plan_a_recorded_cover, plan_any_feed_answer},
        spec_helpers::{nondet_address, nondet_pool},
    },
    constants::MAX_BAD_DEBT_LOCK_D,
    obligation::{
        BorrowPosition, Obligation, ObligationKey, compute_min_collateral_threshold_scaled,
    },
    oracle::{self, Prices},
    pool::Pool,
    processors::process_issue_cover_bad_debt,
    storage,
};

/// What `process_issue_cover_bad_debt` sees of a borrower a liquidation has stripped: one borrow of between one
/// and all of its pool's debt shares, no deposits and no open request on the obligation or its pool. The pool is a
/// `nondet_pool` accrued to now, its token at its own address, its debt shares positive and supply shares
/// non-negative, both within `i64::MAX`, and its fee claim within its cash; the fund is at any address, the floor
/// any in `0..=i64::MAX` cents and the lock duration up to `MAX_BAD_DEBT_LOCK_D`. `priced` fixes the feed at a price
/// in `1..=10_000_000` or at no answer, so a rule can state the dust test under both.
///
/// With no deposits the collateral criterion's loop is empty and nothing seizable is left, so the
/// insolvency criterion passes whatever the debt is worth — the rules below are about the branch after it.
pub(crate) fn seeded_dust_borrower(e: &Env, priced: bool) -> (ObligationKey, Address, i128, u64) {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.last_accrual_timestamp = e.ledger().timestamp();
    cvlr_assume!(pool.total_d_tokens > 0 && pool.total_d_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.total_j_tokens >= 0 && pool.total_j_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.take_rate_fees_sum <= pool.total_available);
    storage::set_pool(e, &pool.pool_address, &pool);

    if priced {
        let price: i128 = nondet();
        cvlr_assume!(0 < price && price <= 10_000_000);
        pin_price(e, &pool.token_address, price);
    } else {
        cvlr_assume!(plan_any_feed_answer(e).is_none());
    }

    storage::set_insurance_fund(e, &nondet_address(e));
    let cents: i128 = nondet();
    cvlr_assume!(cents >= 0 && cents <= i64::MAX as i128);
    storage::set_min_collateral_value_cents(e, cents);
    let duration: u64 = nondet();
    cvlr_assume!(duration <= MAX_BAD_DEBT_LOCK_D);
    storage::set_bad_debt_lock_d(e, duration);

    let d_tokens: i128 = nondet();
    cvlr_assume!(0 < d_tokens && d_tokens <= pool.total_d_tokens);
    let mut obligation = Obligation::new(e);
    obligation
        .borrows
        .set(pool.pool_address.clone(), BorrowPosition { d_tokens, ..Default::default() });
    obligation.positions_count = 1;
    let key = ObligationKey::new(nondet_address(e));
    obligation.set(e, &key);

    (key, pool.pool_address, d_tokens, duration)
}

/// Whether the processor's dust test holds, computed through the very calls it makes: a positive floor and
/// a debt the feed prices at no more than it. The debt's tokens and the floor are assumed to answer.
pub(crate) fn is_dust(e: &Env, pool: &Pool, d_tokens: i128) -> bool {
    let debt = pool.compute_tokens_from_d_tokens_ceil(e, d_tokens).unwrap();
    let floor = compute_min_collateral_threshold_scaled(e).unwrap();
    let value = oracle::get_asset_value_ceil(
        e,
        &mut Prices::new(e),
        debt,
        &pool.token_address,
        pool.token_decimals,
    );

    floor > 0 && matches!(value, Ok(value) if value <= floor)
}

/// **A successful cover of a debt worth no more than a positive floor writes it off with no coverage**, on a priced
/// `seeded_dust_borrower`: the pool's request count, withdraw lock and cash stay as they were, its borrowed and
/// debt-share totals fall by the borrower's debt and shares, and the obligation is removed.
/// `a_debt_the_floor_does_not_cover_goes_to_the_fund` takes the negated dust test, priced or not.
#[rule]
pub fn a_dust_debt_is_written_off_with_no_coverage_and_no_lock() {
    let e = Env::default();
    let (key, address, d_tokens, _) = seeded_dust_borrower(&e, true);
    let before = Pool::try_get(&e, &address).unwrap();
    let debt = before.compute_tokens_from_d_tokens_ceil(&e, d_tokens).unwrap();
    cvlr_assume!(is_dust(&e, &before, d_tokens));

    cvlr_assume!(process_issue_cover_bad_debt(&e, key.clone()).is_ok());

    let after = Pool::try_get(&e, &address).unwrap();
    cvlr_assert!(after.bad_debt_request_count == before.bad_debt_request_count);
    cvlr_assert!(after.bad_debt_lock_d == before.bad_debt_lock_d);
    cvlr_assert!(after.total_available == before.total_available);
    cvlr_assert!(after.total_borrowed == before.total_borrowed - debt);
    cvlr_assert!(after.total_d_tokens == before.total_d_tokens - d_tokens);
    cvlr_assert!(Obligation::try_get(&e, &key).is_err());
}

/// **A successful cover of a debt the floor does not cover files it with the fund instead of writing it off**, on
/// `seeded_dust_borrower` with the fund set to answer `Recorded`: a debt above a positive floor, any debt at a zero
/// floor, and one whose value does not answer, so a feed outage cannot keep the pool open ahead of the loss. The
/// pool's cash, borrowed and debt-share totals and the borrower's shares stay as they were; the pool counts the
/// request and locks until the deadline, and the obligation records it.
#[rule]
pub fn a_debt_the_floor_does_not_cover_goes_to_the_fund() {
    let e = Env::default();
    let priced: bool = nondet();
    let (key, address, d_tokens, duration) = seeded_dust_borrower(&e, priced);
    let before = Pool::try_get(&e, &address).unwrap();
    cvlr_assume!(!is_dust(&e, &before, d_tokens));
    plan_a_recorded_cover(&e);

    cvlr_assume!(process_issue_cover_bad_debt(&e, key.clone()).is_ok());

    let after = Pool::try_get(&e, &address).unwrap();
    cvlr_assert!(
        Some(after.bad_debt_request_count) == before.bad_debt_request_count.checked_add(1)
    );
    cvlr_assert!(Some(after.bad_debt_lock_d) == e.ledger().timestamp().checked_add(duration));
    cvlr_assert!(after.total_available == before.total_available);
    cvlr_assert!(after.total_borrowed == before.total_borrowed);
    cvlr_assert!(after.total_d_tokens == before.total_d_tokens);

    let obligation = Obligation::try_get(&e, &key).unwrap();
    cvlr_assert!(obligation.borrows.get(address).unwrap().d_tokens == d_tokens);
    cvlr_assert!(obligation.insurance_fund_requests_ids.len() == 1);
}

/// **A successful cover never leaves the fee claim above cash plus the debt still owed, nor above where it
/// was**, on `seeded_dust_borrower` priced or not, whatever the fund answers. The take-rate claim is senior to
/// the lenders' shares, so a claim left standing on just-socialized debt would be paid out of the next deposit.
#[rule]
pub fn a_cover_write_off_leaves_the_fee_claim_within_the_backing() {
    let e = Env::default();
    let priced: bool = nondet();
    let (key, address, _, _) = seeded_dust_borrower(&e, priced);
    let before = Pool::try_get(&e, &address).unwrap();

    cvlr_assume!(process_issue_cover_bad_debt(&e, key).is_ok());

    let after = Pool::try_get(&e, &address).unwrap();
    cvlr_assert!(matches!(after.total_available.checked_add(after.total_borrowed),
            Some(backing) if after.take_rate_fees_sum <= backing));
    cvlr_assert!(after.take_rate_fees_sum <= before.take_rate_fees_sum);
}

/// **The cap itself (`Pool::cap_take_rate_fees_at_backing`) leaves the claim at the smaller of what it was and
/// the pool's backing**, on any totals; a backing that does not fit in an `i128` is refused with the claim
/// untouched. Either way the cash, borrowed, share and collateral totals, operation fees and bad-debt count and
/// lock stay as they were.
#[rule]
pub fn capping_the_fee_claim_keeps_it_within_the_pools_backing() {
    let e = Env::default();
    let mut before = nondet_pool(&e);
    // Unconstrained totals, so the backing the method adds up can be the one that does not fit.
    before.total_available = nondet();
    before.total_borrowed = nondet();
    before.take_rate_fees_sum = nondet();
    let mut pool = before.clone();

    let outcome = pool.cap_take_rate_fees_at_backing();

    match before.total_available.checked_add(before.total_borrowed) {
        None => cvlr_assert!(
            outcome == Err(crate::error::MCError::OverOrUnderflow)
                && pool.take_rate_fees_sum == before.take_rate_fees_sum
        ),
        Some(backing) => {
            cvlr_assert!(outcome.is_ok());
            cvlr_assert!(pool.take_rate_fees_sum == i128::min(before.take_rate_fees_sum, backing));
            cvlr_assert!(pool.take_rate_fees_sum <= before.take_rate_fees_sum);
        }
    }
    cvlr_assert!(pool.total_available == before.total_available);
    cvlr_assert!(pool.total_borrowed == before.total_borrowed);
    cvlr_assert!(pool.total_d_tokens == before.total_d_tokens);
    cvlr_assert!(pool.total_j_tokens == before.total_j_tokens);
    cvlr_assert!(pool.total_collateral == before.total_collateral);
    cvlr_assert!(pool.operation_fees_sum == before.operation_fees_sum);
    cvlr_assert!(pool.bad_debt_request_count == before.bad_debt_request_count);
    cvlr_assert!(pool.bad_debt_lock_d == before.bad_debt_lock_d);
}
