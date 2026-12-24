//! Liquidation and the position writes it rests on. The position lookups run before any valuation; a
//! liquidation past them crosses the uncached oracle `decimals()` read. Past the lookup rules every payment is in
//! `1..=1_000_000` and every demand in `0..=1_000_000`, and every liquidation runs between two distinct
//! `unit_rate_pool`s at a zero open and 8 500 bps close LTV, each price in `1..=10_000_000`, at a zero dust floor
//! except in `a_liquidation_never_repays_more_than_it_was_offered_at_a_positive_floor` and its witness, against a
//! borrower whose one deposit and one borrow count as its two positions.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{
    obligation::{BorrowPosition, DepositPosition, Obligation},
    spec_helpers::nondet_pool,
};

/// **A liquidation of a borrower with one borrow and no deposits is refused with `DepositPositionDoesNotExist`**,
/// the lookup's own code, so no valuation ran first.
#[rule]
pub fn liquidating_a_pool_without_a_deposit_is_refused() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let borrow_pool = nondet_pool(&e);
    let collateral_pool = nondet_pool(&e);
    let mut obligation = Obligation::new(&e);
    obligation.borrows.set(
        borrow_pool.pool_address.clone(),
        BorrowPosition { d_tokens: nondet(), originally_borrowed: 0 },
    );

    let (repay_amount, demanded): (i128, i128) = (nondet(), nondet());
    let outcome = obligation.liquidate(
        &e,
        &mut prices,
        &borrow_pool,
        &collateral_pool,
        repay_amount,
        demanded,
    );

    cvlr_assert!(outcome.err() == Some(crate::error::MCError::DepositPositionDoesNotExist));
}

/// **A liquidation of a borrower whose one deposit sits in the named collateral pool and who has no borrows is
/// refused with `BorrowPositionDoesNotExist`.**
#[rule]
pub fn liquidating_a_pool_without_a_borrow_is_refused() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let borrow_pool = nondet_pool(&e);
    let collateral_pool = nondet_pool(&e);
    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(
        collateral_pool.pool_address.clone(),
        DepositPosition {
            j_tokens: nondet(),
            collateral: nondet(),
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );

    let (repay_amount, demanded): (i128, i128) = (nondet(), nondet());
    let outcome = obligation.liquidate(
        &e,
        &mut prices,
        &borrow_pool,
        &collateral_pool,
        repay_amount,
        demanded,
    );

    cvlr_assert!(outcome.err() == Some(crate::error::MCError::BorrowPositionDoesNotExist));
}

/// **A liquidator is never seated beside its own borrow**: crediting seized supply shares to a liquidator whose
/// one borrow sits in the collateral pool refuses with `BorrowPositionForAssetExists`, adds no deposit and keeps
/// its position count. A deposit beside a borrow in one pool could be neither liquidated nor covered;
/// `process_liquidate` credits seized shares only through this step and propagates its refusal.
#[rule]
pub fn a_liquidator_is_never_seated_beside_its_own_borrow() {
    let e = Env::default();
    let collateral_pool = nondet_pool(&e);
    let mut liquidator = Obligation::new(&e);
    liquidator.borrows.set(
        collateral_pool.pool_address.clone(),
        BorrowPosition { d_tokens: nondet(), originally_borrowed: 0 },
    );
    liquidator.positions_count = 1;

    let outcome = liquidator.liquidation_increase_j_tokens(&e, &collateral_pool, nondet());

    cvlr_assert!(outcome == Err(crate::error::MCError::BorrowPositionForAssetExists));
    cvlr_assert!(liquidator.deposits.get(collateral_pool.pool_address.clone()).is_none());
    cvlr_assert!(liquidator.positions_count == 1);
}

/// **A deposit position's shares within `i64::MAX` are never driven negative by a delta within it**: the
/// adjustment succeeds exactly when the result is non-negative and applies the delta, and a refused one leaves
/// the shares as they were.
#[rule]
pub fn a_deposit_position_never_goes_negative() {
    let e = Env::default();
    let j_tokens: i128 = nondet();
    let collateral: i128 = nondet();
    cvlr_assume!(j_tokens >= 0 && collateral >= 0);
    cvlr_assume!(j_tokens <= i64::MAX as i128 && collateral <= i64::MAX as i128);

    let mut position = DepositPosition {
        j_tokens,
        collateral,
        originally_deposited: 0,
        last_scarcity_withdraw_ts: 0,
    };
    let delta: i128 = nondet();
    cvlr_assume!(-(i64::MAX as i128) <= delta && delta <= i64::MAX as i128);

    let outcome = position.adjust_j_tokens(&e, delta);

    cvlr_assert!(position.j_tokens >= 0);
    cvlr_assert!(outcome.is_ok() == (j_tokens + delta >= 0));
    cvlr_assert!(outcome.is_err() || position.j_tokens == j_tokens + delta);
    cvlr_assert!(outcome.is_ok() || position.j_tokens == j_tokens);
}

/// **Plain collateral never goes negative under the same bounds**, and the adjustment succeeds exactly when the
/// result is non-negative.
#[rule]
pub fn a_collateral_balance_never_goes_negative() {
    let e = Env::default();
    let collateral: i128 = nondet();
    cvlr_assume!(0 <= collateral && collateral <= i64::MAX as i128);

    let mut position = DepositPosition {
        j_tokens: 0,
        collateral,
        originally_deposited: 0,
        last_scarcity_withdraw_ts: 0,
    };
    let delta: i128 = nondet();
    cvlr_assume!(-(i64::MAX as i128) <= delta && delta <= i64::MAX as i128);

    let outcome = position.adjust_collateral(&e, delta);

    cvlr_assert!(position.collateral >= 0);
    cvlr_assert!(outcome.is_ok() == (collateral + delta >= 0));
}

/// **Debt shares never go negative under the same bounds**, and the adjustment succeeds exactly when the result is
/// non-negative: a debt that could go negative would be a claim on the pool.
#[rule]
pub fn a_debt_position_never_goes_negative() {
    let e = Env::default();
    let d_tokens: i128 = nondet();
    cvlr_assume!(0 <= d_tokens && d_tokens <= i64::MAX as i128);

    let mut position = BorrowPosition { d_tokens, originally_borrowed: 0 };
    let delta: i128 = nondet();
    cvlr_assume!(-(i64::MAX as i128) <= delta && delta <= i64::MAX as i128);

    let outcome = position.adjust_d_tokens(&e, delta);

    cvlr_assert!(position.d_tokens >= 0);
    cvlr_assert!(outcome.is_ok() == (d_tokens + delta >= 0));
}

/// Reachability: a negative adjustment of no debt shares is refused, so the refusing branch of
/// `a_debt_position_never_goes_negative` is reached.
#[rule]
pub fn a_refused_adjustment_is_reachable() {
    let e = Env::default();
    let mut position = BorrowPosition { d_tokens: 0, originally_borrowed: 0 };
    let delta: i128 = nondet();
    cvlr_assume!(delta < 0 && delta >= -(i64::MAX as i128));

    cvlr_satisfy!(position.adjust_d_tokens(&e, delta).is_err());
}

/// A `nondet_pool`, its token at its own address, at a zero open LTV and the given close LTV, holding `shares` of
/// each kind against `tokens` idle and `tokens` lent and no take-rate claim, its price pinned at `price`: a debt
/// share is worth `tokens / shares` tokens and a supply share twice that. Not yet stored.
fn unit_rate_pool(
    e: &Env,
    close_ltv_bps: i128,
    shares: i128,
    tokens: i128,
    price: i128,
) -> crate::pool::Pool {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.config.health_config.open_ltv_bps = 0;
    pool.config.health_config.close_ltv_bps = close_ltv_bps;
    pool.token_decimals = 7;
    pool.total_j_tokens = shares;
    pool.total_d_tokens = shares;
    pool.total_borrowed = tokens;
    pool.total_available = tokens;
    pool.take_rate_fees_sum = 0;
    crate::certora_spec::external::pin_price(e, &pool.token_address, price);
    pool
}

fn any_price() -> i128 {
    let price: i128 = nondet();
    cvlr_assume!(0 < price && price <= 10_000_000);
    price
}

/// Seeds such a pool at `price` and returns it as stored. `Obligation::liquidate` takes its pools by
/// reference, so the rules pass the seeded value, the same pool a read-back returns.
fn seeded_pool_at(
    e: &Env,
    close_ltv_bps: i128,
    shares: i128,
    tokens: i128,
    price: i128,
) -> crate::pool::Pool {
    let pool = unit_rate_pool(e, close_ltv_bps, shares, tokens, price);
    crate::storage::set_pool(e, &pool.pool_address, &pool);
    pool
}

/// The same at any price in `1..=10_000_000`.
fn seeded_pool(e: &Env, close_ltv_bps: i128, shares: i128, tokens: i128) -> crate::pool::Pool {
    seeded_pool_at(e, close_ltv_bps, shares, tokens, any_price())
}

/// **The health gate spares exactly the obligations whose close-LTV-weighted collateral covers the debt, unless it
/// first refuses with `OracleDecimalsUnsupported`** (liability factor 10 000 bps), at a zero dust floor: the floor's
/// scale is an oracle read this build leaves unresolved, so the floor is zero or, past 38 decimals, that refusal, and
/// `a_healthy_obligation_is_spared_at_any_liability_factor_and_floor` covers a positive one. One deposit and one
/// borrow at a token per debt share and two per supply share: debt shares in `1..=1_000_000`, plain and share
/// collateral each in `0..=1_000_000`. Equality counts as healthy.
#[rule]
pub fn a_healthy_obligation_cannot_be_liquidated() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    crate::storage::set_min_collateral_value_cents(&e, 0);

    let (borrow_price, collateral_price): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 < borrow_price && borrow_price <= 10_000_000);
    cvlr_assume!(0 < collateral_price && collateral_price <= 10_000_000);
    let borrow_pool = seeded_pool_at(&e, 8500, 1_000_000, 1_000_000, borrow_price);
    let collateral_pool = seeded_pool_at(&e, 8500, 1_000_000, 1_000_000, collateral_price);
    let (borrow_address, collateral_address) =
        (borrow_pool.pool_address.clone(), collateral_pool.pool_address.clone());
    cvlr_assume!(borrow_address != collateral_address);

    let (j_tokens, collateral, d_tokens): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(0 <= j_tokens && j_tokens <= 1_000_000);
    cvlr_assume!(0 <= collateral && collateral <= 1_000_000);
    cvlr_assume!(0 < d_tokens && d_tokens <= 1_000_000);

    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(
        collateral_address,
        DepositPosition {
            j_tokens,
            collateral,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation.borrows.set(borrow_address, BorrowPosition { d_tokens, originally_borrowed: 0 });
    obligation.positions_count = 2;

    // A debt share is worth one token and a supply share two, so these are the gate's own figures:
    // the debt valued up, the collateral valued down and then scaled by its close LTV.
    let debt = (d_tokens * borrow_price + 9_999_999) / 10_000_000;
    let covered = (collateral + 2 * j_tokens) * collateral_price / 10_000_000 * 8_500 / 10_000;

    let repay_amount: i128 = nondet();
    cvlr_assume!(repay_amount > 0 && repay_amount <= 1_000_000);

    let outcome =
        obligation.liquidate(&e, &mut prices, &borrow_pool, &collateral_pool, repay_amount, 0);
    let refusal = outcome.err();
    cvlr_assert!(
        refusal == Some(crate::error::MCError::OracleDecimalsUnsupported)
            || (refusal == Some(crate::error::MCError::ObligationIsHealthy)) == (debt <= covered)
    );
}

/// **A successful liquidation splits the liquidator's payment into a repaid part and a refund, both
/// non-negative, that add up to it**, so it never repays more than offered nor refunds more than sent. The
/// position is that of `split_payment`.
#[rule]
pub fn a_liquidation_never_repays_more_than_it_was_offered() {
    split_payment(0);
}

/// **At a positive dust floor too, a successful liquidation splits the liquidator's payment into a repaid part and
/// a refund, both non-negative, that add up to it**, where a small position is bought whole and the rest of the
/// offer refunded: `split_payment` at a floor in `1..=i64::MAX` cents.
#[rule]
pub fn a_liquidation_never_repays_more_than_it_was_offered_at_a_positive_floor() {
    let cents: i128 = nondet();
    cvlr_assume!(0 < cents && cents <= i64::MAX as i128);
    split_payment(cents);
}

/// Asserts the payment split of a successful liquidation at a floor of `cents`, of a position holding 900 000 debt
/// shares worth a token each, any plain collateral and 1 000 supply shares in a pool whose million are backed by
/// 2 000 tokens.
fn split_payment(cents: i128) {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    crate::storage::set_min_collateral_value_cents(&e, cents);

    let borrow_pool = seeded_pool(&e, 8500, 1_000_000, 1_000_000);
    let collateral_pool = seeded_pool(&e, 8500, 1_000_000, 1_000);
    let (borrow_address, collateral_address) =
        (borrow_pool.pool_address.clone(), collateral_pool.pool_address.clone());
    cvlr_assume!(borrow_address != collateral_address);

    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(
        collateral_address,
        DepositPosition {
            j_tokens: 1_000,
            collateral: nondet(),
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation
        .borrows
        .set(borrow_address, BorrowPosition { d_tokens: 900_000, originally_borrowed: 0 });
    obligation.positions_count = 2;

    let repay_amount: i128 = nondet();
    cvlr_assume!(repay_amount > 0 && repay_amount <= 1_000_000);

    if let Ok(result) =
        obligation.liquidate(&e, &mut prices, &borrow_pool, &collateral_pool, repay_amount, 0)
    {
        cvlr_assert!(result.debt_repaid >= 0);
        cvlr_assert!(result.amount_to_send_back >= 0);
        cvlr_assert!(result.debt_repaid + result.amount_to_send_back == repay_amount);
    }
}

/// **A successful liquidation seizes no more plain collateral or supply shares, and burns no more debt shares,
/// than the borrower holds**, for a position up to 1 000 000 and the pools of `split_payment`. It follows from the
/// position writes refusing a negative balance (`a_*_never_goes_negative`): an over-seizure ends in an `Err`.
#[rule]
pub fn a_liquidation_never_seizes_more_than_the_position_holds() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    crate::storage::set_min_collateral_value_cents(&e, 0);

    let borrow_pool = seeded_pool(&e, 8500, 1_000_000, 1_000_000);
    let collateral_pool = seeded_pool(&e, 8500, 1_000_000, 1_000);
    let (borrow_address, collateral_address) =
        (borrow_pool.pool_address.clone(), collateral_pool.pool_address.clone());
    cvlr_assume!(borrow_address != collateral_address);

    let (j_tokens, collateral): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 <= j_tokens && j_tokens <= 1_000_000);
    cvlr_assume!(0 <= collateral && collateral <= 1_000_000);
    let d_tokens: i128 = nondet();
    cvlr_assume!(0 < d_tokens && d_tokens <= 1_000_000);

    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(
        collateral_address,
        DepositPosition {
            j_tokens,
            collateral,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation.borrows.set(borrow_address, BorrowPosition { d_tokens, originally_borrowed: 0 });
    obligation.positions_count = 2;

    let repay_amount: i128 = nondet();
    cvlr_assume!(repay_amount > 0 && repay_amount <= 1_000_000);

    if let Ok(result) =
        obligation.liquidate(&e, &mut prices, &borrow_pool, &collateral_pool, repay_amount, 0)
    {
        cvlr_assert!(result.plain_collateral_seized >= 0);
        cvlr_assert!(result.j_tokens_seized >= 0);
        cvlr_assert!(result.d_tokens_burned >= 0);
        cvlr_assert!(result.plain_collateral_seized <= collateral);
        cvlr_assert!(result.j_tokens_seized <= j_tokens);
        cvlr_assert!(result.d_tokens_burned <= d_tokens);
    }
}

/// Reachability: a repayment of 100 000 against 900 000 debt shares, 1 000 000 plain collateral and 1 000 supply
/// shares, both prices at 10 000 000, seizes something, so `a_liquidation_never_repays_more_than_it_was_offered`
/// and `a_liquidation_never_seizes_more_than_the_position_holds` are not vacuous. Its prices and repayment are
/// those of the native `witness_a_seizing_liquidation_is_reachable`.
#[rule]
pub fn a_seizing_liquidation_is_reachable() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    crate::storage::set_min_collateral_value_cents(&e, 0);

    let borrow_pool = seeded_pool_at(&e, 8500, 1_000_000, 1_000_000, 10_000_000);
    let collateral_pool = seeded_pool_at(&e, 8500, 1_000_000, 1_000, 10_000_000);
    let (borrow_address, collateral_address) =
        (borrow_pool.pool_address.clone(), collateral_pool.pool_address.clone());
    cvlr_assume!(borrow_address != collateral_address);

    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(
        collateral_address,
        DepositPosition {
            j_tokens: 1_000,
            collateral: 1_000_000,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation
        .borrows
        .set(borrow_address, BorrowPosition { d_tokens: 900_000, originally_borrowed: 0 });
    obligation.positions_count = 2;

    let repay_amount: i128 = nondet();
    cvlr_assume!(repay_amount > 0 && repay_amount <= 1_000_000);
    cvlr_assume!(repay_amount == 100_000);

    if let Ok(result) =
        obligation.liquidate(&e, &mut prices, &borrow_pool, &collateral_pool, repay_amount, 0)
    {
        cvlr_satisfy!(result.plain_collateral_seized > 0 || result.j_tokens_seized > 0);
    }
}

/// Reachability: on the seeding of `a_liquidation_never_repays_more_than_it_was_offered_at_a_positive_floor` at a
/// 5-dollar floor, a repayment of 1 000 against 900 000 debt shares, no plain collateral and 1 000 supply shares,
/// both prices at 10 000 000, refunds part of the offer, so that rule is not vacuous: an offer below the debt is
/// refunded only where a small position is bought whole. Its values are those of the native
/// `witness_a_refunding_liquidation_at_a_positive_floor_is_reachable`.
#[rule]
pub fn a_refunding_liquidation_at_a_positive_floor_is_reachable() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let cents: i128 = nondet();
    cvlr_assume!(0 < cents && cents <= i64::MAX as i128);
    cvlr_assume!(cents == 500);
    crate::storage::set_min_collateral_value_cents(&e, cents);

    let borrow_pool = seeded_pool_at(&e, 8500, 1_000_000, 1_000_000, 10_000_000);
    let collateral_pool = seeded_pool_at(&e, 8500, 1_000_000, 1_000, 10_000_000);
    let (borrow_address, collateral_address) =
        (borrow_pool.pool_address.clone(), collateral_pool.pool_address.clone());
    cvlr_assume!(borrow_address != collateral_address);

    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(
        collateral_address,
        DepositPosition {
            j_tokens: 1_000,
            collateral: 0,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation
        .borrows
        .set(borrow_address, BorrowPosition { d_tokens: 900_000, originally_borrowed: 0 });
    obligation.positions_count = 2;

    let repay_amount: i128 = nondet();
    cvlr_assume!(repay_amount > 0 && repay_amount <= 1_000_000);
    cvlr_assume!(repay_amount == 1_000);

    if let Ok(result) =
        obligation.liquidate(&e, &mut prices, &borrow_pool, &collateral_pool, repay_amount, 0)
    {
        cvlr_satisfy!(result.amount_to_send_back > 0);
    }
}

/// **A successful liquidation accounts at least the collateral the liquidator demanded as seized**, the slippage
/// floor `min_demanded_collateral_amount` sets: the plain collateral and the token worth of the shares, not the
/// ceil-rounded shares handed over. For a position up to 1 000 000 between two pools at a token per debt share
/// and two per supply share.
#[rule]
pub fn a_liquidation_delivers_at_least_the_collateral_the_liquidator_demanded() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    crate::storage::set_min_collateral_value_cents(&e, 0);

    let borrow_pool = seeded_pool(&e, 8500, 1_000_000, 1_000_000);
    let collateral_pool = seeded_pool(&e, 8500, 1_000_000, 1_000_000);
    let (borrow_address, collateral_address) =
        (borrow_pool.pool_address.clone(), collateral_pool.pool_address.clone());
    cvlr_assume!(borrow_address != collateral_address);

    let (j_tokens, collateral): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 <= j_tokens && j_tokens <= 1_000_000);
    cvlr_assume!(0 <= collateral && collateral <= 1_000_000);
    let d_tokens: i128 = nondet();
    cvlr_assume!(0 < d_tokens && d_tokens <= 1_000_000);

    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(
        collateral_address,
        DepositPosition {
            j_tokens,
            collateral,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation.borrows.set(borrow_address, BorrowPosition { d_tokens, originally_borrowed: 0 });
    obligation.positions_count = 2;

    let (repay_amount, demanded): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(repay_amount > 0 && repay_amount <= 1_000_000);
    cvlr_assume!(0 <= demanded && demanded <= 1_000_000);

    if let Ok(result) = obligation.liquidate(
        &e,
        &mut prices,
        &borrow_pool,
        &collateral_pool,
        repay_amount,
        demanded,
    ) {
        cvlr_assert!(
            result.plain_collateral_seized + result.tokens_from_j_tokens_seized >= demanded
        );
    }
}

/// Reachability: a repayment of 10 000 demanding 1 000 against 900 000 debt shares, 1 000 000 plain collateral and
/// 1 000 supply shares, both prices at 10 000 000, goes through, so the rule above is not vacuous at a non-zero
/// demand. Its prices and demand are those of the native
/// `witness_a_liquidation_honoring_a_non_zero_demand_is_reachable`.
#[rule]
pub fn a_liquidation_honoring_a_non_zero_demand_is_reachable() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    crate::storage::set_min_collateral_value_cents(&e, 0);

    let borrow_pool = seeded_pool_at(&e, 8500, 1_000_000, 1_000_000, 10_000_000);
    let collateral_pool = seeded_pool_at(&e, 8500, 1_000_000, 1_000_000, 10_000_000);
    let (borrow_address, collateral_address) =
        (borrow_pool.pool_address.clone(), collateral_pool.pool_address.clone());
    cvlr_assume!(borrow_address != collateral_address);

    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(
        collateral_address,
        DepositPosition {
            j_tokens: 1_000,
            collateral: 1_000_000,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation
        .borrows
        .set(borrow_address, BorrowPosition { d_tokens: 900_000, originally_borrowed: 0 });
    obligation.positions_count = 2;

    let demanded: i128 = nondet();
    cvlr_assume!(demanded > 0 && demanded <= 1_000);
    cvlr_assume!(demanded == 1_000);

    cvlr_satisfy!(
        obligation
            .liquidate(&e, &mut prices, &borrow_pool, &collateral_pool, 10_000, demanded)
            .is_ok()
    );
}

/// Seeds a `unit_rate_pool` at 8 500 bps close LTV of 1 000 000 shares of each kind against 1 000 000 tokens idle
/// and `total_borrowed` lent, at a price in `1..=10_000_000`, stamped as accrued in this ledger.
fn accrued_pool(e: &Env, total_borrowed: i128) -> soroban_sdk::Address {
    let mut pool = unit_rate_pool(e, 8500, 1_000_000, 1_000_000, any_price());
    pool.last_accrual_timestamp = e.ledger().timestamp();
    pool.total_borrowed = total_borrowed;
    crate::storage::set_pool(e, &pool.pool_address, &pool);
    pool.pool_address
}

/// A borrower holding `1..=1_000_000` supply shares and no plain collateral against `1..=1_000_000` debt shares
/// worth 1.3 tokens each, at a zero dust floor, an insolvency LTV of 9 500 bps and four positions at most, and a
/// liquidator other than the borrower. The pools are two distinct `accrued_pool`s, so `process_liquidate`'s accrual
/// is a no-op.
fn seeded_share_only_liquidation(
    e: &Env,
) -> (
    crate::obligation::ObligationKey,
    soroban_sdk::Address,
    soroban_sdk::Address,
    soroban_sdk::Address,
) {
    crate::storage::set_min_collateral_value_cents(e, 0);
    crate::storage::set_max_positions(e, 4);
    crate::storage::set_insolvency_ltv_bps(e, 9_500);

    // Debt shares at 1.3 tokens: at one token each, retiring `debt_repaid` shares in place of
    // `d_tokens_burned` is invisible.
    let borrow_address = accrued_pool(e, 1_300_000);
    let collateral_address = accrued_pool(e, 1_000_000);
    cvlr_assume!(borrow_address != collateral_address);

    let key = crate::obligation::ObligationKey::new(crate::spec_helpers::nondet_address(e));
    let mut obligation = Obligation::new(e);
    let (j_tokens, d_tokens): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 < j_tokens && j_tokens <= 1_000_000);
    cvlr_assume!(0 < d_tokens && d_tokens <= 1_000_000);
    obligation.deposits.set(
        collateral_address.clone(),
        DepositPosition {
            j_tokens,
            collateral: 0,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation
        .borrows
        .set(borrow_address.clone(), BorrowPosition { d_tokens, originally_borrowed: 0 });
    obligation.positions_count = 2;
    obligation.set(e, &key);

    let liquidator = crate::spec_helpers::nondet_address(e);
    cvlr_assume!(liquidator != key.user);

    (key, liquidator, borrow_address, collateral_address)
}

/// The borrower's supply shares in a pool, zero once the obligation itself is gone.
fn held_j_tokens(
    e: &Env,
    key: &crate::obligation::ObligationKey,
    pool: &soroban_sdk::Address,
) -> i128 {
    Obligation::try_get(e, key)
        .ok()
        .and_then(|o| o.deposits.get(pool.clone()))
        .map_or(0, |d| d.j_tokens)
}

/// The borrower's debt shares in a pool, on the same convention.
fn held_d_tokens(
    e: &Env,
    key: &crate::obligation::ObligationKey,
    pool: &soroban_sdk::Address,
) -> i128 {
    Obligation::try_get(e, key)
        .ok()
        .and_then(|o| o.borrows.get(pool.clone()))
        .map_or(0, |b| b.d_tokens)
}

/// **A successful `process_liquidate` moves supply shares without minting or burning them**, on
/// `seeded_share_only_liquidation`: the pool's share total holds and the borrower's loss equals the liquidator's
/// gain. Minting would dilute every other lender, burning would strand the seized value.
#[rule]
pub fn a_liquidation_moves_supply_shares_without_minting_or_burning_them() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let (key, liquidator, borrow_address, collateral_address) = seeded_share_only_liquidation(&e);
    let liquidator_key = crate::obligation::ObligationKey::new(liquidator.clone());

    let supply_before = crate::pool::Pool::try_get(&e, &collateral_address).unwrap().total_j_tokens;
    let borrower_before = held_j_tokens(&e, &key, &collateral_address);
    let liquidator_before = held_j_tokens(&e, &liquidator_key, &collateral_address);

    let (repay_amount, demanded): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(repay_amount > 0 && repay_amount <= 1_000_000);
    cvlr_assume!(0 <= demanded && demanded <= 1_000_000);
    cvlr_assume!(
        crate::processors::process_liquidate(
            &e,
            &mut prices,
            &liquidator_key,
            &key,
            &borrow_address,
            &collateral_address,
            repay_amount,
            demanded,
        )
        .is_ok()
    );

    let supply_after = crate::pool::Pool::try_get(&e, &collateral_address).unwrap().total_j_tokens;
    let borrower_after = held_j_tokens(&e, &key, &collateral_address);
    let liquidator_after = held_j_tokens(&e, &liquidator_key, &collateral_address);

    cvlr_assert!(supply_after == supply_before);
    cvlr_assert!(borrower_before - borrower_after == liquidator_after - liquidator_before);
}

/// **A successful `process_liquidate` repays debt without retiring value**, on `seeded_share_only_liquidation`:
/// the borrow pool's cash plus borrowed total holds, and the pool retires exactly the debt shares the borrower
/// loses. A gap either way is a lender's money.
#[rule]
pub fn a_liquidation_repays_debt_without_retiring_the_pools_value() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let (key, liquidator, borrow_address, collateral_address) = seeded_share_only_liquidation(&e);

    let before = crate::pool::Pool::try_get(&e, &borrow_address).unwrap();
    let (value_before, shares_before) =
        (before.total_available + before.total_borrowed, before.total_d_tokens);
    let borrower_before = held_d_tokens(&e, &key, &borrow_address);

    let (repay_amount, demanded): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(repay_amount > 0 && repay_amount <= 1_000_000);
    cvlr_assume!(0 <= demanded && demanded <= 1_000_000);
    cvlr_assume!(
        crate::processors::process_liquidate(
            &e,
            &mut prices,
            &crate::obligation::ObligationKey::new(liquidator.clone()),
            &key,
            &borrow_address,
            &collateral_address,
            repay_amount,
            demanded,
        )
        .is_ok()
    );

    let after = crate::pool::Pool::try_get(&e, &borrow_address).unwrap();
    let borrower_after = held_d_tokens(&e, &key, &borrow_address);

    cvlr_assert!(after.total_available + after.total_borrowed == value_before);
    cvlr_assert!(shares_before - after.total_d_tokens == borrower_before - borrower_after);
}

/// Reachability: on `seeded_share_only_liquidation`, a `process_liquidate` repaying 100 000 against 900 000 debt
/// shares and 500 000 supply shares, both prices at 10 000 000, goes through and leaves the liquidator holding
/// supply shares, so the two rules above are not vacuous. Its pins are those of the native
/// `witness_a_liquidation_seizing_supply_shares_through_the_entry_point_is_reachable`.
#[rule]
pub fn a_liquidation_seizing_supply_shares_through_the_entry_point_is_reachable() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let (key, liquidator, borrow_address, collateral_address) = seeded_share_only_liquidation(&e);
    let liquidator_key = crate::obligation::ObligationKey::new(liquidator.clone());
    crate::certora_spec::external::pin_price(&e, &borrow_address, 10_000_000);
    crate::certora_spec::external::pin_price(&e, &collateral_address, 10_000_000);
    cvlr_assume!(held_j_tokens(&e, &key, &collateral_address) == 500_000);
    cvlr_assume!(held_d_tokens(&e, &key, &borrow_address) == 900_000);
    let untouched = |address: &soroban_sdk::Address| {
        let pool = crate::pool::Pool::try_get(&e, address).unwrap();
        pool.total_collateral == 0 && pool.operation_fees_sum == 0
    };
    cvlr_assume!(untouched(&borrow_address) && untouched(&collateral_address));
    cvlr_assume!(
        !e.storage().persistent().has(&crate::storage::DataKey::Obligation(liquidator_key.clone()))
    );

    let repay_amount: i128 = nondet();
    cvlr_assume!(repay_amount > 0 && repay_amount <= 1_000_000);
    cvlr_assume!(repay_amount == 100_000);
    cvlr_assume!(
        crate::processors::process_liquidate(
            &e,
            &mut prices,
            &liquidator_key,
            &key,
            &borrow_address,
            &collateral_address,
            repay_amount,
            0,
        )
        .is_ok()
    );

    cvlr_satisfy!(held_j_tokens(&e, &liquidator_key, &collateral_address) > 0);
}

/// The same shape as `seeded_share_only_liquidation`, but the position holds `1..=1_000_000` plain collateral
/// beside up to 1 000 000 shares, and a debt share is worth one token. A seizure takes the plain part first and the
/// shares only for what it outruns.
fn seeded_mixed_collateral_liquidation(
    e: &Env,
) -> (
    crate::obligation::ObligationKey,
    soroban_sdk::Address,
    soroban_sdk::Address,
    soroban_sdk::Address,
) {
    crate::storage::set_min_collateral_value_cents(e, 0);
    crate::storage::set_max_positions(e, 4);
    crate::storage::set_insolvency_ltv_bps(e, 9_500);

    let borrow_address = accrued_pool(e, 1_000_000);
    let collateral_address = accrued_pool(e, 1_000_000);
    cvlr_assume!(borrow_address != collateral_address);

    let key = crate::obligation::ObligationKey::new(crate::spec_helpers::nondet_address(e));
    let mut obligation = Obligation::new(e);
    let (j_tokens, collateral, d_tokens): (i128, i128, i128) = (nondet(), nondet(), nondet());
    cvlr_assume!(0 <= j_tokens && j_tokens <= 1_000_000);
    cvlr_assume!(0 < collateral && collateral <= 1_000_000);
    cvlr_assume!(0 < d_tokens && d_tokens <= 1_000_000);
    obligation.deposits.set(
        collateral_address.clone(),
        DepositPosition {
            j_tokens,
            collateral,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation
        .borrows
        .set(borrow_address.clone(), BorrowPosition { d_tokens, originally_borrowed: 0 });
    obligation.positions_count = 2;
    obligation.set(e, &key);

    let liquidator = crate::spec_helpers::nondet_address(e);
    cvlr_assume!(liquidator != key.user);

    (key, liquidator, borrow_address, collateral_address)
}

/// The borrower's plain collateral in a pool, zero once the obligation itself is gone.
fn held_collateral(
    e: &Env,
    key: &crate::obligation::ObligationKey,
    pool: &soroban_sdk::Address,
) -> i128 {
    Obligation::try_get(e, key)
        .ok()
        .and_then(|o| o.deposits.get(pool.clone()))
        .map_or(0, |d| d.collateral)
}

/// **A successful `process_liquidate` debits the collateral pool's plain-collateral total by exactly the plain
/// collateral the borrower loses**, never the shares seized beside it, on `seeded_mixed_collateral_liquidation`.
/// The supply cap reads the field, and the pool getters publish it.
#[rule]
pub fn a_liquidation_debits_the_collateral_pools_total() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let (key, liquidator, borrow_address, collateral_address) =
        seeded_mixed_collateral_liquidation(&e);

    let total_before =
        crate::pool::Pool::try_get(&e, &collateral_address).unwrap().total_collateral;
    let held_before = held_collateral(&e, &key, &collateral_address);

    let (repay_amount, demanded): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(repay_amount > 0 && repay_amount <= 1_000_000);
    cvlr_assume!(0 <= demanded && demanded <= 1_000_000);
    cvlr_assume!(
        crate::processors::process_liquidate(
            &e,
            &mut prices,
            &crate::obligation::ObligationKey::new(liquidator.clone()),
            &key,
            &borrow_address,
            &collateral_address,
            repay_amount,
            demanded,
        )
        .is_ok()
    );

    let total_after = crate::pool::Pool::try_get(&e, &collateral_address).unwrap().total_collateral;
    let held_after = held_collateral(&e, &key, &collateral_address);

    cvlr_assert!(total_before - total_after == held_before - held_after);
}
