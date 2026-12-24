//! Bad-debt cover. Both entry points are permissionless and both call the insurance fund, so these rules
//! assert only the contract's own answers and accounting.
//!
//! The rules that cross the modeled oracle `decimals()` read run on the modeled build; the rest never reach
//! that read.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Address, Env};

use crate::{
    certora_spec::external::plan_a_recorded_cover,
    error::MCError,
    obligation::{BorrowPosition, DepositPosition, Obligation, ObligationKey},
    oracle,
    pool::Pool,
    processors::{process_claim_cover_bad_debt_results, process_issue_cover_bad_debt},
    spec_helpers::{nondet_address, nondet_pool},
    storage,
};

/// A `nondet_pool`, its token at its own address, with positive supply shares within `i64::MAX` and a take-rate
/// claim within its cash, accrued to now, its price pinned in `1..=10_000_000`, so the valuation loop reads a price
/// the feed could have answered rather than an unconstrained one.
fn seeded_priced_pool(e: &Env) -> Address {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.token_decimals = 7;
    pool.last_accrual_timestamp = e.ledger().timestamp();
    cvlr_assume!(pool.total_j_tokens > 0 && pool.total_j_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.take_rate_fees_sum <= pool.total_available);

    let price: i128 = nondet();
    cvlr_assume!(0 < price && price <= 10_000_000);
    crate::certora_spec::external::pin_price(e, &pool.token_address, price);
    storage::set_pool(e, &pool.pool_address, &pool);
    pool.pool_address
}

/// An obligation whose one position owes between one and all of a pool's debt shares, with one open cover request
/// `(pool, 0)`; the pool a `nondet_pool`, its token at its own address, with positive debt and supply shares within
/// `i64::MAX`, a take-rate claim within its cash, a non-zero lock and any request count; a fund at any address. It
/// is the state `claim_cover_bad_debt_results` settles, accrued to now so the rule sees the settlement alone.
fn seeded_open_request(e: &Env) -> (ObligationKey, Address, i128) {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.last_accrual_timestamp = e.ledger().timestamp();
    cvlr_assume!(pool.total_d_tokens > 0 && pool.total_d_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.total_j_tokens > 0 && pool.total_j_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.take_rate_fees_sum <= pool.total_available);
    pool.bad_debt_request_count = nondet();
    pool.bad_debt_lock_d = nondet();
    cvlr_assume!(pool.bad_debt_lock_d != 0);
    storage::set_pool(e, &pool.pool_address, &pool);
    storage::set_insurance_fund(e, &nondet_address(e));

    let d_tokens: i128 = nondet();
    cvlr_assume!(0 < d_tokens && d_tokens <= pool.total_d_tokens);

    let mut obligation = Obligation::new(e);
    obligation
        .borrows
        .set(pool.pool_address.clone(), BorrowPosition { d_tokens, ..Default::default() });
    obligation.insurance_fund_requests_ids.set((pool.pool_address.clone(), 0u64), nondet());
    obligation.positions_count = 1;

    let key = ObligationKey::new(nondet_address(e));
    obligation.set(e, &key);
    (key, pool.pool_address, d_tokens)
}

/// **The borrow and open-request gates each read only their own map, and neither answers with the other's error**,
/// on an obligation holding zero or one entry in each, so an obligation refused for an open request is never
/// reported as having no debt.
#[rule]
pub fn each_bad_debt_cover_gate_reads_its_own_map() {
    let e = Env::default();
    let (has_borrow, has_request): (bool, bool) = (nondet(), nondet());

    let mut obligation = Obligation::new(&e);
    if has_borrow {
        obligation.borrows.set(nondet_address(&e), BorrowPosition::default());
    }
    if has_request {
        obligation.insurance_fund_requests_ids.set((nondet_address(&e), 0u64), 0u64);
    }

    let borrow_gate = obligation.require_borrow_exists();
    let request_gate = obligation.require_no_active_cover_bad_debt_requests_exists();

    cvlr_assert!(borrow_gate.is_ok() == has_borrow);
    cvlr_assert!(request_gate.is_err() == has_request);
    cvlr_assert!(
        borrow_gate.err().unwrap_or(MCError::InternalError)
            != MCError::ObligationContainsOpenCoverBadDebtRequests
    );
    cvlr_assert!(
        request_gate.err().unwrap_or(MCError::InternalError)
            != MCError::BadDebtCoverageCriterionIsNotMet
    );
}

/// **A depositor with no borrow is refused with `BadDebtCoverageCriterionIsNotMet` and keeps its deposit**, so a
/// stranger cannot close out a lender: the entry point takes no auth. One deposit in a `seeded_priced_pool`, both
/// parts in `0..=i64::MAX`.
#[rule]
pub fn a_cover_is_refused_on_an_obligation_with_no_borrow() {
    let e = Env::default();
    let address = seeded_priced_pool(&e);

    let collateral: i128 = nondet();
    let j_tokens: i128 = nondet();
    cvlr_assume!(0 <= collateral && collateral <= i64::MAX as i128);
    cvlr_assume!(0 <= j_tokens && j_tokens <= i64::MAX as i128);

    let mut obligation = Obligation::new(&e);
    obligation
        .deposits
        .set(address.clone(), DepositPosition { j_tokens, collateral, ..Default::default() });
    obligation.positions_count = 1;
    let key = ObligationKey::new(nondet_address(&e));
    obligation.set(&e, &key);

    cvlr_assert!(
        process_issue_cover_bad_debt(&e, key.clone())
            == Err(MCError::BadDebtCoverageCriterionIsNotMet)
    );

    let after = Obligation::try_get(&e, &key).unwrap();
    let position = after.deposits.get(address).unwrap();
    cvlr_assert!(position.collateral == collateral && position.j_tokens == j_tokens);
}

/// Gives the obligation a deposit of zero up to the pool's share total and zero up to `i64::MAX` plain, in a pool from
/// `seeded_priced_pool`, and returns the value `require_no_liquidatable_collateral_exists` puts on it, through the
/// very calls it makes, assumed to answer.
fn seeded_deposit(e: &Env, obligation: &mut Obligation, address: &Address) -> i128 {
    let pool = Pool::try_get(e, address).unwrap();
    let (j_tokens, collateral): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 <= j_tokens && j_tokens <= pool.total_j_tokens);
    cvlr_assume!(0 <= collateral && collateral <= i64::MAX as i128);
    obligation
        .deposits
        .set(address.clone(), DepositPosition { j_tokens, collateral, ..Default::default() });

    let tokens = pool.compute_tokens_from_j_tokens_floor(e, j_tokens).unwrap() + collateral;
    oracle::get_asset_value_floor(
        e,
        &mut crate::oracle::Prices::new(e),
        tokens,
        &pool.token_address,
        pool.token_decimals,
    )
    .unwrap()
}

/// **At a zero dust threshold, a borrower with one borrow and two `seeded_deposit`s is refused with
/// `BadDebtCoverageCriterionIsNotMet` exactly when either deposit has a positive floored value, unless the floor's
/// oracle read first refuses with `OracleDecimalsUnsupported`**, so a stranger cannot cover a position whose
/// collateral is worth anything. Its three pools are distinct `seeded_priced_pool`s, its debt `1..=i64::MAX` shares,
/// with the fund and a zero lock duration stored. Zero is the one threshold independent of the modeled decimals.
/// Crosses the modeled oracle `decimals()` read, at most 38, so only the `_over_steps` and `_over_modular` reruns,
/// which read the feed's decimals, can see that refusal.
#[rule]
pub fn a_stranger_cannot_cover_a_position_that_still_holds_collateral() {
    let e = Env::default();
    storage::set_min_collateral_value_cents(&e, 0);
    storage::set_insurance_fund(&e, &nondet_address(&e));
    storage::set_bad_debt_lock_d(&e, 0);
    let (first, second, debt) =
        (seeded_priced_pool(&e), seeded_priced_pool(&e), seeded_priced_pool(&e));
    cvlr_assume!(first != second && first != debt && second != debt);

    let mut obligation = Obligation::new(&e);
    let first_value = seeded_deposit(&e, &mut obligation, &first);
    let second_value = seeded_deposit(&e, &mut obligation, &second);
    let d_tokens: i128 = nondet();
    cvlr_assume!(0 < d_tokens && d_tokens <= i64::MAX as i128);
    obligation.borrows.set(debt, BorrowPosition { d_tokens, ..Default::default() });
    obligation.positions_count = 3;
    let key = ObligationKey::new(nondet_address(&e));
    obligation.set(&e, &key);

    let outcome = process_issue_cover_bad_debt(&e, key);
    cvlr_assert!(
        outcome == Err(MCError::OracleDecimalsUnsupported)
            || (outcome == Err(MCError::BadDebtCoverageCriterionIsNotMet))
                == (first_value > 0 || second_value > 0)
    );
}

/// **A settlement pass on `seeded_open_request` raises the pool's cash by at most the borrower's debt and never
/// lowers it**: anything more the fund sends is dropped, not booked, so no fund can inflate the lenders' claim.
/// **Trust assumption:** the fund never approves a negative amount (the repository's fund refuses one); a
/// negative approval matched by a balance drop would debit `total_available`.
#[rule]
pub fn a_settled_cover_never_credits_more_than_the_debt() {
    settled_cover_credit(None);
}

/// `a_settled_cover_never_credits_more_than_the_debt`'s body, limited to the paths that settle the seeded
/// request exactly when `settles` says, or all of them for `None`.
fn settled_cover_credit(settles: Option<bool>) {
    let e = Env::default();
    unsafe { crate::certora_spec::external::FUND_APPROVES_NOTHING_NEGATIVE = true };
    let (key, address, d_tokens) = seeded_open_request(&e);

    let before = Pool::try_get(&e, &address).unwrap();
    let debt = before.compute_tokens_from_d_tokens_ceil(&e, d_tokens).unwrap();
    let available_before = before.total_available;

    cvlr_assume!(process_claim_cover_bad_debt_results(&e, key.clone()).is_ok());
    if let Some(settles) = settles {
        cvlr_assume!(request_settled(&e, &key, &address) == settles);
    }

    let after = Pool::try_get(&e, &address).unwrap();
    cvlr_assert!(after.total_available - available_before <= debt);
    cvlr_assert!(after.total_available >= available_before);
}

/// Part 1 of 2 of `a_settled_cover_never_credits_more_than_the_debt`: a pass that settles the request.
#[rule]
pub fn a_settled_cover_never_credits_more_than_the_debt_when_its_request_settles() {
    settled_cover_credit(Some(true));
}

/// Part 2 of 2: a pass that leaves the request open. A request is settled or not, so the two parts
/// cover exactly the original's paths.
#[rule]
pub fn a_settled_cover_never_credits_more_than_the_debt_when_its_request_stays_open() {
    settled_cover_credit(Some(false));
}

/// Whether the obligation's one request, `(pool, 0)`, is gone after a settlement pass.
fn request_settled(e: &Env, key: &ObligationKey, address: &Address) -> bool {
    Obligation::try_get(e, key)
        .map_or(true, |o| !o.insurance_fund_requests_ids.contains_key((address.clone(), 0u64)))
}

/// **A settlement only ever writes debt off, and exactly the borrower's**: on `seeded_open_request`, a settled
/// request takes the position's debt and debt shares off the pool, one left open moves neither, and supply
/// shares stay. The call is permissionless, so a path that grew the pool's debt would let anyone charge the
/// remaining borrowers.
#[rule]
pub fn a_settlement_never_raises_the_pool_debt() {
    settlement_debt(None);
}

/// `a_settlement_never_raises_the_pool_debt`'s body, limited to the paths that settle the seeded request
/// exactly when `settles` says, or all of them for `None`.
fn settlement_debt(settles: Option<bool>) {
    let e = Env::default();
    let (key, address, d_tokens) = seeded_open_request(&e);

    let before = Pool::try_get(&e, &address).unwrap();
    let (borrowed_before, d_before) = (before.total_borrowed, before.total_d_tokens);
    let debt = before.compute_tokens_from_d_tokens_ceil(&e, d_tokens).unwrap();

    cvlr_assume!(process_claim_cover_bad_debt_results(&e, key.clone()).is_ok());

    let after = Pool::try_get(&e, &address).unwrap();
    let settled = request_settled(&e, &key, &address);
    if let Some(settles) = settles {
        cvlr_assume!(settled == settles);
    }
    let (debt_off, shares_off) = if settled { (debt, d_tokens) } else { (0, 0) };
    cvlr_assert!(after.total_borrowed == borrowed_before - debt_off);
    cvlr_assert!(after.total_d_tokens == d_before - shares_off);
    cvlr_assert!(after.total_j_tokens == before.total_j_tokens);
}

/// Part 1 of 2 of `a_settlement_never_raises_the_pool_debt`: a pass that settles the request.
#[rule]
pub fn a_settlement_never_raises_the_pool_debt_when_its_request_settles() {
    settlement_debt(Some(true));
}

/// Part 2 of 2: a pass that leaves the request open. A request is settled or not, so the two parts
/// cover exactly the original's paths.
#[rule]
pub fn a_settlement_never_raises_the_pool_debt_when_its_request_stays_open() {
    settlement_debt(Some(false));
}

/// **A settled request takes exactly one off the pool's count, and the withdraw lock lifts exactly when the
/// count reaches zero**, on `seeded_open_request`, the seeded request counted as every open one is. A counter
/// that dropped more than one would lift the lock under open requests; one that wrapped would freeze every
/// lender's deposit.
#[rule]
pub fn the_bad_debt_lock_clears_exactly_when_the_last_request_is_settled() {
    bad_debt_lock(None);
}

/// `the_bad_debt_lock_clears_exactly_when_the_last_request_is_settled`'s body, limited to the paths that
/// settle the seeded request exactly when `settles` says, or all of them for `None`.
fn bad_debt_lock(settles: Option<bool>) {
    let e = Env::default();
    let (key, address, _) = seeded_open_request(&e);

    let before = Pool::try_get(&e, &address).unwrap();
    let (count_before, lock_before) = (before.bad_debt_request_count, before.bad_debt_lock_d);
    cvlr_assume!(count_before >= 1);

    cvlr_assume!(process_claim_cover_bad_debt_results(&e, key.clone()).is_ok());

    let after = Pool::try_get(&e, &address).unwrap();
    let settled = request_settled(&e, &key, &address);
    if let Some(settles) = settles {
        cvlr_assume!(settled == settles);
    }
    cvlr_assert!(after.bad_debt_request_count == count_before - settled as u32);
    cvlr_assert!((after.bad_debt_lock_d == 0) == (after.bad_debt_request_count == 0));
    cvlr_assert!(settled || after.bad_debt_lock_d == lock_before);
}

/// Part 1 of 2 of `the_bad_debt_lock_clears_exactly_when_the_last_request_is_settled`: a pass that
/// settles the request.
#[rule]
pub fn the_bad_debt_lock_clears_exactly_when_the_last_request_is_settled_when_it_settles() {
    bad_debt_lock(Some(true));
}

/// Part 2 of 2: a pass that leaves the request open. A request is settled or not, so the two parts
/// cover exactly the original's paths.
#[rule]
pub fn the_bad_debt_lock_clears_exactly_when_the_last_request_is_settled_when_it_stays_open() {
    bad_debt_lock(Some(false));
}

/// Reachability: on `seeded_open_request` at a count of one, 400 of 1 000 debt shares and 1 000 borrowed, with a fund
/// that approves nothing negative, a settlement resolves the last request, lifts the lock and lowers the pool's debt,
/// so `a_settlement_never_raises_the_pool_debt`, `the_bad_debt_lock_clears_exactly_when_the_last_request_is_settled`
/// and `a_settled_cover_never_credits_more_than_the_debt` are not vacuous. Its debt is that of the native
/// `witness_a_settled_bad_debt_request_is_reachable`.
#[rule]
pub fn a_settled_bad_debt_request_is_reachable() {
    let e = Env::default();
    unsafe { crate::certora_spec::external::FUND_APPROVES_NOTHING_NEGATIVE = true };
    let (key, address, d_tokens) = seeded_open_request(&e);

    let before = Pool::try_get(&e, &address).unwrap();
    cvlr_assume!(before.bad_debt_request_count == 1);
    cvlr_assume!(
        d_tokens == 400 && before.total_d_tokens == 1_000 && before.total_borrowed == 1_000
    );
    cvlr_assume!(process_claim_cover_bad_debt_results(&e, key).is_ok());

    let after = Pool::try_get(&e, &address).unwrap();
    cvlr_satisfy!(
        after.bad_debt_request_count == 0
            && after.bad_debt_lock_d == 0
            && after.total_borrowed < before.total_borrowed
    );
}

use crate::constants::MAX_BAD_DEBT_LOCK_D;

/// The obligation a liquidation leaves behind: one borrow, of between one and all of its pool's debt shares, and no
/// deposits or open request. The pool is a `nondet_pool`, its token at its own address, with positive debt and supply
/// shares within `i64::MAX` and a take-rate claim within its cash, accrued to now. Seeds the fund, a zero dust
/// threshold and a lock duration within `MAX_BAD_DEBT_LOCK_D`: seeding those three panicking getters keeps a
/// refusal rule false rather than vacuous when the gate order changes under it.
fn seeded_coverable_borrower(e: &Env) -> (ObligationKey, Address, i128, u64) {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.last_accrual_timestamp = e.ledger().timestamp();
    cvlr_assume!(pool.total_d_tokens > 0 && pool.total_d_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.total_j_tokens > 0 && pool.total_j_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.take_rate_fees_sum <= pool.total_available);
    storage::set_pool(e, &pool.pool_address, &pool);

    storage::set_insurance_fund(e, &nondet_address(e));
    storage::set_min_collateral_value_cents(e, 0);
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

/// **An obligation with no borrows or deposits and zero or one open request is refused with
/// `BadDebtCoverageCriterionIsNotMet` and keeps its request count**: the open-request gate never answers first,
/// so a caller reading the error code cannot confuse the two refusals.
#[rule]
pub fn a_cover_refused_for_a_missing_borrow_never_names_the_open_request() {
    let e = Env::default();
    storage::set_insurance_fund(&e, &nondet_address(&e));
    storage::set_min_collateral_value_cents(&e, 0);
    storage::set_bad_debt_lock_d(&e, 0);

    let has_request: bool = nondet();
    let mut obligation = Obligation::new(&e);
    if has_request {
        obligation.insurance_fund_requests_ids.set((nondet_address(&e), 0u64), nondet());
    }
    let key = ObligationKey::new(nondet_address(&e));
    obligation.set(&e, &key);
    let filed = obligation.insurance_fund_requests_ids.len();

    let outcome = process_issue_cover_bad_debt(&e, key.clone());

    cvlr_assert!(outcome == Err(MCError::BadDebtCoverageCriterionIsNotMet));
    cvlr_assert!(Obligation::try_get(&e, &key).unwrap().insurance_fund_requests_ids.len() == filed);
}

/// **The processor refuses with `ObligationContainsOpenCoverBadDebtRequests` exactly when a request stands, unless the
/// floor's oracle read first refuses with `OracleDecimalsUnsupported`**, on `seeded_coverable_borrower` given zero or
/// one open request. Crosses the modeled oracle `decimals()` read, which the collateral criterion makes even on an
/// obligation holding no deposits, so only the `_over_steps` rerun, which reads the feed's decimals, can see that
/// refusal.
#[rule]
pub fn the_open_request_gate_answers_only_for_the_request_map() {
    let e = Env::default();
    let (key, address, _, _) = seeded_coverable_borrower(&e);

    let has_request: bool = nondet();
    if has_request {
        let mut obligation = Obligation::try_get(&e, &key).unwrap();
        obligation.insurance_fund_requests_ids.set((address, 0u64), nondet());
        obligation.set(&e, &key);
    }

    let outcome = process_issue_cover_bad_debt(&e, key);

    cvlr_assert!(
        outcome == Err(MCError::OracleDecimalsUnsupported)
            || (outcome == Err(MCError::ObligationContainsOpenCoverBadDebtRequests)) == has_request
    );
}

/// Part 1 of 2 of `the_open_request_gate_answers_only_for_the_request_map`: with a request standing, the
/// processor refuses with `ObligationContainsOpenCoverBadDebtRequests`. Crosses the modeled oracle `decimals()`
/// read.
#[rule]
pub fn the_open_request_gate_refuses_a_borrower_with_a_request() {
    let e = Env::default();
    let (key, address, _, _) = seeded_coverable_borrower(&e);

    let mut obligation = Obligation::try_get(&e, &key).unwrap();
    obligation.insurance_fund_requests_ids.set((address, 0u64), nondet());
    obligation.set(&e, &key);

    let outcome = process_issue_cover_bad_debt(&e, key);

    cvlr_assert!(outcome == Err(MCError::ObligationContainsOpenCoverBadDebtRequests));
}

/// Part 2 of 2: with no request, the processor never refuses with that error. The two parts imply the original
/// at each value of `has_request`. Crosses the modeled oracle `decimals()` read.
#[rule]
pub fn the_open_request_gate_passes_a_borrower_without_a_request() {
    let e = Env::default();
    let (key, _, _, _) = seeded_coverable_borrower(&e);

    let outcome = process_issue_cover_bad_debt(&e, key);

    cvlr_assert!(outcome != Err(MCError::ObligationContainsOpenCoverBadDebtRequests));
}

/// **A recorded cover writes off nothing**, on `seeded_coverable_borrower`: the pool's borrowed, debt-share, cash,
/// supply-share and collateral totals and the borrower's debt shares stay; the request count rises by one, and the
/// pool lock and the one filed request both carry the deadline now plus the lock duration. Scoped to `Recorded` by
/// planning the fund's answer. Crosses the modeled oracle `decimals()` read.
#[rule]
pub fn a_recorded_cover_writes_off_nothing_and_only_shuts_the_pool() {
    let e = Env::default();
    let (key, address, d_tokens, duration) = seeded_coverable_borrower(&e);
    plan_a_recorded_cover(&e);
    let before = Pool::try_get(&e, &address).unwrap();

    cvlr_assume!(process_issue_cover_bad_debt(&e, key.clone()).is_ok());

    let after = Pool::try_get(&e, &address).unwrap();
    cvlr_assert!(
        Some(after.bad_debt_request_count) == before.bad_debt_request_count.checked_add(1)
    );

    cvlr_assert!(after.total_borrowed == before.total_borrowed);
    cvlr_assert!(after.total_d_tokens == before.total_d_tokens);
    cvlr_assert!(after.total_available == before.total_available);
    cvlr_assert!(after.total_j_tokens == before.total_j_tokens);
    cvlr_assert!(after.total_collateral == before.total_collateral);
    cvlr_assert!(Some(after.bad_debt_lock_d) == e.ledger().timestamp().checked_add(duration));

    let obligation = Obligation::try_get(&e, &key).unwrap();
    cvlr_assert!(obligation.borrows.get(address).unwrap().d_tokens == d_tokens);
    cvlr_assert!(obligation.insurance_fund_requests_ids.len() == 1);
    // Read through the iterator: the prover cannot ground the quantifier behind `map_values`, so
    // `values().get(0)` reads as any value; with the one entry asserted above the two agree.
    cvlr_assert!(
        obligation.insurance_fund_requests_ids.iter().next().map(|(_, deadline)| deadline)
            == Some(after.bad_debt_lock_d)
    );
}

/// **A recorded cover locks the pool's exit and leaves its supply and supply shares as they were**, on
/// `seeded_coverable_borrower`: filing socializes no loss; settlement does (`a_settlement_never_raises_the_pool_debt`,
/// `a_settled_cover_never_credits_more_than_the_debt`). Crosses the modeled oracle `decimals()` read.
#[rule]
pub fn an_issued_cover_shuts_the_pool_without_repricing_a_share() {
    let e = Env::default();
    let (key, address, _, _) = seeded_coverable_borrower(&e);
    plan_a_recorded_cover(&e);
    let before = Pool::try_get(&e, &address).unwrap();
    let supply_before = before.total_supply().unwrap();

    cvlr_assume!(process_issue_cover_bad_debt(&e, key).is_ok());

    let after = Pool::try_get(&e, &address).unwrap();

    cvlr_assert!(after.total_supply().unwrap() == supply_before);
    cvlr_assert!(after.total_j_tokens == before.total_j_tokens);
    cvlr_assert!(after.require_bad_debt_unlocked(&e) == Err(MCError::PoolBadDebtLocked));
}

/// Reachability: an obligation with an open request and no borrow or deposit is refused with
/// `BadDebtCoverageCriterionIsNotMet` and keeps the request, so the request side of
/// `a_cover_refused_for_a_missing_borrow_never_names_the_open_request`, where the two refusals could be confused, is
/// not vacuous.
#[rule]
pub fn a_cover_refused_for_a_missing_borrow_is_reachable() {
    let e = Env::default();
    storage::set_insurance_fund(&e, &nondet_address(&e));
    storage::set_min_collateral_value_cents(&e, 0);
    storage::set_bad_debt_lock_d(&e, 0);

    let mut obligation = Obligation::new(&e);
    obligation.insurance_fund_requests_ids.set((nondet_address(&e), 0u64), nondet());
    let key = ObligationKey::new(nondet_address(&e));
    obligation.set(&e, &key);

    cvlr_satisfy!(
        process_issue_cover_bad_debt(&e, key.clone())
            == Err(MCError::BadDebtCoverageCriterionIsNotMet)
            && !Obligation::try_get(&e, &key).unwrap().insurance_fund_requests_ids.is_empty()
    );
}

/// **The accrual pass answers before the cover criteria**: an obligation with a deposit in a missing pool, no
/// debt and an open request, so failing two criteria, is refused with `PoolDoesNotExist`.
#[rule]
pub fn the_accrual_pass_answers_before_any_cover_criterion() {
    let e = Env::default();
    storage::set_insurance_fund(&e, &nondet_address(&e));
    storage::set_min_collateral_value_cents(&e, 0);
    storage::set_bad_debt_lock_d(&e, 0);

    let ghost = nondet_address(&e);
    cvlr_assume!(storage::get_pool(&e, &ghost).is_none());

    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(ghost, DepositPosition::default());
    obligation.insurance_fund_requests_ids.set((nondet_address(&e), 0u64), nondet());
    obligation.positions_count = 1;
    let key = ObligationKey::new(nondet_address(&e));
    obligation.set(&e, &key);

    cvlr_assert!(process_issue_cover_bad_debt(&e, key) == Err(MCError::PoolDoesNotExist));
}
