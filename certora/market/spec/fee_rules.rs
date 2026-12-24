//! Fee distribution: the contract's own accounting, which an unresolved token transfer cannot launder, in the
//! keeper's strict mode and the setters' tolerant one, which skips a beneficiary that cannot receive. Steps builds
//! run each payout pass as `steps::pay_fee_beneficiary` (proved on the original in `steps_fact_rules.rs` and
//! `fee_fact_rules.rs`).

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Address, Env, Map};

use crate::{
    certora_spec::external::plan_fee_payouts,
    pool::Pool,
    processors::process_distribute_pool_fees,
    spec_helpers::{nondet_address, nondet_pool},
    storage,
};

/// A single beneficiary taking the whole bucket, or no map at all.
fn maybe_one_beneficiary(e: &Env) -> Option<Map<Address, u32>> {
    nondet::<bool>().then(|| {
        let mut beneficiaries: Map<Address, u32> = Map::new(e);
        beneficiaries.set(nondet_address(e), 10_000);
        beneficiaries
    })
}

/// No take-rate map, one beneficiary taking the whole bucket, or a 3 333 / 6 667 split. The split's floored
/// payouts can sum below the bucket, which separates retiring the bucket from retiring the payouts; its shares are
/// constants the steps' payout pass takes by case, so its products stay linear.
fn maybe_split_beneficiaries(e: &Env) -> Option<Map<Address, u32>> {
    if nondet::<bool>() {
        return maybe_one_beneficiary(e);
    }
    let (first, second) = (nondet_address(e), nondet_address(e));
    cvlr_assume!(first != second);
    let mut beneficiaries: Map<Address, u32> = Map::new(e);
    beneficiaries.set(first, 3_333);
    beneficiaries.set(second, 6_667);
    Some(beneficiaries)
}

/// A pool stamped now, with a share total in `1..=i64::MAX`, a take-rate bucket within its cash and an operation
/// bucket in `0..=i64::MAX`, each of its two beneficiary maps present or not, so both the payout and the silent path
/// run. Only the take-rate payout moves `total_available`, so only that map is split.
fn seeded_pool(e: &Env) -> soroban_sdk::Address {
    // A payout reads the insurance fund through a getter that panics when unset; seeding it keeps every path.
    storage::set_insurance_fund(e, &nondet_address(e));
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    cvlr_assume!(pool.total_j_tokens > 0 && pool.total_j_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.take_rate_fees_sum <= pool.total_available);
    cvlr_assume!(pool.operation_fees_sum >= 0 && pool.operation_fees_sum <= i64::MAX as i128);
    pool.last_accrual_timestamp = e.ledger().timestamp();
    pool.config.fee_config.take_rate_beneficiaries = maybe_split_beneficiaries(e);
    pool.config.fee_config.operation_fee_beneficiaries = maybe_one_beneficiary(e);
    storage::set_pool(e, &pool.pool_address, &pool);
    pool.pool_address
}

/// Paying out a `seeded_pool`'s fees leaves the lenders' claim, its supply and share total, exactly as it was,
/// whether no beneficiary, one, or a split is named, and whether or not each can receive.
#[rule]
pub fn distributing_fees_leaves_the_lenders_claim_alone() {
    let e = Env::default();
    let address = seeded_pool(&e);
    let tolerant: bool = nondet();

    let before = Pool::try_get(&e, &address).unwrap();
    let (supply_before, shares_before) = (before.total_supply().unwrap(), before.total_j_tokens);

    cvlr_assume!(process_distribute_pool_fees(&e, address.clone(), tolerant).is_ok());

    let after = Pool::try_get(&e, &address).unwrap();
    cvlr_assert!(after.total_supply().unwrap() == supply_before);
    cvlr_assert!(after.total_j_tokens == shares_before);
}

/// A distribution from a `seeded_pool` never grows a fee bucket nor drives one below zero, whether or not a
/// beneficiary is named or can receive.
#[rule]
pub fn distributing_fees_never_grows_a_bucket() {
    let e = Env::default();
    let address = seeded_pool(&e);
    let tolerant: bool = nondet();

    let before = Pool::try_get(&e, &address).unwrap();
    let (take_rate_before, operation_before) =
        (before.take_rate_fees_sum, before.operation_fees_sum);

    cvlr_assume!(process_distribute_pool_fees(&e, address.clone(), tolerant).is_ok());

    let after = Pool::try_get(&e, &address).unwrap();
    cvlr_assert!(after.take_rate_fees_sum <= take_rate_before);
    cvlr_assert!(after.operation_fees_sum <= operation_before);
    cvlr_assert!(after.take_rate_fees_sum >= 0);
    cvlr_assert!(after.operation_fees_sum >= 0);
}

/// The same pool with both beneficiary maps explicitly absent.
fn pool_without_beneficiaries(e: &Env) -> soroban_sdk::Address {
    let address = seeded_pool(e);
    let mut pool = Pool::try_get(e, &address).unwrap();
    pool.config.fee_config.take_rate_beneficiaries = None;
    pool.config.fee_config.operation_fee_beneficiaries = None;
    storage::set_pool(e, &address, &pool);

    address
}

/// **Distributing a pool's positive take-rate fees with nobody to pay reports success and leaves both fee buckets
/// and the cash as they were.** This pins behavior, not a guard: a keeper reading only the return value records
/// the fees as paid while `take_rate_fees_sum` keeps growing.
#[rule]
pub fn distributing_fees_without_beneficiaries_reports_success_and_moves_nothing() {
    let e = Env::default();
    let address = pool_without_beneficiaries(&e);

    let before = Pool::try_get(&e, &address).unwrap();
    cvlr_assume!(before.take_rate_fees_sum > 0);

    cvlr_assert!(process_distribute_pool_fees(&e, address.clone(), nondet()).is_ok());

    let after = Pool::try_get(&e, &address);
    cvlr_assert!(after.is_ok());
    if let Ok(after) = after {
        cvlr_assert!(after.take_rate_fees_sum == before.take_rate_fees_sum);
        cvlr_assert!(after.operation_fees_sum == before.operation_fees_sum);
        cvlr_assert!(after.total_available == before.total_available);
    }
}

/// **A distribution retires exactly the floored shares it pays**: remainders and refused tolerant shares stay in
/// the bucket, and only the take-rate payout lowers `total_available`. Scope: buckets in `0..=i64::MAX`, take rate
/// to one beneficiary or a 3 333 / 6 667 split, operation fees to one, all tolerant payouts received or all refused.
#[rule]
pub fn a_distribution_retires_exactly_the_floored_shares_it_pays() {
    let e = Env::default();
    let (tolerant, received): (bool, bool) = (nondet(), nondet());
    plan_fee_payouts(&e, received);
    storage::set_insurance_fund(&e, &nondet_address(&e));

    let mut pool = nondet_pool(&e);
    pool.token_address = pool.pool_address.clone();
    pool.last_accrual_timestamp = e.ledger().timestamp();
    let (take, operation) = (pool.take_rate_fees_sum, pool.operation_fees_sum);
    cvlr_assume!(0 <= take && take <= i64::MAX as i128);
    cvlr_assume!(0 <= operation && operation <= i64::MAX as i128);

    let (first, second) = (nondet_address(&e), nondet_address(&e));
    cvlr_assume!(first != second);
    let split: bool = nondet();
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
