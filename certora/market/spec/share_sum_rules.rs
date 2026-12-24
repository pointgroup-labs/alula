//! The share sums' inductive step for deposit, collateral addition and removal, borrow, repayment, cover and a
//! borrower's withdrawal, on the `certora-modular` build: what an operation moves on the obligation it names (supply
//! shares, plain collateral, debt shares), the pool's totals move by exactly as much. The processors run as code
//! over the build's summaries, on `recorded_pool`s, the cover on `seeded_dust_borrower`'s; `exit_rules.rs` states a
//! debt-free depositor's withdrawal.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use insurance_fund_interface::InsuranceFundClient;
use soroban_sdk::{Address, Env, Vec};

use crate::{
    certora_spec::{
        dust_cover_rules::seeded_dust_borrower,
        external::plan_a_recorded_cover,
        modular_cover::{cover_steps, reset_cover_steps},
        modular_liquidation::{
            self, CACHED_PRICES, COVER_STEP, CRITERION, DEBT_WORTH, DECIMALS_MODEL,
        },
        modular_money::sane,
        processor_steps::{
            ACCRUE_FRESH, ACCRUE_ONE, ACCRUE_TWO, BASIS, J_CEIL, J_WORTH_CEIL, J_WORTH_FLOOR, arm,
        },
        shares::quotient,
        spec_helpers::nondet_address,
        steps::{any_stored_pool, clear_health_notes, health_notes, reset},
    },
    obligation::{
        BorrowPosition, DepositPosition, Obligation, ObligationKey,
        compute_min_collateral_threshold_scaled,
    },
    oracle::{self, Prices},
    pool::Pool,
    processors::{
        issue_cover_borrow_unsummarized, process_add_collateral, process_borrow, process_deposit,
        process_issue_cover_bad_debt, process_remove_collateral, process_repay, process_withdraw,
    },
    storage::{self, DataKey, MarketStatus},
};

/// A pool any storage could hold, `sane` and with its collateral in `0..=i64::MAX`, recorded for the run at `stamp`.
pub(crate) fn recorded_pool_at(e: &Env, stamp: u64) -> Pool {
    let mut pool = any_stored_pool(e);
    cvlr_assume!(sane(&pool));
    cvlr_assume!(0 <= pool.total_collateral && pool.total_collateral <= i64::MAX as i128);
    pool.last_accrual_timestamp = stamp;
    pool.set(e);
    pool
}

/// The same, stamped with this ledger: its accrual moves nothing.
pub(crate) fn recorded_pool(e: &Env) -> Pool {
    recorded_pool_at(e, e.ledger().timestamp())
}

/// A deposit position the pool can account for: shares and collateral within its totals, its original deposit in
/// `0..=i64::MAX`.
pub(crate) fn any_deposit_position(pool: &Pool) -> DepositPosition {
    let (j_tokens, collateral, originally_deposited): (i128, i128, i128) =
        (nondet(), nondet(), nondet());
    cvlr_assume!(0 <= j_tokens && j_tokens <= pool.total_j_tokens);
    cvlr_assume!(0 <= collateral && collateral <= pool.total_collateral);
    cvlr_assume!(0 <= originally_deposited && originally_deposited <= i64::MAX as i128);
    DepositPosition {
        j_tokens,
        collateral,
        originally_deposited,
        last_scarcity_withdraw_ts: nondet(),
    }
}

/// A debt position the pool can account for: at least one share, within its total, its original borrow in
/// `0..=i64::MAX`.
pub(crate) fn any_borrow_position(pool: &Pool) -> BorrowPosition {
    let (d_tokens, originally_borrowed): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 < d_tokens && d_tokens <= pool.total_d_tokens);
    cvlr_assume!(0 <= originally_borrowed && originally_borrowed <= i64::MAX as i128);
    BorrowPosition { d_tokens, originally_borrowed }
}

/// Stores `obligation` under a fresh key, its position count what it holds.
pub(crate) fn stored(e: &Env, mut obligation: Obligation) -> ObligationKey {
    obligation.positions_count = obligation.deposits.len() + obligation.borrows.len();
    let key = ObligationKey::new(nondet_address(e));
    obligation.set(e, &key);
    key
}

/// The market state the money paths read: active, room for positions.
pub(crate) fn open_market(e: &Env) {
    storage::set_market_status(e, &MarketStatus::Active);
    storage::set_max_positions(e, 10);
}

/// An amount in `1..=i64::MAX`.
pub(crate) fn any_amount() -> i128 {
    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);
    amount
}

pub(crate) fn any_referrer(e: &Env) -> Option<Address> {
    nondet::<bool>().then(|| nondet_address(e))
}

/// What the obligation holds in the pool: supply shares, plain collateral, debt shares; none once removed.
fn holdings(e: &Env, key: &ObligationKey, pool_address: &Address) -> (i128, i128, i128) {
    let Ok(obligation) = Obligation::try_get(e, key) else {
        return (0, 0, 0);
    };
    let (j_tokens, collateral) = obligation
        .deposits
        .get(pool_address.clone())
        .map_or((0, 0), |position| (position.j_tokens, position.collateral));
    let d_tokens = obligation.borrows.get(pool_address.clone()).map_or(0, |b| b.d_tokens);
    (j_tokens, collateral, d_tokens)
}

/// The pool's matching totals.
fn totals(e: &Env, pool_address: &Address) -> (i128, i128, i128) {
    let pool = Pool::try_get(e, pool_address).unwrap();
    (pool.total_j_tokens, pool.total_collateral, pool.total_d_tokens)
}

/// Both sides, read together.
fn sides(e: &Env, key: &ObligationKey, pool_address: &Address) -> [i128; 6] {
    let (j, c, d) = holdings(e, key, pool_address);
    let (tj, tc, td) = totals(e, pool_address);
    [j, c, d, tj, tc, td]
}

/// Whether every holding moved by exactly what its total moved.
fn moved_alike(before: [i128; 6], after: [i128; 6]) -> bool {
    after[0] - before[0] == after[3] - before[3]
        && after[1] - before[1] == after[4] - before[4]
        && after[2] - before[2] == after[5] - before[5]
}

/// A key with no stored obligation, or one holding nothing, or a deposit position in the pool.
pub(crate) fn depositor(e: &Env, pool: &Pool) -> ObligationKey {
    let key = ObligationKey::new(nondet_address(e));
    match nondet::<u8>() {
        0 => {
            cvlr_assume!(!e.storage().persistent().has(&DataKey::Obligation(key.clone())));
            key
        }
        1 => stored(e, Obligation::new(e)),
        _ => {
            let mut obligation = Obligation::new(e);
            obligation.deposits.set(pool.pool_address.clone(), any_deposit_position(pool));
            stored(e, obligation)
        }
    }
}

/// **A deposit moves the depositor's shares one for one with the pool's**, at any fee and an amount up to
/// `i64::MAX`, into a new or the one held position: the supply shares the obligation gains are the shares the pool
/// issues, and its plain collateral and debt shares move as the pool's totals do.
#[rule]
pub fn a_deposit_moves_the_depositors_shares_one_for_one_with_the_pool() {
    reset();
    let e = Env::default();
    open_market(&e);
    let pool = recorded_pool(&e);
    let key = depositor(&e, &pool);
    let before = sides(&e, &key, &pool.pool_address);

    cvlr_assume!(
        process_deposit(
            &e,
            &mut Prices::new(&e),
            &key,
            &pool.pool_address,
            any_amount(),
            &any_referrer(&e)
        )
        .is_ok()
    );

    cvlr_assert!(moved_alike(before, sides(&e, &key, &pool.pool_address)));
}

/// **Added collateral lands on the position one for one with the pool's collateral total**, at any fee and an
/// amount up to `i64::MAX`, into a new or the one held position; its shares move as the pool's share totals do.
#[rule]
pub fn adding_collateral_moves_the_position_one_for_one_with_the_pools_total() {
    reset();
    arm(ACCRUE_ONE | ACCRUE_FRESH);
    let e = Env::default();
    open_market(&e);
    let pool = recorded_pool(&e);
    let key = depositor(&e, &pool);
    let before = sides(&e, &key, &pool.pool_address);

    cvlr_assume!(
        process_add_collateral(
            &e,
            &mut Prices::new(&e),
            &key,
            &pool.pool_address,
            any_amount(),
            &any_referrer(&e)
        )
        .is_ok()
    );

    cvlr_assert!(moved_alike(before, sides(&e, &key, &pool.pool_address)));
}

/// **Removed collateral leaves the position one for one with the pool's collateral total**, at an amount up to
/// `i64::MAX`, with or without one debt elsewhere, whatever the health limit answers, a removed position or
/// obligation included; its shares move as the pool's share totals do.
#[rule]
pub fn removing_collateral_moves_the_position_one_for_one_with_the_pools_total() {
    reset();
    modular_liquidation::arm(CACHED_PRICES);
    arm(ACCRUE_TWO | ACCRUE_FRESH);
    let e = Env::default();
    open_market(&e);
    let pool = recorded_pool(&e);
    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(pool.pool_address.clone(), any_deposit_position(&pool));
    if nondet::<bool>() {
        let debt_pool = recorded_pool(&e);
        cvlr_assume!(debt_pool.pool_address != pool.pool_address);
        obligation.borrows.set(debt_pool.pool_address.clone(), any_borrow_position(&debt_pool));
    }
    let key = stored(&e, obligation);
    let before = sides(&e, &key, &pool.pool_address);

    cvlr_assume!(
        process_remove_collateral(
            &e,
            &mut Prices::new(&e),
            &key,
            &pool.pool_address,
            any_amount(),
            &any_referrer(&e)
        )
        .is_ok()
    );

    cvlr_assert!(moved_alike(before, sides(&e, &key, &pool.pool_address)));
}

/// **A borrow issues its debt shares to the borrower and the pool alike, at the ceiling count**, into a new or a
/// held position at any fee, for a borrower with one deposit elsewhere: both gain `⌈b·D/B⌉` shares for a new debt
/// `b` against `D` shares of `B` debt, `b` itself while no debt share exists; supply shares and collateral move
/// alike too.
#[rule]
pub fn a_borrow_issues_the_ceiling_debt_shares_to_the_borrower_and_the_pool_alike() {
    reset();
    modular_liquidation::arm(CACHED_PRICES);
    arm(ACCRUE_TWO | ACCRUE_FRESH);
    let e = Env::default();
    open_market(&e);
    let collateral_pool = recorded_pool(&e);
    let pool = recorded_pool(&e);
    cvlr_assume!(collateral_pool.pool_address != pool.pool_address);
    let mut obligation = Obligation::new(&e);
    obligation
        .deposits
        .set(collateral_pool.pool_address.clone(), any_deposit_position(&collateral_pool));
    if nondet::<bool>() {
        obligation.borrows.set(pool.pool_address.clone(), any_borrow_position(&pool));
    }
    let key = stored(&e, obligation);
    let before = sides(&e, &key, &pool.pool_address);

    cvlr_assume!(
        process_borrow(
            &e,
            &mut Prices::new(&e),
            &key,
            &pool.pool_address,
            nondet(),
            &any_referrer(&e)
        )
        .is_ok()
    );

    let after = sides(&e, &key, &pool.pool_address);
    cvlr_assert!(moved_alike(before, after));
    let lent = Pool::try_get(&e, &pool.pool_address).unwrap().total_borrowed - pool.total_borrowed;
    let issued = after[5] - before[5];
    cvlr_assert!(if pool.total_d_tokens == 0 {
        issued == lent
    } else {
        pool.total_borrowed > 0
            && quotient(pool.total_d_tokens, lent, pool.total_borrowed, true) == Some(issued)
    });
}

/// **A repayment burns the same debt shares from the borrower and the pool**, partial or whole, at any fee and an
/// amount up to `i64::MAX`, for a borrower holding only this debt; supply shares and collateral move alike too.
#[rule]
pub fn a_repayment_burns_the_same_debt_shares_from_the_borrower_and_the_pool() {
    reset();
    arm(ACCRUE_ONE | ACCRUE_FRESH);
    let e = Env::default();
    open_market(&e);
    let pool = recorded_pool(&e);
    let mut obligation = Obligation::new(&e);
    obligation.borrows.set(pool.pool_address.clone(), any_borrow_position(&pool));
    let key = stored(&e, obligation);
    let before = sides(&e, &key, &pool.pool_address);

    cvlr_assume!(
        process_repay(&e, &key, &pool.pool_address, any_amount(), &any_referrer(&e)).is_ok()
    );

    cvlr_assert!(moved_alike(before, sides(&e, &key, &pool.pool_address)));
}

/// **A successful cover step writes off exactly the debt shares of the position it drops**: over every branch
/// (dust, a filed claim, an immediate payment), the step for `seeded_dust_borrower`'s one borrow takes its shares
/// off the pool's total exactly when it queues the position for removal, and none otherwise; no supply share or
/// collateral total moves. With `a_single_borrow_cover_keeps_exactly_what_its_one_step_left`, the cover's debt side.
#[rule]
pub fn a_cover_step_writes_off_exactly_the_debt_shares_of_the_position_it_drops() {
    cover_step_write_off(nondet(), None);
}

/// The cover step rule's body on one seeding, `priced` or not, its runs limited to a step that queues the
/// position for removal exactly when `drops` says, or all of them for `None`.
fn cover_step_write_off(priced: bool, drops: Option<bool>) {
    reset();
    modular_liquidation::reset_valuations();
    modular_liquidation::arm(DEBT_WORTH | DECIMALS_MODEL | CACHED_PRICES);
    cover_step_write_off_armed(priced, drops);
}

/// The same body over the price, valuation and floor summaries its caller armed after `reset`.
fn cover_step_write_off_armed(priced: bool, drops: Option<bool>) {
    use crate::certora_spec::processor_steps::{OBLIGATION_TWO, POOL_ONE};
    arm(POOL_ONE | OBLIGATION_TWO);
    let e = Env::default();
    let (key, address, d_tokens, _) = seeded_dust_borrower(&e, priced);
    if nondet::<bool>() {
        plan_a_recorded_cover(&e);
    }
    let before = Pool::try_get(&e, &address).unwrap();

    let mut obligation = Obligation::try_get(&e, &key).unwrap();
    let position = obligation.borrows.get(address.clone()).unwrap();
    let mut prices = Prices::new(&e);
    if nondet::<bool>() {
        let _ = oracle::get_asset_price(&e, &mut prices, &before.token_address);
    }
    let client = InsuranceFundClient::new(&e, &storage::get_insurance_fund(&e));
    let mut queued = Vec::new(&e);
    let floor = compute_min_collateral_threshold_scaled(&e);
    cvlr_assume!(floor.is_ok());
    let outcome = issue_cover_borrow_unsummarized(
        &e,
        key,
        &mut obligation,
        &client,
        &mut prices,
        floor.unwrap(),
        address.clone(),
        position,
        &mut queued,
    );
    cvlr_assume!(outcome.is_ok());
    if let Some(drops) = drops {
        cvlr_assume!(queued.is_empty() != drops);
    }

    let after = Pool::try_get(&e, &address).unwrap();
    let written_off = before.total_d_tokens - after.total_d_tokens;
    cvlr_assert!(written_off == if queued.is_empty() { 0 } else { d_tokens });
    cvlr_assert!(after.total_j_tokens == before.total_j_tokens);
    cvlr_assert!(after.total_collateral == before.total_collateral);
}

/// Part 1 of 4 of `a_cover_step_writes_off_exactly_the_debt_shares_of_the_position_it_drops`, split by
/// seeding and by whether the step queues the position: a priced step that drops the position.
#[rule]
pub fn a_priced_cover_step_dropping_the_position_writes_off_exactly_its_debt_shares() {
    cover_step_write_off(true, Some(true));
}

/// Part 2 of 4: a priced step that keeps the position.
#[rule]
pub fn a_priced_cover_step_keeping_the_position_writes_off_none_of_its_debt_shares() {
    cover_step_write_off(true, Some(false));
}

/// Part 3 of 4: an unpriceable step that drops the position, on the code's own price reads, which
/// `CACHED_PRICES` only widens: the silent feed refuses them, so the dust test fails and only the fund's
/// immediate answer drops the position. The dust valuation and the floor are drawn (`CEILINGS`, `FLOOR_DRAWN`).
#[rule]
pub fn an_unpriceable_cover_step_dropping_the_position_writes_off_exactly_its_debt_shares() {
    use crate::certora_spec::{
        modular_ceilings::reset_ceilings,
        modular_liquidation::{CEILINGS, FLOOR_DRAWN},
    };
    reset();
    modular_liquidation::reset_valuations();
    modular_liquidation::arm(DEBT_WORTH | DECIMALS_MODEL | CEILINGS | FLOOR_DRAWN);
    reset_ceilings();
    cover_step_write_off_armed(false, Some(true));
}

/// Part 4 of 4: an unpriceable step that keeps the position.
#[rule]
pub fn an_unpriceable_cover_step_keeping_the_position_writes_off_none_of_its_debt_shares() {
    cover_step_write_off(false, Some(false));
}

/// **A cover retires the written-off deposit's shares and collateral from its pool, one for one**: for a priced
/// `seeded_dust_borrower` given one deposit position in another pool, a successful cover removes that position and
/// the pool's supply-share and collateral totals fall by exactly what it held, debt shares untouched, the plain
/// collateral joining the cash. The borrow side is the cover step's, the criteria are free and the floor drawn
/// (`COVER_STEP`, `CRITERIA_FREE`, `FLOOR_DRAWN`).
#[rule]
pub fn a_cover_retires_the_deposits_shares_and_collateral_from_its_pool_one_for_one() {
    cover_retirement(None, None);
}

/// The cover retirement rule's body, its runs limited to a step that closes the obligation (queues the position
/// and leaves no request) exactly when `closes` says, and to one that queues the position exactly when `drops`
/// says, armed in the step; `None` limits nothing. The holdings before are the position it stores; after, that
/// position must be gone from both maps, so none is decoded.
fn cover_retirement(closes: Option<bool>, drops: Option<bool>) {
    use crate::certora_spec::{
        modular_liquidation::{CRITERIA_FREE, FLOOR_DRAWN, POSITION_DROPPED, POSITION_KEPT},
        processor_steps::{OBLIGATION_TWO, POOL_TWO, RECORDED_READS},
    };
    reset();
    modular_liquidation::reset_valuations();
    let gates = CRITERIA_FREE | FLOOR_DRAWN;
    let case = drops.map_or(0, |drops| if drops { POSITION_DROPPED } else { POSITION_KEPT });
    modular_liquidation::arm(
        COVER_STEP | DECIMALS_MODEL | DEBT_WORTH | CRITERION | CACHED_PRICES | gates | case,
    );
    reset_cover_steps();
    arm(ACCRUE_TWO | ACCRUE_FRESH | POOL_TWO | OBLIGATION_TWO | RECORDED_READS);
    let e = Env::default();
    let (key, debt_address, _, _) = seeded_dust_borrower(&e, true);
    let pool = recorded_pool(&e);
    cvlr_assume!(pool.pool_address != debt_address);
    let mut obligation = Obligation::try_get(&e, &key).unwrap();
    let position = any_deposit_position(&pool);
    obligation.deposits.set(pool.pool_address.clone(), position);
    obligation.positions_count = 2;
    obligation.set(&e, &key);

    cvlr_assume!(process_issue_cover_bad_debt(&e, key.clone()).is_ok());
    if let Some(closes) = closes {
        let step = cover_steps();
        cvlr_assume!((step.queued && step.requests_empty) == closes);
    }

    if let Ok(obligation) = Obligation::try_get(&e, &key) {
        cvlr_assert!(!obligation.deposits.contains_key(pool.pool_address.clone()));
        cvlr_assert!(!obligation.borrows.contains_key(pool.pool_address.clone()));
    }
    let after = Pool::try_get(&e, &pool.pool_address).unwrap();
    cvlr_assert!(after.total_j_tokens == pool.total_j_tokens - position.j_tokens);
    cvlr_assert!(after.total_collateral == pool.total_collateral - position.collateral);
    cvlr_assert!(after.total_d_tokens == pool.total_d_tokens);
    cvlr_assert!(after.total_available - pool.total_available == position.collateral);
}

/// Part 1 of 2 of `a_cover_retires_the_deposits_shares_and_collateral_from_its_pool_one_for_one`, split by
/// whether the step closes the obligation: a cover whose step closes it.
#[rule]
pub fn a_cover_closing_the_obligation_retires_the_deposits_shares_and_collateral_one_for_one() {
    cover_retirement(Some(true), None);
}

/// Part 2 of 2: a cover whose step keeps it.
#[rule]
pub fn a_cover_keeping_the_obligation_retires_the_deposits_shares_and_collateral_one_for_one() {
    cover_retirement(Some(false), None);
}

/// Part 1 of 2 of `a_cover_keeping_the_obligation_retires_the_deposits_shares_and_collateral_one_for_one`, split
/// by whether the step drops the debt position: a step keeping the position (`POSITION_KEPT`),
/// which keeps the obligation whatever requests it leaves.
#[rule]
pub fn a_cover_keeping_the_debt_position_retires_the_deposits_shares_and_collateral_one_for_one() {
    cover_retirement(Some(false), Some(false));
}

/// Part 2 of 2: a step dropping the position (`POSITION_DROPPED`), which keeps the obligation only by leaving a
/// request.
#[rule]
pub fn a_cover_dropping_the_debt_position_with_a_request_left_retires_the_deposits_shares_and_collateral_one_for_one()
 {
    cover_retirement(Some(false), Some(true));
}

/// A borrower's withdrawal from the deposit pool of a position that holds supply shares and owes in a second pool,
/// both stamped with this ledger, the withdrawal's conversions as their steps: what the pool paid out, the
/// position's floor worth and the pool's payable cash before, the health limit the code computed, and whether both
/// sides moved alike.
fn borrowers_withdrawal(amount: i128) -> (i128, i128, i128, Option<i128>, bool) {
    reset();
    modular_liquidation::arm(CACHED_PRICES);
    arm(J_WORTH_FLOOR | J_CEIL | J_WORTH_CEIL | BASIS | ACCRUE_TWO | ACCRUE_FRESH);
    let e = Env::default();
    open_market(&e);
    let pool = recorded_pool(&e);
    let debt_pool = recorded_pool(&e);
    cvlr_assume!(debt_pool.pool_address != pool.pool_address);
    let position = any_deposit_position(&pool);
    cvlr_assume!(position.j_tokens > 0);
    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(pool.pool_address.clone(), position);
    obligation.borrows.set(debt_pool.pool_address.clone(), any_borrow_position(&debt_pool));
    let key = stored(&e, obligation);
    let before = sides(&e, &key, &pool.pool_address);
    // The worth step answers an equal question alike, so this is the worth the withdrawal reads.
    let worth = pool.compute_tokens_from_j_tokens_floor(&e, position.j_tokens).unwrap();
    let payable = pool.payable_available(&e).unwrap();
    clear_health_notes();

    cvlr_assume!(
        process_withdraw(
            &e,
            &mut Prices::new(&e),
            &key,
            &pool.pool_address,
            amount,
            &any_referrer(&e)
        )
        .is_ok()
    );

    let paid =
        pool.total_available - Pool::try_get(&e, &pool.pool_address).unwrap().total_available;
    let alike = moved_alike(before, sides(&e, &key, &pool.pool_address));
    (paid, worth, payable, health_notes().2, alike)
}

/// **A borrower's withdrawal stays within its position and its health limit**, at an amount up to `i64::MAX`
/// (`borrowers_withdrawal`): the pool pays out no more than the position's floor worth and no more than the health
/// limit the code computed for it, and the withdrawer's holdings move as the pool's totals do.
#[rule]
pub fn a_borrowers_withdrawal_stays_within_its_position_and_health_limit() {
    let (paid, worth, _, limit, alike) = borrowers_withdrawal(any_amount());
    cvlr_assert!(paid <= worth);
    cvlr_assert!(limit.is_some_and(|limit| paid <= limit));
    cvlr_assert!(alike);
}

/// **The same at `i128::MAX`**, the withdraw-all form: no more than the position's floor worth, the health
/// limit and the pool's payable cash.
#[rule]
pub fn a_borrowers_full_withdrawal_stays_within_its_position_health_limit_and_cash() {
    let (paid, worth, payable, limit, alike) = borrowers_withdrawal(i128::MAX);
    cvlr_assert!(paid <= worth);
    cvlr_assert!(limit.is_some_and(|limit| paid <= limit));
    cvlr_assert!(paid <= payable);
    cvlr_assert!(alike);
}
