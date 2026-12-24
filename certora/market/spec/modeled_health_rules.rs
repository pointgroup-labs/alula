//! Health limits under `certora-oracle-model`, whose live branch reads the modeled decimals, so the verdicts hold
//! under that model: `get_oracle_price_decimals` answers one stored value, assumed at most 38, and no shipped build
//! enables it. Each rule borrows from one `seeded_value_pool`, at the default liability factor, against the supply
//! shares of another, whose 1 000 000 shares hold 10^9 tokens at an open LTV of 8 000 bps.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{
    obligation::{DepositPosition, Obligation},
    pool::Pool,
    spec_helpers::nondet_pool,
    storage,
};

/// Seeds a 7-decimal `nondet_pool`, its token at its own address, at the given open LTV and an 8 500-bps close LTV,
/// with no borrows or take-rate fees, `shares` of each share kind, `tokens` of cash and a price in `1..=10_000_000`.
/// A witness may pin the price to its native replay's.
fn seeded_value_pool(
    e: &Env,
    open_ltv_bps: i128,
    shares: i128,
    tokens: i128,
    pinned_price: Option<i128>,
) -> soroban_sdk::Address {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.config.health_config.open_ltv_bps = open_ltv_bps;
    pool.config.health_config.close_ltv_bps = 8500;
    pool.token_decimals = 7;
    pool.total_j_tokens = shares;
    pool.total_d_tokens = shares;
    pool.total_available = tokens;
    pool.total_borrowed = 0;
    pool.take_rate_fees_sum = 0;

    let price: i128 = nondet();
    cvlr_assume!(0 < price && price <= 10_000_000);
    if let Some(pinned) = pinned_price {
        cvlr_assume!(price == pinned);
    }
    crate::certora_spec::external::pin_price(e, &pool.token_address, price);
    storage::set_pool(e, &pool.pool_address, &pool);
    pool.pool_address
}

/// **A debt-free position gets positive headroom whenever the calculation succeeds**: one deposit of all 1 000 000
/// supply shares, at a zero collateral floor.
#[rule]
pub fn a_position_carrying_value_has_room_to_borrow() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    storage::set_min_collateral_value_cents(&e, 0);

    let collateral_address = seeded_value_pool(&e, 8000, 1_000_000, 1_000_000_000, None);
    let borrow_address = seeded_value_pool(&e, 8000, 1_000_000, 1_000_000, None);
    cvlr_assume!(collateral_address != borrow_address);

    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(
        collateral_address,
        DepositPosition {
            j_tokens: 1_000_000,
            collateral: 0,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation.positions_count = 1;

    let pool = Pool::try_get(&e, &borrow_address).unwrap();
    match obligation.compute_max_healthy_debt_added_amount(&e, &mut prices, &pool) {
        Ok(headroom) => cvlr_assert!(headroom > 0),
        // An arithmetic refusal is acceptable; silently reporting no room is not.
        Err(_) => cvlr_assert!(true),
    }
}

/// **More supply shares never lower the headroom**, for a debt-free position holding 1 to 1 000 000 of them at a zero
/// collateral floor; only successful calculations are compared.
#[rule]
pub fn more_collateral_never_lowers_the_borrowing_headroom() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    storage::set_min_collateral_value_cents(&e, 0);

    let collateral_address = seeded_value_pool(&e, 8000, 1_000_000, 1_000_000_000, None);
    let borrow_address = seeded_value_pool(&e, 8000, 1_000_000, 1_000_000, None);
    cvlr_assume!(collateral_address != borrow_address);
    let pool = Pool::try_get(&e, &borrow_address).unwrap();

    let (fewer, more): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 < fewer && fewer <= more && more <= 1_000_000);

    let less_room = headroom_at(&e, &mut prices, &collateral_address, &pool, fewer);
    let more_room = headroom_at(&e, &mut prices, &collateral_address, &pool, more);
    if let Ok(less_room) = less_room
        && let Ok(more_room) = more_room
    {
        cvlr_assert!(less_room <= more_room);
    }
}

/// The borrowing headroom of an obligation holding only `shares` supply shares of `collateral_address`.
fn headroom_at(
    e: &Env,
    prices: &mut crate::oracle::Prices,
    collateral_address: &soroban_sdk::Address,
    pool: &Pool,
    shares: i128,
) -> Result<i128, crate::error::MCError> {
    let mut obligation = Obligation::new(e);
    obligation.deposits.set(
        collateral_address.clone(),
        DepositPosition {
            j_tokens: shares,
            collateral: 0,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation.positions_count = 1;
    obligation.compute_max_healthy_debt_added_amount(e, prices, pool)
}

/// Reachability: positive headroom for all 1 000 000 shares on the seeding of the two rules above, at the native
/// `witness_positive_borrowing_headroom_is_reachable`'s prices, so `a_position_carrying_value_has_room_to_borrow`
/// and `more_collateral_never_lowers_the_borrowing_headroom` are not vacuous.
#[rule]
pub fn positive_borrowing_headroom_is_reachable() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    storage::set_min_collateral_value_cents(&e, 0);

    let price = Some(10_000_000);
    let collateral_address = seeded_value_pool(&e, 8000, 1_000_000, 1_000_000_000, price);
    let borrow_address = seeded_value_pool(&e, 8000, 1_000_000, 1_000_000, price);
    cvlr_assume!(collateral_address != borrow_address);

    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(
        collateral_address,
        DepositPosition {
            j_tokens: 1_000_000,
            collateral: 0,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation.positions_count = 1;

    let pool = Pool::try_get(&e, &borrow_address).unwrap();
    let headroom = obligation.compute_max_healthy_debt_added_amount(&e, &mut prices, &pool);

    cvlr_satisfy!(headroom.is_ok() && headroom.unwrap() > 0);
}

/// **A debt-free position's borrowing limit is non-negative or refused with `OverOrUnderflow`**, for one deposit
/// of all 1 000 000 supply shares at any non-negative collateral floor: never an oracle, config or collateral-floor
/// error. Crosses the modeled `decimals()` read.
#[rule]
pub fn the_live_borrowing_limit_refuses_only_by_arithmetic() {
    let e = Env::default();
    let mut prices = crate::oracle::Prices::new(&e);
    let cents: i128 = nondet();
    cvlr_assume!(cents >= 0);
    storage::set_min_collateral_value_cents(&e, cents);

    let collateral_address = seeded_value_pool(&e, 8000, 1_000_000, 1_000_000_000, None);
    let borrow_address = seeded_value_pool(&e, 8000, 1_000_000, 1_000_000, None);
    cvlr_assume!(collateral_address != borrow_address);

    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(
        collateral_address,
        DepositPosition {
            j_tokens: 1_000_000,
            collateral: 0,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation.positions_count = 1;

    let pool = Pool::try_get(&e, &borrow_address).unwrap();
    match obligation.compute_max_healthy_debt_added_amount(&e, &mut prices, &pool) {
        Ok(limit) => cvlr_assert!(limit >= 0),
        Err(error) => cvlr_assert!(error == crate::error::MCError::OverOrUnderflow),
    }
}
