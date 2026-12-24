//! Pairs of independent derivations of one quantity that must agree, which pins a rounding direction without
//! naming it: `obligation.rs`'s `compute_asset_value_scaled_{floor,ceil}` against `oracle.rs`'s
//! `get_asset_value_{floor,ceil}`, and `Pool`'s share price through `SorobanFixedPoint` against its `FixedPoint`
//! one, two call sites of the same i128 `mul_div` with its first two operands swapped. Beside them, a bound on the
//! collateral a position can free.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{
    constants::BPS_FACTOR,
    error::MCError,
    math_utils::MathUtils,
    obligation::{BorrowPosition, DepositPosition, Obligation},
    oracle,
    pool::Pool,
    spec_helpers::nondet_pool,
    storage,
};

// Calls the modular build summarizes as steps, taken there as their originals so the `_over_modular`
// restatements run these rules' exact text; elsewhere each is the plain call.
#[cfg(feature = "certora-modular")]
macro_rules! debt_value {
    ($obligation:expr, $e:expr, $prices:expr) => {
        $obligation.compute_debt_value_unsummarized($e, $prices)
    };
}
#[cfg(not(feature = "certora-modular"))]
macro_rules! debt_value {
    ($obligation:expr, $e:expr, $prices:expr) => {
        $obligation.compute_debt_value($e, $prices)
    };
}
#[cfg(feature = "certora-modular")]
macro_rules! collateral_value {
    ($obligation:expr, $e:expr, $prices:expr) => {
        $obligation.compute_collateral_value_unsummarized($e, $prices)
    };
}
#[cfg(not(feature = "certora-modular"))]
macro_rules! collateral_value {
    ($obligation:expr, $e:expr, $prices:expr) => {
        $obligation.compute_collateral_value($e, $prices)
    };
}
// `Pool::compute_tokens_from_{d,j}_tokens_*`'s one-line bodies over the original share conversion.
#[cfg(feature = "certora-modular")]
macro_rules! tokens_from_d_tokens_ceil {
    ($pool:expr, $e:expr, $d_tokens:expr) => {
        Pool::original_tokens_from_shares_ceil(
            $e,
            $d_tokens,
            $pool.total_d_tokens,
            $pool.total_borrowed,
        )
    };
}
#[cfg(not(feature = "certora-modular"))]
macro_rules! tokens_from_d_tokens_ceil {
    ($pool:expr, $e:expr, $d_tokens:expr) => {
        $pool.compute_tokens_from_d_tokens_ceil($e, $d_tokens)
    };
}
#[cfg(feature = "certora-modular")]
macro_rules! tokens_from_j_tokens_floor {
    ($pool:expr, $e:expr, $j_tokens:expr) => {
        $pool.total_supply().and_then(|supply| {
            Pool::original_tokens_from_shares_floor($e, $j_tokens, $pool.total_j_tokens, supply)
        })
    };
}
#[cfg(not(feature = "certora-modular"))]
macro_rules! tokens_from_j_tokens_floor {
    ($pool:expr, $e:expr, $j_tokens:expr) => {
        $pool.compute_tokens_from_j_tokens_floor($e, $j_tokens)
    };
}
#[cfg(feature = "certora-modular")]
macro_rules! asset_value_floor {
    ($($argument:expr),* $(,)?) => {
        oracle::get_asset_value_floor_unsummarized($($argument),*)
    };
}
#[cfg(not(feature = "certora-modular"))]
macro_rules! asset_value_floor {
    ($($argument:expr),* $(,)?) => {
        oracle::get_asset_value_floor($($argument),*)
    };
}

// The pool side of the pairs below: the pool's whole debt and collateral valued through the oracle.
fn pool_debt_value(e: &Env, prices: &mut oracle::Prices, pool: &Pool) -> Result<i128, MCError> {
    let debt = pool.total_debt()?;
    oracle::get_asset_value_ceil(e, prices, debt, &pool.token_address, pool.token_decimals)
}

fn pool_collateral_value(
    e: &Env,
    prices: &mut oracle::Prices,
    pool: &Pool,
) -> Result<i128, MCError> {
    let deposited = tokens_from_j_tokens_floor!(pool, e, pool.total_j_tokens)?;
    let sum = deposited.checked_add(pool.total_collateral).map_over_or_underflow()?;
    asset_value_floor!(e, prices, sum, &pool.token_address, pool.token_decimals)
}

/// `nondet_pool` with its share counts and collateral also in 0..=`i64::MAX`, so the products the conversions
/// form stay inside i128.
fn nondet_share_pool(e: &Env) -> Pool {
    let pool = nondet_pool(e);
    cvlr_assume!(0 <= pool.total_d_tokens && pool.total_d_tokens <= i64::MAX as i128);
    cvlr_assume!(0 <= pool.total_j_tokens && pool.total_j_tokens <= i64::MAX as i128);
    cvlr_assume!(0 <= pool.total_collateral && pool.total_collateral <= i64::MAX as i128);
    pool
}

/// A `nondet_share_pool` in storage, its token address its own, whose asset carries a pinned price in
/// `1..=u64::MAX`, up to $184 467 at 14 decimals (the market refuses a non-positive one). The valuation loops read
/// the pool back through `Pool::try_get`, so the local and stored copies are the same bytes.
fn priced_pool_in_storage(e: &Env) -> Pool {
    let mut pool = nondet_share_pool(e);
    pool.token_address = pool.pool_address.clone();

    let price: i128 = nondet();
    cvlr_assume!(0 < price && price <= u64::MAX as i128);
    crate::certora_spec::external::pin_price(e, &pool.token_address, price);
    storage::set_pool(e, &pool.pool_address, &pool);
    pool
}

fn obligation_owing(e: &Env, pool: &Pool, d_tokens: i128) -> Obligation {
    let mut obligation = Obligation::new(e);
    obligation
        .borrows
        .set(pool.pool_address.clone(), BorrowPosition { d_tokens, originally_borrowed: 0 });
    obligation.positions_count = 1;
    obligation
}

fn obligation_holding(e: &Env, pool: &Pool, j_tokens: i128, collateral: i128) -> Obligation {
    let mut obligation = Obligation::new(e);
    obligation.deposits.set(
        pool.pool_address.clone(),
        DepositPosition {
            j_tokens,
            collateral,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation.positions_count = 1;
    obligation
}

/// **Two copies of the debt valuation.** For an obligation with one borrow, `obligation.rs`'s private arithmetic
/// and `oracle.rs`'s copy land on the same number whenever the first succeeds.
#[rule]
pub fn an_obligations_debt_value_is_its_only_borrow_valued_at_the_oracle_ceiling() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = priced_pool_in_storage(&e);
    let d_tokens: i128 = nondet();
    cvlr_assume!(0 <= d_tokens && d_tokens <= pool.total_d_tokens);

    let obligation = obligation_owing(&e, &pool, d_tokens);
    let by_obligation = debt_value!(obligation, &e, &mut prices);
    cvlr_assume!(by_obligation.is_ok());

    let debt = tokens_from_d_tokens_ceil!(pool, &e, d_tokens);
    cvlr_assume!(debt.is_ok());
    let by_oracle = oracle::get_asset_value_ceil(
        &e,
        &mut prices,
        debt.unwrap(),
        &pool.token_address,
        pool.token_decimals,
    );

    cvlr_assert!(by_oracle == by_obligation);
}

/// **Two copies of the collateral valuation.** The floor sibling of the debt pair: whenever the obligation's
/// valuation of its one deposit succeeds, the deposit's shares priced into tokens, plus its plain collateral, are
/// worth what the oracle says the same holding is worth.
#[rule]
pub fn an_obligations_collateral_value_is_its_only_deposit_valued_at_the_oracle_floor() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = priced_pool_in_storage(&e);
    let (j_tokens, collateral): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 <= j_tokens && j_tokens <= pool.total_j_tokens);
    cvlr_assume!(0 <= collateral && collateral <= i64::MAX as i128);

    let obligation = obligation_holding(&e, &pool, j_tokens, collateral);
    let by_obligation = collateral_value!(obligation, &e, &mut prices);
    cvlr_assume!(by_obligation.is_ok());

    let supply = tokens_from_j_tokens_floor!(pool, &e, j_tokens);
    cvlr_assume!(supply.is_ok());
    let held = supply.unwrap().checked_add(collateral);
    cvlr_assume!(held.is_some());
    let by_oracle = asset_value_floor!(
        &e,
        &mut prices,
        held.unwrap(),
        &pool.token_address,
        pool.token_decimals,
    );

    cvlr_assert!(by_oracle == by_obligation);
}

/// **The utilization ratio is a share of the supply, and the pool already knows how to price one.**
/// `compute_utilization_ratio_bps` divides through `FixedPoint` and the share conversion multiplies through
/// `SorobanFixedPoint`; capped at full utilization, they agree for every supply of at least `BPS_FACTOR`, the
/// claim the share guard admits.
#[rule]
pub fn the_utilization_ratio_is_the_pools_debt_priced_as_a_share_of_its_supply() {
    let e = Env::default();
    let pool = nondet_pool(&e);
    let supply = pool.total_supply();
    cvlr_assume!(supply.is_ok());
    let supply = supply.unwrap();
    // The share conversion refuses a claim larger than the float.
    cvlr_assume!(supply >= BPS_FACTOR);

    let by_pool = pool.compute_utilization_ratio_bps();
    cvlr_assume!(by_pool.is_ok());
    let by_shares =
        Pool::compute_tokens_from_shares_ceil(&e, BPS_FACTOR, supply, pool.total_borrowed)
            .map(|share| if share < BPS_FACTOR { share } else { BPS_FACTOR });

    cvlr_assert!(by_shares == by_pool);
}

/// **The pool and its only borrower price the same debt the same way** whenever the borrower's valuation
/// succeeds. The pool values `total_borrowed` through the oracle; the borrower reaches it through the debt-share
/// conversion and the obligation's valuation.
#[rule]
pub fn a_sole_borrower_owes_exactly_the_pools_own_debt_value() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = priced_pool_in_storage(&e);
    cvlr_assume!(pool.total_d_tokens > 0);

    let obligation = obligation_owing(&e, &pool, pool.total_d_tokens);
    let by_position = debt_value!(obligation, &e, &mut prices);
    cvlr_assume!(by_position.is_ok());

    cvlr_assert!(pool_debt_value(&e, &mut prices, &pool) == by_position);
}

/// **The pool and its only depositor price the same collateral the same way** whenever the depositor's
/// valuation succeeds. The floor sibling of the sole-borrower pair, which also pins the plain-collateral term the
/// pool and the obligation each add.
#[rule]
pub fn a_sole_depositor_holds_exactly_the_pools_own_collateral_value() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = priced_pool_in_storage(&e);

    let obligation = obligation_holding(&e, &pool, pool.total_j_tokens, pool.total_collateral);
    let by_position = collateral_value!(obligation, &e, &mut prices);
    cvlr_assume!(by_position.is_ok());

    cvlr_assert!(pool_collateral_value(&e, &mut prices, &pool) == by_position);
}

/// **One ratio, two call sites.** `compute_shares_from_tokens_ceil` divides in i128 and
/// `compute_tokens_from_shares_ceil` multiplies through `SorobanFixedPoint`; against each other's totals they are
/// one ratio, on a `nondet_share_pool` with supply shares issued and any amount up to its supply. Unlike the
/// one-sided bounds in `conversion_rules`, this pins the share burn of a withdrawal and a seizure itself.
#[rule]
pub fn converting_tokens_to_supply_shares_mirrors_converting_shares_to_tokens() {
    let e = Env::default();
    let pool = nondet_share_pool(&e);
    cvlr_assume!(pool.total_j_tokens > 0);
    let supply = pool.total_supply();
    cvlr_assume!(supply.is_ok());
    let supply = supply.unwrap();
    let tokens: i128 = nondet();
    cvlr_assume!(0 <= tokens && tokens <= supply);

    let by_division = pool.compute_j_tokens_from_tokens_ceil(tokens);
    cvlr_assume!(by_division.is_ok());
    let by_multiplication =
        Pool::compute_tokens_from_shares_ceil(&e, tokens, supply, pool.total_j_tokens);

    cvlr_assert!(by_multiplication == by_division);
}

/// **The flooring sibling.** The debt side of the same mirror: the shares a repayment burns, derived once by
/// division and once by multiplication, on a `nondet_share_pool` with debt shares issued and any amount up to its debt.
#[rule]
pub fn converting_tokens_to_debt_shares_mirrors_converting_shares_to_tokens() {
    let e = Env::default();
    let pool = nondet_share_pool(&e);
    cvlr_assume!(pool.total_d_tokens > 0);
    let tokens: i128 = nondet();
    cvlr_assume!(0 <= tokens && tokens <= pool.total_borrowed);

    let by_division = pool.compute_d_tokens_from_tokens_floor(tokens);
    cvlr_assume!(by_division.is_ok());
    let by_multiplication = Pool::compute_tokens_from_shares_floor(
        &e,
        tokens,
        pool.total_borrowed,
        pool.total_d_tokens,
    );

    cvlr_assert!(by_multiplication == by_division);
}

/// Reachability: an obligation's debt can be valued one above the floor of its worth, at one debt share of a pool
/// lending one unit at a unit price, worth a ten-millionth: the floor values it at 0, the ceiling at 1. So the two
/// debt pairs, `an_obligations_debt_value_is_its_only_borrow_valued_at_the_oracle_ceiling` and
/// `a_sole_borrower_owes_exactly_the_pools_own_debt_value`, do not hold only over exact divisions.
#[rule]
pub fn a_debt_valuation_that_rounded_up_is_reachable() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let pool = priced_pool_in_storage(&e);
    crate::certora_spec::external::pin_price(&e, &pool.token_address, 1);
    cvlr_assume!(pool.total_d_tokens == 1 && pool.total_borrowed == 1);
    let d_tokens: i128 = nondet();
    cvlr_assume!(0 < d_tokens && d_tokens <= pool.total_d_tokens);
    cvlr_assume!(d_tokens == 1);

    let obligation = obligation_owing(&e, &pool, d_tokens);
    let debt = pool.compute_tokens_from_d_tokens_ceil(&e, d_tokens);
    cvlr_assume!(debt.is_ok());
    let floor = oracle::get_asset_value_floor(
        &e,
        &mut prices,
        debt.unwrap(),
        &pool.token_address,
        pool.token_decimals,
    );
    cvlr_assume!(floor.is_ok());

    cvlr_satisfy!(obligation.compute_debt_value(&e, &mut prices) == Ok(floor.unwrap() + 1));
}

/// Reachability: a pool whose utilization the ceiling lifts by one bps exists, so the ratio pair does not hold
/// only over supplies the debt divides exactly.
#[rule]
pub fn a_utilization_ratio_that_rounded_up_is_reachable() {
    let e = Env::default();
    let pool = nondet_pool(&e);
    let supply = pool.total_supply();
    cvlr_assume!(supply.is_ok());
    let supply = supply.unwrap();
    cvlr_assume!(supply >= BPS_FACTOR);

    let floor = Pool::compute_tokens_from_shares_floor(&e, BPS_FACTOR, supply, pool.total_borrowed);
    cvlr_assume!(floor.is_ok());

    cvlr_satisfy!(pool.compute_utilization_ratio_bps() == Ok(floor.unwrap() + 1));
}

/// **The advertised share rates are the pool's own price of `BPS_FACTOR` shares.** The rate views divide in i128
/// through `FixedPoint` and the share conversions multiply through `SorobanFixedPoint`, in i128 at these bounds.
#[rule]
pub fn the_advertised_share_rates_are_the_pools_own_price_of_a_bps_factor_share() {
    let e = Env::default();
    let pool = priced_pool_in_storage(&e);
    // The share conversions refuse a claim larger than the float, so a rate's worth of shares must exist.
    cvlr_assume!(pool.total_j_tokens >= BPS_FACTOR && pool.total_d_tokens >= BPS_FACTOR);

    let by_supply_shares = pool.compute_tokens_from_j_tokens_floor(&e, BPS_FACTOR);
    let by_debt_shares = pool.compute_tokens_from_d_tokens_ceil(&e, BPS_FACTOR);
    cvlr_assume!(by_supply_shares.is_ok() && by_debt_shares.is_ok());

    let data = pool.get_pool_data(&e);
    cvlr_assume!(data.is_ok());
    let data = data.unwrap();

    cvlr_assert!(Ok(data.j_token_rate_floor_bps) == by_supply_shares);
    cvlr_assert!(Ok(data.d_token_rate_ceil_bps) == by_debt_shares);
}

/// **The headroom is the scaled valuation run backwards, so it cannot hand back more than went in**: with plain
/// collateral and one borrow in one pool whose open LTV and liability factor are one positive scalar below 100 %, the
/// position frees at most what it holds less what it owes, or zero. Crosses the modeled oracle-decimals read; the
/// collateral floor is zero, so the threshold is zero whatever the model returns.
#[rule]
pub fn a_position_can_free_no_more_of_an_asset_than_it_holds_beyond_what_it_owes() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    storage::set_min_collateral_value_cents(&e, 0);

    let mut pool = priced_pool_in_storage(&e);
    let scalar_bps: i128 = nondet();
    cvlr_assume!(0 < scalar_bps && scalar_bps < BPS_FACTOR);
    pool.config.health_config.open_ltv_bps = scalar_bps;
    pool.config.health_config.liability_factor_bps = scalar_bps;
    storage::set_pool(&e, &pool.pool_address, &pool);

    let (collateral, d_tokens): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 <= collateral && collateral <= i64::MAX as i128);
    cvlr_assume!(0 <= d_tokens && d_tokens <= pool.total_d_tokens);

    let owed = pool.compute_tokens_from_d_tokens_ceil(&e, d_tokens);
    cvlr_assume!(owed.is_ok());
    let owed = owed.unwrap();

    let mut obligation = obligation_holding(&e, &pool, 0, collateral);
    obligation
        .borrows
        .set(pool.pool_address.clone(), BorrowPosition { d_tokens, originally_borrowed: 0 });
    obligation.positions_count = 2;

    let freeable = obligation.compute_max_healthy_collateral_removed_amount(&e, &mut prices, &pool);
    cvlr_assume!(freeable.is_ok());

    cvlr_assert!(freeable.unwrap() <= i128::max(collateral - owed, 0));
}

/// Reachability: on the seeding of `the_advertised_share_rates_are_the_pools_own_price_of_a_bps_factor_share`, the
/// advertised debt rate can sit one bps above the floor of the same division, at 30 001 units lent against 30 000
/// debt shares (10 000.33 bps, lifted to 10 001), 1 000 available, 10 000 supply shares, no collateral and no fees,
/// so that rule's debt rate is not vacuous.
#[rule]
pub fn an_advertised_debt_rate_that_rounded_up_is_reachable() {
    let e = Env::default();
    let pool = priced_pool_in_storage(&e);
    cvlr_assume!(pool.total_j_tokens >= BPS_FACTOR && pool.total_d_tokens >= BPS_FACTOR);
    cvlr_assume!(pool.total_borrowed == 30_001 && pool.total_d_tokens == 30_000);
    cvlr_assume!(pool.total_available == 1_000 && pool.total_j_tokens == 10_000);
    cvlr_assume!(pool.total_collateral == 0);
    cvlr_assume!(pool.operation_fees_sum == 0 && pool.take_rate_fees_sum == 0);
    cvlr_assume!(pool.compute_tokens_from_j_tokens_floor(&e, BPS_FACTOR).is_ok());
    cvlr_assume!(pool.compute_tokens_from_d_tokens_ceil(&e, BPS_FACTOR).is_ok());

    let floor = Pool::compute_tokens_from_shares_floor(
        &e,
        BPS_FACTOR,
        pool.total_d_tokens,
        pool.total_borrowed,
    );
    cvlr_assume!(floor.is_ok());
    let floor = floor.unwrap();

    let rate = pool.get_pool_data(&e).map(|data| data.d_token_rate_ceil_bps);
    cvlr_satisfy!(rate == Ok(floor + 1));
}

/// Reachability: a position carrying real debt still has room to free collateral, so the headroom bound does not
/// hold only on the branch that answers zero. Crosses the modeled oracle-decimals read. Pinned to 10^12 units
/// (10^5 tokens) against 10^7 owed at a 50 % LTV and a price of 10^14.
#[rule]
pub fn a_headroom_above_zero_alongside_a_real_debt_is_reachable() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    storage::set_min_collateral_value_cents(&e, 0);

    let mut pool = priced_pool_in_storage(&e);
    crate::certora_spec::external::pin_price(&e, &pool.token_address, 100_000_000_000_000);
    cvlr_assume!(pool.total_d_tokens == 10_000_000 && pool.total_borrowed == 10_000_000);
    let scalar_bps: i128 = nondet();
    cvlr_assume!(0 < scalar_bps && scalar_bps < BPS_FACTOR);
    cvlr_assume!(scalar_bps == 5_000);
    pool.config.health_config.open_ltv_bps = scalar_bps;
    pool.config.health_config.liability_factor_bps = scalar_bps;
    storage::set_pool(&e, &pool.pool_address, &pool);

    let (collateral, d_tokens): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 <= collateral && collateral <= i64::MAX as i128);
    cvlr_assume!(0 < d_tokens && d_tokens <= pool.total_d_tokens);
    cvlr_assume!(collateral == 1_000_000_000_000 && d_tokens == 10_000_000);

    let owed = pool.compute_tokens_from_d_tokens_ceil(&e, d_tokens).unwrap_or(0);

    let mut obligation = obligation_holding(&e, &pool, 0, collateral);
    obligation
        .borrows
        .set(pool.pool_address.clone(), BorrowPosition { d_tokens, originally_borrowed: 0 });
    obligation.positions_count = 2;

    let freeable = obligation
        .compute_max_healthy_collateral_removed_amount(&e, &mut prices, &pool)
        .unwrap_or(0);

    cvlr_satisfy!(owed > 0 && freeable > 0);
}
