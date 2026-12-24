//! Native twins of the processor-step facts and of the withdraw, borrow and deposit rules restated over
//! those steps (`modular_steps_rules.rs`), the memo facts (`memo_fact_rules.rs`) and the share-issue facts
//! (`share_issue_fact_rules.rs`). Natively the steps are the originals, so each twin runs the code its rule
//! is about.
#![cfg(test)]

use std::panic::{AssertUnwindSafe, catch_unwind};

use market::{
    error::MCError,
    obligation::{BorrowResult, Obligation, ObligationKey},
    pool::{Pool, PoolConfig},
};
use soroban_sdk::{
    Address, Env, String as SorobanString,
    testutils::{Address as _, Ledger as _},
};

use crate::{
    DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture,
    certora_props_cover_and_pricing::set_oracle_decimals, make_oracle_prices_different,
};

const STEP_BOUND: i128 = i64::MAX as i128;

fn pool_shape(e: &Env, address: &Address) -> Pool {
    Pool {
        pool_address: address.clone(),
        token_address: address.clone(),
        token_symbol: SorobanString::from_str(e, "S"),
        token_decimals: 7,
        total_borrowed: 0,
        total_d_tokens: 0,
        total_j_tokens: 0,
        total_available: 0,
        total_collateral: 0,
        name: SorobanString::from_str(e, "N"),
        config: PoolConfig::default(),
        last_accrual_timestamp: 0,
        borrow_apr_bps: 0,
        supply_apr_bps: 0,
        operation_fees_sum: 0,
        take_rate_fees_sum: 0,
        interest_rate_modifier_bps: 0,
        farm_supply: None,
        farm_debt: None,
        bad_debt_lock_d: 0,
        bad_debt_request_count: 0,
    }
}

/// Pools across cash, debt, fee claims, share totals and utilization limits around the bound, each
/// checked in its own invocation: the steps publish events, and an invocation caps their size.
fn pools(check: impl Fn(&Env, &Pool)) {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let address = Address::generate(&e);
    for available in [0, 1, 1_000, STEP_BOUND] {
        for borrowed in [0, 7, 1_000, STEP_BOUND] {
            for take in [0, 5, 2_000, i128::MAX] {
                for j_total in [-1, 0, 1, 3, 1_000, STEP_BOUND] {
                    for (d_total, limit) in [(0, 0), (1, 8_000), (999, 10_000), (STEP_BOUND, 5_000)]
                    {
                        let mut pool = Pool {
                            total_available: available,
                            total_borrowed: borrowed,
                            take_rate_fees_sum: take,
                            total_j_tokens: j_total,
                            total_d_tokens: d_total,
                            ..pool_shape(&e, &address)
                        };
                        pool.config.health_config.utilization_ratio_limit_bps = limit;
                        e.as_contract(&contract_id, || check(&e, &pool));
                    }
                }
            }
        }
    }
}

fn amounts() -> [i128; 8] {
    [-1, 0, 1, 2, 999, 10_000_000, STEP_BOUND, i128::MAX]
}

/// The answer, or `None` where the original traps: the prover drops a trapping path.
fn answer<T>(call: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(call)).ok()
}

fn covers_the_tokens_premise(tokens: i128, total_shares: i128, supply: i128) -> bool {
    0 < tokens
        && tokens <= STEP_BOUND
        && 0 < total_shares
        && total_shares <= STEP_BOUND
        && 0 < supply
        && supply <= 2 * STEP_BOUND
}

fn covers_the_tokens(shares: i128, tokens: i128, total_shares: i128, supply: i128) -> bool {
    1 <= shares && shares.checked_mul(supply).is_some_and(|worth| worth >= tokens * total_shares)
}

fn within_the_shares(j_tokens: i128, total_shares: i128, supply: i128) -> bool {
    0 < j_tokens
        && j_tokens <= total_shares
        && total_shares <= STEP_BOUND
        && (0..=2 * STEP_BOUND).contains(&supply)
}

fn covered_by_the_shares(worth: i128, j_tokens: i128, total_shares: i128, supply: i128) -> bool {
    0 <= worth && worth <= supply && worth * total_shares <= j_tokens * supply
}

#[test]
fn prop_a_ceiling_share_count_keeps_its_zero_cases_and_refuses_only_by_overflow() {
    pools(|_, pool| {
        for tokens in amounts() {
            let Some(outcome) = answer(|| pool.compute_j_tokens_from_tokens_ceil(tokens)) else {
                continue;
            };
            match pool.total_supply() {
                Err(_) => assert_eq!(outcome, Err(MCError::OverOrUnderflow)),
                Ok(_) if tokens == 0 => assert_eq!(outcome, Ok(0)),
                Ok(_) if pool.total_j_tokens == 0 => assert_eq!(outcome, Ok(tokens)),
                Ok(_) => assert!(matches!(outcome, Ok(_) | Err(MCError::OverOrUnderflow))),
            }
        }
    });
}

#[test]
fn prop_a_ceiling_share_count_is_at_least_one_share_for_a_positive_amount() {
    let issued = std::cell::Cell::new(0);
    pools(|_, pool| {
        let supply = pool.total_supply().unwrap_or(-1);
        for tokens in amounts() {
            if !covers_the_tokens_premise(tokens, pool.total_j_tokens, supply) {
                continue;
            }
            if let Some(Ok(shares)) = answer(|| pool.compute_j_tokens_from_tokens_ceil(tokens)) {
                assert!(1 <= shares);
                issued.set(issued.get() + 1);
            }
        }
    });
    assert!(issued.get() > 100);
}

#[test]
fn prop_a_ceiling_share_count_is_worth_at_least_its_tokens() {
    let covered = std::cell::Cell::new(0);
    pools(|_, pool| {
        let supply = pool.total_supply().unwrap_or(-1);
        for tokens in amounts() {
            if !covers_the_tokens_premise(tokens, pool.total_j_tokens, supply) {
                continue;
            }
            if let Some(Ok(shares)) = answer(|| pool.compute_j_tokens_from_tokens_ceil(tokens)) {
                assert!(covers_the_tokens(shares, tokens, pool.total_j_tokens, supply));
                covered.set(covered.get() + 1);
            }
        }
    });
    assert!(covered.get() > 100);
}

#[test]
fn prop_a_floor_worth_of_shares_keeps_its_cases() {
    pools(|e, pool| {
        for j_tokens in amounts() {
            let Some(outcome) = answer(|| pool.compute_tokens_from_j_tokens_floor(e, j_tokens))
            else {
                continue;
            };
            match pool.total_supply() {
                Err(_) => assert_eq!(outcome, Err(MCError::OverOrUnderflow)),
                Ok(_) if j_tokens == 0 => assert_eq!(outcome, Ok(0)),
                Ok(_) if pool.total_j_tokens < j_tokens => {
                    assert_eq!(outcome, Err(MCError::InternalError))
                }
                Ok(_) => assert!(outcome.is_ok()),
            }
        }
    });
}

#[test]
fn prop_a_floor_worth_of_shares_is_covered_by_them() {
    let covered = std::cell::Cell::new(0);
    pools(|e, pool| {
        let supply = pool.total_supply().unwrap_or(-1);
        for j_tokens in amounts() {
            if !within_the_shares(j_tokens, pool.total_j_tokens, supply) {
                continue;
            }
            if let Some(Ok(worth)) = answer(|| pool.compute_tokens_from_j_tokens_floor(e, j_tokens))
            {
                assert!(covered_by_the_shares(worth, j_tokens, pool.total_j_tokens, supply));
                covered.set(covered.get() + 1);
            }
        }
    });
    assert!(covered.get() > 100);
}

#[test]
fn prop_a_ceiling_worth_of_shares_refuses_only_by_overflow_or_an_internal_error() {
    pools(|e, pool| {
        for j_tokens in amounts() {
            if let Some(outcome) = answer(|| pool.compute_tokens_from_j_tokens_ceil(e, j_tokens)) {
                assert!(matches!(
                    outcome,
                    Ok(_) | Err(MCError::OverOrUnderflow) | Err(MCError::InternalError)
                ));
            }
        }
    });
}

#[test]
fn prop_a_debt_share_conversion_refuses_only_by_overflow_or_an_internal_error() {
    pools(|e, pool| {
        for tokens in amounts() {
            if let Some(outcome) = answer(|| pool.compute_d_tokens_from_tokens_ceil(e, tokens)) {
                assert!(matches!(
                    outcome,
                    Ok(_) | Err(MCError::OverOrUnderflow) | Err(MCError::InternalError)
                ));
            }
        }
    });
}

#[test]
fn prop_the_utilization_capped_borrow_refuses_only_by_overflow() {
    pools(|e, pool| {
        if let Some(outcome) = answer(|| pool.compute_available_utilization_ratio_capped_borrow(e))
        {
            assert!(matches!(outcome, Ok(_) | Err(MCError::OverOrUnderflow)));
        }
    });
}

/// Every code `Obligation::borrow` refuses with, as `processor_steps::is_borrow_refusal`.
fn is_borrow_refusal(code: &MCError) -> bool {
    matches!(
        code,
        MCError::InternalError
            | MCError::OracleDoesNotKnowAssetPrice
            | MCError::NonPositiveOraclePrice
            | MCError::OracleStalePrice
            | MCError::OracleDecimalsUnsupported
            | MCError::OverOrUnderflow
            | MCError::UnhealthyOperation
            | MCError::PoolUtilizationRatioCapExceeded
            | MCError::NotEnoughPoolFunds
            | MCError::TooManyPositions
            | MCError::NonPositiveSharesAmount
    )
}

/// Five borrows from the USDC pool by each of three users (gold collateral, collateral and debt, nothing), over
/// reservations of nothing, half and all of the cash: the obligation step's outcome and the pool it read.
fn borrows(check: impl Fn(&Env, &Pool, Result<BorrowResult, MCError>)) {
    let fixture = TestMarketFixture::new();
    let TestMarketFixture {
        e,
        contract_client,
        contract_id,
        users,
        usdc_pool_address,
        gold_pool_address,
        ..
    } = &fixture;
    contract_client.deposit(
        &ObligationKey::new(users[1].clone()),
        usdc_pool_address,
        &(100 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    for user in [&users[0], &users[2]] {
        contract_client.add_collateral(
            &ObligationKey::new(user.clone()),
            gold_pool_address,
            &(20 * DEFAULT_DEPOSIT_AMOUNT),
            &None,
        );
    }
    contract_client.borrow(
        &ObligationKey::new(users[2].clone()),
        usdc_pool_address,
        &(2 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    let cash = contract_client.get_pool(usdc_pool_address).total_available;
    for reservation in [0, cash / 2, cash] {
        e.as_contract(contract_id, || {
            market::storage::set_flash_reserved(e, usdc_pool_address, reservation)
        });
        for user in [&users[0], &users[2], &users[3]] {
            for amount in [
                1,
                DEFAULT_DEPOSIT_AMOUNT,
                50 * DEFAULT_DEPOSIT_AMOUNT,
                95 * DEFAULT_DEPOSIT_AMOUNT,
                i128::MAX,
            ] {
                e.as_contract(contract_id, || {
                    let key = ObligationKey::new(user.clone());
                    let mut obligation = Obligation::try_get(e, &key).unwrap_or(Obligation::new(e));
                    let pool = Pool::try_get(e, usdc_pool_address).unwrap();
                    let mut prices = market::oracle::Prices::new(e);
                    let outcome = obligation.borrow(e, &mut prices, &pool, amount, &None);
                    check(e, &pool, outcome);
                });
            }
        }
    }
}

#[test]
fn prop_a_borrow_refuses_only_with_its_codes() {
    let refused = std::cell::Cell::new(0);
    borrows(|_, _, outcome| {
        if let Err(code) = outcome {
            assert!(is_borrow_refusal(&code), "a borrow refused with {code:?}");
            refused.set(refused.get() + 1);
        }
    });
    assert!(refused.get() > 0);

    // Past 38 oracle decimals a collateralized borrow's health limit refuses at its floor read.
    let fixture = TestMarketFixture::new();
    let key = ObligationKey::new(fixture.users[0].clone());
    let gold = &fixture.gold_pool_address;
    fixture.contract_client.add_collateral(&key, gold, &(20 * DEFAULT_DEPOSIT_AMOUNT), &None);
    set_oracle_decimals(&fixture, 39);
    let e = &fixture.e;
    e.as_contract(&fixture.contract_id, || {
        let mut obligation = Obligation::try_get(e, &key).unwrap();
        let pool = Pool::try_get(e, &fixture.usdc_pool_address).unwrap();
        let mut prices = market::oracle::Prices::new(e);
        let outcome = obligation.borrow(e, &mut prices, &pool, DEFAULT_DEPOSIT_AMOUNT, &None);
        let code = outcome.err().unwrap();
        assert_eq!(code, MCError::OracleDecimalsUnsupported);
        assert!(is_borrow_refusal(&code));
    });
}

#[test]
fn prop_a_borrow_takes_no_more_than_the_reducible_cash_and_the_headroom() {
    let lent = std::cell::Cell::new(0);
    borrows(|e, pool, outcome| {
        if let Ok(result) = outcome {
            let new_debt = result.borrower_new_debt;
            assert!(new_debt <= pool.reducible_available(e).unwrap());
            assert!(new_debt <= pool.compute_available_utilization_ratio_capped_borrow(e).unwrap());
            lent.set(lent.get() + 1);
        }
    });
    assert!(lent.get() > 0);
}

/// A one-unit deposit into a pool whose share rate accrual lifted above one: its refusal, and the pool before
/// and after it.
fn a_dust_deposit_on_a_live_pool() -> (Option<MCError>, Pool, Pool) {
    let TestMarketFixture {
        e, contract_client, users, usdc_pool_address, gold_pool_address, ..
    } = TestMarketFixture::new();
    let lender = ObligationKey::new(users[1].clone());
    contract_client.deposit(&lender, &usdc_pool_address, &(100 * DEFAULT_DEPOSIT_AMOUNT), &None);
    let borrower = ObligationKey::new(users[2].clone());
    contract_client.add_collateral(
        &borrower,
        &gold_pool_address,
        &(10 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    contract_client.borrow(&borrower, &usdc_pool_address, &(2 * DEFAULT_DEPOSIT_AMOUNT), &None);
    e.ledger().with_mut(|li| li.timestamp += 30 * 24 * 60 * 60);
    contract_client.refresh_pool(&usdc_pool_address);

    let before = contract_client.get_pool(&usdc_pool_address);
    let key = ObligationKey::new(users[0].clone());
    let refused = contract_client
        .try_deposit(&key, &usdc_pool_address, &1, &None)
        .err()
        .and_then(|error| error.ok());
    (refused, before, contract_client.get_pool(&usdc_pool_address))
}

#[test]
fn prop_a_deposit_buying_no_share_is_refused_with_its_code() {
    let (refused, _, _) = a_dust_deposit_on_a_live_pool();
    assert_eq!(refused, Some(MCError::NonPositiveSharesAmount));
}

#[test]
fn prop_a_deposit_refused_for_buying_no_share_writes_no_pool() {
    let (refused, before, after) = a_dust_deposit_on_a_live_pool();
    assert_eq!(refused, Some(MCError::NonPositiveSharesAmount));
    assert!(after == before, "a refused deposit wrote its pool");
}

/// A borrower with collateral in a funded market whose status is `status`: whether its borrow was refused for the
/// market.
fn a_borrow_refused_for_the_market(status: u32) -> bool {
    let TestMarketFixture { contract_client, users, usdc_pool_address, gold_pool_address, .. } =
        TestMarketFixture::new();
    let lender = ObligationKey::new(users[1].clone());
    contract_client.deposit(&lender, &usdc_pool_address, &(100 * DEFAULT_DEPOSIT_AMOUNT), &None);
    let key = ObligationKey::new(users[0].clone());
    contract_client.add_collateral(&key, &gold_pool_address, &(10 * DEFAULT_DEPOSIT_AMOUNT), &None);
    contract_client.update_market_status(&status);
    contract_client.try_borrow(&key, &usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None).err()
        == Some(Ok(MCError::BorrowForbiddenOnMarket))
}

#[test]
fn prop_borrowing_on_a_frozen_market_is_refused_for_it() {
    // 1 = BorrowFrozen.
    assert!(a_borrow_refused_for_the_market(1));
}

#[test]
fn prop_borrowing_on_an_active_market_is_not_refused_for_it() {
    assert!(!a_borrow_refused_for_the_market(0));
}

#[test]
fn prop_a_withdrawal_from_a_position_without_shares_is_refused_as_burning_none() {
    let TestMarketFixture { contract_client, users, gold_pool_address, .. } =
        TestMarketFixture::new();
    let poster = ObligationKey::new(users[0].clone());
    contract_client.add_collateral(&poster, &gold_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    for amount in [1i128, 1_000, DEFAULT_DEPOSIT_AMOUNT] {
        assert_eq!(
            contract_client.try_withdraw(&poster, &gold_pool_address, &amount, &None).err(),
            Some(Ok(MCError::NonPositiveSharesAmount))
        );
    }
}

#[test]
fn prop_a_withdrawal_burning_shares_is_never_refused_as_burning_none() {
    let TestMarketFixture { contract_client, users, usdc_pool_address, .. } =
        TestMarketFixture::new();
    let lender = ObligationKey::new(users[1].clone());
    contract_client.deposit(&lender, &usdc_pool_address, &(10 * DEFAULT_DEPOSIT_AMOUNT), &None);
    for amount in [1i128, 1_000, DEFAULT_DEPOSIT_AMOUNT] {
        assert_ne!(
            contract_client.try_withdraw(&lender, &usdc_pool_address, &amount, &None).err(),
            Some(Ok(MCError::NonPositiveSharesAmount))
        );
    }
}

/// Two pools agreeing on `key` and apart in debt shares, collateral, operation fees, open LTV and take rate.
fn twin_pools(e: &Env, key: impl Fn(&mut Pool)) -> (Pool, Pool) {
    let mut p = pool_shape(e, &Address::generate(e));
    let mut q = pool_shape(e, &Address::generate(e));
    (q.total_d_tokens, q.total_collateral, q.operation_fees_sum) = (7, 11, 13);
    q.config.health_config.open_ltv_bps = 1_234;
    q.config.fee_config.take_rate_bps = 999;
    key(&mut p);
    key(&mut q);
    (p, q)
}

#[test]
fn prop_a_floor_worth_of_shares_is_a_function_of_its_key() {
    let e = Env::default();
    for (shares, total, available, borrowed, fees) in
        [(1, 3, 10, 0, 0), (2, 7, 1_000, 500, 100), (5, 5, 9, 1, 3)]
    {
        let (mut p, q) = twin_pools(&e, |pool| {
            (pool.total_j_tokens, pool.total_available) = (total, available);
            (pool.total_borrowed, pool.take_rate_fees_sum) = (borrowed, fees);
        });
        // The same supply from other fields: more cash, more claim.
        (p.total_available, p.take_rate_fees_sum) = (available + 4, fees + 4);
        assert_eq!(p.total_supply(), q.total_supply());
        assert_eq!(
            p.compute_tokens_from_j_tokens_floor(&e, shares),
            q.compute_tokens_from_j_tokens_floor(&e, shares)
        );
    }
}

#[test]
fn prop_the_utilization_headroom_is_a_function_of_its_key() {
    let e = Env::default();
    for (available, borrowed, fees, limit) in
        [(1_000, 500, 0, 9_000), (10, 9, 1, 5_000), (1_000_000, 0, 0, 9_000)]
    {
        let (p, q) = twin_pools(&e, |pool| {
            (pool.total_available, pool.total_borrowed) = (available, borrowed);
            pool.take_rate_fees_sum = fees;
            pool.config.health_config.utilization_ratio_limit_bps = limit;
        });
        assert_eq!(
            p.compute_available_utilization_ratio_capped_borrow(&e),
            q.compute_available_utilization_ratio_capped_borrow(&e)
        );
    }
}

#[test]
fn prop_operation_fees_without_a_referrer_are_a_function_of_their_key() {
    let e = Env::default();
    let (p, mut q) = twin_pools(&e, |_| {});
    q.config.fee_config.deposit_fee_bps = 77;
    for (amount, fee_bps) in [(0i128, 30u32), (1_000, 0), (1_000, 30), (7, 10_000)] {
        let answer = |pool: &Pool| {
            market::obligation::compute_operation_fees(
                amount,
                fee_bps,
                &None,
                &pool.config.fee_config,
            )
            .map(|fees| (fees.fee_sum, fees.referrer_fee))
        };
        assert_eq!(answer(&p), answer(&q));
    }
}

/// `memo_fact_rules::share_issue_of_key`: the share issue's steps on its key alone.
fn share_issue_of_key(
    e: &Env,
    tokens: i128,
    total_j_tokens: i128,
    supply: Result<i128, MCError>,
) -> Result<(i128, i128), MCError> {
    use market::math_utils::MathUtils;
    use soroban_fixed_point_math::FixedPoint;
    let supply = supply?;
    let j_tokens = if tokens == 0 {
        0
    } else if total_j_tokens == 0 {
        tokens
    } else {
        total_j_tokens.fixed_div_floor(supply, tokens).map_over_or_underflow()?
    };
    let new_j_tokens = total_j_tokens.checked_add(j_tokens).map_over_or_underflow()?;
    let new_supply = supply.checked_add(tokens).map_over_or_underflow()?;
    let worth = Pool::compute_tokens_from_shares_floor(e, j_tokens, new_j_tokens, new_supply)?;
    Ok((j_tokens, worth))
}

/// A pool's share issue against its key's own answer, and against a pool with the same key from other fields.
fn assert_share_issue_of_its_key(e: &Env, p: &Pool, q: &Pool, tokens: i128) {
    let answer = p.compute_j_tokens_from_tokens_floor(e, tokens);
    assert_eq!(answer, share_issue_of_key(e, tokens, p.total_j_tokens, p.total_supply()));
    assert_eq!(answer, q.compute_j_tokens_from_tokens_floor(e, tokens));
}

#[test]
fn prop_a_share_issue_is_a_function_of_its_key() {
    let e = Env::default();
    for (tokens, total, available, borrowed) in [(1, 3, 10, 0), (100, 7, 1_000, 500), (5, 0, 0, 0)]
    {
        let (mut p, q) = twin_pools(&e, |pool| {
            (pool.total_j_tokens, pool.total_available) = (total, available);
            pool.total_borrowed = borrowed;
        });
        (p.total_available, p.take_rate_fees_sum) = (available + 4, 4);
        assert_eq!(p.total_supply(), q.total_supply());
        assert_share_issue_of_its_key(&e, &p, &q, tokens);
    }
}

/// `prop_a_share_issue_is_a_function_of_its_key` on the keys of one part, as `memo_fact_rules` sorts them:
/// 0 issues no share or refuses, 1 asks a nonzero amount of a pool without shares, 2 issues shares to one with.
fn share_issue_parts(part: u8) {
    let e = Env::default();
    let mut checked = 0;
    for (tokens, total, available, borrowed) in
        [(0, 3, 10, 0), (1, 3, 10, 0), (100, 7, 1_000, 500), (5, 0, 0, 0), (1, 1_000, 10, 0)]
    {
        let (mut p, q) = twin_pools(&e, |pool| {
            (pool.total_j_tokens, pool.total_available) = (total, available);
            pool.total_borrowed = borrowed;
        });
        (p.total_available, p.take_rate_fees_sum) = (available + 4, 4);
        let kind = match share_issue_of_key(&e, tokens, total, q.total_supply()) {
            Ok((shares, _)) if shares != 0 && total == 0 => 1,
            Ok((shares, _)) if shares != 0 => 2,
            _ => 0,
        };
        let takes = if part == 1 { tokens != 0 && total == 0 } else { kind == part };
        if !takes {
            continue;
        }
        assert_share_issue_of_its_key(&e, &p, &q, tokens);
        checked += 1;
    }
    assert!(checked > 0, "no key fell in part {part}");
}

#[test]
fn prop_a_share_issue_of_nothing_is_a_function_of_its_key() {
    share_issue_parts(0);
}

#[test]
fn prop_a_first_share_issue_is_a_function_of_its_key() {
    share_issue_parts(1);
}

#[test]
fn prop_a_quotient_share_issue_is_a_function_of_its_key() {
    share_issue_parts(2);
}

/// **A health limit asked twice on one price map answers alike.** Asked of a one-deposit lender and
/// an empty obligation against each pool, at a minimum collateral value of zero.
#[test]
fn prop_an_answered_health_limit_asked_again_answers_alike() {
    let TestMarketFixture {
        e,
        contract_client,
        contract_id,
        users,
        oracle_client,
        gold_pool_address,
        usdc_pool_address,
        btc_pool_address,
        ..
    } = TestMarketFixture::new();
    // Prices apart, so a price read again at another value moves the limit.
    make_oracle_prices_different(&e, &oracle_client);
    let key = ObligationKey::new(users[0].clone());
    contract_client.deposit(&key, &gold_pool_address, &(20 * DEFAULT_DEPOSIT_AMOUNT), &None);
    let mut in_the_arithmetic = 0;
    e.as_contract(&contract_id, || {
        market::storage::set_min_collateral_value_cents(&e, 0);
        let lender = Obligation::try_get(&e, &key).unwrap();
        assert!(lender.borrows.is_empty() && lender.deposits.len() == 1);
        for obligation in [lender, Obligation::new(&e)] {
            for pool_address in [&usdc_pool_address, &btc_pool_address, &gold_pool_address] {
                let pool = Pool::try_get(&e, pool_address).unwrap();
                let mut prices = market::oracle::Prices::new(&e);
                let first =
                    obligation.compute_max_healthy_debt_added_amount(&e, &mut prices, &pool);
                let again =
                    obligation.compute_max_healthy_debt_added_amount(&e, &mut prices, &pool);
                assert_eq!(again, first, "asked again of {pool_address:?}");
                in_the_arithmetic += first.is_ok_and(|limit| 0 < limit && limit < i128::MAX) as u32;
            }
        }
    });
    assert!(in_the_arithmetic > 1, "no limit reached its arithmetic, so no price was read again");
}

const ISSUE_BOUND: i128 = i64::MAX as i128;

fn issue_premise(tokens: i128, total_shares: i128, supply: i128) -> bool {
    0 < tokens
        && tokens <= ISSUE_BOUND
        && 0 < total_shares
        && total_shares <= ISSUE_BOUND
        && (0..=2 * ISSUE_BOUND).contains(&supply)
}

/// Share issues across share totals, supplies and amounts, the premise's corners and past them, each with the
/// pool's share total, its supply and the amount; the outcome is `None` where the original traps.
fn share_issues(check: impl Fn(i128, i128, i128, Option<Result<(i128, i128), MCError>>)) {
    let e = Env::default();
    let address = Address::generate(&e);
    for total in [-1, 0, 1, 3, 1_000, ISSUE_BOUND, i128::MAX - 1] {
        for (available, borrowed, take) in [
            (0, 0, 0),
            (1, 0, 0),
            (7, 3, 4),
            (1_000, 500, 0),
            (ISSUE_BOUND, 0, 0),
            (ISSUE_BOUND, ISSUE_BOUND, 0),
            (i128::MAX / 2, 0, 0),
        ] {
            let pool = Pool {
                total_j_tokens: total,
                total_available: available,
                total_borrowed: borrowed,
                take_rate_fees_sum: take,
                ..pool_shape(&e, &address)
            };
            let supply = pool.total_supply().unwrap();
            for tokens in [-1, 0, 1, 2, 999, 10_000_000, ISSUE_BOUND, i128::MAX] {
                let issued = answer(|| pool.compute_j_tokens_from_tokens_floor(&e, tokens));
                check(total, supply, tokens, issued);
            }
        }
    }
}

#[test]
fn prop_a_share_issue_refuses_only_by_overflow_or_an_internal_error() {
    let refused = std::cell::Cell::new(0);
    share_issues(|_, _, _, issued| {
        if let Some(outcome) = issued {
            assert!(matches!(
                outcome,
                Ok(_) | Err(MCError::OverOrUnderflow) | Err(MCError::InternalError)
            ));
            refused.set(refused.get() + outcome.is_err() as u32);
        }
    });
    assert!(refused.get() > 0, "no issue was refused, so no refusal code was read");
}

#[test]
fn prop_a_share_issue_buys_no_more_shares_than_its_amount_pays_for() {
    let bought = std::cell::Cell::new(0);
    share_issues(|total, supply, tokens, issued| {
        if let (true, Some(Ok((shares, _)))) = (issue_premise(tokens, total, supply), issued) {
            assert!(shares.checked_mul(supply).is_some_and(|cost| cost <= tokens * total));
            bought.set(bought.get() + 1);
        }
    });
    assert!(bought.get() > 20);
}

/// `recorded_within_the_amount` on the issues inside the premise whose credit's product fits an `i128` if `fits`,
/// or else on the others; how many it checked.
fn records_at_most_its_amount(fits: bool) -> u32 {
    let checked = std::cell::Cell::new(0);
    share_issues(|total, supply, tokens, issued| {
        let (true, Some(Ok((shares, recorded)))) = (issue_premise(tokens, total, supply), issued)
        else {
            return;
        };
        if shares.checked_mul(supply + tokens).is_some() == fits {
            assert!((0..=tokens).contains(&recorded), "{tokens} into {total}/{supply}");
            checked.set(checked.get() + 1);
        }
    });
    checked.get()
}

#[test]
fn prop_a_share_issue_records_at_most_its_amount_where_the_product_fits() {
    assert!(records_at_most_its_amount(true) > 20);
}

#[test]
fn prop_a_share_issues_shares_are_worth_at_most_its_amount_at_the_totals_it_leaves_where_the_product_fits()
 {
    let checked = std::cell::Cell::new(0);
    share_issues(|total, supply, tokens, issued| {
        let (true, Some(Ok((shares, _)))) = (issue_premise(tokens, total, supply), issued) else {
            return;
        };
        if let Some(credited) = shares.checked_mul(supply + tokens) {
            let paid = tokens.checked_mul(total + shares);
            assert!(paid.is_none_or(|paid| credited <= paid), "{tokens} into {total}/{supply}");
            checked.set(checked.get() + 1);
        }
    });
    assert!(checked.get() > 20);
}

#[test]
fn prop_a_share_issue_records_at_most_its_amount_past_the_product_bound() {
    assert!(records_at_most_its_amount(false) > 0, "no credit took the 256-bit path");
}
