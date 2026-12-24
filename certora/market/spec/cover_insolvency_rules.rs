//! The insolvency criterion ahead of a bad-debt cover, `Obligation::require_insolvent`: debt the seizable
//! collateral still covers is left to liquidation, so a stranger cannot have a position socialized while a
//! liquidator would take it. The criterion rules take a debt whose value answers.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{
    certora_spec::spec_helpers::{nondet_address, nondet_pool},
    constants::BPS_FACTOR,
    error::MCError,
    obligation::{BorrowPosition, DepositPosition, Obligation, ObligationKey},
    oracle::{self, Prices},
    pool::Pool,
    storage,
};

/// The highest price `seeded_pool` draws.
const PRICE_BAND: i128 = 10_000_000;

/// A stored `nondet_pool`, its token at its own address, at a price the rule puts in the `Prices` map: where the
/// criterion ahead leaves a deposit pool's price, and assumed for a debt pool, so no feed is read here. Its
/// collateral is seizable exactly when `seizable`: a close LTV in `1..=BPS_FACTOR`, else zero. The price
/// (`1..=PRICE_BAND`) and the share totals (positive, within `i64::MAX`) stay in the band where scaling a value by
/// `BPS_FACTOR`, which the criterion does to every term, cannot overflow; the fee claim stays within cash.
fn seeded_pool(e: &Env, prices: &mut Prices, seizable: bool) -> Pool {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    cvlr_assume!(pool.total_j_tokens > 0 && pool.total_j_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.total_d_tokens > 0 && pool.total_d_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.take_rate_fees_sum <= pool.total_available);

    let close_ltv_bps: i128 = nondet();
    cvlr_assume!(close_ltv_bps <= BPS_FACTOR);
    cvlr_assume!(if seizable { close_ltv_bps > 0 } else { close_ltv_bps == 0 });
    pool.config.health_config.close_ltv_bps = close_ltv_bps;

    let price: i128 = nondet();
    cvlr_assume!(0 < price && price <= PRICE_BAND);
    prices.set(pool.token_address.clone(), price);
    storage::set_pool(e, &pool.pool_address, &pool);
    pool
}

/// Gives the obligation a deposit in `pool` of zero up to the pool's share total and zero up to `i64::MAX` plain;
/// returns the pool as stored and the deposit.
fn placed_deposit(e: &Env, obligation: &mut Obligation, pool: &Pool) -> (Pool, DepositPosition) {
    let pool = Pool::try_get(e, &pool.pool_address).unwrap();
    place_deposit(obligation, pool)
}

/// `placed_deposit` on a pool already read from storage.
fn place_deposit(obligation: &mut Obligation, pool: Pool) -> (Pool, DepositPosition) {
    let (j_tokens, collateral): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 <= j_tokens && j_tokens <= pool.total_j_tokens);
    cvlr_assume!(0 <= collateral && collateral <= i64::MAX as i128);
    let deposit = DepositPosition { j_tokens, collateral, ..Default::default() };
    obligation.deposits.set(pool.pool_address.clone(), deposit);
    (pool, deposit)
}

/// The deposit's tokens and their floored value (`oracle::get_asset_value_floor`), both assumed to answer;
/// `a_seizable_deposit_is_worth_its_floored_value_to_the_cover_criterion` ties that value to the criterion's term.
fn deposit_worth(
    e: &Env,
    prices: &mut Prices,
    pool: &Pool,
    deposit: &DepositPosition,
) -> (i128, i128) {
    let tokens =
        pool.compute_tokens_from_j_tokens_floor(e, deposit.j_tokens).unwrap() + deposit.collateral;
    let value =
        oracle::get_asset_value_floor(e, prices, tokens, &pool.token_address, pool.token_decimals)
            .unwrap();
    (tokens, value)
}

/// `placed_deposit`, returning the deposit's floored value.
fn seeded_deposit(e: &Env, prices: &mut Prices, obligation: &mut Obligation, pool: &Pool) -> i128 {
    let (pool, deposit) = placed_deposit(e, obligation, pool);
    deposit_worth(e, prices, &pool, &deposit).1
}

/// **The criterion returns `BadDebtCoverageCriterionIsNotMet` exactly when the seizable collateral's floored
/// value is positive and at least the debt's**, over three distinct `seeded_pool`s: one borrow of up to its pool's
/// debt shares whose value answers, one deposit a liquidator could take and one in a pool that cannot be seized,
/// both deposits' floored values answering. The unseizable deposit never counts, and a seizable deposit worth
/// nothing never refuses, even against a debt worth nothing.
#[rule]
pub fn a_cover_is_refused_while_the_seizable_collateral_covers_the_debt() {
    let e = Env::default();
    let mut prices = Prices::new(&e);
    let (seizable, unseizable, debt_pool) = (
        seeded_pool(&e, &mut prices, true),
        seeded_pool(&e, &mut prices, false),
        seeded_pool(&e, &mut prices, true),
    );
    cvlr_assume!(seizable.pool_address != unseizable.pool_address);
    cvlr_assume!(seizable.pool_address != debt_pool.pool_address);
    cvlr_assume!(unseizable.pool_address != debt_pool.pool_address);

    let mut obligation = Obligation::new(&e);
    let seizable_value = seeded_deposit(&e, &mut prices, &mut obligation, &seizable);
    let _unseizable_value = seeded_deposit(&e, &mut prices, &mut obligation, &unseizable);
    let d_tokens: i128 = nondet();
    cvlr_assume!(0 < d_tokens && d_tokens <= debt_pool.total_d_tokens);
    obligation
        .borrows
        .set(debt_pool.pool_address.clone(), BorrowPosition { d_tokens, ..Default::default() });
    obligation.positions_count = 3;
    obligation.set(&e, &ObligationKey::new(nondet_address(&e)));

    let debt_value = obligation.compute_debt_value(&e, &mut prices);
    cvlr_assume!(debt_value.is_ok());
    let debt_value = debt_value.unwrap_or_default();

    let outcome = obligation.require_insolvent(&e, &mut prices);

    cvlr_assert!(
        (outcome == Err(MCError::BadDebtCoverageCriterionIsNotMet))
            == (seizable_value > 0 && seizable_value >= debt_value)
    );
}

/// Whether `read` carries every field of `written` the cover criterion and its valuations read.
fn reads_back(read: &Pool, written: &Pool) -> bool {
    read.pool_address == written.pool_address
        && read.token_address == written.token_address
        && read.token_decimals == written.token_decimals
        && read.total_available == written.total_available
        && read.total_borrowed == written.total_borrowed
        && read.take_rate_fees_sum == written.take_rate_fees_sum
        && read.total_j_tokens == written.total_j_tokens
        && read.total_d_tokens == written.total_d_tokens
        && read.config.health_config.close_ltv_bps == written.config.health_config.close_ltv_bps
}

/// **A pool `seeded_pool` stores reads back with every field the cover criterion reads** (modeled build): the
/// read-back `seeded_seizable` assumes.
#[rule]
pub fn a_seeded_pool_reads_back_what_the_cover_criterion_reads() {
    let e = Env::default();
    let mut prices = Prices::new(&e);
    let seeded = seeded_pool(&e, &mut prices, nondet());
    let read = Pool::try_get(&e, &seeded.pool_address);
    cvlr_assert!(matches!(read, Ok(read) if reads_back(&read, &seeded)));
}

/// A deposit `seeded_seizable` placed: its pool as stored, the position, its tokens and their floored value.
struct Seizable {
    pool: Pool,
    deposit: DepositPosition,
    tokens: i128,
    value: i128,
}

/// The seizable pool, priced and stored, its read-back assumed to carry what the criterion reads
/// (`a_seeded_pool_reads_back_what_the_cover_criterion_reads`), and an obligation holding only its deposit, with
/// the deposit's floored value: `a_seizable_deposit_is_worth_its_floored_value_to_the_cover_criterion`'s seeding.
fn seeded_seizable(e: &Env) -> (Prices, Obligation, Seizable) {
    let mut prices = Prices::new(e);
    let seeded = seeded_pool(e, &mut prices, true);
    let pool = Pool::try_get(e, &seeded.pool_address).unwrap();
    // Held: a_seeded_pool_reads_back_what_the_cover_criterion_reads; without it the decode loses the totals' bounds.
    cvlr_assume!(reads_back(&pool, &seeded));
    let mut obligation = Obligation::new(e);
    let (pool, deposit) = place_deposit(&mut obligation, pool);
    let (tokens, value) = deposit_worth(e, &mut prices, &pool, &deposit);
    (prices, obligation, Seizable { pool, deposit, tokens, value })
}

/// `a_cover_is_refused_while_the_seizable_collateral_covers_the_debt`'s obligation, stored, with the values its
/// criterion compares, the debt's assumed to answer. The seizable pool is seeded first, by `seeded_seizable`, so
/// `a_seizable_deposit_is_worth_its_floored_value_to_the_cover_criterion` holds where it is assumed; the other pools,
/// at other keys, leave the original's states unchanged. The unseizable deposit is placed but not valued, as the
/// criterion skips its pool, so the parts hold on a superset of the original's paths.
fn priced_cover(e: &Env) -> (Obligation, Prices, i128, i128) {
    let (mut prices, mut obligation, seized) = seeded_seizable(e);
    let (seizable, seizable_value) = (seized.pool, seized.value);
    // Held: a_seizable_deposit_is_worth_its_floored_value_to_the_cover_criterion, so the criterion's term is
    // this code on the same reads and no part relates the floored valuation to the scaled one.
    cvlr_assume!(obligation.compute_collateral_value(e, &mut prices) == Ok(seizable_value));
    let (unseizable, debt_pool) =
        (seeded_pool(e, &mut prices, false), seeded_pool(e, &mut prices, true));
    cvlr_assume!(seizable.pool_address != unseizable.pool_address);
    cvlr_assume!(seizable.pool_address != debt_pool.pool_address);
    cvlr_assume!(unseizable.pool_address != debt_pool.pool_address);

    placed_deposit(e, &mut obligation, &unseizable);
    let d_tokens: i128 = nondet();
    cvlr_assume!(0 < d_tokens && d_tokens <= debt_pool.total_d_tokens);
    obligation
        .borrows
        .set(debt_pool.pool_address.clone(), BorrowPosition { d_tokens, ..Default::default() });
    obligation.positions_count = 3;
    obligation.set(e, &ObligationKey::new(nondet_address(e)));

    let debt_value = obligation.compute_debt_value(e, &mut prices);
    cvlr_assume!(debt_value.is_ok());
    (obligation, prices, seizable_value, debt_value.unwrap_or_default())
}

/// Part 1 of 3 of `a_cover_is_refused_while_the_seizable_collateral_covers_the_debt`, on `priced_cover`: seizable
/// collateral worth something and at least the debt returns `BadDebtCoverageCriterionIsNotMet`.
#[rule]
pub fn a_cover_is_refused_when_the_seizable_collateral_covers_the_debt() {
    let e = Env::default();
    let (obligation, mut prices, seizable_value, debt_value) = priced_cover(&e);
    cvlr_assume!(seizable_value > 0 && seizable_value >= debt_value);
    let outcome = obligation.require_insolvent(&e, &mut prices);
    cvlr_assert!(outcome == Err(MCError::BadDebtCoverageCriterionIsNotMet));
}

/// Part 2 of 3: seizable collateral worth something but less than the debt never returns
/// `BadDebtCoverageCriterionIsNotMet`.
#[rule]
pub fn a_cover_is_admitted_when_the_seizable_collateral_falls_short_of_the_debt() {
    let e = Env::default();
    let (obligation, mut prices, seizable_value, debt_value) = priced_cover(&e);
    cvlr_assume!(seizable_value > 0 && seizable_value < debt_value);
    let outcome = obligation.require_insolvent(&e, &mut prices);
    cvlr_assert!(outcome != Err(MCError::BadDebtCoverageCriterionIsNotMet));
}

/// Part 3 of 3: seizable collateral worth nothing never returns `BadDebtCoverageCriterionIsNotMet`, whatever the
/// unseizable deposit is worth.
#[rule]
pub fn a_cover_is_admitted_when_the_seizable_collateral_is_worth_nothing() {
    let e = Env::default();
    let (obligation, mut prices, seizable_value, _) = priced_cover(&e);
    cvlr_assume!(seizable_value <= 0);
    let outcome = obligation.require_insolvent(&e, &mut prices);
    cvlr_assert!(outcome != Err(MCError::BadDebtCoverageCriterionIsNotMet));
}

/// **The criterion values a seizable deposit at what `a_cover_is_refused_while_the_seizable_collateral_covers_the_debt`
/// compares**, on `seeded_seizable`, the link `priced_cover` assumes: a one-deposit `compute_collateral_value`,
/// whose one term is `compute_pool_collateral_value_scaled` at `BPS_FACTOR`, is the floored value of the tokens.
/// Assumes the value bound `a_seizable_deposit_is_worth_little_enough_to_scale_by_the_bps_factor` proves.
#[rule]
pub fn a_seizable_deposit_is_worth_its_floored_value_to_the_cover_criterion() {
    let e = Env::default();
    let (mut prices, obligation, Seizable { value, .. }) = seeded_seizable(&e);
    // Held: a_seizable_deposit_is_worth_little_enough_to_scale_by_the_bps_factor, the bound the term's scaling needs.
    cvlr_assume!(0 <= value && value <= i128::MAX / BPS_FACTOR);
    cvlr_assert!(obligation.compute_collateral_value(&e, &mut prices) == Ok(value));
}

/// **A seizable deposit is worth little enough to scale by `BPS_FACTOR`**, on `seeded_seizable`: its floored value
/// is at least zero and at most `i128::MAX / BPS_FACTOR`, so the criterion's scaling of it cannot overflow. Assumes
/// `no_shares_are_worth_no_tokens`, `more_shares_are_worth_no_less`, `no_holding_is_worth_more_than_the_pool` and
/// `a_floored_valuation_at_a_banded_price_is_at_most_the_amount_times_the_band`.
#[rule]
pub fn a_seizable_deposit_is_worth_little_enough_to_scale_by_the_bps_factor() {
    let e = Env::default();
    let (prices, _, Seizable { pool, deposit, tokens, value }) = seeded_seizable(&e);
    // Held, each where its own premise holds: no_shares_are_worth_no_tokens, more_shares_are_worth_no_less and
    // no_holding_is_worth_more_than_the_pool put the share worth between nothing and the supply, and
    // a_floored_valuation_at_a_banded_price_is_at_most_the_amount_times_the_band bounds the value.
    let supply = pool.total_supply().unwrap();
    let (shares, total_shares) = (deposit.j_tokens, pool.total_j_tokens);
    if 0 <= shares && shares <= total_shares && 0 < total_shares && 0 <= supply {
        let none = Pool::compute_tokens_from_shares_floor(&e, 0, total_shares, supply);
        let worth = Pool::compute_tokens_from_shares_floor(&e, shares, total_shares, supply);
        cvlr_assume!(none == Ok(0));
        if let (Ok(none), Ok(worth)) = (none, worth) {
            cvlr_assume!(worth <= supply && none <= worth);
        }
    }
    let price = prices.get(pool.token_address.clone());
    let banded =
        prices.len() == 1 && matches!(price, Some(price) if 0 < price && price <= PRICE_BAND);
    if banded && 0 <= tokens && tokens <= i128::MAX / PRICE_BAND {
        cvlr_assume!(0 <= value && value <= tokens * PRICE_BAND);
    }
    cvlr_assert!(0 <= value && value <= i128::MAX / BPS_FACTOR);
}

/// **A floored valuation that answers, at a price in `seeded_pool`'s band, is at least zero and at most the amount
/// times the band's top**, for any amount from zero to `i128::MAX / PRICE_BAND` and any decimals.
#[rule]
pub fn a_floored_valuation_at_a_banded_price_is_at_most_the_amount_times_the_band() {
    let e = Env::default();
    let token = nondet_address(&e);
    let mut prices = Prices::new(&e);
    let price: i128 = nondet();
    cvlr_assume!(0 < price && price <= PRICE_BAND);
    prices.set(token.clone(), price);
    let (amount, decimals): (i128, u32) = (nondet(), nondet());
    cvlr_assume!(0 <= amount && amount <= i128::MAX / PRICE_BAND);
    let value = oracle::get_asset_value_floor(&e, &mut prices, amount, &token, decimals);
    if let Ok(value) = value {
        cvlr_assert!(0 <= value && value <= amount * PRICE_BAND);
    }
}
