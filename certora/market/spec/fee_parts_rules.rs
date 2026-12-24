//! `a_distribution_retires_exactly_the_floored_shares_it_pays` over the steps build by parts: the same
//! pool, maps, modes and assertions, one take-rate map shape and one payout outcome each, a payout being made
//! unless a tolerant one is refused. The four parts state the rule.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Address, Env, Map};

use crate::{
    certora_spec::{
        external::plan_fee_payouts,
        steps::{fee_shares_by_case, reset},
    },
    pool::Pool,
    processors::process_distribute_pool_fees,
    spec_helpers::{nondet_address, nondet_pool},
    storage,
};

/// The rule's body, at the map shapes and modes `case` admits: `case(split, tolerant, received)`.
fn retires_where(case: impl Fn(bool, bool, bool) -> bool) {
    let e = Env::default();
    let (tolerant, received): (bool, bool) = (nondet(), nondet());
    plan_fee_payouts(&e, received);
    storage::set_insurance_fund(&e, &nondet_address(&e));

    let mut pool = nondet_pool(&e);
    pool.token_address = pool.pool_address.clone();
    pool.last_accrual_timestamp = e.ledger().timestamp();
    // The same cash and buckets, in the `0..=i64::MAX` that `nondet_pool` and the assumptions below leave them,
    // drawn with their zero high bits explicit.
    let low = || (nondet::<u64>() >> 1) as i128;
    (pool.total_available, pool.take_rate_fees_sum, pool.operation_fees_sum) =
        (low(), low(), low());
    let (take, operation) = (pool.take_rate_fees_sum, pool.operation_fees_sum);
    cvlr_assume!(0 <= take && take <= i64::MAX as i128);
    cvlr_assume!(0 <= operation && operation <= i64::MAX as i128);

    let (first, second) = (nondet_address(&e), nondet_address(&e));
    cvlr_assume!(first != second);
    let split: bool = nondet();
    cvlr_assume!(case(split, tolerant, received));
    let mut take_rate: Map<Address, u32> = Map::new(&e);
    let take_paid = if split {
        take_rate.set(first.clone(), 3_333);
        take_rate.set(second, 6_667);
        take * 3_333 / 10_000 + take * 6_667 / 10_000
    } else {
        take_rate.set(first.clone(), 10_000);
        take
    };
    let mut operations: Map<Address, u32> = Map::new(&e);
    operations.set(first, 10_000);
    pool.config.fee_config.take_rate_beneficiaries = Some(take_rate);
    pool.config.fee_config.operation_fee_beneficiaries = Some(operations);
    storage::set_pool(&e, &pool.pool_address, &pool);

    let pays = received || !tolerant;
    let take_paid = if pays && pool.total_available > take { take_paid } else { 0 };
    let operation_paid = if pays { operation } else { 0 };

    cvlr_assume!(process_distribute_pool_fees(&e, pool.pool_address.clone(), tolerant).is_ok());

    let after = Pool::try_get(&e, &pool.pool_address).unwrap();
    cvlr_assert!(after.take_rate_fees_sum == take - take_paid);
    cvlr_assert!(after.total_available == pool.total_available - take_paid);
    cvlr_assert!(after.operation_fees_sum == operation - operation_paid);
}

/// The paying parts: no tolerant payout refused.
fn paid(tolerant: bool, received: bool) -> bool {
    received || !tolerant
}

/// **A distribution paying one beneficiary retires exactly its floored share**, over steps. Part 1 of 4 of
/// `a_distribution_retires_exactly_the_floored_shares_it_pays`.
#[rule]
pub fn a_distribution_paying_one_beneficiary_retires_exactly_its_floored_share_over_steps() {
    reset();
    fee_shares_by_case(true);
    retires_where(|split, tolerant, received| !split && paid(tolerant, received));
}

/// **A distribution paying a 3 333 / 6 667 split retires exactly the floored shares**, over steps. Part 2 of 4.
#[rule]
pub fn a_distribution_paying_a_split_retires_exactly_the_floored_shares_over_steps() {
    reset();
    fee_shares_by_case(true);
    retires_where(|split, tolerant, received| split && paid(tolerant, received));
}

/// **A distribution one beneficiary refuses retires nothing of either bucket**, over steps. Part 3 of 4.
#[rule]
pub fn a_distribution_refused_by_one_beneficiary_retires_nothing_over_steps() {
    reset();
    fee_shares_by_case(true);
    retires_where(|split, tolerant, received| !split && !paid(tolerant, received));
}

/// **A distribution a split refuses retires nothing of either bucket**, over steps. Part 4 of 4.
#[rule]
pub fn a_distribution_refused_by_a_split_retires_nothing_over_steps() {
    reset();
    fee_shares_by_case(true);
    retires_where(|split, tolerant, received| split && !paid(tolerant, received));
}
