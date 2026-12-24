//! Position bookkeeping and the operation-fee split.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{
    constants::BPS_FACTOR,
    obligation::{BorrowPosition, DepositPosition, Obligation, compute_operation_fees},
    pool::PoolFeeConfig,
    spec_helpers::nondet_address,
};

/// **A fresh obligation holds nothing**: it reads as empty and as no borrower, the no-deposit, no-borrow and
/// no-cover-request gates pass, and `require_borrow_exists` refuses.
#[rule]
pub fn a_fresh_obligation_holds_no_positions() {
    let e = Env::default();
    let obligation = Obligation::new(&e);
    let pool = nondet_address(&e);

    cvlr_assert!(obligation.is_empty());
    cvlr_assert!(!obligation.borrow_exists());
    cvlr_assert!(obligation.require_no_borrow_position_exists(&pool).is_ok());
    cvlr_assert!(obligation.require_no_deposit_position_exists(&pool).is_ok());
    cvlr_assert!(obligation.require_no_active_cover_bad_debt_requests_exists().is_ok());
    cvlr_assert!(obligation.require_borrow_exists().is_err());
}

/// **A deposit closes only its own pool's deposit gate, and no borrow gate.**
#[rule]
pub fn each_position_gate_reads_its_own_map() {
    let e = Env::default();
    let mut obligation = Obligation::new(&e);
    let pool = nondet_address(&e);
    let other = nondet_address(&e);

    let j_tokens: i128 = nondet();
    obligation.deposits.set(
        pool.clone(),
        DepositPosition {
            j_tokens,
            collateral: nondet(),
            originally_deposited: nondet(),
            last_scarcity_withdraw_ts: 0,
        },
    );

    cvlr_assert!(obligation.require_no_deposit_position_exists(&pool).is_err());
    cvlr_assert!(obligation.require_no_borrow_position_exists(&pool).is_ok());
    cvlr_assert!(!obligation.borrow_exists());
    cvlr_assume!(other != pool);
    cvlr_assert!(obligation.require_no_deposit_position_exists(&other).is_ok());
}

/// **A borrow anywhere makes the obligation a borrower, and only the borrow gate of that pool closes.**
#[rule]
pub fn a_borrow_is_seen_only_where_it_was_taken() {
    let e = Env::default();
    let mut obligation = Obligation::new(&e);
    let pool = nondet_address(&e);
    let other = nondet_address(&e);

    obligation
        .borrows
        .set(pool.clone(), BorrowPosition { d_tokens: nondet(), originally_borrowed: nondet() });

    cvlr_assert!(obligation.borrow_exists());
    cvlr_assert!(obligation.require_borrow_exists().is_ok());
    cvlr_assert!(obligation.require_no_borrow_position_exists(&pool).is_err());
    cvlr_assert!(obligation.require_no_deposit_position_exists(&pool).is_ok());
    cvlr_assume!(other != pool);
    cvlr_assert!(obligation.require_no_borrow_position_exists(&other).is_ok());
}

/// **With no referrer, a fee at a rate of at most 10 000 bps on an amount in `0..=i64::MAX` lies between zero and
/// that amount**, and nothing is split off.
#[rule]
pub fn a_fee_never_exceeds_the_amount_it_is_charged_on() {
    let e = Env::default();
    let _ = &e;
    let original_amount: i128 = nondet();
    let fee_bps: u32 = nondet();
    cvlr_assume!(0 <= original_amount && original_amount <= i64::MAX as i128);
    cvlr_assume!((fee_bps as i128) <= BPS_FACTOR);

    let fees =
        compute_operation_fees(original_amount, fee_bps, &None, &PoolFeeConfig::default()).unwrap();

    cvlr_assert!(fees.fee_sum >= 0);
    cvlr_assert!(fees.fee_sum <= original_amount);
    cvlr_assert!(fees.referrer_fee == 0);
}

/// **With no referrer, a zero rate on an amount in `0..=i64::MAX`, or any rate on a zero amount, charges nothing.**
#[rule]
pub fn nothing_is_charged_on_a_zero_amount_or_a_zero_rate() {
    let original_amount: i128 = nondet();
    let fee_bps: u32 = nondet();
    cvlr_assume!(0 <= original_amount && original_amount <= i64::MAX as i128);

    let config = PoolFeeConfig::default();
    let zero_rate = compute_operation_fees(original_amount, 0, &None, &config).unwrap();
    let zero_amount = compute_operation_fees(0, fee_bps, &None, &config).unwrap();

    cvlr_assert!(zero_rate.fee_sum == 0 && zero_rate.referrer_fee == 0);
    cvlr_assert!(zero_amount.fee_sum == 0 && zero_amount.referrer_fee == 0);
}

/// Reachability: a positive fee, so `a_fee_never_exceeds_the_amount_it_is_charged_on` is not only about a zero
/// fee.
#[rule]
pub fn a_charged_fee_is_reachable() {
    let original_amount: i128 = nondet();
    let fee_bps: u32 = nondet();
    cvlr_assume!(original_amount > 0 && original_amount <= i64::MAX as i128);
    cvlr_assume!(0 < fee_bps && (fee_bps as i128) <= BPS_FACTOR);

    let fees =
        compute_operation_fees(original_amount, fee_bps, &None, &PoolFeeConfig::default()).unwrap();

    cvlr_satisfy!(fees.fee_sum > 0);
}

/// **The refusal reads the result, not the delta**: a deposit's j-token count refuses a negative result with
/// `InternalError`, unchanged, and an uncomputable one with `OverOrUnderflow`, and a count already negative refuses
/// even a zero delta.
#[rule]
pub fn a_position_adjustment_is_refused_exactly_when_the_result_would_be_negative_or_overflow() {
    let e = Env::default();
    let current: i128 = nondet();
    let delta: i128 = nondet();
    let mut position = DepositPosition {
        j_tokens: current,
        collateral: 0,
        originally_deposited: 0,
        last_scarcity_withdraw_ts: 0,
    };

    let outcome = position.adjust_j_tokens(&e, delta);

    match current.checked_add(delta) {
        None => cvlr_assert!(outcome == Err(crate::error::MCError::OverOrUnderflow)),
        Some(sum) if sum < 0 => {
            cvlr_assert!(outcome == Err(crate::error::MCError::InternalError));
            cvlr_assert!(position.j_tokens == current);
        }
        Some(sum) => cvlr_assert!(outcome.is_ok() && position.j_tokens == sum),
    }
}

/// **One refusal rule, three fields**: on the same input, the three adjustments agree on the outcome, the error
/// and the resulting value.
#[rule]
pub fn the_three_position_adjustments_share_one_refusal_rule() {
    let e = Env::default();
    let current: i128 = nondet();
    let delta: i128 = nondet();

    let mut deposit = DepositPosition {
        j_tokens: current,
        collateral: current,
        originally_deposited: current,
        last_scarcity_withdraw_ts: 0,
    };
    let mut sibling = deposit;
    let mut borrow = BorrowPosition { d_tokens: current, originally_borrowed: current };

    let by_j_tokens = deposit.adjust_j_tokens(&e, delta);
    let by_collateral = sibling.adjust_collateral(&e, delta);
    let by_d_tokens = borrow.adjust_d_tokens(&e, delta);

    cvlr_assert!(by_j_tokens == by_collateral);
    cvlr_assert!(by_collateral == by_d_tokens);
    cvlr_assert!(deposit.j_tokens == sibling.collateral);
    cvlr_assert!(sibling.collateral == borrow.d_tokens);
}

/// **No cross-talk**: a successful adjustment moves its own field by exactly the delta and leaves every sibling
/// field byte-identical.
#[rule]
pub fn a_successful_position_adjustment_moves_only_its_own_field() {
    let e = Env::default();
    let delta: i128 = nondet();
    let last_scarcity_withdraw_ts: u64 = nondet();
    let before = DepositPosition {
        j_tokens: nondet(),
        collateral: nondet(),
        originally_deposited: nondet(),
        last_scarcity_withdraw_ts,
    };

    let mut moved_j_tokens = before;
    if moved_j_tokens.adjust_j_tokens(&e, delta).is_ok() {
        cvlr_assert!(Some(moved_j_tokens.j_tokens) == before.j_tokens.checked_add(delta));
    } else {
        cvlr_assert!(moved_j_tokens.j_tokens == before.j_tokens);
    }
    cvlr_assert!(moved_j_tokens.collateral == before.collateral);
    cvlr_assert!(moved_j_tokens.originally_deposited == before.originally_deposited);
    cvlr_assert!(moved_j_tokens.last_scarcity_withdraw_ts == last_scarcity_withdraw_ts);

    let mut moved_collateral = before;
    if moved_collateral.adjust_collateral(&e, delta).is_ok() {
        cvlr_assert!(Some(moved_collateral.collateral) == before.collateral.checked_add(delta));
    } else {
        cvlr_assert!(moved_collateral.collateral == before.collateral);
    }
    cvlr_assert!(moved_collateral.j_tokens == before.j_tokens);
    cvlr_assert!(moved_collateral.originally_deposited == before.originally_deposited);
    cvlr_assert!(moved_collateral.last_scarcity_withdraw_ts == last_scarcity_withdraw_ts);

    let originally_borrowed: i128 = nondet();
    let mut moved_d_tokens = BorrowPosition { d_tokens: nondet(), originally_borrowed };
    let d_tokens_before = moved_d_tokens.d_tokens;
    if moved_d_tokens.adjust_d_tokens(&e, delta).is_ok() {
        cvlr_assert!(Some(moved_d_tokens.d_tokens) == d_tokens_before.checked_add(delta));
    } else {
        cvlr_assert!(moved_d_tokens.d_tokens == d_tokens_before);
    }
    cvlr_assert!(moved_d_tokens.originally_borrowed == originally_borrowed);
}

/// Reachability: `adjust_j_tokens` refusing a negative result with `InternalError`, a branch of
/// `a_position_adjustment_is_refused_exactly_when_the_result_would_be_negative_or_overflow`.
#[rule]
pub fn a_refused_position_adjustment_is_reachable() {
    let e = Env::default();
    let current: i128 = nondet();
    let delta: i128 = nondet();
    cvlr_assume!(current >= 0 && delta < 0);
    let mut position = DepositPosition {
        j_tokens: current,
        collateral: 0,
        originally_deposited: 0,
        last_scarcity_withdraw_ts: 0,
    };

    let outcome = position.adjust_j_tokens(&e, delta);

    cvlr_satisfy!(outcome == Err(crate::error::MCError::InternalError));
}

/// **With no referrer, the fee on a non-negative amount refuses exactly when the i128 product `amount * fee_bps`
/// overflows**: at a 100 % rate, above 17014118346046923173168730371588410.
#[rule]
pub fn a_fee_is_refused_exactly_when_the_amount_times_the_rate_overflows() {
    let amount: i128 = nondet();
    let fee_bps: u32 = nondet();
    cvlr_assume!(amount >= 0);

    let fees = compute_operation_fees(amount, fee_bps, &None, &PoolFeeConfig::default());

    cvlr_assert!(fees.is_err() == amount.checked_mul(fee_bps as i128).is_none());
}

/// **At a 1 bps fee, a whole-fee referrer split refuses the top 5 727 amounts, `i128::MAX` included, whose
/// protocol-only fee computes**: paying the referrer re-multiplies the fee by `BPS_FACTOR`.
#[rule]
pub fn a_full_referrer_split_is_refused_on_fees_the_protocol_alone_would_take() {
    let e = Env::default();
    let referrer = nondet_address(&e);
    let mut referrers = soroban_sdk::Map::new(&e);
    referrers.set(referrer.clone(), BPS_FACTOR as u32);
    let config = PoolFeeConfig { referrers: Some(referrers), ..PoolFeeConfig::default() };

    let amount: i128 = nondet();
    cvlr_assume!(amount >= 0);

    cvlr_assert!(compute_operation_fees(amount, 1, &None, &PoolFeeConfig::default()).is_ok());
    cvlr_assert!(
        compute_operation_fees(amount, 1, &Some(referrer), &config).is_err()
            == (amount > 170_141_183_460_469_231_731_687_303_715_884_100_000)
    );
}
