//! The risk limits: the position cap, the supply cap, one side per pool, the utilization cap, and the withdrawal
//! scarcity brake and its cooldown.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::{Address, Env};

use crate::{
    certora_spec::entry_rules::totals_are,
    constants::{BPS_FACTOR, MAX_RESERVES},
    error::MCError,
    obligation::{BorrowPosition, DepositPosition, Obligation, ObligationKey},
    pool::Pool,
    processors::{process_add_collateral, process_deposit, process_withdraw},
    request::RequestTransfers,
    spec_helpers::{nondet_address, nondet_pool},
    storage::{self, MarketStatus},
};

/// Whether the operation refused with exactly this error.
fn refused_with(outcome: Result<RequestTransfers<'_>, MCError>, want: MCError) -> bool {
    match outcome {
        Err(error) => error == want,
        Ok(_) => false,
    }
}

/// A stored pool with no flash reservation, whose token address is its own, whose accrual is a no-op, and whose
/// share and collateral totals lie in `0..=i64::MAX`, as `nondet_pool` bounds its cash and debt.
fn seeded_pool(e: &Env) -> Pool {
    let pool = drawn_pool(e);
    storage::set_flash_reserved(e, &pool.pool_address, 0);
    storage::set_pool(e, &pool.pool_address, &pool);
    pool
}

/// The draws and bounds of `seeded_pool`, before it writes anything.
fn drawn_pool(e: &Env) -> Pool {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.last_accrual_timestamp = e.ledger().timestamp();
    cvlr_assume!(pool.total_j_tokens >= 0 && pool.total_j_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.total_d_tokens >= 0 && pool.total_d_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.total_collateral >= 0 && pool.total_collateral <= i64::MAX as i128);
    pool
}

/// A market that admits deposits and reads a seeded position cap; every other key keeps the arbitrary initial
/// storage.
fn seeded_market(e: &Env, max_positions: u32) {
    storage::set_market_status(e, &MarketStatus::Active);
    storage::set_max_positions(e, max_positions);
}

/// An amount in `1..=i64::MAX`.
fn nondet_amount() -> i128 {
    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);
    amount
}

/// A position count inside the range the market config accepts, so the rules are about a cap
/// governance can actually set.
fn nondet_max_positions() -> u32 {
    let max_positions: u32 = nondet();
    cvlr_assume!(2 <= max_positions && max_positions <= MAX_RESERVES);
    max_positions
}

/// **Opening a deposit or a borrow position is refused with `TooManyPositions` exactly when the count is at or
/// past the cap; a refusal leaves the count, an opening adds one.** Both constructors move the counter alike, at
/// any count and any cap governance can set.
#[rule]
pub fn the_position_cap_counts_a_pool_and_a_side_once() {
    let e = Env::default();
    let max_positions = nondet_max_positions();
    seeded_market(&e, max_positions);

    let mut obligation = Obligation::new(&e);
    obligation.positions_count = nondet();
    let before = obligation.positions_count;

    let mut deposit_side = obligation.clone();
    let opened_deposit = deposit_side.try_create_deposit_position(&e);
    let mut borrow_side = obligation.clone();
    let opened_borrow = borrow_side.try_create_borrow_position(&e);

    cvlr_assert!(
        refused_with_error(&opened_deposit, MCError::TooManyPositions) == (before >= max_positions)
    );
    cvlr_assert!(
        refused_with_error(&opened_borrow, MCError::TooManyPositions) == (before >= max_positions)
    );
    cvlr_assert!(
        deposit_side.positions_count == if before >= max_positions { before } else { before + 1 }
    );
    cvlr_assert!(deposit_side.positions_count == borrow_side.positions_count);
}

fn refused_with_error<T>(outcome: &Result<T, MCError>, want: MCError) -> bool {
    match outcome {
        Err(error) => *error == want,
        Ok(_) => false,
    }
}

/// **At its position cap, an obligation's deposit into the pool it holds is never refused for the cap, and one
/// into another pool always is.** One held position, empty; both deposits run `Obligation::deposit` on clones.
#[rule]
pub fn a_position_the_obligation_already_holds_costs_no_slot() {
    let e = Env::default();
    let max_positions = nondet_max_positions();
    seeded_market(&e, max_positions);
    let pool = seeded_pool(&e);

    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(pool.pool_address.clone(), DepositPosition::default());
    obligation.positions_count = max_positions;

    let amount = nondet_amount();
    let held = obligation.clone().deposit(&e, &pool, amount, &None);
    let fresh_pool = seeded_pool(&e);
    cvlr_assume!(fresh_pool.pool_address != pool.pool_address);
    let fresh = obligation.clone().deposit(&e, &fresh_pool, amount, &None);

    cvlr_assert!(!refused_with_error(&held, MCError::TooManyPositions));
    cvlr_assert!(refused_with_error(&fresh, MCError::TooManyPositions));
}

/// An obligation at the position cap holding a position in a seeded pool, seeded as in
/// `a_position_the_obligation_already_holds_costs_no_slot`. That rule's two deposits work on clones and write
/// no storage, so the two rules below, one deposit each, together state at least it.
fn obligation_at_the_cap(e: &Env) -> (Obligation, Pool) {
    let max_positions = nondet_max_positions();
    seeded_market(e, max_positions);
    let pool = seeded_pool(e);

    let mut obligation = Obligation::new(e);
    obligation.deposits.set(pool.pool_address.clone(), DepositPosition::default());
    obligation.positions_count = max_positions;
    (obligation, pool)
}

/// **At its position cap, a deposit into the pool the obligation holds is never refused for the cap**: Part 1 of
/// 2 of `a_position_the_obligation_already_holds_costs_no_slot`.
#[rule]
pub fn a_deposit_topping_up_a_held_pool_is_never_refused_for_the_cap() {
    let e = Env::default();
    let (mut obligation, pool) = obligation_at_the_cap(&e);
    let held = obligation.deposit(&e, &pool, nondet_amount(), &None);
    cvlr_assert!(!refused_with_error(&held, MCError::TooManyPositions));
}

/// **A deposit into a pool the obligation does not hold is refused at the position cap**: Part 2 of 2.
#[rule]
pub fn a_deposit_into_a_fresh_pool_at_the_cap_is_refused() {
    let e = Env::default();
    let (mut obligation, pool) = obligation_at_the_cap(&e);
    let fresh_pool = seeded_pool(&e);
    cvlr_assume!(fresh_pool.pool_address != pool.pool_address);
    let fresh = obligation.deposit(&e, &fresh_pool, nondet_amount(), &None);
    cvlr_assert!(refused_with_error(&fresh, MCError::TooManyPositions));
}

/// A stored `nondet_pool` with no flash reservation, whose token address is its own and whose accrual is a no-op,
/// with any non-negative deposit cap, no deposit fee and its supply-share and collateral totals in `0..=i64::MAX`, in
/// an active market capped at `MAX_RESERVES` positions.
fn seeded_capped_pool(e: &Env) -> Pool {
    seeded_market(e, MAX_RESERVES);
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.last_accrual_timestamp = e.ledger().timestamp();
    pool.config.health_config.supply_limit = nondet();
    pool.config.fee_config.deposit_fee_bps = 0;
    cvlr_assume!(pool.config.health_config.supply_limit >= 0);
    cvlr_assume!(pool.total_j_tokens >= 0 && pool.total_j_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.total_collateral >= 0 && pool.total_collateral <= i64::MAX as i128);
    storage::set_flash_reserved(e, &pool.pool_address, 0);
    storage::set_pool(e, &pool.pool_address, &pool);
    pool
}

/// **The deposit cap is read before the deposit is credited, and it counts the supply base and the pool's plain
/// collateral rather than the raw liquidity field.** A zero cap means unlimited, and the boundary is inclusive: a
/// deposit taking the two exactly to the cap is admitted. It counts the amount gross of the deposit fee, drawn here
/// below 100 %. On a pool with every flag set and no bad-debt lock.
#[rule]
pub fn the_supply_cap_counts_the_deposit_before_it_is_credited() {
    let e = Env::default();
    let mut pool = seeded_capped_pool(&e);
    pool.config.fee_config.deposit_fee_bps = nondet();
    cvlr_assume!(pool.config.fee_config.deposit_fee_bps < BPS_FACTOR as u32);
    storage::set_pool(&e, &pool.pool_address, &pool);
    let limit = pool.config.health_config.supply_limit;
    let held = pool.total_supply().unwrap() + pool.total_collateral;
    let amount = nondet_amount();

    let outcome = process_deposit(
        &e,
        &mut crate::oracle::Prices::new(&e),
        &ObligationKey::new(nondet_address(&e)),
        &pool.pool_address,
        amount,
        &None,
    );

    cvlr_assert!(
        refused_with(outcome, MCError::PoolSupplyLimitExceeded)
            == (limit != 0 && held + amount > limit)
    );
}

/// The deposit of `the_supply_cap_counts_the_deposit_before_it_is_credited`, seeded and drawn alike: its
/// cap, the supply and collateral it is counted against, its amount, and whether the cap refused it. The three rules
/// below split that rule by case — no cap, past the cap, on or under it — and together state exactly it.
fn capped_deposit(e: &Env) -> (i128, i128, i128, bool) {
    let mut pool = seeded_capped_pool(e);
    pool.config.fee_config.deposit_fee_bps = nondet();
    cvlr_assume!(pool.config.fee_config.deposit_fee_bps < BPS_FACTOR as u32);
    storage::set_pool(e, &pool.pool_address, &pool);
    let limit = pool.config.health_config.supply_limit;
    let held = pool.total_supply().unwrap() + pool.total_collateral;
    let amount = nondet_amount();

    let outcome = process_deposit(
        e,
        &mut crate::oracle::Prices::new(e),
        &ObligationKey::new(nondet_address(e)),
        &pool.pool_address,
        amount,
        &None,
    );

    (limit, held, amount, refused_with(outcome, MCError::PoolSupplyLimitExceeded))
}

/// **A zero cap is no cap**: the cap never refuses a deposit into a pool whose `supply_limit` is zero. Part 1 of 3
/// of `the_supply_cap_counts_the_deposit_before_it_is_credited`.
#[rule]
pub fn a_pool_without_a_supply_cap_never_refuses_a_deposit_for_it() {
    let e = Env::default();
    let (limit, _, _, refused) = capped_deposit(&e);
    cvlr_assume!(limit == 0);
    cvlr_assert!(!refused);
}

/// **A deposit that would take the supply and collateral past a cap is refused by it**, counted before it is
/// credited: Part 2 of 3.
#[rule]
pub fn a_deposit_past_the_supply_cap_is_refused_by_it() {
    let e = Env::default();
    let (limit, held, amount, refused) = capped_deposit(&e);
    cvlr_assume!(limit != 0 && held + amount > limit);
    cvlr_assert!(refused);
}

/// **A deposit landing on or under the cap is never refused by it**: the boundary is inclusive. Part 3 of 3.
#[rule]
pub fn a_deposit_landing_on_or_under_the_supply_cap_is_not_refused_by_it() {
    let e = Env::default();
    let (limit, held, amount, refused) = capped_deposit(&e);
    cvlr_assume!(limit != 0 && held + amount <= limit);
    cvlr_assert!(!refused);
}

/// **Adding collateral is refused for the supply cap exactly when the pool's supply, its plain collateral and the
/// amount together exceed a nonzero cap**, as a deposit is: a zero cap is no cap, and collateral landing exactly on
/// the cap is admitted. For a fresh obligation on a `seeded_capped_pool`.
#[rule]
pub fn the_supply_cap_binds_deposits_and_collateral() {
    let e = Env::default();
    let pool = seeded_capped_pool(&e);
    let limit = pool.config.health_config.supply_limit;
    let held = pool.total_supply().unwrap() + pool.total_collateral;
    let key = ObligationKey::new(nondet_address(&e));
    Obligation::new(&e).set(&e, &key);
    let amount = nondet_amount();

    let outcome = process_add_collateral(
        &e,
        &mut crate::oracle::Prices::new(&e),
        &key,
        &pool.pool_address,
        amount,
        &None,
    );

    cvlr_assert!(
        refused_with(outcome, MCError::PoolSupplyLimitExceeded)
            == (limit != 0 && held + amount > limit)
    );
}

/// `seeded_pool` with any utilization limit in `0..=10 000` bps rather than the shipped 9000.
fn seeded_utilization_capped_pool(e: &Env) -> Pool {
    let mut pool = seeded_pool(e);
    pool.config.health_config.utilization_ratio_limit_bps = nondet();
    cvlr_assume!(
        0 <= pool.config.health_config.utilization_ratio_limit_bps
            && pool.config.health_config.utilization_ratio_limit_bps <= BPS_FACTOR
    );
    storage::set_pool(e, &pool.pool_address, &pool);
    pool
}

/// **The utilization cap refuses exactly the borrows beyond its headroom, which is zero above the limit and never
/// exceeds the idle liquidity**, on a `seeded_utilization_capped_pool`. Accrual alone can lift utilization past the
/// limit; the headroom is then zero, not negative.
#[rule]
pub fn the_utilization_cap_is_the_headroom_to_the_limit_and_shuts_above_it() {
    let e = Env::default();
    let pool = seeded_utilization_capped_pool(&e);
    let limit = pool.config.health_config.utilization_ratio_limit_bps;

    let utilization = pool.compute_utilization_ratio_bps().unwrap();
    let headroom = pool.compute_available_utilization_ratio_capped_borrow(&e).unwrap();
    let amount = nondet_amount();

    cvlr_assert!(pool.require_borrow_preserves_ur_cap(&e, amount).is_err() == (amount > headroom));
    cvlr_assert!(utilization <= limit || headroom == 0);
    // The headroom never exceeds what the pool holds idle, so admitting it cannot strand the debt.
    cvlr_assert!(headroom <= pool.total_available().unwrap());
}

/// The draws and bounds of `seeded_utilization_capped_pool`, before it writes anything.
fn unstored_utilization_capped_pool(e: &Env) -> Pool {
    let mut pool = drawn_pool(e);
    pool.config.health_config.utilization_ratio_limit_bps = nondet();
    cvlr_assume!(
        0 <= pool.config.health_config.utilization_ratio_limit_bps
            && pool.config.health_config.utilization_ratio_limit_bps <= BPS_FACTOR
    );
    pool
}

/// The pool of `the_utilization_cap_is_the_headroom_to_the_limit_and_shuts_above_it`, drawn alike, with its
/// limit, utilization and headroom. The three rules below split that rule by assertion; the last two skip its
/// gate call, which can only cut paths, and the last assumes the bounds of `quotient_bounded`, each proved below,
/// so together they state at least it. The pool stays unstored: nothing the rule computes reads storage, so its
/// writes decide nothing here.
fn utilization_capped(e: &Env) -> (Pool, i128, i128, i128) {
    let pool = unstored_utilization_capped_pool(e);
    let limit = pool.config.health_config.utilization_ratio_limit_bps;
    let utilization = pool.compute_utilization_ratio_bps().unwrap();
    let headroom = pool.compute_available_utilization_ratio_capped_borrow(e).unwrap();
    (pool, limit, utilization, headroom)
}

/// **The utilization cap refuses a borrow exactly beyond the headroom**: Part 1 of 3 of
/// `the_utilization_cap_is_the_headroom_to_the_limit_and_shuts_above_it`.
#[rule]
pub fn the_utilization_cap_refuses_a_borrow_exactly_beyond_its_headroom() {
    let e = Env::default();
    let (pool, _, _, headroom) = utilization_capped(&e);
    let amount = nondet_amount();
    cvlr_assert!(pool.require_borrow_preserves_ur_cap(&e, amount).is_err() == (amount > headroom));
}

/// **Above its limit the cap shuts completely**: the headroom is zero, not negative. Part 2 of 3.
#[rule]
pub fn the_utilization_cap_shuts_above_its_limit() {
    let e = Env::default();
    let (_, limit, utilization, headroom) = utilization_capped(&e);
    cvlr_assert!(utilization <= limit || headroom == 0);
}

/// **The headroom never exceeds what the pool holds idle**, on the pool of `quotient_bounded`: Part 3 of 3.
#[rule]
pub fn the_utilization_headroom_never_exceeds_the_idle_liquidity() {
    let e = Env::default();
    let (pool, _, _, headroom, ..) = quotient_bounded(&e);
    cvlr_assert!(headroom <= pool.total_available().unwrap());
}

/// **A borrow the utilization cap admits leaves utilization at or under the limit**, the borrow applied to the
/// pool's cash and debt totals alone.
#[rule]
pub fn a_borrow_the_utilization_cap_admits_lands_at_or_under_the_limit() {
    let e = Env::default();
    let mut pool = seeded_utilization_capped_pool(&e);
    let limit = pool.config.health_config.utilization_ratio_limit_bps;

    let amount = nondet_amount();
    cvlr_assume!(pool.require_borrow_preserves_ur_cap(&e, amount).is_ok());

    pool.adjust_total_borrowed(&e, amount).unwrap();
    pool.adjust_total_available(&e, -amount).unwrap();

    cvlr_assert!(pool.compute_utilization_ratio_bps().unwrap() <= limit);
}

/// `a_borrow_the_utilization_cap_admits_lands_at_or_under_the_limit` with its pool drawn alike but not stored:
/// of what that rule writes, its path reads only the flash reservation (`adjust_total_available`), kept here.
#[rule]
pub fn a_borrow_the_utilization_cap_admits_lands_at_or_under_the_limit_on_an_unstored_pool() {
    let e = Env::default();
    let mut pool = unstored_utilization_capped_pool(&e);
    storage::set_flash_reserved(&e, &pool.pool_address, 0);
    let limit = pool.config.health_config.utilization_ratio_limit_bps;

    let amount = nondet_amount();
    cvlr_assume!(pool.require_borrow_preserves_ur_cap(&e, amount).is_ok());

    pool.adjust_total_borrowed(&e, amount).unwrap();
    pool.adjust_total_available(&e, -amount).unwrap();

    cvlr_assert!(pool.compute_utilization_ratio_bps().unwrap() <= limit);
}

/// **A deposit is refused with `BorrowPositionForAssetExists` exactly when the obligation holds a borrow position
/// in that pool.** One empty borrow position, in that pool or another, on a `seeded_capped_pool` with no supply cap
/// and its price pinned in `1..=i64::MAX`, which the pricing gate of a deposit beside a borrow elsewhere reads.
#[rule]
pub fn a_pool_that_already_lends_to_an_obligation_refuses_its_deposits() {
    let e = Env::default();
    let mut pool = seeded_capped_pool(&e);
    pool.config.health_config.supply_limit = 0;
    storage::set_pool(&e, &pool.pool_address, &pool);
    let price: i128 = nondet();
    cvlr_assume!(0 < price && price <= i64::MAX as i128);
    crate::certora_spec::external::pin_price(&e, &pool.token_address, price);

    let borrows_here: i128 = nondet();
    let key = ObligationKey::new(nondet_address(&e));
    let mut obligation = Obligation::new(&e);
    let debt_pool = if borrows_here == 0 { nondet_address(&e) } else { pool.pool_address.clone() };
    cvlr_assume!(borrows_here != 0 || debt_pool != pool.pool_address);
    obligation.borrows.set(debt_pool, BorrowPosition { d_tokens: 0, originally_borrowed: 0 });
    obligation.positions_count = 1;
    obligation.set(&e, &key);

    let amount = nondet_amount();
    let outcome = process_deposit(
        &e,
        &mut crate::oracle::Prices::new(&e),
        &key,
        &pool.pool_address,
        amount,
        &None,
    );

    cvlr_assert!(
        refused_with(outcome, MCError::BorrowPositionForAssetExists) == (borrows_here != 0)
    );
}

/// `seeded_pool` with any utilization and scarcity limits in `0..=10 000` bps, a cooldown of at most a day, no
/// withdrawal fee and a positive supply.
fn seeded_scarcity_pool(e: &Env) -> Pool {
    let mut pool = seeded_pool(e);
    let health = &mut pool.config.health_config;
    health.utilization_ratio_limit_bps = nondet();
    health.withdraw_scarcity_limit_bps = nondet();
    health.withdraw_scarcity_cooldown_s = nondet();
    cvlr_assume!(
        0 <= health.utilization_ratio_limit_bps && health.utilization_ratio_limit_bps <= BPS_FACTOR
    );
    cvlr_assume!(
        0 <= health.withdraw_scarcity_limit_bps && health.withdraw_scarcity_limit_bps <= BPS_FACTOR
    );
    cvlr_assume!(health.withdraw_scarcity_cooldown_s <= 24 * 60 * 60);
    pool.config.fee_config.withdraw_fee_bps = 0;
    cvlr_assume!(pool.total_supply().unwrap() > 0);
    storage::set_pool(e, &pool.pool_address, &pool);
    pool
}

/// A lender holding some of the pool's supply shares and nothing else, so `borrow_exists()` is false and the
/// withdrawal reads no price.
fn seeded_lender(e: &Env, pool: &Pool, last_scarcity_withdraw_ts: u64) -> (ObligationKey, i128) {
    let j_tokens: i128 = nondet();
    cvlr_assume!(0 < j_tokens && j_tokens <= pool.total_j_tokens);

    let key = ObligationKey::new(nondet_address(e));
    let mut obligation = Obligation::new(e);
    obligation.deposits.set(
        pool.pool_address.clone(),
        DepositPosition {
            j_tokens,
            collateral: 0,
            originally_deposited: 0,
            last_scarcity_withdraw_ts,
        },
    );
    obligation.positions_count = 1;
    obligation.set(e, &key);
    (key, j_tokens)
}

/// The withdrawal the brake sees: an amount in `1..=i64::MAX` capped to the position and to what the pool can pay,
/// so every gate that runs ahead of the brake has already been passed.
fn nondet_unshadowed_withdrawal(e: &Env, pool: &Pool, j_tokens: i128) -> i128 {
    let amount = nondet_amount();
    cvlr_assume!(amount <= pool.compute_tokens_from_j_tokens_floor(e, j_tokens).unwrap());
    cvlr_assume!(amount <= pool.payable_available(e).unwrap());
    amount
}

/// The withdrawal the pool treats as free: everything up to the point where utilization would touch the limit, and
/// zero once utilization is past the limit or the limit is zero. Unlike the contract's, it is not floored: it is
/// negative when the supply sits under the debt at a 100 % limit.
pub(crate) fn safe_headroom(pool: &Pool) -> i128 {
    let limit = pool.config.health_config.utilization_ratio_limit_bps;
    let supply = pool.total_supply().unwrap();
    if pool.compute_utilization_ratio_bps().unwrap() <= limit && limit > 0 {
        supply - pool.total_borrowed.fixed_div_ceil(limit, BPS_FACTOR).unwrap()
    } else {
        0
    }
}

/// The most the brake lets out: the free headroom plus a share of the liquidity that would be left
/// standing at the limit.
pub(crate) fn max_braked_withdrawal(pool: &Pool) -> i128 {
    max_braked_withdrawal_from(pool, safe_headroom(pool))
}

/// `max_braked_withdrawal` at the free headroom `safe_headroom(pool)` already evaluated.
pub(crate) fn max_braked_withdrawal_from(pool: &Pool, headroom: i128) -> i128 {
    let at_threshold = pool.total_supply().unwrap() - headroom - pool.total_borrowed;
    headroom
        + at_threshold
            .fixed_mul_floor(pool.config.health_config.withdraw_scarcity_limit_bps, BPS_FACTOR)
            .unwrap()
}

/// Whether this withdrawal leaves the pool above its utilization limit.
pub(crate) fn tips_the_pool_over(pool: &Pool, amount: i128) -> bool {
    let remaining = pool.total_supply().unwrap() - amount;
    let utilization = if remaining == 0 {
        0
    } else {
        pool.total_borrowed.fixed_div_ceil(remaining, BPS_FACTOR).unwrap()
    };
    utilization > pool.config.health_config.utilization_ratio_limit_bps
}

/// **The scarcity brake refuses (`WithdrawScarcityOverLimit`) exactly a withdrawal that leaves the pool above its
/// utilization limit and asks for more than the free headroom plus `withdraw_scarcity_limit_bps` of the liquidity
/// standing at that limit.** A withdrawal within the position and the payable cash, by a `seeded_lender` whose
/// stamp is zero, on a `seeded_scarcity_pool` with no bad-debt lock.
#[rule]
pub fn the_withdrawal_scarcity_brake_refuses_exactly_beyond_its_allowance() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = seeded_scarcity_pool(&e);
    let (key, j_tokens) = seeded_lender(&e, &pool, 0);
    let amount = nondet_unshadowed_withdrawal(&e, &pool, j_tokens);

    let allowance = max_braked_withdrawal(&pool);
    let braked = tips_the_pool_over(&pool, amount);
    let outcome = process_withdraw(&e, &mut prices, &key, &pool.pool_address, amount, &None);

    cvlr_assert!(
        refused_with(outcome, MCError::WithdrawScarcityOverLimit) == (braked && amount > allowance)
    );
}

/// The withdrawal of `the_withdrawal_scarcity_brake_refuses_exactly_beyond_its_allowance`, seeded and drawn
/// alike: whether it tips the pool over, whether it asks past the allowance, and whether the brake refused
/// it. The three rules below split that rule by case and together state exactly it.
fn brake_case(e: &Env) -> (bool, bool, bool) {
    let mut prices = crate::oracle::Prices::new(e);
    let pool = seeded_scarcity_pool(e);
    let (key, j_tokens) = seeded_lender(e, &pool, 0);
    let amount = nondet_unshadowed_withdrawal(e, &pool, j_tokens);

    let allowance = max_braked_withdrawal(&pool);
    let braked = tips_the_pool_over(&pool, amount);
    let outcome = process_withdraw(e, &mut prices, &key, &pool.pool_address, amount, &None);

    (braked, amount > allowance, refused_with(outcome, MCError::WithdrawScarcityOverLimit))
}

/// **A withdrawal that leaves the pool within its utilization limit is never braked**: Part 1 of 3 of
/// `the_withdrawal_scarcity_brake_refuses_exactly_beyond_its_allowance`.
#[rule]
pub fn a_withdrawal_that_does_not_tip_the_pool_is_never_braked() {
    let e = Env::default();
    let (braked, _, refused) = brake_case(&e);
    cvlr_assume!(!braked);
    cvlr_assert!(!refused);
}

/// **A withdrawal that tips the pool over and asks past the allowance is braked**: Part 2 of 3.
#[rule]
pub fn a_tipping_withdrawal_past_the_allowance_is_braked() {
    let e = Env::default();
    let (braked, past, refused) = brake_case(&e);
    cvlr_assume!(braked && past);
    cvlr_assert!(refused);
}

/// **A tipping withdrawal within the allowance is not braked**: the boundary is inclusive. Part 3 of 3.
#[rule]
pub fn a_tipping_withdrawal_within_the_allowance_is_not_braked() {
    let e = Env::default();
    let (braked, past, refused) = brake_case(&e);
    cvlr_assume!(braked && !past);
    cvlr_assert!(!refused);
}

/// **At its shipped default, a `withdraw_scarcity_limit_bps` of 100 %, the brake refuses no withdrawal of up to
/// `i64::MAX`**, by a `seeded_lender` on a `seeded_scarcity_pool`: the allowance is then the pool's idle liquidity,
/// past which `require_total_available` refuses first.
#[rule]
pub fn the_withdrawal_scarcity_brake_never_binds_at_its_default_setting() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let mut pool = seeded_scarcity_pool(&e);
    pool.config.health_config.withdraw_scarcity_limit_bps = BPS_FACTOR;
    storage::set_pool(&e, &pool.pool_address, &pool);
    let (key, _) = seeded_lender(&e, &pool, 0);

    let amount = nondet_amount();
    let outcome = process_withdraw(&e, &mut prices, &key, &pool.pool_address, amount, &None);

    cvlr_assert!(!refused_with(outcome, MCError::WithdrawScarcityOverLimit));
}

/// **Within the brake's allowance, the cooldown refuses (`ScarcityCooldownPeriod`) exactly a dip, a withdrawal
/// that tips the pool over past the free headroom, made before the position's stamp plus the cooldown.** The
/// window is half-open: at its end the cooldown no longer refuses. Seeded as
/// `the_withdrawal_scarcity_brake_refuses_exactly_beyond_its_allowance`, with any stamp up to now.
#[rule]
pub fn the_scarcity_cooldown_refuses_exactly_a_second_dip_inside_the_window() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = seeded_scarcity_pool(&e);
    let last_withdraw_ts: u64 = nondet();
    cvlr_assume!(last_withdraw_ts <= e.ledger().timestamp());
    let (key, j_tokens) = seeded_lender(&e, &pool, last_withdraw_ts);
    let amount = nondet_unshadowed_withdrawal(&e, &pool, j_tokens);

    let headroom = safe_headroom(&pool);
    let braked = tips_the_pool_over(&pool, amount);
    cvlr_assume!(amount <= max_braked_withdrawal_from(&pool, headroom));

    let cooldown = pool.config.health_config.withdraw_scarcity_cooldown_s;
    // The code answers a stamp the cooldown cannot be added to with an overflow, never the cooldown.
    let inside_the_window =
        last_withdraw_ts.checked_add(cooldown).is_some_and(|end| e.ledger().timestamp() < end);
    let outcome = process_withdraw(&e, &mut prices, &key, &pool.pool_address, amount, &None);

    cvlr_assert!(
        refused_with(outcome, MCError::ScarcityCooldownPeriod)
            == (braked && amount > headroom && inside_the_window)
    );
}

/// The withdrawal of `the_scarcity_cooldown_refuses_exactly_a_second_dip_inside_the_window`, seeded and drawn
/// alike: whether it is a dip past the free headroom inside the window, and whether the cooldown refused
/// it. The two rules below split that rule by case and together state exactly it.
fn cooldown_case(e: &Env) -> (bool, bool) {
    let mut prices = crate::oracle::Prices::new(e);
    let pool = seeded_scarcity_pool(e);
    let last_withdraw_ts: u64 = nondet();
    cvlr_assume!(last_withdraw_ts <= e.ledger().timestamp());
    let (key, j_tokens) = seeded_lender(e, &pool, last_withdraw_ts);
    let amount = nondet_unshadowed_withdrawal(e, &pool, j_tokens);

    let headroom = safe_headroom(&pool);
    let braked = tips_the_pool_over(&pool, amount);
    cvlr_assume!(amount <= max_braked_withdrawal_from(&pool, headroom));

    let cooldown = pool.config.health_config.withdraw_scarcity_cooldown_s;
    // The code answers a stamp the cooldown cannot be added to with an overflow, never the cooldown.
    let inside_the_window =
        last_withdraw_ts.checked_add(cooldown).is_some_and(|end| e.ledger().timestamp() < end);
    let outcome = process_withdraw(e, &mut prices, &key, &pool.pool_address, amount, &None);

    (
        braked && amount > headroom && inside_the_window,
        refused_with(outcome, MCError::ScarcityCooldownPeriod),
    )
}

/// **A second dip past the free headroom inside the window is refused by the cooldown**: Part 1 of 2 of
/// `the_scarcity_cooldown_refuses_exactly_a_second_dip_inside_the_window`.
#[rule]
pub fn a_second_dip_inside_the_cooldown_window_is_refused() {
    let e = Env::default();
    let (second_dip, refused) = cooldown_case(&e);
    cvlr_assume!(second_dip);
    cvlr_assert!(refused);
}

/// **Anything but a second dip inside the window is not held back by the cooldown**: Part 2 of 2.
#[rule]
pub fn a_withdrawal_that_is_no_second_dip_is_not_held_by_the_cooldown() {
    let e = Env::default();
    let (second_dip, refused) = cooldown_case(&e);
    cvlr_assume!(!second_dip);
    cvlr_assert!(!refused);
}

/// Reads the clock the cooldown is measured from, or `None` once the position it lives on is gone.
fn stamped_at(e: &Env, key: &ObligationKey, pool_address: &Address) -> Option<u64> {
    Obligation::try_get(e, key)
        .ok()
        .and_then(|obligation| obligation.deposits.get(pool_address.clone()))
        .map(|position| position.last_scarcity_withdraw_ts)
}

/// **A successful withdrawal within the free headroom leaves the position's cooldown stamp as it was**, if the
/// position survives: the cooldown is charged per dip, not per withdrawal.
#[rule]
pub fn a_withdrawal_inside_the_safe_headroom_leaves_the_cooldown_clock_alone() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = seeded_scarcity_pool(&e);
    let last_withdraw_ts: u64 = nondet();
    cvlr_assume!(last_withdraw_ts <= e.ledger().timestamp());
    let (key, j_tokens) = seeded_lender(&e, &pool, last_withdraw_ts);
    let amount = nondet_unshadowed_withdrawal(&e, &pool, j_tokens);

    cvlr_assume!(amount <= safe_headroom(&pool));
    cvlr_assume!(
        process_withdraw(&e, &mut prices, &key, &pool.pool_address, amount, &None).is_ok()
    );

    cvlr_assert!(
        stamped_at(&e, &key, &pool.pool_address).unwrap_or(last_withdraw_ts) == last_withdraw_ts
    );
}

/// **At a zero maximum scarcity fee, a successful withdrawal leaves the position's cooldown stamp as it was**, if
/// the position survives, on a `seeded_scarcity_pool` with a positive cooldown. The stamp is written only when the
/// computed fee is positive, which is why validation refuses a cooldown with a zero fee.
#[rule]
pub fn a_pool_that_charges_no_scarcity_fee_never_arms_its_cooldown() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let mut pool = seeded_scarcity_pool(&e);
    pool.config.fee_config.withdraw_max_scarcity_fee_bps = 0;
    cvlr_assume!(pool.config.health_config.withdraw_scarcity_cooldown_s > 0);
    storage::set_pool(&e, &pool.pool_address, &pool);

    let last_withdraw_ts: u64 = nondet();
    cvlr_assume!(last_withdraw_ts <= e.ledger().timestamp());
    let (key, j_tokens) = seeded_lender(&e, &pool, last_withdraw_ts);
    let amount = nondet_unshadowed_withdrawal(&e, &pool, j_tokens);
    cvlr_assume!(
        process_withdraw(&e, &mut prices, &key, &pool.pool_address, amount, &None).is_ok()
    );

    cvlr_assert!(
        stamped_at(&e, &key, &pool.pool_address).unwrap_or(last_withdraw_ts) == last_withdraw_ts
    );
}

/// Reachability: opening a deposit position takes an obligation from below its position cap to exactly the cap,
/// under the seeding of `the_position_cap_counts_a_pool_and_a_side_once`.
#[rule]
pub fn an_obligation_at_its_position_cap_is_reachable() {
    let e = Env::default();
    let max_positions = nondet_max_positions();
    seeded_market(&e, max_positions);

    let mut obligation = Obligation::new(&e);
    obligation.positions_count = nondet();

    cvlr_satisfy!(
        obligation.positions_count < max_positions
            && obligation.try_create_deposit_position(&e).is_ok()
            && obligation.positions_count == max_positions
    );
}

/// Reachability: plain collateral takes a pool to exactly its own supply cap, 100 added to a supply of 1 000 and
/// collateral of 200 against a cap of 1 300. Its free values are pinned to those of the native
/// `witness_a_pool_at_its_own_supply_cap_is_reachable`.
#[rule]
pub fn a_pool_at_its_own_supply_cap_is_reachable() {
    let e = Env::default();
    let pool = seeded_capped_pool(&e);
    cvlr_assume!(totals_are(&pool, 1_000, 0, 0, 0, 200));
    cvlr_assume!(pool.config.health_config.supply_limit == 1_300);
    let key = ObligationKey::new(nondet_address(&e));
    Obligation::new(&e).set(&e, &key);
    let amount = nondet_amount();
    cvlr_assume!(amount == 100);

    cvlr_satisfy!(
        pool.config.health_config.supply_limit > 0
            && pool.total_supply().unwrap() + pool.total_collateral + amount
                == pool.config.health_config.supply_limit
            && process_add_collateral(
                &e,
                &mut crate::oracle::Prices::new(&e),
                &key,
                &pool.pool_address,
                amount,
                &None
            )
            .is_ok()
    );
}

/// Reachability: the brake refuses (`WithdrawScarcityOverLimit`) a withdrawal the gates ahead of it pass, 500 by a
/// lender of all 10 000 shares of a pool lending 9 000 of its 10 000 supply at a 90 % utilization limit and a 10 %
/// scarcity limit, seeded as `the_withdrawal_scarcity_brake_refuses_exactly_beyond_its_allowance`. Its free values
/// are pinned to those of the native `witness_a_withdrawal_braked_by_scarcity_is_reachable`.
#[rule]
pub fn a_withdrawal_braked_by_scarcity_is_reachable() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = seeded_scarcity_pool(&e);
    cvlr_assume!(totals_are(&pool, 1_000, 9_000, 10_000, 9_000, 0));
    let health = &pool.config.health_config;
    cvlr_assume!(
        health.utilization_ratio_limit_bps == 9_000
            && health.withdraw_scarcity_limit_bps == 1_000
            && health.withdraw_scarcity_cooldown_s == 0
    );
    let (key, j_tokens) = seeded_lender(&e, &pool, 0);
    cvlr_assume!(j_tokens == 10_000);
    let amount = nondet_unshadowed_withdrawal(&e, &pool, j_tokens);
    cvlr_assume!(amount == 500);

    let outcome = process_withdraw(&e, &mut prices, &key, &pool.pool_address, amount, &None);

    cvlr_satisfy!(refused_with(outcome, MCError::WithdrawScarcityOverLimit));
}

/// The supply's shares at the limit and at the utilization the quotient bounds compare, each product taken once.
/// Within the pools below neither overflows: the supply stays under `2^67`, both rates within the whole.
fn supply_shares(supply: i128, limit: i128, utilization: i128) -> (i128, i128) {
    (supply * limit, supply * utilization)
}

/// The ceiling quotient's bound: a utilization under the whole, `⌈debt · 10 000 / supply⌉`, covers the debt's share.
fn ceiling_bound(supply: i128, debt: i128, utilization: i128, at_utilization: i128) -> bool {
    !(supply > 0 && utilization < BPS_FACTOR) || at_utilization >= debt * BPS_FACTOR
}

/// The floor quotient's bound: the headroom `⌊supply · (limit − utilization) / 10 000⌋` and the share at the
/// utilization fit under the share at the limit, wherever utilization is within it.
fn floor_bound(
    supply: i128,
    limit: i128,
    utilization: i128,
    headroom: i128,
    at_limit: i128,
    at_utilization: i128,
) -> bool {
    !(supply > 0 && 0 <= utilization && utilization <= limit)
        || headroom * BPS_FACTOR + at_utilization <= at_limit
}

/// A share at a limit within the whole is at most the whole supply.
fn whole_bound(supply: i128, limit: i128, at_limit: i128) -> bool {
    !(0 <= supply && limit <= BPS_FACTOR) || at_limit <= supply * BPS_FACTOR
}

/// The ceiling quotient's upper bound: the share at the utilization stays under the debt's share plus one supply,
/// for a debt within the supply, where the quotient is never capped at the whole.
fn ceiling_upper_bound(supply: i128, debt: i128, at_utilization: i128) -> bool {
    !(supply > 0 && 0 <= debt && debt <= supply) || at_utilization < debt * BPS_FACTOR + supply
}

/// Monotonicity of the shares: a share at the utilization under the share at the limit plus one supply reads a
/// utilization within the limit.
fn monotone_bound(
    supply: i128,
    limit: i128,
    utilization: i128,
    at_limit: i128,
    at_utilization: i128,
) -> bool {
    !(supply > 0 && at_utilization < at_limit + supply) || utilization <= limit
}

/// The pool of `utilization_capped`, its limit, utilization and headroom, its supply and its share at the limit,
/// with the three quotient bounds assumed at its own values. Each is a fact below proved on a pool drawn alike,
/// so assuming it drops no pool.
fn quotient_bounded(e: &Env) -> (Pool, i128, i128, i128, i128, i128) {
    let (pool, limit, utilization, headroom) = utilization_capped(e);
    let supply = pool.total_supply().unwrap();
    let (at_limit, at_utilization) = supply_shares(supply, limit, utilization);
    cvlr_assume!(ceiling_bound(supply, pool.total_borrowed, utilization, at_utilization));
    cvlr_assume!(floor_bound(supply, limit, utilization, headroom, at_limit, at_utilization));
    cvlr_assume!(whole_bound(supply, limit, at_limit));
    (pool, limit, utilization, headroom, supply, at_limit)
}

/// **A utilization under the whole covers the debt's share of the supply**: `supply · utilization ≥ debt · 10 000`,
/// on the pool of `utilization_capped`.
#[rule]
pub fn a_utilization_under_the_whole_covers_the_debts_share_of_the_supply() {
    let e = Env::default();
    let (pool, limit, utilization, _) = utilization_capped(&e);
    let supply = pool.total_supply().unwrap();
    let (_, at_utilization) = supply_shares(supply, limit, utilization);
    cvlr_assert!(ceiling_bound(supply, pool.total_borrowed, utilization, at_utilization));
}

/// **The headroom and the share at the utilization fit under the share at the limit**: `headroom · 10 000 + supply ·
/// utilization ≤ supply · limit` wherever utilization is within the limit, on the pool of `utilization_capped`.
#[rule]
pub fn the_headroom_and_the_share_at_the_utilization_fit_under_the_share_at_the_limit() {
    let e = Env::default();
    let (pool, limit, utilization, headroom) = utilization_capped(&e);
    let supply = pool.total_supply().unwrap();
    let (at_limit, at_utilization) = supply_shares(supply, limit, utilization);
    cvlr_assert!(floor_bound(supply, limit, utilization, headroom, at_limit, at_utilization));
}

/// **A share at a limit within the whole is at most the supply**: `supply · limit ≤ supply · 10 000`, on the pool of
/// `utilization_capped`.
#[rule]
pub fn a_share_at_a_limit_within_the_whole_is_at_most_the_supply() {
    let e = Env::default();
    let (pool, limit, utilization, _) = utilization_capped(&e);
    let supply = pool.total_supply().unwrap();
    let (at_limit, _) = supply_shares(supply, limit, utilization);
    cvlr_assert!(whole_bound(supply, limit, at_limit));
}

/// The pool of `unstored_utilization_capped_pool` with its debt anywhere in `0..=2^66`: every pool a borrow within its
/// headroom leaves, its cash no larger and its debt larger by at most the supply.
fn borrowed_utilization_capped_pool(e: &Env) -> Pool {
    let mut pool = unstored_utilization_capped_pool(e);
    pool.total_borrowed = nondet();
    cvlr_assume!(0 <= pool.total_borrowed && pool.total_borrowed <= 1 << 66);
    pool
}

/// **The share at the utilization stays under the debt's share plus one supply**: `supply · utilization < debt ·
/// 10 000 + supply` for a debt within the supply, the ceiling quotient's upper bound, on any pool a borrow within
/// the headroom leaves.
#[rule]
pub fn the_share_at_the_utilization_stays_under_the_debts_share_plus_one_supply() {
    let e = Env::default();
    let pool = borrowed_utilization_capped_pool(&e);
    let limit = pool.config.health_config.utilization_ratio_limit_bps;
    let utilization = pool.compute_utilization_ratio_bps().unwrap();
    let supply = pool.total_supply().unwrap();
    let (_, at_utilization) = supply_shares(supply, limit, utilization);
    cvlr_assert!(ceiling_upper_bound(supply, pool.total_borrowed, at_utilization));
}

/// **A share at the utilization under the share at the limit plus one supply reads a utilization within the
/// limit**, for every supply, limit and utilization any pool above can read: monotonicity, on plain numbers.
#[rule]
pub fn a_share_under_the_limits_plus_one_supply_reads_a_utilization_within_the_limit() {
    let (supply, limit, utilization): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(0 <= supply && supply <= 1 << 67);
    cvlr_assume!(
        0 <= limit && limit <= BPS_FACTOR && 0 <= utilization && utilization <= BPS_FACTOR
    );
    let (at_limit, at_utilization) = supply_shares(supply, limit, utilization);
    cvlr_assert!(monotone_bound(supply, limit, utilization, at_limit, at_utilization));
}

/// **A borrow within the headroom lands at or under the limit**, on the unstored pool, with the bounds of
/// `quotient_bounded` assumed before it and `ceiling_upper_bound` and `monotone_bound` after, each proved above. With
/// those rules and `the_utilization_cap_refuses_a_borrow_exactly_beyond_its_headroom`, whose gate admits exactly
/// these borrows, it states `a_borrow_the_utilization_cap_admits_lands_at_or_under_the_limit_on_an_unstored_pool`.
#[rule]
pub fn a_borrow_within_the_headroom_lands_at_or_under_the_limit_on_an_unstored_pool() {
    let e = Env::default();
    let (mut pool, limit, _, headroom, ..) = quotient_bounded(&e);
    storage::set_flash_reserved(&e, &pool.pool_address, 0);

    let amount = nondet_amount();
    cvlr_assume!(amount <= headroom);

    pool.adjust_total_borrowed(&e, amount).unwrap();
    pool.adjust_total_available(&e, -amount).unwrap();

    let utilization = pool.compute_utilization_ratio_bps().unwrap();
    let supply = pool.total_supply().unwrap();
    let (at_limit, at_utilization) = supply_shares(supply, limit, utilization);
    cvlr_assume!(ceiling_upper_bound(supply, pool.total_borrowed, at_utilization));
    cvlr_assume!(monotone_bound(supply, limit, utilization, at_limit, at_utilization));
    cvlr_assert!(utilization <= limit);
}
