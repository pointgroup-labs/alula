//! Native twins of the pool accrual rules (`pool_accrual_rules.rs`, `pool_accrual_summarized_rules.rs`,
//! `accrual_parts_rules.rs`), the accrual and `bin_pow` summary facts (`summary_rules.rs`,
//! `accrual_fact_rules.rs`, `bin_pow_order_rules.rs`) and the prover's arithmetic controls
//! (`prover_controls_rules.rs`). The pool twins drive `Pool::accrue_interest`, which every money operation
//! runs first.
#![cfg(test)]

use market::{
    accrual::{Accrual, AccrualModel},
    constants::*,
    error::MCError,
    interest_rate::{compound_debt, next_interest_rate_modifier, supply_apr, take_rate_share},
    math_utils::{bin_pow, bin_pow_step, i256_fixed_mul_floor},
    obligation::ObligationKey,
    pool::{Pool, PoolConfig, PoolFeeConfig, PoolHealthConfig},
};
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::{Env, I256, testutils::Ledger as _};

use crate::{DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture};

fn reactive_config(reactivity: u32) -> PoolConfig {
    PoolConfig {
        health_config: PoolHealthConfig {
            utilization_ratio_limit_bps: BPS_FACTOR,
            ..Default::default()
        },
        ir_reactivity_constant: reactivity,
        ..Default::default()
    }
}

/// A market whose USDC pool lends `utilization_pct` % of its single deposit; at 0 it carries no debt.
fn market_with(pool_config: PoolConfig, utilization_pct: i128) -> TestMarketFixture<'static> {
    let f = TestMarketFixture::new_with_pool_config(pool_config);
    f.contract_client.deposit(
        &ObligationKey::new(f.users[1].clone()),
        &f.usdc_pool_address,
        &DEFAULT_DEPOSIT_AMOUNT,
        &None,
    );
    let borrower = ObligationKey::new(f.users[0].clone());
    f.contract_client.add_collateral(
        &borrower,
        &f.gold_pool_address,
        &(10 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    if utilization_pct > 0 {
        f.contract_client.borrow(
            &borrower,
            &f.usdc_pool_address,
            &(DEFAULT_DEPOSIT_AMOUNT * utilization_pct / 100),
            &None,
        );
    }
    f
}

fn market_at(utilization_pct: i128, reactivity: u32) -> TestMarketFixture<'static> {
    market_with(reactive_config(reactivity), utilization_pct)
}

fn pool_of(f: &TestMarketFixture<'_>) -> Pool {
    f.e.as_contract(&f.contract_id, || Pool::try_get(&f.e, &f.usdc_pool_address).unwrap())
}

/// Runs the function under test on a copy of the stored pool and hands back both sides.
fn accrue(f: &TestMarketFixture<'_>) -> (Pool, Result<(), MCError>, Pool) {
    let before = pool_of(f);
    let mut after = before.clone();
    let outcome = f.e.as_contract(&f.contract_id, || after.accrue_interest(&f.e));
    (before, outcome, after)
}

#[test]
fn prop_an_accrual_behind_the_last_one_is_refused_and_moves_nothing() {
    let f = market_at(80, MAX_REACTIVITY_CONSTANT);
    f.e.ledger().with_mut(|li| li.timestamp += 1_000);
    f.contract_client.refresh_pool(&f.usdc_pool_address);
    f.e.ledger().with_mut(|li| li.timestamp -= 500);

    let (before, outcome, after) = accrue(&f);

    assert_eq!(outcome, Err(MCError::InternalError), "a backwards clock was accepted");
    assert_eq!(after.total_borrowed, before.total_borrowed);
    assert_eq!(after.take_rate_fees_sum, before.take_rate_fees_sum);
    assert_eq!(after.last_accrual_timestamp, before.last_accrual_timestamp);
    assert_eq!(after.borrow_apr_bps, before.borrow_apr_bps);
    assert_eq!(after.supply_apr_bps, before.supply_apr_bps);
    assert_eq!(after.interest_rate_modifier_bps, before.interest_rate_modifier_bps);
    assert!(
        before.last_accrual_timestamp > f.e.ledger().timestamp(),
        "the stamp was not ahead of the clock, so nothing was refused"
    );
}

#[test]
fn prop_a_zero_length_accrual_moves_no_field() {
    let f = market_at(80, MAX_REACTIVITY_CONSTANT);
    f.e.ledger().with_mut(|li| li.timestamp += SECONDS_PER_DAY);
    f.contract_client.refresh_pool(&f.usdc_pool_address);

    let (before, outcome, after) = accrue(&f);

    assert_eq!(outcome, Ok(()));
    assert_eq!(after.total_borrowed, before.total_borrowed);
    assert_eq!(after.take_rate_fees_sum, before.take_rate_fees_sum);
    assert_eq!(after.borrow_apr_bps, before.borrow_apr_bps);
    assert_eq!(after.supply_apr_bps, before.supply_apr_bps);
    assert_eq!(after.interest_rate_modifier_bps, before.interest_rate_modifier_bps);
    assert!(
        before.borrow_apr_bps > 0 && before.take_rate_fees_sum > 0 && before.total_borrowed > 0,
        "the pool was cold, so an unchanged field proves nothing"
    );
}

#[test]
fn prop_an_accrual_stamps_the_pool_with_the_ledger_time() {
    let f = market_at(80, MAX_REACTIVITY_CONSTANT);
    let mut stamped_forward = 0;
    for elapsed in [0u64, 1, SECONDS_PER_DAY, SECONDS_IN_YEAR] {
        f.e.ledger().with_mut(|li| li.timestamp += elapsed);
        let (before, outcome, after) = accrue(&f);
        assert_eq!(outcome, Ok(()));
        assert_eq!(
            after.last_accrual_timestamp,
            f.e.ledger().timestamp(),
            "an accrual over {elapsed}s left the pool unstamped"
        );
        if after.last_accrual_timestamp > before.last_accrual_timestamp {
            stamped_forward += 1;
        }
    }
    assert!(stamped_forward > 0, "no accrual ever moved the stamp, so the rule proves nothing");
}

#[test]
fn prop_the_take_rate_bucket_grows_by_no_more_than_the_interest() {
    let mut charged = 0;
    for take_rate in [0u32, DEFAULT_TAKE_RATE_BPS, 9_999] {
        let config = PoolConfig {
            fee_config: PoolFeeConfig { take_rate_bps: take_rate, ..Default::default() },
            ..reactive_config(MAX_REACTIVITY_CONSTANT)
        };
        let f = market_with(config, 80);
        for elapsed in [1u64, SECONDS_PER_DAY, SECONDS_IN_YEAR] {
            f.e.ledger().with_mut(|li| li.timestamp += elapsed);
            let (before, outcome, after) = accrue(&f);
            assert_eq!(outcome, Ok(()));
            let accrued = after.total_borrowed - before.total_borrowed;
            let booked = after.take_rate_fees_sum - before.take_rate_fees_sum;
            assert!(accrued >= 0, "an accrual over {elapsed}s reduced the debt");
            assert!(booked >= 0, "an accrual over {elapsed}s drained the fee bucket");
            assert!(
                booked <= accrued,
                "take rate {take_rate} booked {booked} out of {accrued} accrued: the cut came out \
                 of principal"
            );
            if accrued > 0 && booked > 0 {
                charged += 1;
            }
        }
    }
    assert!(charged > 0, "no accrual ever booked a fee, so the bound proves nothing");
}

/// Runs each pool twice; the second run books a day of interest first, so its utilization can round up.
#[test]
fn prop_the_supply_rate_never_exceeds_the_borrow_rate() {
    let (mut both_positive, mut scaled_down, mut rounded_up) = (0, 0, 0);
    for take_rate in [0u32, DEFAULT_TAKE_RATE_BPS, 9_999] {
        for (utilization_pct, booked) in
            [20i128, 80, 100].into_iter().flat_map(|u| [(u, false), (u, true)])
        {
            let config = PoolConfig {
                fee_config: PoolFeeConfig { take_rate_bps: take_rate, ..Default::default() },
                ..reactive_config(MAX_REACTIVITY_CONSTANT)
            };
            let f = market_with(config, utilization_pct);
            if booked {
                f.e.ledger().with_mut(|li| li.timestamp += SECONDS_PER_DAY);
                f.contract_client.refresh_pool(&f.usdc_pool_address);
            }
            f.e.ledger().with_mut(|li| li.timestamp += SECONDS_PER_DAY);
            let (before, outcome, after) = accrue(&f);
            assert_eq!(outcome, Ok(()));
            assert!(after.supply_apr_bps >= 0);
            assert!(
                after.supply_apr_bps <= after.borrow_apr_bps,
                "at {utilization_pct}% utilization and take rate {take_rate}, lenders were \
                 promised {} against {} paid",
                after.supply_apr_bps,
                after.borrow_apr_bps
            );
            let utilization = before.compute_utilization_ratio_bps().unwrap();
            let lent_share = after.borrow_apr_bps.fixed_mul_floor(utilization, BPS_FACTOR).unwrap();
            assert!(
                after.supply_apr_bps <= lent_share,
                "at {utilization} bps utilization and take rate {take_rate}, lenders were \
                 promised {} against the {lent_share} the lent share pays",
                after.supply_apr_bps
            );
            if after.supply_apr_bps > 0 && after.borrow_apr_bps > 0 {
                both_positive += 1;
            }
            scaled_down += i32::from(after.supply_apr_bps > 0 && lent_share < after.borrow_apr_bps);
            rounded_up +=
                i32::from(before.total_borrowed * BPS_FACTOR % before.total_supply().unwrap() != 0);
        }
    }
    assert!(both_positive > 0, "every rate measured was zero, so the bound proves nothing");
    assert!(
        scaled_down > 0,
        "utilization never scaled the rate down, so its factor was not compared"
    );
    assert!(
        rounded_up > 0,
        "every utilization was a whole bps, so its rounding never took its slack"
    );
}

#[test]
fn prop_the_rate_modifier_never_leaves_its_band() {
    let mut reached_floor = false;
    let mut reached_ceiling = false;
    // Repeated long steps saturate the modifier above and below target, so both clamps are exercised.
    for (utilization_pct, elapsed) in [(80i128, SECONDS_PER_HOUR), (20, SECONDS_PER_DAY)] {
        let f = market_at(utilization_pct, MAX_REACTIVITY_CONSTANT);
        for _ in 0..7 {
            f.e.ledger().with_mut(|li| li.timestamp += elapsed);
            f.contract_client.refresh_pool(&f.usdc_pool_address);
            let modifier = pool_of(&f).interest_rate_modifier_bps;
            assert!(
                (MIN_IR_MODIFIER..=MAX_IR_MODIFIER).contains(&modifier),
                "the modifier reached {modifier}, outside [{MIN_IR_MODIFIER},{MAX_IR_MODIFIER}]"
            );
            reached_floor |= modifier == MIN_IR_MODIFIER;
            reached_ceiling |= modifier == MAX_IR_MODIFIER;
        }
    }
    assert!(
        reached_floor && reached_ceiling,
        "neither clamp was reached, so the band proves nothing"
    );
}

#[test]
fn prop_the_rate_modifier_rises_above_target_and_falls_below_it() {
    let (mut fell, mut rose) = (0, 0);
    for (utilization_pct, target) in [
        (80i128, DEFAULT_TARGET_UTILIZATION_RATIO_BPS),
        (40, DEFAULT_TARGET_UTILIZATION_RATIO_BPS),
        (80, 8_000),
    ] {
        let config = PoolConfig {
            target_utilization_ratio_bps: target,
            ..reactive_config(MAX_REACTIVITY_CONSTANT)
        };
        let f = market_with(config, utilization_pct);
        f.e.ledger().with_mut(|li| li.timestamp += 100);
        let (before, outcome, after) = accrue(&f);
        assert_eq!(outcome, Ok(()));

        let utilization = before.compute_utilization_ratio_bps().unwrap();
        let (was, now) = (before.interest_rate_modifier_bps, after.interest_rate_modifier_bps);
        if utilization >= target {
            assert!(
                now >= was,
                "utilization {utilization} at or above target {target} lowered the modifier {was} \
                 -> {now}"
            );
        } else {
            assert!(
                now <= was,
                "utilization {utilization} below target {target} raised the modifier {was} -> \
                 {now}"
            );
        }
        fell += i32::from(now < was);
        rose += i32::from(now > was);
    }
    assert!(
        fell > 0 && rose > 0,
        "the modifier never moved both ways, so the direction proves nothing"
    );
}

#[test]
fn prop_utilization_never_exceeds_a_fully_lent_pool() {
    let f = market_at(0, 0);
    let untouched = f.e.as_contract(&f.contract_id, || {
        Pool::try_get(&f.e, &f.btc_pool_address).unwrap().compute_utilization_ratio_bps().unwrap()
    });
    assert_eq!(untouched, 0, "an empty pool reported a utilization ratio");

    // Only a take-rate bucket outgrowing the cash shrinks the supply base below the debt.
    f.contract_client.borrow(
        &ObligationKey::new(f.users[0].clone()),
        &f.usdc_pool_address,
        &i128::MAX,
        &None,
    );
    for _ in 0..8 {
        f.e.ledger().with_mut(|li| li.timestamp += 365 * 24 * 60 * 60);
        f.contract_client.refresh_pool(&f.usdc_pool_address);
    }

    let pool = pool_of(&f);
    let utilization = pool.compute_utilization_ratio_bps().unwrap();
    assert!(
        (0..=BPS_FACTOR).contains(&utilization),
        "a clamped pool reported {utilization} bps of utilization"
    );
    assert!(
        pool.take_rate_fees_sum > pool.total_available,
        "the clamped state was not reached, so the bound proves nothing"
    );
    assert_eq!(utilization, BPS_FACTOR, "the clamp did not push utilization to fully lent");

    let mut drained = pool.clone();
    drained.take_rate_fees_sum = drained.total_available + drained.total_borrowed;
    assert_eq!(drained.total_supply(), Ok(0));
    assert_eq!(
        drained.compute_utilization_ratio_bps(),
        Ok(BPS_FACTOR),
        "unbacked debt read unlent"
    );
    drained.total_borrowed = 0;
    drained.take_rate_fees_sum = drained.total_available;
    assert_eq!(drained.compute_utilization_ratio_bps(), Ok(0), "an empty pool read lent");
}

#[test]
fn prop_an_accrual_moves_no_liquidity_and_no_collateral() {
    let f = market_at(80, MAX_REACTIVITY_CONSTANT);
    // Collateral in the same pool, so the field under test is not trivially zero.
    f.contract_client.add_collateral(
        &ObligationKey::new(f.users[2].clone()),
        &f.usdc_pool_address,
        &DEFAULT_DEPOSIT_AMOUNT,
        &None,
    );

    let mut accrued_somewhere = 0;
    for elapsed in [0u64, 1, SECONDS_PER_DAY, SECONDS_IN_YEAR] {
        f.e.ledger().with_mut(|li| li.timestamp += elapsed);
        let (before, outcome, after) = accrue(&f);
        assert_eq!(outcome, Ok(()));
        assert_eq!(
            after.total_available, before.total_available,
            "an accrual over {elapsed}s moved idle liquidity"
        );
        assert_eq!(after.total_collateral, before.total_collateral);
        accrued_somewhere += i32::from(after.total_borrowed > before.total_borrowed);
        assert!(before.total_collateral > 0 && before.total_available > 0);
    }
    assert!(accrued_somewhere > 0, "nothing ever accrued, so the untouched fields prove nothing");
}

/// The real accrual across take rates, reactivities, utilizations and elapsed times; the accrual
/// summary's soundness twins read this grid.
fn accrual_grid() -> std::vec::Vec<(u64, Pool, Result<(), MCError>, Pool)> {
    let mut cases = std::vec::Vec::new();
    for take_rate_bps in [0u32, DEFAULT_TAKE_RATE_BPS, 9_999] {
        for reactivity in [0u32, MAX_REACTIVITY_CONSTANT] {
            for utilization_pct in [0i128, 50, 95] {
                let mut config = reactive_config(reactivity);
                config.fee_config.take_rate_bps = take_rate_bps;
                let f = market_with(config, utilization_pct);
                for step in [0u64, 1, 3_600, SECONDS_IN_YEAR, 10 * SECONDS_IN_YEAR] {
                    f.e.ledger().with_mut(|li| li.timestamp += step);
                    let (before, outcome, after) = accrue(&f);
                    cases.push((f.e.ledger().timestamp(), before, outcome, after));
                }
            }
        }
    }
    cases
}

#[test]
fn prop_a_pool_accrual_fails_only_with_its_summarys_codes() {
    for (_, _, outcome, _) in accrual_grid() {
        if let Err(code) = outcome {
            assert!(matches!(
                code,
                MCError::InternalError
                    | MCError::InvalidInputAmount
                    | MCError::InvalidLoanPoolConfig
                    | MCError::OverOrUnderflow
            ));
        }
    }
}

#[test]
fn prop_a_pool_accrual_at_its_stamp_succeeds_and_moves_nothing() {
    let mut at_stamp = 0;
    for (now, before, outcome, after) in accrual_grid() {
        if now == before.last_accrual_timestamp {
            assert_eq!(
                (outcome, &after),
                (Ok(()), &before),
                "an accrual at its own stamp did something"
            );
            at_stamp += 1;
        }
    }
    assert!(at_stamp > 0, "no accrual ran at its own stamp");
}

#[test]
fn prop_a_pool_accrual_behind_its_stamp_fails_with_internal_error() {
    let f = market_at(80, MAX_REACTIVITY_CONSTANT);
    f.e.ledger().with_mut(|li| li.timestamp += 1_000);
    f.contract_client.refresh_pool(&f.usdc_pool_address);
    f.e.ledger().with_mut(|li| li.timestamp -= 500);
    let (before, outcome, _) = accrue(&f);
    assert!(f.e.ledger().timestamp() < before.last_accrual_timestamp, "the clock was not behind");
    assert_eq!(outcome, Err(MCError::InternalError));
}

#[test]
fn prop_a_pool_accrual_at_or_past_its_stamp_never_fails_with_internal_error() {
    let mut past = 0;
    for (now, before, outcome, _) in accrual_grid() {
        if now >= before.last_accrual_timestamp {
            assert_ne!(outcome, Err(MCError::InternalError));
            past += 1;
        }
    }
    assert!(past > 0, "no accrual ran at or past its stamp");
}

#[test]
fn prop_a_pool_accrual_moves_only_its_summarys_fields() {
    let mut moved = false;
    for (now, before, outcome, after) in accrual_grid() {
        if outcome.is_err() {
            continue;
        }
        if now == before.last_accrual_timestamp {
            assert_eq!(after, before);
            continue;
        }
        assert_eq!(after.last_accrual_timestamp, now);
        let kept = Pool {
            total_borrowed: before.total_borrowed,
            take_rate_fees_sum: before.take_rate_fees_sum,
            borrow_apr_bps: before.borrow_apr_bps,
            supply_apr_bps: before.supply_apr_bps,
            last_accrual_timestamp: before.last_accrual_timestamp,
            interest_rate_modifier_bps: before.interest_rate_modifier_bps,
            ..after.clone()
        };
        assert_eq!(kept, before, "an accrual moved a field the summary keeps");
        moved = true;
    }
    assert!(moved, "no accrual moved the clock, so nothing was compared");
}

#[test]
fn prop_a_pool_accrual_keeps_the_modifier_in_its_band() {
    let in_band = |m: i128| (MIN_IR_MODIFIER..=MAX_IR_MODIFIER).contains(&m);
    for (_, before, outcome, after) in accrual_grid() {
        if outcome.is_ok() && in_band(before.interest_rate_modifier_bps) {
            assert!(in_band(after.interest_rate_modifier_bps));
        }
    }
}

#[test]
fn prop_a_pool_accrual_moves_an_in_band_modifier_with_the_utilization_error() {
    let in_band = |m: i128| (MIN_IR_MODIFIER..=MAX_IR_MODIFIER).contains(&m);
    let (mut rose, mut fell) = (0, 0);
    for (now, before, outcome, after) in accrual_grid() {
        let was = before.interest_rate_modifier_bps;
        if outcome.is_err() || now <= before.last_accrual_timestamp || !in_band(was) {
            continue;
        }
        let utilization = before.compute_utilization_ratio_bps().unwrap();
        let target = before.config.target_utilization_ratio_bps;
        let moved = after.interest_rate_modifier_bps;
        assert!(
            utilization < target || moved >= was,
            "{utilization} >= {target}: {was} -> {moved}"
        );
        assert!(
            utilization >= target || moved <= was,
            "{utilization} < {target}: {was} -> {moved}"
        );
        rose += i32::from(moved > was);
        fell += i32::from(moved < was);
    }
    assert!(
        rose > 0 && fell > 0,
        "the modifier never moved both ways, so the direction proves nothing"
    );
}

#[test]
fn prop_a_pool_accrual_stores_a_non_negative_borrow_rate_and_the_supply_rate_it_asks_for() {
    let mut paid = 0;
    for (now, before, outcome, after) in accrual_grid() {
        if outcome.is_err() || now <= before.last_accrual_timestamp {
            continue;
        }
        let utilization = before.compute_utilization_ratio_bps().unwrap();
        let take_rate = before.config.fee_config.take_rate_bps;
        assert!(after.borrow_apr_bps >= 0);
        assert_eq!(
            Ok(after.supply_apr_bps),
            supply_apr(after.borrow_apr_bps, utilization, take_rate),
            "at {utilization} bps and take rate {take_rate}"
        );
        paid += i32::from(after.supply_apr_bps > 0);
    }
    assert!(paid > 0, "every supply rate was zero, so the stored rate was not compared");
}

/// Pins what the rule leaves open, since the prover orders the code's `I256` equality arbitrarily: the
/// charge is the ceiling, rounded up exactly when the division is inexact.
#[test]
fn prop_an_accrual_charges_the_rounded_product_of_debt_and_multiplier() {
    let e = Env::default();
    let one = I256::from_i128(&e, SCALED_FIXED_POINT_DENOMINATOR);
    let (mut charged, mut rounded_up) = (false, 0);
    for (now, before, outcome, after) in accrual_grid() {
        if outcome.is_err() || now <= before.last_accrual_timestamp {
            continue;
        }
        let seconds = now - before.last_accrual_timestamp;
        let multiplier =
            AccrualModel::Compounded.compute_multiplier(&e, after.borrow_apr_bps, seconds).unwrap();
        let (floor, up) = crate::certora_properties::rounded_debt_candidates(
            &e,
            before.total_borrowed,
            multiplier,
        );
        let product =
            I256::from_i128(&e, before.total_borrowed).mul(&I256::from_i128(&e, multiplier));
        let exact = product.rem_euclid(&one) == I256::from_i32(&e, 0);
        assert_eq!(
            Some(after.total_borrowed),
            if exact { floor } else { up },
            "{} over {seconds}s at {} bps, {} division",
            before.total_borrowed,
            after.borrow_apr_bps,
            if exact { "an exact" } else { "an inexact" }
        );
        charged |= after.total_borrowed > before.total_borrowed;
        rounded_up += i32::from(!exact);
    }
    assert!(charged, "no accrual charged anything, so nothing was compared");
    assert!(rounded_up > 0, "every division was exact, so the rounding direction was not compared");
}

#[test]
fn prop_a_pool_accrual_never_shrinks_a_non_negative_debt() {
    let mut grew = false;
    for (_, before, outcome, after) in accrual_grid() {
        if outcome.is_ok() {
            assert!(before.total_borrowed < 0 || after.total_borrowed >= before.total_borrowed);
            grew |= after.total_borrowed > before.total_borrowed;
        }
    }
    assert!(grew, "no case accrued debt, so nothing was compared");
}

#[test]
fn prop_a_pool_accrual_books_exactly_the_take_rate_share() {
    let mut shared = false;
    for (_, before, outcome, after) in accrual_grid() {
        if outcome.is_ok() {
            let accrued = after.total_borrowed - before.total_borrowed;
            let share = accrued
                .fixed_mul_floor(before.config.fee_config.take_rate_bps as i128, BPS_FACTOR)
                .unwrap();
            assert_eq!(after.take_rate_fees_sum - before.take_rate_fees_sum, share);
            shared |= share > 0;
        }
    }
    assert!(shared, "no case booked a take-rate share, so nothing was compared");
}

/// `bin_pow`'s step operands: its 1e18 scale on either side, and i128's edge, whose square still fits.
fn step_operands(e: &Env) -> std::vec::Vec<I256> {
    let d = SCALED_FIXED_POINT_DENOMINATOR;
    [0, 1, 2, 7, d - 1, d, d + 1, 3 * d / 2, 2 * d, 100 * d, i128::MAX / 2, i128::MAX, -1, -d]
        .into_iter()
        .map(|v| I256::from_i128(e, v))
        .collect()
}

#[test]
fn prop_the_floor_step_never_shrinks_what_it_scales_up() {
    let e = Env::default();
    let (zero, operands) = (I256::from_i32(&e, 0), step_operands(&e));
    let mut grew = false;
    for x in &operands {
        for y in &operands {
            for d in &operands {
                if *d > zero && y >= d && *x >= zero {
                    let scaled = i256_fixed_mul_floor(&e, x, y, d);
                    assert!(scaled >= *x, "{x:?} * {y:?} / {d:?} gave {scaled:?}");
                    grew |= scaled > *x;
                }
            }
        }
    }
    assert!(grew, "no step scaled anything up, so nothing was compared");
}

#[test]
fn prop_the_floor_step_keeps_at_least_one_at_least_one() {
    let e = Env::default();
    let one = I256::from_i128(&e, SCALED_FIXED_POINT_DENOMINATOR);
    let operands = step_operands(&e);
    let mut compared = false;
    for x in operands.iter().filter(|x| **x >= one) {
        for y in operands.iter().filter(|y| **y >= one) {
            let scaled = i256_fixed_mul_floor(&e, x, y, &one);
            assert!(scaled >= one, "{x:?} * {y:?} / {one:?} gave {scaled:?}");
            compared = true;
        }
    }
    assert!(compared, "no operand pair was at least one, so nothing was compared");
}

#[test]
fn prop_the_floor_step_by_its_own_denominator_is_exact() {
    let e = Env::default();
    let (zero, operands) = (I256::from_i32(&e, 0), step_operands(&e));
    for x in &operands {
        for d in operands.iter().filter(|d| **d > zero) {
            assert_eq!(i256_fixed_mul_floor(&e, x, d, d), *x);
        }
    }
}

/// Debts and multipliers around the scale and at i128's edge, where the product overflows i128.
fn compounding_cases() -> std::vec::Vec<(i128, i128)> {
    let d = SCALED_FIXED_POINT_DENOMINATOR;
    let debts = [0, 1, 7, d - 1, d, 3 * d + 1, i64::MAX as i128, i128::MAX / 2, i128::MAX, -1, -d];
    let multipliers = [0, 1, d - 1, d, d + 1, d + 3_170_979_198, 2 * d, 7 * d / 3, i128::MAX, -d];
    debts.iter().flat_map(|&a| multipliers.iter().map(move |&m| (a, m))).collect()
}

#[test]
fn prop_compounding_a_debt_fails_only_with_an_overflow() {
    let e = Env::default();
    let mut failed = false;
    for (debt, multiplier) in compounding_cases() {
        if let Err(code) = compound_debt(&e, debt, multiplier) {
            assert_eq!(code, MCError::OverOrUnderflow, "{debt} * {multiplier}");
            failed = true;
        }
    }
    assert!(failed, "nothing overflowed, so no code was compared");
}

#[test]
fn prop_compounding_a_non_negative_debt_by_at_least_one_never_shrinks_it() {
    let e = Env::default();
    let mut grew = false;
    for (debt, multiplier) in compounding_cases() {
        if debt >= 0
            && multiplier >= SCALED_FIXED_POINT_DENOMINATOR
            && let Ok(charged) = compound_debt(&e, debt, multiplier)
        {
            assert!(charged >= debt, "{debt} * {multiplier} gave {charged}");
            grew |= charged > debt;
        }
    }
    assert!(grew, "no debt grew, so nothing was compared");
}

/// Growths of both signs up to i128's edge, at rates from nothing past 100 %.
fn share_cases() -> std::vec::Vec<(i128, u32)> {
    let growths =
        [0, 1, 9_999, 10_000, 123_456_789, i64::MAX as i128, i128::MAX / 3, i128::MAX, -1, -10_001];
    let rates = [0, 1, 1_000, 9_999, 10_000, 10_001, u32::MAX];
    growths.iter().flat_map(|&g| rates.iter().map(move |&r| (g, r))).collect()
}

#[test]
fn prop_the_take_rate_share_is_the_floor_of_the_growth_at_its_rate() {
    for (growth, rate) in share_cases() {
        let floor =
            growth.fixed_mul_floor(rate as i128, BPS_FACTOR).ok_or(MCError::OverOrUnderflow);
        assert_eq!(take_rate_share(growth, rate), floor, "{growth} at {rate}");
    }
}

#[test]
fn prop_the_take_rate_share_of_a_growth_is_between_nothing_and_the_growth() {
    let mut shared = false;
    for (growth, rate) in share_cases() {
        if growth >= 0
            && rate as i128 <= BPS_FACTOR
            && let Ok(share) = take_rate_share(growth, rate)
        {
            assert!((0..=growth).contains(&share), "{growth} at {rate} gave {share}");
            shared |= share > 0 && share < growth;
        }
    }
    assert!(shared, "no share fell strictly inside its growth, so the bounds were not compared");
}

/// Borrow rates, utilizations and take rates around their bounds and past them.
fn supply_rate_cases() -> std::vec::Vec<(i128, i128, u32)> {
    let mut cases = std::vec::Vec::new();
    for borrow in [0, 1, 500, 10_000, 1_000_000, i64::MAX as i128, i128::MAX, -1] {
        for utilization in [0, 1, 5_000, BPS_FACTOR, BPS_FACTOR + 1, -1] {
            for take_rate in [0, 1, 1_000, 10_000, 10_001, u32::MAX] {
                cases.push((borrow, utilization, take_rate));
            }
        }
    }
    cases
}

#[test]
fn prop_the_supply_rate_fails_only_with_an_overflow() {
    let mut failed = false;
    for (borrow, utilization, take_rate) in supply_rate_cases() {
        if let Err(code) = supply_apr(borrow, utilization, take_rate) {
            assert_eq!(code, MCError::OverOrUnderflow);
            failed = true;
        }
    }
    assert!(failed, "nothing overflowed, so no code was compared");
}

#[test]
fn prop_the_supply_rate_is_between_nothing_and_the_borrow_rate() {
    let (mut inside, mut tight) = (false, false);
    for (borrow, utilization, take_rate) in supply_rate_cases() {
        if borrow >= 0 && (0..=BPS_FACTOR).contains(&utilization) && take_rate as i128 <= BPS_FACTOR
        {
            let rate = supply_apr(borrow, utilization, take_rate);
            let Some(lent_share) = borrow.fixed_mul_floor(utilization, BPS_FACTOR) else {
                assert!(rate.is_err(), "{borrow} at {utilization}: the lent share overflows");
                continue;
            };
            let Ok(rate) = rate else { continue };
            assert!(
                (0..=lent_share).contains(&rate),
                "{borrow} at {utilization}, {take_rate}: {rate}"
            );
            inside |= rate > 0 && rate < borrow;
            tight |= rate == lent_share && lent_share < borrow;
        }
    }
    assert!(inside, "no rate fell strictly inside, so the bounds were not compared");
    assert!(tight, "no rate met its lent share below the borrow rate");
}

#[test]
fn prop_the_supply_rate_never_exceeds_the_borrow_rate_it_is_given() {
    let (mut below, mut equal) = (false, false);
    for (borrow, utilization, take_rate) in supply_rate_cases() {
        if borrow >= 0 && (0..=BPS_FACTOR).contains(&utilization) && take_rate as i128 <= BPS_FACTOR
        {
            let Ok(rate) = supply_apr(borrow, utilization, take_rate) else { continue };
            assert!(rate <= borrow, "{borrow} at {utilization}, {take_rate}: {rate}");
            below |= rate < borrow;
            equal |= rate == borrow && borrow > 0;
        }
    }
    assert!(below && equal, "the bound was never met with room and never met exactly");
}

/// Modifiers across the band and past it, errors of both signs, the clamped and an unclamped interval.
fn controller_cases() -> std::vec::Vec<(i128, i128, u64, u32)> {
    let mut cases = std::vec::Vec::new();
    for modifier in [
        MIN_IR_MODIFIER - 1,
        MIN_IR_MODIFIER,
        5_000,
        BPS_FACTOR,
        MAX_IR_MODIFIER,
        MAX_IR_MODIFIER + 1,
    ] {
        for diff in [-BPS_FACTOR, -1, 0, 1, 3_000, BPS_FACTOR, i128::MAX / 2] {
            for seconds in [0, 1, MAX_IR_INTEGRATION_SECONDS, u64::MAX] {
                for reactivity in [0, 1, 1_000, u32::MAX] {
                    cases.push((modifier, diff, seconds, reactivity));
                }
            }
        }
    }
    cases
}

#[test]
fn prop_the_rate_controller_fails_only_with_an_overflow() {
    let mut failed = false;
    for (modifier, diff, seconds, reactivity) in controller_cases() {
        if let Err(code) = next_interest_rate_modifier(modifier, diff, seconds, reactivity) {
            assert_eq!(code, MCError::OverOrUnderflow);
            failed = true;
        }
    }
    assert!(failed, "nothing overflowed, so no code was compared");
}

#[test]
fn prop_the_rate_controller_keeps_the_band_and_moves_with_the_error() {
    let in_band = |m: i128| (MIN_IR_MODIFIER..=MAX_IR_MODIFIER).contains(&m);
    let (mut fell, mut rose) = (false, false);
    for (modifier, diff, seconds, reactivity) in controller_cases() {
        if !in_band(modifier) {
            continue;
        }
        if let Ok(next) = next_interest_rate_modifier(modifier, diff, seconds, reactivity) {
            assert!(in_band(next), "{modifier} left the band: {next}");
            assert!(diff < 0 || next >= modifier, "{modifier} fell at diff {diff}: {next}");
            assert!(diff >= 0 || next <= modifier, "{modifier} rose at diff {diff}: {next}");
            fell |= next < modifier;
            rose |= next > modifier;
        }
    }
    assert!(fell && rose, "the controller never moved both ways, so direction was not compared");
}

#[test]
fn prop_a_bin_pow_pass_halves_the_exponent_and_ends_at_zero() {
    let e = Env::default();
    let one = I256::from_i128(&e, SCALED_FIXED_POINT_DENOMINATOR);
    for exp in [0, 1, 2, 3, 4, 5, 31_556_926, u64::MAX - 1, u64::MAX] {
        let (mut result, mut base, mut halved) = (one.clone(), one.clone(), exp);
        let last = bin_pow_step(&e, &mut result, &mut base, &mut halved, &one);
        assert_eq!((halved, last), (exp / 2, exp / 2 == 0), "{exp}");
    }
}

#[test]
fn prop_a_bin_pow_pass_keeps_operands_of_at_least_one_at_least_one() {
    let e = Env::default();
    let one = I256::from_i128(&e, SCALED_FIXED_POINT_DENOMINATOR);
    let operands = step_operands(&e);
    let mut grew = false;
    for x in operands.iter().filter(|x| **x >= one) {
        for y in operands.iter().filter(|y| **y >= one) {
            for exp in [2, 3, 6, 7] {
                let (mut result, mut base, mut exp) = (x.clone(), y.clone(), exp);
                bin_pow_step(&e, &mut result, &mut base, &mut exp, &one);
                assert!(result >= one && base >= one, "{x:?}, {y:?} gave {result:?}, {base:?}");
                grew |= result > *x || base > *y;
            }
        }
    }
    assert!(grew, "no pass moved an operand, so nothing was compared");
}

#[test]
fn prop_a_bin_pow_pass_keeps_operands_of_exactly_one_at_one() {
    let e = Env::default();
    let one = I256::from_i128(&e, SCALED_FIXED_POINT_DENOMINATOR);
    for exp in [0, 1, 2, 3, u64::MAX] {
        let (mut result, mut base, mut exp) = (one.clone(), one.clone(), exp);
        bin_pow_step(&e, &mut result, &mut base, &mut exp, &one);
        assert_eq!((result, base), (one.clone(), one.clone()));
    }
}

#[test]
fn prop_the_floor_step_by_at_least_one_never_shrinks_its_scale() {
    let e = Env::default();
    let (zero, one) = (I256::from_i32(&e, 0), I256::from_i128(&e, SCALED_FIXED_POINT_DENOMINATOR));
    let operands = step_operands(&e);
    let mut grew = false;
    for x in operands.iter().filter(|x| **x >= one) {
        for y in operands.iter().filter(|y| **y >= zero) {
            let scaled = i256_fixed_mul_floor(&e, x, y, &one);
            assert!(scaled >= *y, "{x:?} * {y:?} / {one:?} gave {scaled:?}");
            grew |= scaled > *y;
        }
    }
    assert!(grew, "no step scaled anything up, so nothing was compared");
}

#[test]
fn prop_the_floor_step_keeps_the_order_of_what_it_scales() {
    let e = Env::default();
    let (zero, one) = (I256::from_i32(&e, 0), I256::from_i128(&e, SCALED_FIXED_POINT_DENOMINATOR));
    let operands = step_operands(&e);
    let mut strict = false;
    for x0 in operands.iter().filter(|x| **x >= zero) {
        for x1 in operands.iter().filter(|x| *x >= x0) {
            for y in operands.iter().filter(|y| **y >= zero) {
                let (scaled0, scaled1) =
                    (i256_fixed_mul_floor(&e, x0, y, &one), i256_fixed_mul_floor(&e, x1, y, &one));
                assert!(
                    scaled0 <= scaled1,
                    "{x0:?} <= {x1:?} scaled by {y:?} came back out of order"
                );
                strict |= scaled0 < scaled1;
            }
        }
    }
    assert!(strict, "no two steps differed, so the order was never tested");
}

#[test]
fn prop_the_floor_step_reads_its_scale_by_value() {
    let e = Env::default();
    let (one, operands) = (I256::from_i128(&e, SCALED_FIXED_POINT_DENOMINATOR), step_operands(&e));
    for x in &operands {
        for y in &operands {
            // A second object of the same value, built from its parts rather than cloned.
            let again = I256::from_be_bytes(&e, &y.to_be_bytes());
            assert_eq!(
                i256_fixed_mul_floor(&e, x, y, &one),
                i256_fixed_mul_floor(&e, x, &again, &one)
            );
        }
    }
}

/// Results and bases of a run in flight, from one up: squared, the largest still fits an `I256`.
fn run_operands(e: &Env) -> std::vec::Vec<I256> {
    let d = SCALED_FIXED_POINT_DENOMINATOR;
    [d, d + 1, d + 7, 3 * d / 2, 2 * d, 100 * d]
        .into_iter()
        .map(|v| I256::from_i128(e, v))
        .collect()
}

const PASS_EXPONENTS: [u64; 7] = [1, 2, 3, 4, 6, 7, 9];

#[test]
fn prop_a_bin_pow_pass_keeps_a_runs_result_at_most_its_base() {
    let e = Env::default();
    let (one, operands) = (I256::from_i128(&e, SCALED_FIXED_POINT_DENOMINATOR), run_operands(&e));
    let (mut lasted, mut went_on) = (0, 0);
    for base in &operands {
        for result in operands.iter().filter(|r| *r <= base) {
            for exp in PASS_EXPONENTS {
                let (mut r, mut b, mut exp) = (result.clone(), base.clone(), exp);
                let last = bin_pow_step(&e, &mut r, &mut b, &mut exp, &one);
                assert!(one <= r);
                if last {
                    lasted += 1;
                } else {
                    assert!(one <= b && r <= b, "{result:?} <= {base:?} went to {r:?} > {b:?}");
                    went_on += 1;
                }
            }
        }
    }
    assert!(lasted > 0 && went_on > 0, "a side of the pass was never reached");
}

#[test]
fn prop_a_bin_pow_pass_at_one_exponent_keeps_two_runs_ordered() {
    let e = Env::default();
    let (one, operands) = (I256::from_i128(&e, SCALED_FIXED_POINT_DENOMINATOR), run_operands(&e));
    let (mut lasted, mut went_on) = (0, 0);
    for base in &operands {
        for result_m in operands.iter().filter(|r| *r <= base) {
            for result_n in operands.iter().filter(|r| *r >= result_m && *r <= base) {
                for exp in PASS_EXPONENTS {
                    let (mut r_m, mut b_m, mut e_m) = (result_m.clone(), base.clone(), exp);
                    let (mut r_n, mut b_n, mut e_n) = (result_n.clone(), base.clone(), exp);
                    let last_m = bin_pow_step(&e, &mut r_m, &mut b_m, &mut e_m, &one);
                    let last_n = bin_pow_step(&e, &mut r_n, &mut b_n, &mut e_n, &one);
                    assert!(last_m == last_n && e_m == e_n && r_m <= r_n);
                    if last_m {
                        lasted += 1;
                    } else {
                        assert!(b_m == b_n && one <= r_m && r_m <= b_m && one <= r_n && r_n <= b_n);
                        went_on += 1;
                    }
                }
            }
        }
    }
    assert!(lasted > 0 && went_on > 0, "a side of the pass was never reached");
}

#[test]
fn prop_a_bin_pow_pass_keeps_a_run_behind_another_below_it_or_their_base() {
    let e = Env::default();
    let (one, operands) = (I256::from_i128(&e, SCALED_FIXED_POINT_DENOMINATOR), run_operands(&e));
    let (mut met, mut apart) = (0, 0);
    for base in &operands {
        for result_m in operands.iter().filter(|r| *r <= base) {
            for result_n in operands.iter().filter(|r| *r <= base) {
                for exp_m in PASS_EXPONENTS {
                    for exp_n in PASS_EXPONENTS.into_iter().filter(|exp_n| *exp_n > exp_m) {
                        let (mut r_m, mut b_m, mut e_m) = (result_m.clone(), base.clone(), exp_m);
                        let (mut r_n, mut b_n, mut e_n) = (result_n.clone(), base.clone(), exp_n);
                        let last_m = bin_pow_step(&e, &mut r_m, &mut b_m, &mut e_m, &one);
                        let last_n = bin_pow_step(&e, &mut r_n, &mut b_n, &mut e_n, &one);
                        assert!(e_m <= e_n);
                        if e_m == e_n {
                            assert!(r_m <= r_n);
                            met += 1;
                        } else {
                            assert!(!last_n && r_m <= b_n);
                            apart += 1;
                        }
                        if !last_m {
                            assert!(b_m == b_n && one <= r_m && r_m <= b_m);
                        }
                        if !last_n {
                            assert!(one <= r_n && r_n <= b_n);
                        }
                    }
                }
            }
        }
    }
    assert!(met > 0 && apart > 0, "a side of the pass was never reached");
}

#[test]
fn prop_a_bin_pow_pass_keeps_a_finished_run_below_one_still_running() {
    let e = Env::default();
    let (one, operands) = (I256::from_i128(&e, SCALED_FIXED_POINT_DENOMINATOR), run_operands(&e));
    let (mut lasted, mut went_on) = (0, 0);
    for base in &operands {
        for result in operands.iter().filter(|r| *r <= base) {
            for finished in operands.iter().filter(|r| *r <= base) {
                for exp in PASS_EXPONENTS {
                    let (mut r, mut b, mut exp) = (result.clone(), base.clone(), exp);
                    if bin_pow_step(&e, &mut r, &mut b, &mut exp, &one) {
                        assert!(*finished <= r);
                        lasted += 1;
                    } else {
                        assert!(*finished <= b && one <= r && r <= b);
                        went_on += 1;
                    }
                }
            }
        }
    }
    assert!(lasted > 0 && went_on > 0, "a side of the pass was never reached");
}

/// `bin_pow_order_rules::invariant` on real passes.
fn order_invariant(
    one: &I256,
    going: (bool, bool),
    m: (&I256, &I256, u64),
    n: (&I256, &I256, u64),
) -> bool {
    let running =
        |base: &I256, result: &I256, exp: u64| one <= result && result <= base && exp >= 1;
    let ((base_m, result_m, exp_m), (base_n, result_n, exp_n)) = (m, n);
    match going {
        (true, true) => {
            running(base_m, result_m, exp_m)
                && running(base_n, result_n, exp_n)
                && base_m == base_n
                && exp_m <= exp_n
                && (exp_m != exp_n || result_m <= result_n)
                && (exp_m == exp_n || result_m <= base_m)
        }
        (false, true) => running(base_n, result_n, exp_n) && result_m <= base_n,
        (false, false) => result_m <= result_n,
        (true, false) => false,
    }
}

#[test]
fn prop_a_side_by_side_bin_pow_pass_keeps_the_order_invariant() {
    let e = Env::default();
    let one = I256::from_i128(&e, SCALED_FIXED_POINT_DENOMINATOR);
    let (mut apart, mut together) = (0, 0);
    for base in run_operands(&e) {
        for m in 1u64..=9 {
            for n in m..=9 {
                // A run of one has left with the base paid; a longer one starts its loop at one.
                let start = |exp: u64| if exp >= 2 { one.clone() } else { base.clone() };
                let (mut going_m, mut going_n) = (m >= 2, n >= 2);
                let (mut result_m, mut base_m, mut exp_m) = (start(m), base.clone(), m);
                let (mut result_n, mut base_n, mut exp_n) = (start(n), base.clone(), n);
                loop {
                    assert!(
                        order_invariant(
                            &one,
                            (going_m, going_n),
                            (&base_m, &result_m, exp_m),
                            (&base_n, &result_n, exp_n),
                        ),
                        "{base:?} at {m} and {n}"
                    );
                    if !going_n {
                        break;
                    }
                    let left_m =
                        going_m && bin_pow_step(&e, &mut result_m, &mut base_m, &mut exp_m, &one);
                    let left_n = bin_pow_step(&e, &mut result_n, &mut base_n, &mut exp_n, &one);
                    if going_m {
                        together += 1;
                    } else {
                        apart += 1;
                    }
                    (going_m, going_n) = (going_m && !left_m, !left_n);
                }
            }
        }
    }
    assert!(apart > 0 && together > 0, "a side of the invariant was never reached");
}

#[test]
fn prop_raising_to_the_first_power_gives_the_base_back() {
    let e = Env::default();
    let d = SCALED_FIXED_POINT_DENOMINATOR;
    let (mut gave, mut refused) = (0, 0);
    for base in [i128::MIN, -d, -1, 0, 1, d, d + 3_170_979, 100 * d, i128::MAX / d, i128::MAX] {
        match bin_pow(&e, base, 1, d) {
            Ok(raised) => {
                assert_eq!(raised, base);
                gave += 1;
            }
            Err(_) => refused += 1,
        }
    }
    assert!(gave > 0 && refused > 0, "a side of the first power was never reached");
}

#[test]
fn prop_narrowing_keeps_the_order_of_two_values() {
    let e = Env::default();
    let d = SCALED_FIXED_POINT_DENOMINATOR;
    let mut values: std::vec::Vec<I256> = [i128::MIN, -d, -1, 0, 1, d, i128::MAX]
        .into_iter()
        .map(|v| I256::from_i128(&e, v))
        .collect();
    values.push(I256::from_parts(&e, 0, 1, 0, 0));
    values.push(I256::from_parts(&e, -1, u64::MAX - 1, u64::MAX, u64::MAX));
    let (mut compared, mut too_wide) = (0, 0);
    for x in &values {
        for y in values.iter().filter(|y| *y >= x) {
            match (x.to_i128(), y.to_i128()) {
                (Some(a), Some(b)) => {
                    assert!(a <= b, "{x:?} <= {y:?} narrowed to {a} > {b}");
                    compared += 1;
                }
                _ => too_wide += 1,
            }
        }
    }
    assert!(compared > 0 && too_wide > 0, "a side of narrowing was never reached");
}

// Twins of the pool accrual rules over `bin_pow`'s summary (`pool_accrual_summarized_rules.rs`): natively
// `accrue_interest` runs the original.

#[test]
fn prop_an_accrual_stamps_the_pool_with_the_ledger_time_over_bin_pows_summary() {
    prop_an_accrual_stamps_the_pool_with_the_ledger_time();
}

#[test]
fn prop_the_take_rate_bucket_grows_by_no_more_than_the_interest_over_bin_pows_summary() {
    prop_the_take_rate_bucket_grows_by_no_more_than_the_interest();
}

#[test]
fn prop_the_supply_rate_never_exceeds_the_borrow_rate_over_bin_pows_summary() {
    prop_the_supply_rate_never_exceeds_the_borrow_rate();
}

#[test]
fn prop_the_rate_modifier_never_leaves_its_band_over_bin_pows_summary() {
    prop_the_rate_modifier_never_leaves_its_band();
}

#[test]
fn prop_the_rate_modifier_rises_above_target_and_falls_below_it_over_bin_pows_summary() {
    prop_the_rate_modifier_rises_above_target_and_falls_below_it();
}

// Twins of `prover_controls_rules.rs`.

#[test]
fn prop_a_negative_product_divides_back_to_its_factor() {
    for a in [-1_000i128, -999, -7, -1] {
        for b in [1i128, 2, 3, 7] {
            assert_eq!((a * b) / b, a, "{a} * {b}");
        }
    }
}

#[test]
fn prop_the_controllers_error_below_target_is_its_exact_product() {
    for seconds in [1u64, 2, 59, market::constants::MAX_IR_INTEGRATION_SECONDS] {
        for difference in [-10_000i128, -9_999, -7, -1] {
            assert_eq!(
                (seconds as i128).checked_mul(difference),
                Some(-((seconds as i128) * -difference)),
                "{seconds} s at {difference}"
            );
        }
    }
}

// Natively the model is the crate's own I256 floor; the rule checks the prover follows it.
#[test]
fn prop_the_i256_models_floor_of_a_negative_product_rounds_down() {
    let e = Env::default();
    for (a, z, floor) in [(-7i128, 2i128, -4i128), (-6, 2, -3), (-1, 3, -1)] {
        let modeled = soroban_fixed_point_math::SorobanFixedPoint::fixed_mul_floor(
            &I256::from_i128(&e, a),
            &e,
            &I256::from_i128(&e, 1),
            &I256::from_i128(&e, z),
        );
        assert_eq!(modeled.to_i128(), Some(floor), "{a} / {z}");
        assert_eq!(a.div_euclid(z), floor);
    }
}

#[test]
fn prop_an_i128_euclidean_remainder_of_a_negative_is_non_negative() {
    for a in [-1_000i128, -999, -7, -1] {
        for b in [1i128, 2, 3, 7] {
            let remainder = a.rem_euclid(b);
            assert!((0..b).contains(&remainder), "{a} % {b} = {remainder}");
            assert_eq!(a.div_euclid(b) * b + remainder, a);
        }
    }
}
