//! Eight money processors against the accrual (`certora-modular` build), all but the flash loan in an `open_market`,
//! on pools stamped before this ledger (`stale_pool`; the borrow's collateral pool is stamped with it) and whatever
//! interest the accrual adds, with deposit, repayment, collateral and flash amounts in `1..=i64::MAX`
//! (`any_amount`): deposit, withdrawal, borrow, repayment, collateral removal and liquidation write their pools
//! accrued to now, the first four pricing shares on the totals the accrual left. Collateral added by an obligation
//! holding nothing and a standalone flash loan skip the accrual and move none of the totals it reads.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Address, Env};

use crate::{
    certora_spec::{
        modular_liquidation::{self, CACHED_PRICES, LIQUIDATE, REPAYMENT_FREE},
        processor_steps::{
            ACCRUE_ONE, ACCRUE_TWO, BASIS, J_WORTH_CEIL, J_WORTH_FLOOR, NEGATIVE_FLOOR,
            QUOTIENT_FREE, QUOTIENT_MEMO, arm,
        },
        share_sum_rules::{
            any_amount, any_borrow_position, any_deposit_position, any_referrer, depositor,
            open_market, recorded_pool, recorded_pool_at, stored,
        },
        shares::{shares_from_tokens_ceil, shares_from_tokens_floor},
        spec_helpers::nondet_address,
        steps::reset,
    },
    obligation::{Obligation, ObligationKey},
    oracle::Prices,
    pool::Pool,
    processors::{
        process_add_collateral, process_borrow, process_deposit, process_flash_loan,
        process_liquidate, process_remove_collateral, process_repay, process_withdraw,
    },
};

/// A `share_sum_rules::recorded_pool_at` pool last accrued before this ledger.
fn stale_pool(e: &Env) -> Pool {
    let stamp: u64 = nondet();
    cvlr_assume!(stamp < e.ledger().timestamp());
    recorded_pool_at(e, stamp)
}

fn read(e: &Env, pool_address: &Address) -> Pool {
    Pool::try_get(e, pool_address).unwrap()
}

/// The supply that prices a pool's shares.
fn supply(available: i128, borrowed: i128, fees: i128) -> i128 {
    (available + borrowed - fees).max(0)
}

/// Asserts the pool's cash, debt, take-rate bucket and both share totals unchanged. One assert per field: an array
/// compare or an `&&` chain compiles to a `memcmp` loop longer than the conf's `loop_iter`.
fn assert_same_accrual_inputs(after: &Pool, before: &Pool) {
    cvlr_assert!(after.total_available == before.total_available);
    cvlr_assert!(after.total_borrowed == before.total_borrowed);
    cvlr_assert!(after.take_rate_fees_sum == before.take_rate_fees_sum);
    cvlr_assert!(after.total_j_tokens == before.total_j_tokens);
    cvlr_assert!(after.total_d_tokens == before.total_d_tokens);
}

/// **A deposit accrues its pool before it prices a share**: for a `depositor`, it stamps the pool with this ledger
/// and issues `shares_from_tokens_floor` of the net amount at the supply the accrual left, whatever interest it
/// added.
#[rule]
pub fn a_deposit_prices_its_shares_on_the_pool_accrued_to_now() {
    reset();
    arm(BASIS | QUOTIENT_MEMO | QUOTIENT_FREE);
    let e = Env::default();
    open_market(&e);
    let pool = stale_pool(&e);
    let key = depositor(&e, &pool);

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

    let after = read(&e, &pool.pool_address);
    let deposited = after.total_available - pool.total_available;
    let priced_on = supply(pool.total_available, after.total_borrowed, after.take_rate_fees_sum);
    cvlr_assert!(after.last_accrual_timestamp == e.ledger().timestamp());
    cvlr_assert!(
        shares_from_tokens_floor(deposited, pool.total_j_tokens, priced_on)
            == Ok(after.total_j_tokens - pool.total_j_tokens)
    );
}

/// **A withdrawal accrues its pool before it prices the burn**: from an obligation holding only that deposit, it
/// stamps the pool with this ledger and burns the whole position or `shares_from_tokens_ceil` of the deposit
/// decrease, fees included, at the supply the accrual left, capped at the position. The position's worth and the new
/// basis come from their step summaries.
#[rule]
pub fn a_withdrawal_prices_its_burn_on_the_pool_accrued_to_now() {
    reset();
    arm(J_WORTH_FLOOR | J_WORTH_CEIL | BASIS | ACCRUE_ONE | QUOTIENT_MEMO | QUOTIENT_FREE);
    let e = Env::default();
    open_market(&e);
    let pool = stale_pool(&e);
    let position = any_deposit_position(&pool);
    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(pool.pool_address.clone(), position);
    let key = stored(&e, obligation);

    cvlr_assume!(
        process_withdraw(
            &e,
            &mut Prices::new(&e),
            &key,
            &pool.pool_address,
            nondet(),
            &any_referrer(&e)
        )
        .is_ok()
    );

    let after = read(&e, &pool.pool_address);
    let paid = pool.total_available - after.total_available;
    let priced_on = supply(pool.total_available, after.total_borrowed, after.take_rate_fees_sum);
    let burned = pool.total_j_tokens - after.total_j_tokens;
    cvlr_assert!(after.last_accrual_timestamp == e.ledger().timestamp());
    cvlr_assert!(
        burned == position.j_tokens
            || shares_from_tokens_ceil(paid, pool.total_j_tokens, priced_on)
                .is_ok_and(|shares| burned == shares.min(position.j_tokens))
    );
}

/// **A borrow accrues its pool before it prices the debt shares**, into a pool the obligation already owes in or a
/// new one, against one deposit in another pool stamped with this ledger (`recorded_pool`): it stamps the pool with
/// this ledger and issues `shares_from_tokens_ceil` of the new debt at the accrued debt.
#[rule]
pub fn a_borrow_prices_its_debt_shares_on_the_pool_accrued_to_now() {
    reset();
    modular_liquidation::arm(CACHED_PRICES);
    arm(ACCRUE_TWO | QUOTIENT_MEMO | QUOTIENT_FREE);
    let e = Env::default();
    open_market(&e);
    let collateral_pool = recorded_pool(&e);
    let pool = stale_pool(&e);
    cvlr_assume!(collateral_pool.pool_address != pool.pool_address);
    let mut obligation = Obligation::new(&e);
    obligation
        .deposits
        .set(collateral_pool.pool_address.clone(), any_deposit_position(&collateral_pool));
    if nondet::<bool>() {
        obligation.borrows.set(pool.pool_address.clone(), any_borrow_position(&pool));
    }
    let key = stored(&e, obligation);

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

    let after = read(&e, &pool.pool_address);
    let lent = pool.total_available - after.total_available;
    cvlr_assert!(after.last_accrual_timestamp == e.ledger().timestamp());
    cvlr_assert!(
        shares_from_tokens_ceil(lent, pool.total_d_tokens, after.total_borrowed - lent)
            == Ok(after.total_d_tokens - pool.total_d_tokens)
    );
}

/// **A repayment accrues its pool before it prices the burn**: on an obligation holding only that debt, it stamps
/// the pool with this ledger and burns the whole position when it closes it, else `shares_from_tokens_floor` of the
/// repayment at the accrued debt.
/// `NEGATIVE_FLOOR` lets the code refuse the negative decrease a free fee allows (`d_tokens_to_burn <= 0`).
#[rule]
pub fn a_repayment_prices_its_burn_on_the_pool_accrued_to_now() {
    reset();
    arm(ACCRUE_ONE | BASIS | QUOTIENT_MEMO | NEGATIVE_FLOOR);
    let e = Env::default();
    open_market(&e);
    let pool = stale_pool(&e);
    let position = any_borrow_position(&pool);
    let mut obligation = Obligation::new(&e);
    obligation.borrows.set(pool.pool_address.clone(), position);
    let key = stored(&e, obligation);

    cvlr_assume!(
        process_repay(&e, &key, &pool.pool_address, any_amount(), &any_referrer(&e)).is_ok()
    );

    let after = read(&e, &pool.pool_address);
    let repaid = after.total_available - pool.total_available;
    let burned = pool.total_d_tokens - after.total_d_tokens;
    let still_owes = Obligation::try_get(&e, &key)
        .is_ok_and(|obligation| obligation.borrows.contains_key(pool.pool_address.clone()));
    cvlr_assert!(after.last_accrual_timestamp == e.ledger().timestamp());
    cvlr_assert!(still_owes || burned == position.d_tokens);
    cvlr_assert!(
        !still_owes
            || shares_from_tokens_floor(repaid, pool.total_d_tokens, after.total_borrowed + repaid)
                == Ok(burned)
    );
}

/// **A collateral removal writes its pool accrued to now**, from an obligation holding only that deposit.
#[rule]
pub fn a_collateral_removal_writes_its_pool_accrued_to_now() {
    reset();
    arm(ACCRUE_ONE);
    let e = Env::default();
    open_market(&e);
    let pool = stale_pool(&e);
    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(pool.pool_address.clone(), any_deposit_position(&pool));
    let key = stored(&e, obligation);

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

    cvlr_assert!(read(&e, &pool.pool_address).last_accrual_timestamp == e.ledger().timestamp());
}

/// **A liquidation writes both its pools accrued to now**, on an obligation holding one deposit and one debt;
/// `LIQUIDATE` leaves its pricing free.
#[rule]
pub fn a_liquidation_writes_both_pools_accrued_to_now() {
    reset();
    modular_liquidation::arm(LIQUIDATE | REPAYMENT_FREE | CACHED_PRICES);
    arm(ACCRUE_TWO | QUOTIENT_MEMO | QUOTIENT_FREE);
    let e = Env::default();
    open_market(&e);
    let borrow_pool = stale_pool(&e);
    let collateral_pool = stale_pool(&e);
    cvlr_assume!(borrow_pool.pool_address != collateral_pool.pool_address);
    let mut obligation = Obligation::new(&e);
    obligation
        .deposits
        .set(collateral_pool.pool_address.clone(), any_deposit_position(&collateral_pool));
    obligation.borrows.set(borrow_pool.pool_address.clone(), any_borrow_position(&borrow_pool));
    let borrower = stored(&e, obligation);
    let liquidator = ObligationKey::new(nondet_address(&e));

    cvlr_assume!(
        process_liquidate(
            &e,
            &mut Prices::new(&e),
            &liquidator,
            &borrower,
            &borrow_pool.pool_address,
            &collateral_pool.pool_address,
            nondet(),
            nondet(),
        )
        .is_ok()
    );

    let now = e.ledger().timestamp();
    cvlr_assert!(read(&e, &borrow_pool.pool_address).last_accrual_timestamp == now);
    cvlr_assert!(read(&e, &collateral_pool.pool_address).last_accrual_timestamp == now);
}

/// **Added collateral skips the accrual only where it moves none of the totals the accrual reads**: for an
/// obligation holding one deposit in the pool, it writes the pool accrued to now; for an empty one, it keeps the
/// old stamp, cash, debt, take-rate bucket and share totals.
#[rule]
pub fn adding_collateral_skips_the_accrual_only_where_it_moves_no_accrual_input() {
    reset();
    arm(ACCRUE_ONE);
    let e = Env::default();
    open_market(&e);
    let pool = stale_pool(&e);
    let held: bool = nondet();
    let mut obligation = Obligation::new(&e);
    if held {
        obligation.deposits.set(pool.pool_address.clone(), any_deposit_position(&pool));
    }
    let key = stored(&e, obligation);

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

    let after = read(&e, &pool.pool_address);
    if held {
        cvlr_assert!(after.last_accrual_timestamp == e.ledger().timestamp());
    } else {
        cvlr_assert!(after.last_accrual_timestamp == pool.last_accrual_timestamp);
        assert_same_accrual_inputs(&after, &pool);
    }
}

/// **A standalone flash loan skips the accrual and moves none of the totals it reads**: it keeps the pool's stamp,
/// cash, debt, take-rate bucket, share totals and collateral.
#[rule]
pub fn a_flash_loan_skips_the_accrual_and_moves_no_accrual_input() {
    reset();
    let e = Env::default();
    let pool = stale_pool(&e);
    let (initiator, receiver) = (nondet_address(&e), nondet_address(&e));

    cvlr_assume!(
        process_flash_loan(&e, &initiator, &receiver, &pool.pool_address, any_amount()).is_ok()
    );

    let after = read(&e, &pool.pool_address);
    cvlr_assert!(after.last_accrual_timestamp == pool.last_accrual_timestamp);
    assert_same_accrual_inputs(&after, &pool);
    cvlr_assert!(after.total_collateral == pool.total_collateral);
}
