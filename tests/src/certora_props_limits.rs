//! Native twins of the risk-limit rules (`limit_rules.rs`, `deposit_read_rules.rs`): the position
//! cap, the supply and utilization caps, the quotient bounds under the utilization cap, and the scarcity brake
//! and cooldown, most driven to the input where their gate flips.
#![cfg(test)]

use market::{
    constants::*,
    error::MCError,
    obligation::ObligationKey,
    pool::{PoolConfig, PoolFeeConfig, PoolHealthConfig},
};
use soroban_sdk::{Address, Env, testutils::Ledger as _};

use crate::{
    DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture, get_deposit_position, get_pool_total_borrowed,
    get_pool_total_supply, get_pool_utilization_ratio_bps,
};

const YEAR_SECONDS: u64 = 365 * 24 * 60 * 60;
const COOLDOWN_SECONDS: u64 = 3_600;

fn div_ceil(a: i128, b: i128) -> i128 {
    (a + b - 1) / b
}

fn set_pool_config(
    e: &Env,
    contract_client: &market::contract::MarketClient,
    pool_address: &Address,
    config: &PoolConfig,
) {
    contract_client.queue_in_pool_set(pool_address, config);
    let period = contract_client.get_global_state().update_in_queue_period;
    e.ledger().with_mut(|li| li.timestamp += period);
    contract_client.apply_pool_set(pool_address);
}

fn set_max_positions(e: &Env, contract_client: &market::contract::MarketClient, n: u32) {
    contract_client.queue_in_market_update(&n, &0, &DEFAULT_BAD_DEBT_LOCK_D);
    let period = contract_client.get_global_state().update_in_queue_period;
    e.ledger().with_mut(|li| li.timestamp += period);
    contract_client.apply_market_update();
}

fn capped_pool_config(supply_limit: i128) -> PoolConfig {
    PoolConfig {
        health_config: PoolHealthConfig { supply_limit, ..Default::default() },
        ..Default::default()
    }
}

fn scarcity_pool_config(
    withdraw_scarcity_limit_bps: i128,
    withdraw_scarcity_cooldown_s: u64,
    withdraw_max_scarcity_fee_bps: u32,
) -> PoolConfig {
    PoolConfig {
        health_config: PoolHealthConfig {
            withdraw_scarcity_limit_bps,
            withdraw_scarcity_cooldown_s,
            ..Default::default()
        },
        fee_config: PoolFeeConfig { withdraw_max_scarcity_fee_bps, ..Default::default() },
        ..Default::default()
    }
}

#[test]
fn prop_the_position_cap_counts_a_pool_and_a_side_once() {
    let TestMarketFixture {
        e,
        contract_client,
        users,
        usdc_pool_address,
        gold_pool_address,
        btc_pool_address,
        ..
    } = TestMarketFixture::new();
    let lender = ObligationKey::new(users[1].clone());
    contract_client.deposit(&lender, &usdc_pool_address, &(100 * DEFAULT_DEPOSIT_AMOUNT), &None);
    contract_client.deposit(&lender, &btc_pool_address, &(100 * DEFAULT_DEPOSIT_AMOUNT), &None);
    set_max_positions(&e, &contract_client, 2);

    let key = ObligationKey::new(users[0].clone());
    contract_client.add_collateral(&key, &gold_pool_address, &(50 * DEFAULT_DEPOSIT_AMOUNT), &None);
    assert_eq!(contract_client.get_user_obligation(&key).positions_count, 1);
    contract_client.borrow(&key, &usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    assert_eq!(
        contract_client.get_user_obligation(&key).positions_count,
        2,
        "a debt in a second pool did not take a slot"
    );

    // Both constructors read the same counter: the third pool is shut on either side.
    let mut refused = 0;
    for outcome in [
        contract_client.try_deposit(&key, &btc_pool_address, &1, &None).err(),
        contract_client.try_add_collateral(&key, &btc_pool_address, &1, &None).err(),
        contract_client.try_borrow(&key, &btc_pool_address, &1, &None).err(),
    ] {
        assert_eq!(outcome, Some(Ok(MCError::TooManyPositions)), "a third slot was opened");
        refused += 1;
    }
    assert_eq!(refused, 3, "no operation was refused, so the cap proves nothing");
    assert_eq!(contract_client.get_user_obligation(&key).positions_count, 2);
}

#[test]
fn prop_a_position_the_obligation_already_holds_costs_no_slot() {
    let TestMarketFixture {
        e,
        contract_client,
        users,
        usdc_pool_address,
        gold_pool_address,
        btc_pool_address,
        ..
    } = TestMarketFixture::new();
    set_max_positions(&e, &contract_client, 2);
    let key = ObligationKey::new(users[0].clone());

    contract_client.deposit(&key, &usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    contract_client.deposit(&key, &gold_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    assert_eq!(contract_client.get_user_obligation(&key).positions_count, 2);

    // Deposits and plain collateral share one position, so topping up either costs nothing.
    contract_client.deposit(&key, &usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    contract_client.add_collateral(&key, &usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    contract_client.add_collateral(&key, &gold_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    assert_eq!(
        contract_client.get_user_obligation(&key).positions_count,
        2,
        "topping up a pool the obligation already holds took a slot"
    );

    assert_eq!(
        contract_client.try_deposit(&key, &btc_pool_address, &1, &None).err(),
        Some(Ok(MCError::TooManyPositions)),
        "a fresh pool was admitted at the cap, so the cap never bound"
    );
}

#[test]
fn prop_the_supply_cap_counts_the_deposit_before_it_is_credited() {
    let limit = 10 * DEFAULT_DEPOSIT_AMOUNT;
    let collateral = 3 * DEFAULT_DEPOSIT_AMOUNT;
    let mut refused = 0;
    for delta in [-1i128, 0, 1] {
        let TestMarketFixture { e, contract_client, users, usdc_pool_address, .. } =
            TestMarketFixture::new();
        set_pool_config(&e, &contract_client, &usdc_pool_address, &capped_pool_config(limit));
        let holder = ObligationKey::new(users[1].clone());
        contract_client.add_collateral(&holder, &usdc_pool_address, &collateral, &None);
        let key = ObligationKey::new(users[0].clone());

        let amount = limit - collateral + delta;
        let outcome = contract_client.try_deposit(&key, &usdc_pool_address, &amount, &None).err();
        if delta > 0 {
            assert_eq!(
                outcome,
                Some(Ok(MCError::PoolSupplyLimitExceeded)),
                "a deposit one over the cap was credited"
            );
            refused += 1;
            assert_eq!(
                get_pool_total_supply(&contract_client, &usdc_pool_address),
                Ok(0),
                "a refused deposit still moved the supply"
            );
        } else {
            assert_eq!(outcome, None, "a deposit landing on the cap was refused");
            assert_eq!(get_pool_total_supply(&contract_client, &usdc_pool_address), Ok(amount));
        }
    }
    assert_eq!(refused, 1, "no deposit was refused, so the cap proves nothing");

    // Lending splits base from cash and a deposit fee gross from net; the cap reads base and gross, plus the
    // pool's plain collateral.
    let TestMarketFixture {
        e, contract_client, users, usdc_pool_address, gold_pool_address, ..
    } = TestMarketFixture::new();
    let config = PoolConfig {
        health_config: PoolHealthConfig { supply_limit: limit, ..Default::default() },
        fee_config: PoolFeeConfig { deposit_fee_bps: 100, ..Default::default() },
        ..Default::default()
    };
    set_pool_config(&e, &contract_client, &usdc_pool_address, &config);
    let lender = ObligationKey::new(users[0].clone());
    contract_client.deposit(&lender, &usdc_pool_address, &(5 * DEFAULT_DEPOSIT_AMOUNT), &None);
    let borrower = ObligationKey::new(users[1].clone());
    contract_client.add_collateral(
        &borrower,
        &gold_pool_address,
        &(100 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    contract_client.borrow(&borrower, &usdc_pool_address, &(4 * DEFAULT_DEPOSIT_AMOUNT), &None);
    let holder = ObligationKey::new(users[2].clone());
    contract_client.add_collateral(&holder, &usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);

    let supply = get_pool_total_supply(&contract_client, &usdc_pool_address).unwrap();
    let pool = contract_client.get_pool(&usdc_pool_address);
    let (raw, collateral) = (pool.total_available, pool.total_collateral);
    assert_eq!(collateral, DEFAULT_DEPOSIT_AMOUNT);
    let headroom = limit - supply - collateral;
    assert!(
        raw + collateral + headroom < limit,
        "the raw field would refuse too, so it proves nothing"
    );
    assert_eq!(
        contract_client.try_deposit(&lender, &usdc_pool_address, &(headroom + 1), &None).err(),
        Some(Ok(MCError::PoolSupplyLimitExceeded)),
        "a deposit one over the supply base's headroom was credited"
    );
    assert_eq!(
        contract_client.try_deposit(&lender, &usdc_pool_address, &headroom, &None).err(),
        None,
        "a deposit landing on the cap of a lent-out pool was refused"
    );
}

#[test]
fn prop_the_supply_cap_binds_deposits_and_collateral() {
    let TestMarketFixture { e, contract_client, users, usdc_pool_address, .. } =
        TestMarketFixture::new();
    let limit = 10 * DEFAULT_DEPOSIT_AMOUNT;
    set_pool_config(&e, &contract_client, &usdc_pool_address, &capped_pool_config(limit));
    let lender = ObligationKey::new(users[0].clone());
    contract_client.deposit(&lender, &usdc_pool_address, &(6 * DEFAULT_DEPOSIT_AMOUNT), &None);

    let holder = ObligationKey::new(users[1].clone());
    let room = limit - 6 * DEFAULT_DEPOSIT_AMOUNT;
    assert_eq!(
        contract_client.try_add_collateral(&holder, &usdc_pool_address, &(room + 1), &None).err(),
        Some(Ok(MCError::PoolSupplyLimitExceeded)),
        "collateral one over the cap was credited"
    );
    contract_client.add_collateral(&holder, &usdc_pool_address, &room, &None);
    let held = get_pool_total_supply(&contract_client, &usdc_pool_address).unwrap()
        + contract_client.get_pool(&usdc_pool_address).total_collateral;
    assert_eq!(held, limit, "collateral landing on the cap was not credited in full");

    // At the cap, the collateral it counts shuts both sides.
    assert_eq!(
        contract_client.try_deposit(&lender, &usdc_pool_address, &1, &None).err(),
        Some(Ok(MCError::PoolSupplyLimitExceeded))
    );
    assert_eq!(
        contract_client.try_add_collateral(&holder, &usdc_pool_address, &1, &None).err(),
        Some(Ok(MCError::PoolSupplyLimitExceeded))
    );
}

/// A USDC pool with a lender, and a borrower holding collateral far in excess of anything borrowed.
fn utilization_fixture() -> (TestMarketFixture<'static>, ObligationKey, i128) {
    let fixture = TestMarketFixture::new();
    let lender = ObligationKey::new(fixture.users[0].clone());
    fixture.contract_client.deposit(
        &lender,
        &fixture.usdc_pool_address,
        &(100 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    let borrower = ObligationKey::new(fixture.users[1].clone());
    fixture.contract_client.add_collateral(
        &borrower,
        &fixture.gold_pool_address,
        &(1_000 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    let supply =
        get_pool_total_supply(&fixture.contract_client, &fixture.usdc_pool_address).unwrap();
    (fixture, borrower, supply * DEFAULT_UTILIZATION_RATIO_LIMIT_BPS / BPS_FACTOR)
}

#[test]
fn prop_the_utilization_cap_is_the_headroom_to_the_limit_and_shuts_above_it() {
    let mut refused = 0;
    for delta in [-1i128, 0, 1] {
        let (fixture, borrower, cap) = utilization_fixture();
        let outcome = fixture
            .contract_client
            .try_borrow(&borrower, &fixture.usdc_pool_address, &(cap + delta), &None)
            .err();
        if delta > 0 {
            assert_eq!(
                outcome,
                Some(Ok(MCError::PoolUtilizationRatioCapExceeded)),
                "a borrow one over the headroom was admitted"
            );
            refused += 1;
        } else {
            assert_eq!(outcome, None, "a borrow inside the headroom was refused");
        }
    }
    assert_eq!(refused, 1, "no borrow was refused, so the cap proves nothing");

    // Accrual alone lifts utilization past the limit; the cap then refuses a one-token borrow.
    let (fixture, borrower, cap) = utilization_fixture();
    let cc = &fixture.contract_client;
    cc.borrow(&borrower, &fixture.usdc_pool_address, &cap, &None);
    fixture.e.ledger().with_mut(|li| li.timestamp += YEAR_SECONDS);
    cc.refresh_pool(&fixture.usdc_pool_address);
    let utilization = get_pool_utilization_ratio_bps(cc, &fixture.usdc_pool_address);
    assert!(
        utilization > DEFAULT_UTILIZATION_RATIO_LIMIT_BPS,
        "accrual left the pool inside its limit, so the shut-above case never ran"
    );

    let stranger = ObligationKey::new(fixture.users[2].clone());
    cc.add_collateral(
        &stranger,
        &fixture.gold_pool_address,
        &(10_000 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    assert_eq!(
        cc.try_borrow(&stranger, &fixture.usdc_pool_address, &1, &None).err(),
        Some(Ok(MCError::PoolUtilizationRatioCapExceeded)),
        "a pool over its limit still lent"
    );
}

#[test]
fn prop_a_borrow_the_utilization_cap_admits_lands_at_or_under_the_limit() {
    let mut admitted = 0;
    for share_bps in [1i128, 2_500, 5_000, 9_000, BPS_FACTOR] {
        let (fixture, borrower, cap) = utilization_fixture();
        let amount = cap * share_bps / BPS_FACTOR;
        if amount <= 0 {
            continue;
        }
        fixture.contract_client.borrow(&borrower, &fixture.usdc_pool_address, &amount, &None);
        let utilization =
            get_pool_utilization_ratio_bps(&fixture.contract_client, &fixture.usdc_pool_address);
        assert!(
            utilization <= DEFAULT_UTILIZATION_RATIO_LIMIT_BPS,
            "a borrow the cap admitted left the pool at {utilization} bps, over its limit"
        );
        admitted += 1;
    }
    assert_eq!(admitted, 5, "no borrow was admitted, so the bound proves nothing");
}

/// Natively every pool is stored, so this twin of the unstored-pool rule reruns the stored-pool twin.
#[test]
fn prop_a_borrow_the_utilization_cap_admits_lands_at_or_under_the_limit_on_an_unstored_pool() {
    prop_a_borrow_the_utilization_cap_admits_lands_at_or_under_the_limit();
}

#[test]
fn prop_a_pool_that_already_lends_to_an_obligation_refuses_its_deposits() {
    let TestMarketFixture { contract_client, users, usdc_pool_address, gold_pool_address, .. } =
        TestMarketFixture::new();
    let lender = ObligationKey::new(users[1].clone());
    contract_client.deposit(&lender, &usdc_pool_address, &(100 * DEFAULT_DEPOSIT_AMOUNT), &None);
    contract_client.deposit(&lender, &gold_pool_address, &(100 * DEFAULT_DEPOSIT_AMOUNT), &None);

    let key = ObligationKey::new(users[0].clone());
    contract_client.add_collateral(&key, &gold_pool_address, &(10 * DEFAULT_DEPOSIT_AMOUNT), &None);
    contract_client.borrow(&key, &usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);

    let mut refused = 0;
    for outcome in [
        contract_client.try_deposit(&key, &usdc_pool_address, &1, &None).err(),
        contract_client.try_add_collateral(&key, &usdc_pool_address, &1, &None).err(),
    ] {
        assert_eq!(outcome, Some(Ok(MCError::BorrowPositionForAssetExists)));
        refused += 1;
    }
    assert_eq!(refused, 2, "nothing was refused, so the exclusion proves nothing");

    // Only the borrowed pool is shut: another pool takes deposits, and a second borrow reuses the position.
    contract_client.deposit(&key, &gold_pool_address, &1, &None);
    contract_client.borrow(&key, &usdc_pool_address, &1, &None);
    // The mirror direction carries its own error, so the two cannot be confused.
    assert_eq!(
        contract_client.try_borrow(&key, &gold_pool_address, &1, &None).err(),
        Some(Ok(MCError::DepositPositionForAssetExists))
    );
}

/// A USDC pool with the scarcity brake configured, a lender, and a borrower who has driven
/// utilization to `target_ur_bps`.
fn scarcity_fixture(
    config: PoolConfig,
    target_ur_bps: i128,
) -> (TestMarketFixture<'static>, ObligationKey) {
    let fixture = TestMarketFixture::new();
    set_pool_config(&fixture.e, &fixture.contract_client, &fixture.usdc_pool_address, &config);

    let lender = ObligationKey::new(fixture.users[0].clone());
    fixture.contract_client.deposit(
        &lender,
        &fixture.usdc_pool_address,
        &(100 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    let borrower = ObligationKey::new(fixture.users[1].clone());
    fixture.contract_client.add_collateral(
        &borrower,
        &fixture.gold_pool_address,
        &(1_000 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    let supply =
        get_pool_total_supply(&fixture.contract_client, &fixture.usdc_pool_address).unwrap();
    fixture.contract_client.borrow(
        &borrower,
        &fixture.usdc_pool_address,
        &(supply * target_ur_bps / BPS_FACTOR),
        &None,
    );
    (fixture, lender)
}

/// The two numbers the brake is built from: everything free of the brake, and the most it lets out.
fn brake_bounds(
    contract_client: &market::contract::MarketClient,
    pool_address: &Address,
    scarcity_bps: i128,
) -> (i128, i128) {
    let supply = get_pool_total_supply(contract_client, pool_address).unwrap();
    let borrowed = get_pool_total_borrowed(contract_client, pool_address);
    let safe_supply = div_ceil(borrowed * BPS_FACTOR, DEFAULT_UTILIZATION_RATIO_LIMIT_BPS);
    let headroom = if get_pool_utilization_ratio_bps(contract_client, pool_address)
        <= DEFAULT_UTILIZATION_RATIO_LIMIT_BPS
    {
        supply - safe_supply
    } else {
        0
    };
    let allowance = (supply - headroom - borrowed) * scarcity_bps / BPS_FACTOR;
    (headroom, headroom + allowance)
}

#[test]
fn prop_the_withdrawal_scarcity_brake_refuses_exactly_beyond_its_allowance() {
    let mut refused = 0;
    let mut admitted = 0;
    for scarcity_bps in [0i128, 1_000, 5_000] {
        for delta in [0i128, 1] {
            let (fixture, lender) =
                scarcity_fixture(scarcity_pool_config(scarcity_bps, 0, 500), 9_000);
            let cc = &fixture.contract_client;
            let pool = &fixture.usdc_pool_address;
            let (_, max_allowed) = brake_bounds(cc, pool, scarcity_bps);
            let amount = max_allowed + delta;
            if amount <= 0 {
                continue;
            }
            let outcome = cc.try_withdraw(&lender, pool, &amount, &None).err();
            if delta > 0 {
                assert_eq!(
                    outcome,
                    Some(Ok(MCError::WithdrawScarcityOverLimit)),
                    "a withdrawal one over the allowance went through at {scarcity_bps} bps"
                );
                refused += 1;
            } else {
                assert_eq!(
                    outcome, None,
                    "a withdrawal landing on the allowance was refused at {scarcity_bps} bps"
                );
                admitted += 1;
            }
        }
    }
    assert_eq!(refused, 3, "nothing was braked, so the allowance proves nothing");
    assert_eq!(admitted, 2, "nothing was admitted, so the boundary is not inclusive here");
}

#[test]
fn prop_the_withdrawal_scarcity_brake_never_binds_at_its_default_setting() {
    let (fixture, lender) =
        scarcity_fixture(scarcity_pool_config(DEFAULT_WITHDRAW_SCARCITY_LIMIT_BPS, 0, 500), 9_000);
    let cc = &fixture.contract_client;
    let pool = &fixture.usdc_pool_address;
    let supply = get_pool_total_supply(cc, pool).unwrap();
    let available = supply - get_pool_total_borrowed(cc, pool);

    let mut past_the_allowance = 0;
    for amount in [available, available + 1, available * 2, supply] {
        let outcome = cc.try_withdraw(&lender, pool, &amount, &None).err();
        assert_ne!(
            outcome,
            Some(Ok(MCError::WithdrawScarcityOverLimit)),
            "the brake fired at a 100% scarcity limit"
        );
        if amount > available {
            assert_eq!(
                outcome,
                Some(Ok(MCError::NotEnoughPoolFunds)),
                "the liquidity gate did not shadow the brake"
            );
            past_the_allowance += 1;
        }
    }
    assert_eq!(
        past_the_allowance, 3,
        "nothing reached past the allowance, so nothing was shadowed"
    );
}

#[test]
fn prop_the_scarcity_cooldown_refuses_exactly_a_second_dip_inside_the_window() {
    let mut refused = 0;
    let mut admitted = 0;
    for advance in [0u64, COOLDOWN_SECONDS - 1, COOLDOWN_SECONDS] {
        let (fixture, lender) =
            scarcity_fixture(scarcity_pool_config(5_000, COOLDOWN_SECONDS, 500), 9_000);
        let cc = &fixture.contract_client;
        let pool = &fixture.usdc_pool_address;
        let user = &fixture.users[0];

        cc.withdraw(&lender, pool, &1, &None);
        let stamped = get_deposit_position(cc, user, pool).unwrap().last_scarcity_withdraw_ts;
        assert_eq!(
            stamped,
            fixture.e.ledger().timestamp(),
            "the first dip did not start the clock, so the window never opened"
        );

        fixture.e.ledger().with_mut(|li| li.timestamp += advance);
        let outcome = cc.try_withdraw(&lender, pool, &1, &None).err();
        if advance < COOLDOWN_SECONDS {
            assert_eq!(
                outcome,
                Some(Ok(MCError::ScarcityCooldownPeriod)),
                "a second dip inside the window went through at +{advance}s"
            );
            refused += 1;
        } else {
            assert_eq!(outcome, None, "a dip on the expiry second was refused");
            admitted += 1;
        }
    }
    assert_eq!(refused, 2, "the cooldown never bound, so the window proves nothing");
    assert_eq!(admitted, 1, "the cooldown never expired, so the window has no far edge");
}

#[test]
fn prop_a_withdrawal_inside_the_safe_headroom_leaves_the_cooldown_clock_alone() {
    let mut stayed = 0;
    let mut stamped_once = 0;
    // Utilization at 8000 bps against a 9000 limit, so there is real headroom before the brake.
    for delta in [-1i128, 0, 1] {
        let (fixture, lender) =
            scarcity_fixture(scarcity_pool_config(1_000, COOLDOWN_SECONDS, 500), 8_000);
        let cc = &fixture.contract_client;
        let pool = &fixture.usdc_pool_address;
        let (headroom, _) = brake_bounds(cc, pool, 1_000);
        assert!(headroom > 0, "there was no headroom, so the rule would hold vacuously");

        cc.withdraw(&lender, pool, &(headroom + delta), &None);
        let stamp = get_deposit_position(cc, &fixture.users[0], pool)
            .map_or(0, |position| position.last_scarcity_withdraw_ts);
        if delta > 0 {
            assert_ne!(stamp, 0, "a withdrawal past the headroom left the clock unstarted");
            stamped_once += 1;
        } else {
            assert_eq!(stamp, 0, "a withdrawal inside the headroom started the clock");
            stayed += 1;
        }
    }
    assert_eq!(stayed, 2, "nothing stayed inside the headroom, so the claim proves nothing");
    assert_eq!(stamped_once, 1, "nothing ever stamped the clock, so the contrast is empty");
}

#[test]
fn prop_a_pool_that_charges_no_scarcity_fee_never_arms_its_cooldown() {
    let (fixture, lender) =
        scarcity_fixture(scarcity_pool_config(5_000, COOLDOWN_SECONDS, 1), 9_000);
    let cc = &fixture.contract_client;
    let pool = &fixture.usdc_pool_address;
    let user = &fixture.users[0];
    // Validation refuses this pair, so it is installed the way the rule installs it.
    fixture.e.as_contract(&fixture.contract_id, || {
        let mut stored = market::pool::Pool::try_get(&fixture.e, pool).unwrap();
        stored.config.fee_config.withdraw_max_scarcity_fee_bps = 0;
        market::storage::set_pool(&fixture.e, pool, &stored);
    });
    let (headroom, max_allowed) = brake_bounds(cc, pool, 5_000);
    assert_eq!(headroom, 0, "the pool was not at its limit, so no withdrawal here is a dip");
    assert!(max_allowed > 1, "the allowance was too small to dip into twice");

    // Every one of these is a dip past the headroom, so each would arm a pool that charged a fee.
    for _ in 0..3 {
        cc.withdraw(&lender, pool, &1, &None);
        assert_eq!(
            get_deposit_position(cc, user, pool).unwrap().last_scarcity_withdraw_ts,
            0,
            "a pool charging no scarcity fee armed its cooldown"
        );
    }
}

#[test]
fn prop_an_obligation_at_its_position_cap_is_reachable() {
    let TestMarketFixture {
        e, contract_client, users, usdc_pool_address, gold_pool_address, ..
    } = TestMarketFixture::new();
    set_max_positions(&e, &contract_client, 2);
    let key = ObligationKey::new(users[0].clone());
    contract_client.deposit(&key, &usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    assert_eq!(contract_client.get_user_obligation(&key).positions_count, 1);
    contract_client.deposit(&key, &gold_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    assert_eq!(contract_client.get_user_obligation(&key).positions_count, 2);
}

#[test]
fn prop_a_pool_at_its_own_supply_cap_is_reachable() {
    let TestMarketFixture { e, contract_client, users, usdc_pool_address, .. } =
        TestMarketFixture::new();
    let limit = 10 * DEFAULT_DEPOSIT_AMOUNT;
    set_pool_config(&e, &contract_client, &usdc_pool_address, &capped_pool_config(limit));
    let lender = ObligationKey::new(users[0].clone());
    contract_client.deposit(&lender, &usdc_pool_address, &(7 * DEFAULT_DEPOSIT_AMOUNT), &None);

    let holder = ObligationKey::new(users[1].clone());
    contract_client.add_collateral(
        &holder,
        &usdc_pool_address,
        &(3 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    let supply = get_pool_total_supply(&contract_client, &usdc_pool_address).unwrap();
    let collateral = contract_client.get_pool(&usdc_pool_address).total_collateral;
    assert_eq!(supply + collateral, limit, "the collateral did not take the pool to its cap");
}

#[test]
fn prop_a_withdrawal_braked_by_scarcity_is_reachable() {
    let (fixture, lender) = scarcity_fixture(scarcity_pool_config(1_000, 0, 500), 9_000);
    let cc = &fixture.contract_client;
    let pool = &fixture.usdc_pool_address;
    let (_, max_allowed) = brake_bounds(cc, pool, 1_000);
    assert_eq!(
        cc.try_withdraw(&lender, pool, &(max_allowed + 1), &None).err(),
        Some(Ok(MCError::WithdrawScarcityOverLimit))
    );
}

// Natively a step reads the stored pool, so the read-pool deposit rules rerun these twins.
#[test]
fn prop_the_supply_cap_counts_a_deposit_against_the_pool_it_read() {
    prop_the_supply_cap_counts_the_deposit_before_it_is_credited();

    // A capped pool stamped with this ledger whose supply sum overflows refuses with `OverOrUnderflow`.
    let TestMarketFixture { e, contract_client, contract_id, users, usdc_pool_address, .. } =
        TestMarketFixture::new();
    set_pool_config(&e, &contract_client, &usdc_pool_address, &capped_pool_config(10));
    e.as_contract(&contract_id, || {
        let mut pool = market::pool::Pool::try_get(&e, &usdc_pool_address).unwrap();
        assert_eq!(pool.last_accrual_timestamp, e.ledger().timestamp());
        pool.total_available = i128::MAX;
        pool.total_borrowed = 1;
        pool.set(&e);
    });
    let key = ObligationKey::new(users[0].clone());
    assert_eq!(
        contract_client.try_deposit(&key, &usdc_pool_address, &1, &None).err(),
        Some(Ok(MCError::OverOrUnderflow))
    );
}

#[test]
fn prop_a_pool_lending_to_an_obligation_refuses_its_deposits_whatever_pool_it_read() {
    prop_a_pool_that_already_lends_to_an_obligation_refuses_its_deposits();
}

/// One deposit of `limit - collateral + delta` into a USDC pool capped at `limit` that holds one deposit amount of
/// plain collateral, or of a hundred deposit amounts when `limit` is zero (no cap), and its refusal if any.
fn deposit_against_a_cap(limit: i128, delta: i128) -> Option<MCError> {
    let TestMarketFixture { e, contract_client, users, usdc_pool_address, .. } =
        TestMarketFixture::new();
    set_pool_config(&e, &contract_client, &usdc_pool_address, &capped_pool_config(limit));
    let collateral = DEFAULT_DEPOSIT_AMOUNT;
    let holder = ObligationKey::new(users[1].clone());
    contract_client.add_collateral(&holder, &usdc_pool_address, &collateral, &None);
    let key = ObligationKey::new(users[0].clone());
    let amount = if limit == 0 { 100 * DEFAULT_DEPOSIT_AMOUNT } else { limit - collateral + delta };
    contract_client
        .try_deposit(&key, &usdc_pool_address, &amount, &None)
        .err()
        .map(|err| err.unwrap())
}

#[test]
fn prop_a_pool_without_a_supply_cap_never_refuses_a_deposit_for_it() {
    assert_eq!(deposit_against_a_cap(0, 0), None, "a pool without a cap refused a deposit");
}

#[test]
fn prop_a_deposit_past_the_supply_cap_is_refused_by_it() {
    let limit = 10 * DEFAULT_DEPOSIT_AMOUNT;
    for delta in [1, DEFAULT_DEPOSIT_AMOUNT] {
        assert_eq!(
            deposit_against_a_cap(limit, delta),
            Some(MCError::PoolSupplyLimitExceeded),
            "a deposit {delta} over the cap was credited"
        );
    }
}

#[test]
fn prop_a_deposit_landing_on_or_under_the_supply_cap_is_not_refused_by_it() {
    let limit = 10 * DEFAULT_DEPOSIT_AMOUNT;
    for delta in [-DEFAULT_DEPOSIT_AMOUNT, -1, 0] {
        assert_eq!(
            deposit_against_a_cap(limit, delta),
            None,
            "a deposit {delta} off the cap was refused"
        );
    }
}

/// The pool's borrowing headroom as the cap reads it.
fn utilization_headroom(fixture: &TestMarketFixture) -> i128 {
    let pool = fixture.contract_client.get_pool(&fixture.usdc_pool_address);
    fixture.e.as_contract(&fixture.contract_client.address, || {
        pool.compute_available_utilization_ratio_capped_borrow(&fixture.e).unwrap()
    })
}

#[test]
fn prop_the_utilization_cap_refuses_a_borrow_exactly_beyond_its_headroom() {
    for delta in [-1i128, 0, 1] {
        let (fixture, borrower, cap) = utilization_fixture();
        assert_eq!(utilization_headroom(&fixture), cap);
        let outcome = fixture
            .contract_client
            .try_borrow(&borrower, &fixture.usdc_pool_address, &(cap + delta), &None)
            .err();
        let want = (delta > 0).then_some(Ok(MCError::PoolUtilizationRatioCapExceeded));
        assert_eq!(outcome, want, "a borrow {delta} off the headroom was answered wrongly");
    }
}

#[test]
fn prop_the_utilization_cap_shuts_above_its_limit() {
    let (fixture, borrower, cap) = utilization_fixture();
    let cc = &fixture.contract_client;
    cc.borrow(&borrower, &fixture.usdc_pool_address, &cap, &None);
    fixture.e.ledger().with_mut(|li| li.timestamp += YEAR_SECONDS);
    cc.refresh_pool(&fixture.usdc_pool_address);
    assert!(
        get_pool_utilization_ratio_bps(cc, &fixture.usdc_pool_address)
            > DEFAULT_UTILIZATION_RATIO_LIMIT_BPS,
        "accrual left the pool inside its limit, so the shut-above case never ran"
    );
    assert_eq!(utilization_headroom(&fixture), 0, "a pool over its limit offered headroom");
}

#[test]
fn prop_the_utilization_headroom_never_exceeds_the_idle_liquidity() {
    for share_bps in [0i128, 5_000, BPS_FACTOR] {
        let (fixture, borrower, cap) = utilization_fixture();
        let amount = cap * share_bps / BPS_FACTOR;
        if amount > 0 {
            fixture.contract_client.borrow(&borrower, &fixture.usdc_pool_address, &amount, &None);
        }
        let idle = fixture.contract_client.get_pool(&fixture.usdc_pool_address).total_available();
        assert!(utilization_headroom(&fixture) <= idle.unwrap(), "the headroom outgrew the cash");
    }
}

/// A withdrawal of the brake's allowance plus `delta` from a pool lent to 90 %, and what it answered.
fn withdrawal_at_the_allowance(scarcity_bps: i128, delta: i128) -> Option<Option<MCError>> {
    let (fixture, lender) = scarcity_fixture(scarcity_pool_config(scarcity_bps, 0, 500), 9_000);
    let cc = &fixture.contract_client;
    let pool = &fixture.usdc_pool_address;
    let (_, max_allowed) = brake_bounds(cc, pool, scarcity_bps);
    let amount = max_allowed + delta;
    (amount > 0)
        .then(|| cc.try_withdraw(&lender, pool, &amount, &None).err().map(|err| err.unwrap()))
}

#[test]
fn prop_a_withdrawal_that_does_not_tip_the_pool_is_never_braked() {
    let (fixture, lender) = scarcity_fixture(scarcity_pool_config(0, 0, 500), 5_000);
    let cc = &fixture.contract_client;
    let pool = &fixture.usdc_pool_address;
    let (headroom, _) = brake_bounds(cc, pool, 0);
    assert!(headroom > 0, "the pool had no free headroom, so nothing stayed inside the limit");
    assert_eq!(cc.try_withdraw(&lender, pool, &headroom, &None).err(), None);
}

#[test]
fn prop_a_tipping_withdrawal_past_the_allowance_is_braked() {
    for scarcity_bps in [0i128, 1_000, 5_000] {
        assert_eq!(
            withdrawal_at_the_allowance(scarcity_bps, 1),
            Some(Some(MCError::WithdrawScarcityOverLimit)),
            "a withdrawal one over the allowance went through at {scarcity_bps} bps"
        );
    }
}

#[test]
fn prop_a_tipping_withdrawal_within_the_allowance_is_not_braked() {
    let mut admitted = 0;
    for scarcity_bps in [1_000i128, 5_000] {
        if let Some(outcome) = withdrawal_at_the_allowance(scarcity_bps, 0) {
            assert_eq!(
                outcome, None,
                "a withdrawal on the allowance was braked at {scarcity_bps} bps"
            );
            admitted += 1;
        }
    }
    assert_eq!(admitted, 2, "nothing was admitted, so the boundary is not inclusive here");
}

/// A second dip of one token, `advance` seconds after the first started the cooldown.
fn second_dip_after(advance: u64) -> Option<MCError> {
    let (fixture, lender) =
        scarcity_fixture(scarcity_pool_config(5_000, COOLDOWN_SECONDS, 500), 9_000);
    let cc = &fixture.contract_client;
    let pool = &fixture.usdc_pool_address;
    cc.withdraw(&lender, pool, &1, &None);
    fixture.e.ledger().with_mut(|li| li.timestamp += advance);
    cc.try_withdraw(&lender, pool, &1, &None).err().map(|err| err.unwrap())
}

#[test]
fn prop_a_second_dip_inside_the_cooldown_window_is_refused() {
    for advance in [0, COOLDOWN_SECONDS - 1] {
        assert_eq!(second_dip_after(advance), Some(MCError::ScarcityCooldownPeriod));
    }
}

#[test]
fn prop_a_withdrawal_that_is_no_second_dip_is_not_held_by_the_cooldown() {
    assert_eq!(second_dip_after(COOLDOWN_SECONDS), None, "a dip on the expiry second was refused");
    let (fixture, lender) =
        scarcity_fixture(scarcity_pool_config(5_000, COOLDOWN_SECONDS, 500), 5_000);
    let cc = &fixture.contract_client;
    let pool = &fixture.usdc_pool_address;
    let (headroom, _) = brake_bounds(cc, pool, 5_000);
    cc.withdraw(&lender, pool, &1, &None);
    assert_eq!(cc.try_withdraw(&lender, pool, &(headroom / 2), &None).err(), None);
}

/// A fixture whose user holds USDC and GOLD positions at a cap of two.
fn obligation_at_a_cap_of_two() -> (TestMarketFixture<'static>, ObligationKey) {
    let fixture = TestMarketFixture::new();
    let cc = &fixture.contract_client;
    set_max_positions(&fixture.e, cc, 2);
    let key = ObligationKey::new(fixture.users[0].clone());
    cc.deposit(&key, &fixture.usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    cc.deposit(&key, &fixture.gold_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    assert_eq!(cc.get_user_obligation(&key).positions_count, 2);
    (fixture, key)
}

#[test]
fn prop_a_deposit_topping_up_a_held_pool_is_never_refused_for_the_cap() {
    let (fixture, key) = obligation_at_a_cap_of_two();
    let cc = &fixture.contract_client;
    for pool in [&fixture.usdc_pool_address, &fixture.gold_pool_address] {
        assert_eq!(cc.try_deposit(&key, pool, &DEFAULT_DEPOSIT_AMOUNT, &None).err(), None);
    }
    assert_eq!(cc.get_user_obligation(&key).positions_count, 2, "a top-up took a slot");
}

#[test]
fn prop_a_deposit_into_a_fresh_pool_at_the_cap_is_refused() {
    let (fixture, key) = obligation_at_a_cap_of_two();
    assert_eq!(
        fixture.contract_client.try_deposit(&key, &fixture.btc_pool_address, &1, &None).err(),
        Some(Ok(MCError::TooManyPositions)),
        "a fresh pool was admitted at the cap"
    );
}

/// Supply, debt, limit, utilization and headroom at five borrowed shares of the cap, none to all, and a
/// year of accrual past the whole cap: the values the quotient-bound rules compare.
fn utilization_states() -> Vec<(i128, i128, i128, i128, i128)> {
    let mut states = Vec::new();
    for (share_bps, accrue) in [
        (0i128, false),
        (2_500, false),
        (5_000, false),
        (9_000, false),
        (BPS_FACTOR, false),
        (BPS_FACTOR, true),
    ] {
        let (fixture, borrower, cap) = utilization_fixture();
        let cc = &fixture.contract_client;
        let amount = cap * share_bps / BPS_FACTOR;
        if amount > 0 {
            cc.borrow(&borrower, &fixture.usdc_pool_address, &amount, &None);
        }
        if accrue {
            fixture.e.ledger().with_mut(|li| li.timestamp += YEAR_SECONDS);
            cc.refresh_pool(&fixture.usdc_pool_address);
        }
        let pool = cc.get_pool(&fixture.usdc_pool_address);
        states.push((
            pool.total_supply().unwrap(),
            pool.total_borrowed,
            pool.config.health_config.utilization_ratio_limit_bps,
            pool.compute_utilization_ratio_bps().unwrap(),
            utilization_headroom(&fixture),
        ));
    }
    states
}

#[test]
fn prop_a_utilization_under_the_whole_covers_the_debts_share_of_the_supply() {
    let mut checked = 0;
    for (supply, debt, _, utilization, _) in utilization_states() {
        if supply > 0 && utilization < BPS_FACTOR {
            assert!(
                supply * utilization >= debt * BPS_FACTOR,
                "the utilization undercounted the debt"
            );
            checked += 1;
        }
    }
    assert!(checked > 0, "no state was under the whole, so the bound proves nothing");
}

#[test]
fn prop_the_headroom_and_the_share_at_the_utilization_fit_under_the_share_at_the_limit() {
    let mut checked = 0;
    for (supply, _, limit, utilization, headroom) in utilization_states() {
        if supply > 0 && 0 <= utilization && utilization <= limit {
            assert!(headroom * BPS_FACTOR + supply * utilization <= supply * limit);
            checked += 1;
        }
    }
    assert!(checked > 0, "no state was within the limit, so the bound proves nothing");
}

#[test]
fn prop_a_share_at_a_limit_within_the_whole_is_at_most_the_supply() {
    for (supply, _, limit, _, _) in utilization_states() {
        assert!(supply * limit <= supply * BPS_FACTOR);
    }
}

#[test]
fn prop_the_share_at_the_utilization_stays_under_the_debts_share_plus_one_supply() {
    let mut checked = 0;
    for (supply, debt, _, utilization, _) in utilization_states() {
        if supply > 0 && 0 <= debt && debt <= supply {
            assert!(
                supply * utilization < debt * BPS_FACTOR + supply,
                "the utilization overcounted"
            );
            checked += 1;
        }
    }
    assert!(checked > 0, "no state had a supply, so the bound proves nothing");
}

#[test]
fn prop_a_share_under_the_limits_plus_one_supply_reads_a_utilization_within_the_limit() {
    let mut within = 0;
    for supply in [1i128, 7, 1_000_003, 1 << 40] {
        for limit in [0i128, 1, 4_999, BPS_FACTOR] {
            for utilization in [0i128, 1, 5_000, BPS_FACTOR] {
                if supply * utilization < supply * limit + supply {
                    assert!(utilization <= limit);
                    within += 1;
                }
            }
        }
    }
    assert!(within > 0, "no case met the premise, so the bound proves nothing");
}

#[test]
fn prop_a_borrow_within_the_headroom_lands_at_or_under_the_limit_on_an_unstored_pool() {
    let mut landed = 0;
    for share_bps in [1i128, 2_500, 5_000, BPS_FACTOR] {
        let (fixture, borrower, _) = utilization_fixture();
        let amount = utilization_headroom(&fixture) * share_bps / BPS_FACTOR;
        if amount <= 0 {
            continue;
        }
        fixture.contract_client.borrow(&borrower, &fixture.usdc_pool_address, &amount, &None);
        let utilization =
            get_pool_utilization_ratio_bps(&fixture.contract_client, &fixture.usdc_pool_address);
        assert!(utilization <= DEFAULT_UTILIZATION_RATIO_LIMIT_BPS, "landed at {utilization} bps");
        landed += 1;
    }
    assert_eq!(landed, 4, "no borrow within the headroom ran");
}
