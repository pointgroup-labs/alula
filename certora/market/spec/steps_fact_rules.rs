//! The facts the `certora-steps` build's valuation, accrual, health and fee-payout summaries grant, and the power
//! table, each proved on the kept original over the build's other summaries.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::{Env, token::TokenClient};

use crate::{
    certora_spec::{
        external::plan_fee_payouts,
        spec_helpers::nondet_address,
        steps::{self, FEE_SHARE_BOUND, reset},
    },
    constants::BPS_FACTOR,
    error::MCError,
    math_utils,
    obligation::{BorrowPosition, DepositPosition, Obligation, accrue_interest_on_pool},
    oracle,
    processors::pay_fee_beneficiary_unsummarized,
};

fn holds(
    amount: i128,
    scalar_bps: i128,
    price: i128,
    decimals: u32,
    value: Result<i128, MCError>,
) -> bool {
    match value {
        Err(error) => error == MCError::OverOrUnderflow,
        Ok(value) => {
            (decimals != 7 || amount < 0 || scalar_bps < 0 || price < 0 || value >= 0)
                && (amount != 0 && scalar_bps != 0 || value == 0)
        }
    }
}

/// **A floor valuation is at least zero for an amount and a scale of at least zero at 7 decimals, and zero for an
/// amount or a scale of zero at any**, at a price the feed answered; once the price is read, its only refusal is an
/// overflow.
#[rule]
pub fn a_floor_valuation_keeps_the_sign_and_the_zero_it_is_given() {
    reset();
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = steps::any_stored_pool(&e);
    let (amount, scalar_bps): (i128, i128) = (nondet(), nondet());
    // Reading the price first caches it, so the valuation reads the same price.
    let price = oracle::get_asset_price(&e, &mut prices, &pool.token_address);
    cvlr_assume!(price.is_ok());
    let value =
        Obligation::original_asset_value_scaled_floor(&e, &mut prices, amount, &pool, scalar_bps);
    cvlr_assert!(holds(amount, scalar_bps, price.unwrap(), pool.token_decimals, value));
}

/// **A ceiling valuation keeps the same sign and zero**, at a price the feed answered, its only refusal an overflow.
#[rule]
pub fn a_ceiling_valuation_keeps_the_sign_and_the_zero_it_is_given() {
    reset();
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = steps::any_stored_pool(&e);
    let (amount, scalar_bps): (i128, i128) = (nondet(), nondet());
    // Reading the price first caches it, so the valuation reads the same price.
    let price = oracle::get_asset_price(&e, &mut prices, &pool.token_address);
    cvlr_assume!(price.is_ok());
    let value =
        Obligation::original_asset_value_scaled_ceil(&e, &mut prices, amount, &pool, scalar_bps);
    cvlr_assert!(holds(amount, scalar_bps, price.unwrap(), pool.token_decimals, value));
}

/// **The power table is the power** for every decimals count up to 38.
#[rule]
pub fn the_power_table_is_the_power() {
    let decimals: u32 = nondet();
    cvlr_assume!(decimals <= 38);
    cvlr_assert!(math_utils::pow10(decimals) == 10_i128.pow(decimals));
}

/// **Accruing one pool writes at most that pool and no obligation, refuses only with five codes, and a
/// refusal writes nothing.** The record moves only by writes, and `Obligation::accrue_interest` runs this step once
/// per borrow key and once per deposit key, so its summary (`steps::obligation_accrue_interest`) is this frame,
/// composed.
#[rule]
pub fn accruing_one_pool_writes_only_that_pool() {
    reset();
    let e = Env::default();
    let target = nondet_address(&e);
    steps::count_writes();

    let outcome = accrue_interest_on_pool(&e, &target);

    let (pool_writes, last, obligation_writes) = steps::writes();
    cvlr_assert!(obligation_writes == 0);
    match outcome {
        Ok(()) => cvlr_assert!(pool_writes == 1 && last == Some(target)),
        Err(error) => {
            cvlr_assert!(pool_writes == 0);
            cvlr_assert!(matches!(
                error,
                MCError::PoolDoesNotExist
                    | MCError::InternalError
                    | MCError::InvalidInputAmount
                    | MCError::InvalidLoanPoolConfig
                    | MCError::OverOrUnderflow
            ));
        }
    }
}

/// **A collateral health term is zero for a pool scaled out, and at least zero for a non-negative position,
/// scale and pool debt at 7 decimals**; `steps::HealthSum` takes the first fact. The price is read through an
/// empty map, so it is the feed's, validated positive.
// Nested on purpose: joined, the sign tests fold into one test of `a | b`, which the bitwise abstraction loses.
#[allow(clippy::collapsible_if)]
#[rule]
pub fn a_collateral_term_is_zero_scaled_out_and_never_negative_on_non_negative_inputs() {
    reset();
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = steps::any_stored_pool(&e);
    let position = DepositPosition {
        j_tokens: nondet(),
        collateral: nondet(),
        originally_deposited: nondet(),
        last_scarcity_withdraw_ts: nondet(),
    };
    let scalar_bps: i128 = nondet();

    let term = Obligation::collateral_term(&e, &mut prices, &pool, &position, scalar_bps);

    if let Ok(term) = term {
        if scalar_bps == 0 {
            cvlr_assert!(term == 0);
        }
        if position.j_tokens >= 0 {
            if position.collateral >= 0 {
                if scalar_bps >= 0 {
                    if pool.total_borrowed >= 0 {
                        if pool.token_decimals == 7 {
                            cvlr_assert!(term >= 0);
                        }
                    }
                }
            }
        }
    }
}

/// **A debt health term is zero for a pool scaled out, and at least zero for a non-negative position, scale
/// and pool debt at 7 decimals.**
// Nested on purpose: joined, the sign tests fold into one test of `a | b`, which the bitwise abstraction loses.
#[allow(clippy::collapsible_if)]
#[rule]
pub fn a_debt_term_is_zero_scaled_out_and_never_negative_on_non_negative_inputs() {
    reset();
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = steps::any_stored_pool(&e);
    let position = BorrowPosition { d_tokens: nondet(), originally_borrowed: nondet() };
    let scalar_bps: i128 = nondet();

    let term = Obligation::debt_term(&e, &mut prices, &pool, &position, scalar_bps);

    if let Ok(term) = term {
        if scalar_bps == 0 {
            cvlr_assert!(term == 0);
        }
        if position.d_tokens >= 0 {
            if scalar_bps >= 0 {
                if pool.total_borrowed >= 0 {
                    if pool.token_decimals == 7 {
                        cvlr_assert!(term >= 0);
                    }
                }
            }
        }
    }
}

/// **The health limit is zero for an obligation whose collateral does not exceed its debt, else `i128::MAX` for an
/// asset scaled out, and it refuses only with the health loop's five codes** (`steps::any_health_code`) **or the
/// floor's `OracleDecimalsUnsupported`**: over the two sums' steps, as the limit read them (`steps::last_limit_sums`).
#[rule]
pub fn the_health_limit_is_zero_underwater_and_unbounded_scaled_out() {
    reset();
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = steps::any_stored_pool(&e);
    let obligation = steps::any_stored_obligation(&e);
    let scalar_bps: i128 = nondet();

    match obligation.original_health_limit(&e, &mut prices, &pool, scalar_bps) {
        Ok(limit) => {
            let (collateral, debt) = steps::last_limit_sums();
            if collateral <= debt {
                cvlr_assert!(limit == 0);
            } else if scalar_bps == 0 {
                cvlr_assert!(limit == i128::MAX);
            }
        }
        Err(error) => cvlr_assert!(matches!(
            error,
            MCError::InternalError
                | MCError::OracleDoesNotKnowAssetPrice
                | MCError::NonPositiveOraclePrice
                | MCError::OracleStalePrice
                | MCError::OverOrUnderflow
                | MCError::OracleDecimalsUnsupported
        )),
    }
}

/// One fee payout pass on its original, to an arbitrary beneficiary, fund and token.
fn run_payout_pass(e: &Env, tolerant: bool, bucket: i128, share_bps: u32) -> Result<i128, MCError> {
    let (token, fund, beneficiary) = (nondet_address(e), nondet_address(e), nondet_address(e));
    pay_fee_beneficiary_unsummarized(
        e,
        &TokenClient::new(e, &token),
        &e.current_contract_address(),
        &fund,
        &token,
        bucket,
        tolerant,
        beneficiary,
        share_bps,
    )
}

/// **A fee payout pass writes no pool and no obligation, and refuses only with an overflow**, whatever the
/// bucket, share and mode.
#[rule]
pub fn a_fee_payout_pass_writes_nothing_and_refuses_only_by_overflow() {
    reset();
    let e = Env::default();
    let (tolerant, planned, received): (bool, bool, bool) = (nondet(), nondet(), nondet());
    if planned {
        plan_fee_payouts(&e, received);
    }
    let (bucket, share_bps): (i128, u32) = (nondet(), nondet());
    steps::count_writes();

    let outcome = run_payout_pass(&e, tolerant, bucket, share_bps);

    let (pool_writes, _, obligation_writes) = steps::writes();
    cvlr_assert!(pool_writes == 0 && obligation_writes == 0);
    cvlr_assert!(outcome.is_ok() || outcome == Err(MCError::OverOrUnderflow));
}

/// **A fee payout pass pays exactly its floored share, or nothing**, as the code's `fixed_mul_floor` answers it: an
/// overflow of the share refused, nothing for a zero share or a tolerant transfer planned refused, and the share for a
/// strict transfer or one planned accepted.
#[rule]
pub fn a_fee_payout_pass_pays_exactly_its_floored_share() {
    reset();
    let e = Env::default();
    let (tolerant, planned, received): (bool, bool, bool) = (nondet(), nondet(), nondet());
    if planned {
        plan_fee_payouts(&e, received);
    }
    let (bucket, share_bps): (i128, u32) = (nondet(), nondet());

    let outcome = run_payout_pass(&e, tolerant, bucket, share_bps);

    let Some(amount) = bucket.fixed_mul_floor(share_bps as i128, BPS_FACTOR) else {
        cvlr_assert!(outcome == Err(MCError::OverOrUnderflow));
        return;
    };
    cvlr_assert!(!(amount == 0 || tolerant && planned && !received) || outcome == Ok(0));
    cvlr_assert!(!(!tolerant || planned && received) || outcome == Ok(amount));
    cvlr_assert!(outcome == Ok(0) || outcome == Ok(amount));
}

/// **For a bucket in `0..=FEE_SHARE_BOUND` the floored share is the truncated product**, which the pass's summary
/// computes with no overflow test.
#[rule]
pub fn a_fee_share_inside_the_share_bound_is_the_truncated_product() {
    let (bucket, share_bps): (i128, u32) = (nondet(), nondet());
    cvlr_assume!(0 <= bucket && bucket <= FEE_SHARE_BOUND);
    cvlr_assert!(
        bucket.fixed_mul_floor(share_bps as i128, BPS_FACTOR)
            == Some(bucket.wrapping_mul(share_bps as i128) / BPS_FACTOR)
    );
}
