//! The pool's write methods, each on a `spec_helpers::nondet_pool`. Each delta rule pins an exact delta, since an
//! inequality would pass a writer moving the right way by the wrong amount. The borrow, withdrawal and
//! collateral-removal payouts, the repay and liquidation refunds and the seized supply shares are free of the gross
//! amounts, so a writer reading the wrong field cannot pass. The delta rules draw amounts in
//! `0..=i64::MAX` and assert on a write that succeeds; `a_referrer_fee_is_never_booked_to_the_protocol` draws any
//! non-negative referrer fee and asserts the outcome too.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{
    obligation::{
        AddCollateralResult, BorrowResult, DepositResult, LiquidationResult, OperationFees,
        RemoveCollateralResult, RepayResult, WithdrawResult,
    },
    spec_helpers::nondet_pool,
    storage,
};

/// Fees the protocol would accept, up to `i64::MAX`: a referrer takes part of the fee, never more than the fee.
fn nondet_fees() -> OperationFees {
    let (fee_sum, referrer_fee): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 <= referrer_fee && referrer_fee <= fee_sum);
    cvlr_assume!(fee_sum <= i64::MAX as i128);
    OperationFees { fee_sum, referrer_fee }
}

/// **A deposit adds exactly what was deposited to the idle liquidity and exactly the shares it issued**, and
/// books only the protocol's part of the fee.
#[rule]
pub fn a_deposit_moves_exactly_its_own_amounts() {
    let e = Env::default();
    let mut pool = nondet_pool(&e);
    let fees = nondet_fees();
    let (j_tokens_to_issue, deposited): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 <= deposited && deposited <= i64::MAX as i128);
    cvlr_assume!(0 <= j_tokens_to_issue && j_tokens_to_issue <= i64::MAX as i128);

    let (available_before, j_before, fees_before) =
        (pool.total_available, pool.total_j_tokens, pool.operation_fees_sum);
    let protocol_fee = fees.fee_sum - fees.referrer_fee;

    let result = DepositResult { j_tokens_to_issue, deposited, operation_fees: fees };
    cvlr_assume!(pool.deposit(&e, &result).is_ok());

    cvlr_assert!(pool.total_available == available_before + deposited);
    cvlr_assert!(pool.total_j_tokens == j_before + j_tokens_to_issue);
    cvlr_assert!(pool.operation_fees_sum == fees_before + protocol_fee);
}

/// **A borrow does not move the supply base, while idle liquidity covers the take-rate bucket before and after**:
/// it shifts liquidity from idle to lent.
#[rule]
pub fn a_borrow_leaves_the_supply_base_untouched() {
    let e = Env::default();
    let mut pool = nondet_pool(&e);
    cvlr_assume!(pool.take_rate_fees_sum <= pool.total_available);
    let fees = nondet_fees();
    let (d_tokens_to_issue, borrower_new_debt): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 <= borrower_new_debt && borrower_new_debt <= i64::MAX as i128);
    cvlr_assume!(0 <= d_tokens_to_issue && d_tokens_to_issue <= i64::MAX as i128);

    let supply_before = pool.total_supply().unwrap();
    let (available_before, borrowed_before, d_before, fees_before) =
        (pool.total_available, pool.total_borrowed, pool.total_d_tokens, pool.operation_fees_sum);
    let protocol_fee = fees.fee_sum - fees.referrer_fee;

    let result = BorrowResult {
        d_tokens_to_issue,
        borrower_new_debt,
        borrower_to_receive: nondet(),
        operation_fees: fees,
    };
    cvlr_assume!(pool.total_available - borrower_new_debt >= pool.take_rate_fees_sum);
    cvlr_assume!(pool.borrow(&e, &result).is_ok());

    cvlr_assert!(pool.total_supply().unwrap() == supply_before);
    cvlr_assert!(pool.total_available == available_before - borrower_new_debt);
    cvlr_assert!(pool.total_borrowed == borrowed_before + borrower_new_debt);
    cvlr_assert!(pool.total_d_tokens == d_before + d_tokens_to_issue);
    cvlr_assert!(pool.operation_fees_sum == fees_before + protocol_fee);
}

/// **A withdrawal removes exactly the liquidity it took and exactly the shares it burned**, and books only the
/// protocol's part of the fee.
#[rule]
pub fn a_withdrawal_moves_exactly_its_own_amounts() {
    let e = Env::default();
    let mut pool = nondet_pool(&e);
    let fees = nondet_fees();
    let (j_tokens_to_burn, deposit_decrease): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 <= deposit_decrease && deposit_decrease <= i64::MAX as i128);
    cvlr_assume!(0 <= j_tokens_to_burn && j_tokens_to_burn <= i64::MAX as i128);

    let (available_before, j_before, fees_before) =
        (pool.total_available, pool.total_j_tokens, pool.operation_fees_sum);
    let protocol_fee = fees.fee_sum - fees.referrer_fee;

    let result = WithdrawResult {
        j_tokens_to_burn,
        deposit_decrease,
        withdrawer_to_receive: nondet(),
        operation_fees: fees,
    };
    cvlr_assume!(pool.withdraw(&e, &result).is_ok());

    cvlr_assert!(pool.total_available == available_before - deposit_decrease);
    cvlr_assert!(pool.total_j_tokens == j_before - j_tokens_to_burn);
    cvlr_assert!(pool.operation_fees_sum == fees_before + protocol_fee);
}

/// **A repayment does not move the supply base, while idle liquidity covers the take-rate bucket**: it shifts
/// liquidity from lent back to idle.
#[rule]
pub fn a_repayment_leaves_the_supply_base_untouched() {
    let e = Env::default();
    let mut pool = nondet_pool(&e);
    cvlr_assume!(pool.take_rate_fees_sum <= pool.total_available);
    let fees = nondet_fees();
    let (d_tokens_to_burn, debt_repaid): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 <= debt_repaid && debt_repaid <= i64::MAX as i128);
    cvlr_assume!(0 <= d_tokens_to_burn && d_tokens_to_burn <= i64::MAX as i128);

    let supply_before = pool.total_supply().unwrap();
    let (available_before, borrowed_before, d_before, j_before, fees_before) = (
        pool.total_available,
        pool.total_borrowed,
        pool.total_d_tokens,
        pool.total_j_tokens,
        pool.operation_fees_sum,
    );
    let protocol_fee = fees.fee_sum - fees.referrer_fee;

    let result = RepayResult {
        d_tokens_to_burn,
        debt_repaid,
        amount_to_send_back: nondet(),
        operation_fees: fees,
    };
    cvlr_assume!(pool.repay(&e, &result).is_ok());

    cvlr_assert!(pool.total_supply().unwrap() == supply_before);
    cvlr_assert!(pool.total_available == available_before + debt_repaid);
    cvlr_assert!(pool.total_borrowed == borrowed_before - debt_repaid);
    cvlr_assert!(pool.total_d_tokens == d_before - d_tokens_to_burn);
    cvlr_assert!(pool.total_j_tokens == j_before);
    cvlr_assert!(pool.operation_fees_sum == fees_before + protocol_fee);
}

/// **Adding or removing collateral moves the collateral total by exactly its amount and nothing a supply share
/// is priced from**, and books only the protocol's part of the fee.
#[rule]
pub fn a_collateral_write_moves_only_the_collateral_total() {
    let e = Env::default();
    let mut pool = nondet_pool(&e);
    let fees = nondet_fees();
    let amount: i128 = nondet();
    cvlr_assume!(0 <= amount && amount <= i64::MAX as i128);

    let (available, borrowed, j, collateral, fees_bucket, fees_before) = (
        pool.total_available,
        pool.total_borrowed,
        pool.total_j_tokens,
        pool.total_collateral,
        pool.take_rate_fees_sum,
        pool.operation_fees_sum,
    );
    let protocol_fee = fees.fee_sum - fees.referrer_fee;
    let adding: bool = nondet();
    if adding {
        let result = AddCollateralResult { added_collateral: amount, operation_fees: fees };
        cvlr_assume!(pool.add_collateral(&e, &result).is_ok());
    } else {
        let result = RemoveCollateralResult {
            collateral_decrease: amount,
            collateral_remover_to_receive: nondet(),
            operation_fees: fees,
        };
        cvlr_assume!(pool.remove_collateral(&e, &result).is_ok());
    }

    cvlr_assert!(
        pool.total_collateral == if adding { collateral + amount } else { collateral - amount }
    );
    cvlr_assert!(pool.total_available == available);
    cvlr_assert!(pool.total_borrowed == borrowed);
    cvlr_assert!(pool.total_j_tokens == j);
    cvlr_assert!(pool.take_rate_fees_sum == fees_bucket);
    cvlr_assert!(pool.operation_fees_sum == fees_before + protocol_fee);
}

/// **A liquidation's two pool writes leave the supply base where it was**, while idle liquidity covers the
/// take-rate bucket: the repayment shifts exactly the repaid amount from lent back to idle and retires exactly the
/// burned debt shares; the redemption moves the collateral total by exactly the seized plain collateral.
#[rule]
pub fn a_liquidations_pool_writes_leave_the_supply_base_untouched() {
    let e = Env::default();
    let mut pool = nondet_pool(&e);
    cvlr_assume!(pool.take_rate_fees_sum <= pool.total_available);
    let (debt_repaid, d_tokens_burned, plain_collateral_seized): (i128, i128, i128) =
        (nondet(), nondet(), nondet());
    cvlr_assume!(0 <= debt_repaid && debt_repaid <= i64::MAX as i128);
    cvlr_assume!(0 <= d_tokens_burned && d_tokens_burned <= i64::MAX as i128);
    cvlr_assume!(0 <= plain_collateral_seized && plain_collateral_seized <= i64::MAX as i128);

    let supply_before = pool.total_supply().unwrap();
    let (available_before, borrowed_before, d_before) =
        (pool.total_available, pool.total_borrowed, pool.total_d_tokens);
    let (j_before, collateral_before) = (pool.total_j_tokens, pool.total_collateral);
    let result = LiquidationResult {
        debt_repaid,
        amount_to_send_back: nondet(),
        d_tokens_burned,
        plain_collateral_seized,
        j_tokens_seized: nondet(),
        tokens_from_j_tokens_seized: nondet(),
    };
    cvlr_assume!(pool.liquidation_repay_debt(&e, &result).is_ok());
    cvlr_assume!(pool.liquidation_redeem_collateral(&e, &result).is_ok());

    cvlr_assert!(pool.total_supply().unwrap() == supply_before);
    cvlr_assert!(pool.total_available == available_before + debt_repaid);
    cvlr_assert!(pool.total_borrowed == borrowed_before - debt_repaid);
    cvlr_assert!(pool.total_d_tokens == d_before - d_tokens_burned);
    cvlr_assert!(pool.total_j_tokens == j_before);
    cvlr_assert!(pool.total_collateral == collateral_before - plain_collateral_seized);
}

/// **Booking an operation fee moves the fee bucket by exactly its amount and nothing a supply share is priced
/// from**: the one pool write a batch's settlement makes, for its flash fee.
#[rule]
pub fn booking_an_operation_fee_moves_only_the_fee_bucket() {
    let e = Env::default();
    let mut pool = nondet_pool(&e);
    let fee: i128 = nondet();
    cvlr_assume!(0 <= fee && fee <= i64::MAX as i128);
    let (bucket, available, borrowed, shares, take_rate_fees) = (
        pool.operation_fees_sum,
        pool.total_available,
        pool.total_borrowed,
        pool.total_j_tokens,
        pool.take_rate_fees_sum,
    );

    cvlr_assume!(pool.adjust_operation_fees_sum(&e, fee).is_ok());

    cvlr_assert!(pool.operation_fees_sum == bucket + fee);
    cvlr_assert!(pool.total_available == available);
    cvlr_assert!(pool.total_borrowed == borrowed);
    cvlr_assert!(pool.total_j_tokens == shares);
    cvlr_assert!(pool.take_rate_fees_sum == take_rate_fees);
}

/// **A referrer's share never becomes the protocol's, and a referrer fee above the whole fee is refused**: on a
/// zero-amount deposit into a pool no other check refuses, the write succeeds exactly when the fee covers it.
#[rule]
pub fn a_referrer_fee_is_never_booked_to_the_protocol() {
    let e = Env::default();
    let mut pool = nondet_pool(&e);
    // The rule tests the outcome, so it excludes every other refusal of a zero-amount `deposit`: negative totals,
    // liquidity under the flash reservation, and fee-bucket overflow (both sums bounded by `i64::MAX`).
    cvlr_assume!(0 <= pool.total_j_tokens);
    cvlr_assume!(0 <= pool.total_available);
    cvlr_assume!(0 <= pool.operation_fees_sum && pool.operation_fees_sum <= i64::MAX as i128);
    // The prover's initial storage is arbitrary, so `get_flash_reserved`'s `unwrap_or(0)` may read any reservation.
    storage::set_flash_reserved(&e, &pool.pool_address, 0);
    let (fee_sum, referrer_fee): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 <= fee_sum && fee_sum <= i64::MAX as i128);
    cvlr_assume!(0 <= referrer_fee);

    let fees_before = pool.operation_fees_sum;
    let result = DepositResult {
        j_tokens_to_issue: 0,
        deposited: 0,
        operation_fees: OperationFees { fee_sum, referrer_fee },
    };
    let outcome = pool.deposit(&e, &result);

    cvlr_assert!(outcome.is_ok() == (referrer_fee <= fee_sum));
    cvlr_assert!(
        outcome.is_err() || pool.operation_fees_sum == fees_before + fee_sum - referrer_fee
    );
}

/// Reachability: a successful deposit write of a positive amount raises the pool's idle liquidity.
#[rule]
pub fn a_moving_write_is_reachable() {
    let e = Env::default();
    let mut pool = nondet_pool(&e);
    let deposited: i128 = nondet();
    cvlr_assume!(deposited > 0 && deposited <= i64::MAX as i128);

    let before = pool.total_available;
    let result = DepositResult {
        j_tokens_to_issue: 1,
        deposited,
        operation_fees: OperationFees { fee_sum: 0, referrer_fee: 0 },
    };
    cvlr_assume!(pool.deposit(&e, &result).is_ok());

    cvlr_satisfy!(pool.total_available > before);
}
