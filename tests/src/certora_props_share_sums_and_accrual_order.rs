//! Native twins of the liquidation-gate (`liquidation_gate_rules.rs`), share-sum (`share_sum_rules.rs`),
//! accrual-order (`accrual_order_rules.rs`) and accrual-time (`accrual_time_rules.rs`) rules. The cover's
//! share-sum twins live in `certora_props_cover_and_pricing.rs`.
#![cfg(test)]

use market::{
    accrual::{Accrual, AccrualModel},
    constants::BPS_FACTOR,
    error::MCError,
    interest_rate::compound_debt,
    interest_rate_model::InterestRate,
    obligation::{
        BorrowPosition, DepositPosition, Obligation, ObligationKey,
        compute_min_collateral_threshold_scaled,
    },
    oracle::{self, Prices},
    pool::{Pool, PoolConfig},
    processors::process_flash_loan,
};
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::{Address, Env, testutils::Address as _};

use crate::{TestMarketFixture, certora_props_flash_loan::ProbingTaker};

/// A hundred tokens at seven decimals.
const AMOUNT: i128 = 1_000_000_000;
const DAY: u64 = 24 * 60 * 60;
/// A dollar at the feed's 14 decimals.
const DOLLAR: i128 = 1_00000000000000;

/// Every operation fee non-zero, so a booking that confuses gross and net shows.
fn fee_config() -> PoolConfig {
    let mut config = PoolConfig::default();
    let fees = &mut config.fee_config;
    fees.deposit_fee_bps = 30;
    fees.borrow_fee_bps = 50;
    fees.repay_fee_bps = 20;
    fees.withdraw_fee_bps = 40;
    fees.add_collateral_fee_bps = 10;
    fees.remove_collateral_fee_bps = 15;
    config
}

fn key(f: &TestMarketFixture, user: usize) -> ObligationKey {
    ObligationKey::new(f.users[user].clone())
}

/// A lender and a GOLD-backed borrower on USDC after a month of accrual, then a day unaccrued: the
/// USDC pool's share rates are off one and its stamp is a day old.
fn live<'a>() -> TestMarketFixture<'a> {
    let f = TestMarketFixture::new_with_pool_config(fee_config());
    f.e.cost_estimate().budget().reset_unlimited();
    let c = &f.contract_client;
    c.deposit(&key(&f, 0), &f.usdc_pool_address, &(100 * AMOUNT), &None);
    c.add_collateral(&key(&f, 1), &f.gold_pool_address, &(100 * AMOUNT), &None);
    c.borrow(&key(&f, 1), &f.usdc_pool_address, &(30 * AMOUNT), &None);
    f.pass_time(30 * DAY);
    c.refresh_pool(&f.usdc_pool_address);
    f.pass_time(DAY);
    f
}

/// `user`'s supply shares, plain collateral and debt shares in `pool`, then the pool's totals.
fn sides(f: &TestMarketFixture, user: usize, pool: &Address) -> [i128; 6] {
    let (j, c, d) = f.obligation(&f.users[user]).map_or((0, 0, 0), |o| {
        let (j, c) = o.deposits.get(pool.clone()).map_or((0, 0), |p| (p.j_tokens, p.collateral));
        (j, c, o.borrows.get(pool.clone()).map_or(0, |b| b.d_tokens))
    });
    let p = f.contract_client.get_pool(pool);
    [j, c, d, p.total_j_tokens, p.total_collateral, p.total_d_tokens]
}

fn moved_alike(before: [i128; 6], after: [i128; 6]) -> bool {
    (0..3).all(|i| after[i] - before[i] == after[i + 3] - before[i + 3])
}

/// `⌈a·b/z⌉` or `⌊a·b/z⌋` in `i128`, for the twins' small figures.
fn quotient(a: i128, b: i128, z: i128, ceil: bool) -> i128 {
    let (q, r) = (a * b / z, a * b % z);
    if ceil && r != 0 { q + 1 } else { q }
}

#[test]
fn prop_a_deposit_moves_the_depositors_shares_one_for_one_with_the_pool() {
    let f = live();
    let usdc = &f.usdc_pool_address;
    for (user, amount) in [(2, AMOUNT), (2, 7 * AMOUNT / 3), (0, 12_345), (3, 1_000)] {
        let before = sides(&f, user, usdc);
        f.contract_client.deposit(&key(&f, user), usdc, &amount, &None);
        let after = sides(&f, user, usdc);
        assert!(moved_alike(before, after), "{amount} by {user}: {before:?} -> {after:?}");
        assert!(after[0] > before[0], "the deposit issued no share");
    }
}

#[test]
fn prop_adding_collateral_moves_the_position_one_for_one_with_the_pools_total() {
    let f = live();
    let gold = &f.gold_pool_address;
    for (user, amount) in [(2, AMOUNT), (2, 333_333), (1, 7 * AMOUNT)] {
        let before = sides(&f, user, gold);
        f.contract_client.add_collateral(&key(&f, user), gold, &amount, &None);
        let after = sides(&f, user, gold);
        assert!(moved_alike(before, after), "{amount} by {user}: {before:?} -> {after:?}");
        assert!(after[1] - before[1] < amount, "the fee was not charged, so gross and net agree");
    }
}

#[test]
fn prop_removing_collateral_moves_the_position_one_for_one_with_the_pools_total() {
    let f = live();
    let gold = &f.gold_pool_address;
    f.contract_client.add_collateral(&key(&f, 2), gold, &(5 * AMOUNT), &None);
    // A borrower's partial and capped removals, then a debt-free partial one and one emptying the obligation.
    for (user, amount) in [(1, AMOUNT), (1, i128::MAX), (2, AMOUNT), (2, i128::MAX)] {
        let before = sides(&f, user, gold);
        f.contract_client.remove_collateral(&key(&f, user), gold, &amount, &None);
        let after = sides(&f, user, gold);
        assert!(moved_alike(before, after), "{amount} by {user}: {before:?} -> {after:?}");
    }
    assert!(f.obligation(&f.users[2]).is_none(), "the emptied obligation was kept");
}

#[test]
fn prop_a_borrow_issues_the_ceiling_debt_shares_to_the_borrower_and_the_pool_alike() {
    let f = live();
    let c = &f.contract_client;
    c.add_collateral(&key(&f, 2), &f.gold_pool_address, &(100 * AMOUNT), &None);
    c.deposit(&key(&f, 3), &f.btc_pool_address, &(100 * AMOUNT), &None);
    let mut inexact = false;
    // A new and a held USDC debt at a rate off one, and BTC's first debt, which has no share yet.
    for (pool, amount) in [
        (&f.usdc_pool_address, 3 * AMOUNT),
        (&f.usdc_pool_address, 1_234_567),
        (&f.btc_pool_address, AMOUNT),
    ] {
        // Accrued in this ledger first, as the rule's pools are, so the borrow's own accrual is a no-op.
        c.refresh_pool(pool);
        let pool_before = c.get_pool(pool);
        let before = sides(&f, 2, pool);
        c.borrow(&key(&f, 2), pool, &amount, &None);
        let after = sides(&f, 2, pool);
        assert!(moved_alike(before, after), "{amount}: {before:?} -> {after:?}");
        let lent = c.get_pool(pool).total_borrowed - pool_before.total_borrowed;
        let issued = after[5] - before[5];
        let expected = if pool_before.total_d_tokens == 0 {
            lent
        } else {
            quotient(pool_before.total_d_tokens, lent, pool_before.total_borrowed, true)
        };
        assert_eq!(issued, expected, "{amount} borrowed");
        inexact |= pool_before.total_d_tokens * lent % pool_before.total_borrowed.max(1) != 0;
    }
    assert!(inexact, "every issue divided exactly, so the ceiling never showed");
}

#[test]
fn prop_a_repayment_burns_the_same_debt_shares_from_the_borrower_and_the_pool() {
    let f = live();
    let usdc = &f.usdc_pool_address;
    for amount in [AMOUNT, 777_777, 1_000 * AMOUNT] {
        let before = sides(&f, 1, usdc);
        f.contract_client.repay(&key(&f, 1), usdc, &amount, &None);
        let after = sides(&f, 1, usdc);
        assert!(moved_alike(before, after), "{amount}: {before:?} -> {after:?}");
    }
    assert_eq!(sides(&f, 1, usdc)[2], 0, "the last repayment did not settle the debt");
}

/// A borrower with USDC supply and GOLD collateral, owing BTC, withdraws USDC. Returns the payout,
/// the position's floor worth, the health limit, payable cash, and whether both sides moved alike.
fn borrowers_withdrawal(
    f: &TestMarketFixture,
    amount: i128,
) -> Option<(i128, i128, i128, i128, bool)> {
    let usdc = &f.usdc_pool_address;
    let (worth, limit, payable) = f.e.as_contract(&f.contract_id, || {
        let pool = Pool::try_get(&f.e, usdc).unwrap();
        let obligation = Obligation::try_get(&f.e, &key(f, 2)).unwrap();
        let j_tokens = obligation.deposits.get(usdc.clone()).unwrap().j_tokens;
        let limit = obligation
            .compute_max_healthy_collateral_removed_amount(&f.e, &mut Prices::new(&f.e), &pool)
            .unwrap();
        (
            pool.compute_tokens_from_j_tokens_floor(&f.e, j_tokens).unwrap(),
            limit,
            pool.payable_available(&f.e).unwrap(),
        )
    });
    let cash = f.contract_client.get_pool(usdc).total_available;
    let before = sides(f, 2, usdc);
    f.contract_client.try_withdraw(&key(f, 2), usdc, &amount, &None).ok()?.ok()?;
    let paid = cash - f.contract_client.get_pool(usdc).total_available;
    Some((paid, worth, limit, payable, moved_alike(before, sides(f, 2, usdc))))
}

fn borrower_with_supply<'a>() -> TestMarketFixture<'a> {
    let f = live();
    let c = &f.contract_client;
    c.refresh_pool(&f.usdc_pool_address);
    c.deposit(&key(&f, 3), &f.btc_pool_address, &(100 * AMOUNT), &None);
    c.deposit(&key(&f, 2), &f.usdc_pool_address, &(2 * AMOUNT), &None);
    c.add_collateral(&key(&f, 2), &f.gold_pool_address, &(50 * AMOUNT), &None);
    c.borrow(&key(&f, 2), &f.btc_pool_address, &(10 * AMOUNT), &None);
    f
}

#[test]
fn prop_a_borrowers_withdrawal_stays_within_its_position_and_health_limit() {
    let mut paid_out = 0;
    // An amount inside the position, and two past it, which the position caps.
    for amount in [AMOUNT / 2, 5 * AMOUNT, 1_000 * AMOUNT] {
        let f = borrower_with_supply();
        let Some((paid, worth, limit, _, alike)) = borrowers_withdrawal(&f, amount) else {
            continue;
        };
        assert!(paid <= worth, "{amount}: paid {paid} for a position worth {worth}");
        assert!(paid <= limit, "{amount}: paid {paid} past the health limit {limit}");
        assert!(alike, "{amount}: the shares moved apart");
        paid_out += i32::from(paid > 0);
    }
    assert!(paid_out >= 2, "only {paid_out} withdrawals went through");
}

#[test]
fn prop_a_borrowers_full_withdrawal_stays_within_its_position_health_limit_and_cash() {
    let f = borrower_with_supply();
    let (paid, worth, limit, payable, alike) = borrowers_withdrawal(&f, i128::MAX).unwrap();
    assert!(paid > 0, "the full withdrawal paid nothing");
    assert!(paid <= worth && paid <= limit && paid <= payable, "{paid} {worth} {limit} {payable}");
    assert!(alike);
}

fn usdc_pool(f: &TestMarketFixture) -> Pool {
    f.contract_client.get_pool(&f.usdc_pool_address)
}

fn now(f: &TestMarketFixture) -> u64 {
    f.e.ledger().timestamp()
}

#[test]
fn prop_a_deposit_prices_its_shares_on_the_pool_accrued_to_now() {
    for amount in [AMOUNT, 3_333_333, 12_345] {
        let f = live();
        let before = usdc_pool(&f);
        assert!(before.last_accrual_timestamp < now(&f), "the pool is not stale");
        f.contract_client.deposit(&key(&f, 2), &f.usdc_pool_address, &amount, &None);
        let after = usdc_pool(&f);
        let deposited = after.total_available - before.total_available;
        let priced_on = before.total_available + after.total_borrowed - after.take_rate_fees_sum;
        assert_eq!(after.last_accrual_timestamp, now(&f));
        assert!(after.total_borrowed > before.total_borrowed, "the accrual added no interest");
        assert_eq!(
            after.total_j_tokens - before.total_j_tokens,
            quotient(before.total_j_tokens, deposited, priced_on, false)
        );
    }
}

#[test]
fn prop_a_withdrawal_prices_its_burn_on_the_pool_accrued_to_now() {
    for amount in [AMOUNT, 7_654_321, i128::MAX] {
        let f = live();
        let before = usdc_pool(&f);
        let held = sides(&f, 0, &f.usdc_pool_address)[0];
        f.contract_client.withdraw(&key(&f, 0), &f.usdc_pool_address, &amount, &None);
        let after = usdc_pool(&f);
        let paid = before.total_available - after.total_available;
        let priced_on = before.total_available + after.total_borrowed - after.take_rate_fees_sum;
        let burned = before.total_j_tokens - after.total_j_tokens;
        assert_eq!(after.last_accrual_timestamp, now(&f));
        assert!(
            burned == held
                || burned == quotient(before.total_j_tokens, paid, priced_on, true).min(held),
            "{amount}: burned {burned}"
        );
    }
}

#[test]
fn prop_a_borrow_prices_its_debt_shares_on_the_pool_accrued_to_now() {
    // A borrower who already owes USDC, and one taking a first USDC debt.
    for (user, amount) in [(1, AMOUNT), (2, 2 * AMOUNT), (2, 1_234_567)] {
        let f = live();
        f.contract_client.add_collateral(&key(&f, 2), &f.gold_pool_address, &(50 * AMOUNT), &None);
        let before = usdc_pool(&f);
        f.contract_client.borrow(&key(&f, user), &f.usdc_pool_address, &amount, &None);
        let after = usdc_pool(&f);
        let lent = before.total_available - after.total_available;
        assert_eq!(after.last_accrual_timestamp, now(&f));
        assert_eq!(
            after.total_d_tokens - before.total_d_tokens,
            quotient(before.total_d_tokens, lent, after.total_borrowed - lent, true)
        );
    }
}

#[test]
fn prop_a_repayment_prices_its_burn_on_the_pool_accrued_to_now() {
    for amount in [AMOUNT, 4_444_444, 1_000 * AMOUNT] {
        let f = live();
        let before = usdc_pool(&f);
        let held = sides(&f, 1, &f.usdc_pool_address)[2];
        f.contract_client.repay(&key(&f, 1), &f.usdc_pool_address, &amount, &None);
        let after = usdc_pool(&f);
        let repaid = after.total_available - before.total_available;
        let burned = before.total_d_tokens - after.total_d_tokens;
        let still_owes = sides(&f, 1, &f.usdc_pool_address)[2] > 0;
        assert_eq!(after.last_accrual_timestamp, now(&f));
        if still_owes {
            assert_eq!(
                burned,
                quotient(before.total_d_tokens, repaid, after.total_borrowed + repaid, false)
            );
        } else {
            assert_eq!(burned, held);
        }
    }
}

#[test]
fn prop_a_collateral_removal_writes_its_pool_accrued_to_now() {
    let f = live();
    let gold = &f.gold_pool_address;
    assert!(f.contract_client.get_pool(gold).last_accrual_timestamp < now(&f));
    f.contract_client.remove_collateral(&key(&f, 1), gold, &AMOUNT, &None);
    assert_eq!(f.contract_client.get_pool(gold).last_accrual_timestamp, now(&f));
}

#[test]
fn prop_a_liquidation_writes_both_pools_accrued_to_now() {
    let f = live();
    let (usdc, gold) = (&f.usdc_pool_address, &f.gold_pool_address);
    // At a quarter dollar the borrower's 10 000 GOLD is worth less than its USDC debt of over 3 000.
    f.oracle_client.set_price_stable(&soroban_sdk::vec![&f.e, DOLLAR / 4, DOLLAR, DOLLAR]);
    f.pass_time(1);
    assert!(f.contract_client.get_pool(gold).last_accrual_timestamp < now(&f));
    f.contract_client.liquidate(&f.users[3], &key(&f, 1), usdc, gold, &AMOUNT, &0);
    assert_eq!(f.contract_client.get_pool(usdc).last_accrual_timestamp, now(&f));
    assert_eq!(f.contract_client.get_pool(gold).last_accrual_timestamp, now(&f));
}

fn accrual_inputs(pool: &Pool) -> [i128; 5] {
    [
        pool.total_available,
        pool.total_borrowed,
        pool.take_rate_fees_sum,
        pool.total_j_tokens,
        pool.total_d_tokens,
    ]
}

#[test]
fn prop_adding_collateral_skips_the_accrual_only_where_it_moves_no_accrual_input() {
    let f = live();
    let usdc = &f.usdc_pool_address;
    // Into a pool the obligation holds: user 0 supplies USDC.
    f.contract_client.add_collateral(&key(&f, 0), usdc, &AMOUNT, &None);
    assert_eq!(usdc_pool(&f).last_accrual_timestamp, now(&f));
    // Into one it does not: user 3 has no position, and the USDC pool is a day old again.
    f.pass_time(DAY);
    let before = usdc_pool(&f);
    f.contract_client.add_collateral(&key(&f, 3), usdc, &AMOUNT, &None);
    let after = usdc_pool(&f);
    assert_eq!(after.last_accrual_timestamp, before.last_accrual_timestamp);
    assert!(after.last_accrual_timestamp < now(&f));
    assert_eq!(accrual_inputs(&after), accrual_inputs(&before));
    assert!(after.total_collateral > before.total_collateral);
}

#[test]
fn prop_a_flash_loan_skips_the_accrual_and_moves_no_accrual_input() {
    let f = live();
    let usdc = &f.usdc_pool_address;
    let taker = f.e.register(ProbingTaker, (f.contract_id.clone(), usdc.clone(), 0u32));
    f.usdc_sac.mint(&taker, &(10 * AMOUNT));
    let before = usdc_pool(&f);
    let outcome = f.e.as_contract(&f.contract_id, || {
        process_flash_loan(&f.e, &f.users[0], &taker, usdc, 5 * AMOUNT)
    });
    assert_eq!(outcome, Ok(()));
    let after = usdc_pool(&f);
    assert!(after.last_accrual_timestamp < now(&f));
    assert_eq!(after.last_accrual_timestamp, before.last_accrual_timestamp);
    assert_eq!(accrual_inputs(&after), accrual_inputs(&before));
    assert_eq!(after.total_collateral, before.total_collateral);
    assert!(after.operation_fees_sum > before.operation_fees_sum, "no fee was booked");
}

/// The USDC pool of `live`, its rate modifier off one, restamped as last accrued `seconds` ago.
fn aged_pool(f: &TestMarketFixture, seconds: u64) -> Pool {
    let mut pool = usdc_pool(f);
    pool.interest_rate_modifier_bps = 12_000;
    pool.last_accrual_timestamp = now(f) - seconds;
    pool
}

#[test]
fn prop_an_accrual_compounds_the_debt_over_exactly_the_elapsed_time() {
    let f = live();
    let e = &f.e;
    // Past 900 s the controller's window is clamped; the accrual's must not be.
    for seconds in [1u64, 900, 901, 3_600, 30 * DAY] {
        let mut pool = aged_pool(&f, seconds);
        let before = pool.clone();
        let apr = before
            .config
            .interest_rate_model
            .compute_borrow_apr(before.compute_utilization_ratio_bps().unwrap())
            .unwrap()
            .fixed_mul_ceil(before.interest_rate_modifier_bps, BPS_FACTOR)
            .unwrap();
        let multiplier = AccrualModel::Compounded.compute_multiplier(e, apr, seconds).unwrap();
        let expected = compound_debt(e, before.total_borrowed, multiplier).unwrap();
        e.as_contract(&f.contract_id, || pool.accrue_interest(e)).unwrap();
        assert_eq!(pool.borrow_apr_bps, apr, "{seconds} s");
        assert_eq!(pool.total_borrowed, expected, "{seconds} s");
        assert!(pool.total_borrowed > before.total_borrowed, "{seconds} s accrued nothing");
    }
}

#[test]
fn prop_compounding_by_a_larger_multiplier_never_charges_less() {
    let e = Env::default();
    let one = 1_000_000_000_000_000_000i128;
    let multipliers = [one, one + 1, one + one / 3, 2 * one - 1, 2 * one, 7 * one + 13];
    for debt in [0i128, 1, 3, 7, 999_999_999, 123_456_789_012_345] {
        for (i, &smaller) in multipliers.iter().enumerate() {
            for &larger in &multipliers[i..] {
                let less = compound_debt(&e, debt, smaller).unwrap();
                let more = compound_debt(&e, debt, larger).unwrap();
                assert!(less <= more, "{debt} at {smaller} charged {less}, at {larger} {more}");
            }
        }
    }
}

#[test]
fn prop_a_longer_wait_never_accrues_less_debt() {
    let f = live();
    let ages = [0u64, 1, 899, 900, 901, 7_200, 30 * DAY];
    // The live pool, and a three-stroop debt whose interest over one second is under a stroop, so rounding
    // below the floor would show as a longer wait owing less.
    for tiny in [false, true] {
        let aged = |age| {
            let mut pool = aged_pool(&f, age);
            if tiny {
                (pool.total_available, pool.total_borrowed, pool.take_rate_fees_sum) = (7, 3, 0);
                (pool.total_j_tokens, pool.total_d_tokens) = (10, 3);
            }
            pool
        };
        for (i, &shorter_age) in ages.iter().enumerate() {
            for &longer_age in &ages[i..] {
                let (mut shorter, mut longer) = (aged(shorter_age), aged(longer_age));
                f.e.as_contract(&f.contract_id, || {
                    shorter.accrue_interest(&f.e).unwrap();
                    longer.accrue_interest(&f.e).unwrap();
                });
                assert!(
                    longer.total_borrowed >= shorter.total_borrowed,
                    "{shorter_age} vs {longer_age}, tiny {tiny}"
                );
            }
        }
    }
}

/// A fresh stored pool with `1_000 * AMOUNT` in each total, so a debt share is worth one token and a
/// supply share two, at the given close LTV, liability factor and price.
fn unit_pool(
    f: &TestMarketFixture,
    base: &Pool,
    prices: &mut Prices,
    close_ltv: i128,
    lf: i128,
    price: i128,
) -> Pool {
    let mut pool = base.clone();
    pool.pool_address = Address::generate(&f.e);
    pool.token_address = pool.pool_address.clone();
    pool.token_decimals = 7;
    pool.config.health_config.close_ltv_bps = close_ltv;
    pool.config.health_config.liability_factor_bps = lf;
    pool.total_j_tokens = 1_000 * AMOUNT;
    pool.total_available = 1_000 * AMOUNT;
    pool.total_d_tokens = 1_000 * AMOUNT;
    pool.total_borrowed = 1_000 * AMOUNT;
    pool.take_rate_fees_sum = 0;
    pool.last_accrual_timestamp = now(f);
    prices.set(pool.token_address.clone(), price);
    market::storage::set_pool(&f.e, &pool.pool_address, &pool);
    pool
}

/// The gate's two figures in closed form: the liability-factor debt of `d_tokens` at a dollar,
/// valued up, and each position's close-LTV value, valued down, less the floor when close LTV > 0.
fn gate_figures(
    lf: i128,
    d_tokens: i128,
    positions: &[(i128, i128, i128, i128)],
    floor: i128,
) -> (i128, i128) {
    let debt = quotient(quotient(d_tokens, DOLLAR, 10_000_000, true), lf, BPS_FACTOR, true);
    let mut cover = 0;
    for &(tokens, collateral, price, close_ltv) in positions {
        let value = quotient(tokens + collateral, price, 10_000_000, false);
        cover +=
            quotient(value, close_ltv, BPS_FACTOR, false) - if close_ltv > 0 { floor } else { 0 };
    }
    (debt, cover)
}

#[test]
fn prop_a_healthy_obligation_is_spared_at_any_liability_factor_and_floor() {
    let f = TestMarketFixture::new();
    f.e.cost_estimate().budget().reset_unlimited();
    let base = usdc_pool(&f);
    let (mut spared, mut liquidated, mut on_the_edge) = (0, 0, 0);
    // Liability factors at and above one, one or two positions counted against the floor, three floors.
    for (lf, second_close, cents) in
        [(10_000, 0, 500), (12_500, 7_000, 500), (15_000, 8_500, 2_000), (12_500, 0, 1)]
    {
        f.e.as_contract(&f.contract_id, || {
            market::storage::set_min_collateral_value_cents(&f.e, cents);
            let floor = compute_min_collateral_threshold_scaled(&f.e).unwrap();
            assert!(floor > 0);
            let mut prices = Prices::new(&f.e);
            let (first_price, second_price) = (DOLLAR, DOLLAR / 4);
            let borrow_pool = unit_pool(&f, &base, &mut prices, 8_000, lf, DOLLAR);
            let first = unit_pool(&f, &base, &mut prices, 8_000, BPS_FACTOR, first_price);
            let second = unit_pool(&f, &base, &mut prices, second_close, BPS_FACTOR, second_price);
            let (j, j2) = (3 * AMOUNT, 5 * AMOUNT);
            // Plain collateral that puts the cover on a whole number of debt shares, so the edge is exact.
            let step = lf * 1_000;
            let (c, edge) = (0..50)
                .find_map(|c| {
                    let positions =
                        [(2 * j, c, first_price, 8_000), (2 * j2, 0, second_price, second_close)];
                    let (_, cover) = gate_figures(lf, 0, &positions, floor);
                    (cover > step && cover % step == 0).then_some((c, cover / step))
                })
                .expect("no collateral puts the cover on a whole share");
            let positions =
                [(2 * j, c, first_price, 8_000), (2 * j2, 0, second_price, second_close)];
            for d_tokens in [edge - 1, edge, edge + 1] {
                let (debt, cover) = gate_figures(lf, d_tokens, &positions, floor);
                let mut obligation = Obligation::new(&f.e);
                for (pool, j_tokens, collateral) in [(&first, j, c), (&second, j2, 0)] {
                    obligation.deposits.set(
                        pool.pool_address.clone(),
                        DepositPosition {
                            j_tokens,
                            collateral,
                            originally_deposited: 0,
                            last_scarcity_withdraw_ts: 0,
                        },
                    );
                }
                obligation.borrows.set(
                    borrow_pool.pool_address.clone(),
                    BorrowPosition { d_tokens, originally_borrowed: 0 },
                );
                let refused =
                    obligation.liquidate(&f.e, &mut prices, &borrow_pool, &first, AMOUNT, 0).err()
                        == Some(MCError::ObligationIsHealthy);
                assert_eq!(refused, debt <= cover, "lf {lf}, cents {cents}: {debt} vs {cover}");
                spared += i32::from(refused);
                liquidated += i32::from(!refused);
                on_the_edge += i32::from(debt == cover);
            }
        });
    }
    assert!(
        spared > 0 && liquidated > 0 && on_the_edge == 4,
        "{spared} {liquidated} {on_the_edge}"
    );
}

/// The gate's predicate on the stored obligation, through the pieces the gate sums: each position
/// at the oracle, scaled by close LTV or liability factor, less the floor per positive close LTV.
fn healthy(f: &TestMarketFixture, borrower: &ObligationKey) -> bool {
    let e = &f.e;
    e.as_contract(&f.contract_id, || {
        let obligation = Obligation::try_get(e, borrower).unwrap();
        let mut prices = Prices::new(e);
        let (mut covered, mut counted, mut debt) = (0i128, 0i128, 0i128);
        for (address, position) in obligation.deposits.iter() {
            let pool = Pool::try_get(e, &address).unwrap();
            let tokens = pool.compute_tokens_from_j_tokens_floor(e, position.j_tokens).unwrap()
                + position.collateral;
            let value = oracle::get_asset_value_floor(
                e,
                &mut prices,
                tokens,
                &pool.token_address,
                pool.token_decimals,
            )
            .unwrap();
            let close_ltv = pool.config.health_config.close_ltv_bps;
            covered += value.fixed_mul_floor(close_ltv, BPS_FACTOR).unwrap();
            counted += i128::from(close_ltv > 0);
        }
        for (address, position) in obligation.borrows.iter() {
            let pool = Pool::try_get(e, &address).unwrap();
            let tokens = pool.compute_tokens_from_d_tokens_ceil(e, position.d_tokens).unwrap();
            let value = oracle::get_asset_value_ceil(
                e,
                &mut prices,
                tokens,
                &pool.token_address,
                pool.token_decimals,
            )
            .unwrap();
            let lf = pool.config.health_config.liability_factor_bps;
            debt += value.fixed_mul_ceil(lf, BPS_FACTOR).unwrap();
        }
        let floor = compute_min_collateral_threshold_scaled(e).unwrap();
        debt <= covered - floor * counted
    })
}

#[test]
fn prop_a_liquidation_succeeds_only_against_an_unhealthy_obligation() {
    let (mut refused, mut succeeded) = (0, 0);
    for gold_price in [DOLLAR, DOLLAR / 2, DOLLAR / 3, DOLLAR / 4] {
        let f = live();
        f.set_min_collateral_value_cents(500);
        f.oracle_client.set_price_stable(&soroban_sdk::vec![&f.e, gold_price, DOLLAR, DOLLAR]);
        f.contract_client.refresh_pool(&f.usdc_pool_address);
        f.contract_client.refresh_pool(&f.gold_pool_address);
        let was_healthy = healthy(&f, &key(&f, 1));
        let outcome = f.contract_client.try_liquidate(
            &f.users[3],
            &key(&f, 1),
            &f.usdc_pool_address,
            &f.gold_pool_address,
            &AMOUNT,
            &0,
        );
        let ok = matches!(outcome, Ok(Ok(_)));
        assert!(!ok || !was_healthy, "a healthy obligation was liquidated at {gold_price}");
        refused += i32::from(was_healthy && !ok);
        succeeded += i32::from(ok);
    }
    assert!(refused > 0 && succeeded > 0, "{refused} refused, {succeeded} liquidated");
}
