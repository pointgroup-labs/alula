//! Native twins of the bad-debt cover rules (`bad_debt_rules.rs`), driven through the permissionless issue
//! and claim entry points, and a run of one `modular_liquidation_rules.rs` rule.
#![cfg(test)]

use market::{
    constants::SECONDS_IN_YEAR,
    error::MCError,
    obligation::{BorrowPosition, Obligation, ObligationKey},
    pool::Pool,
};
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::{Address, map as smap, testutils::Ledger as _};

use crate::{
    DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture, compute_user_obligation_collateral_value,
    compute_user_obligation_debt_value, get_obligation_d_tokens_as_tokens,
};

fn debt_of(f: &TestMarketFixture, user: &Address) -> i128 {
    get_obligation_d_tokens_as_tokens(&f.e, &f.contract_client, user, &f.usdc_pool_address).unwrap()
}

fn debt_shares_of(f: &TestMarketFixture, user: &Address) -> i128 {
    let obligation = f.contract_client.get_user_obligation(&ObligationKey::new(user.clone()));
    obligation.borrows.get(f.usdc_pool_address.clone()).map_or(0, |b| b.d_tokens)
}

/// Drives a borrower down to bad debt on the USDC pool. The controlled fund answers only `Recorded`,
/// so this is the two-step issue-then-claim path, never the immediate one.
fn bad_debt_recorded() -> (TestMarketFixture<'static>, ObligationKey, ObligationKey) {
    let f = TestMarketFixture::new();
    let borrower = ObligationKey::new(f.users[0].clone());
    let lender = ObligationKey::new(f.users[1].clone());
    let liquidator = f.users[2].clone();

    f.contract_client.set_take_rate_fees_beneficiaries(
        &f.usdc_pool_address,
        &smap![&f.e, (f.insurance_fund.clone(), 10_000)],
    );
    f.contract_client.add_collateral(
        &borrower,
        &f.gold_pool_address,
        &DEFAULT_DEPOSIT_AMOUNT,
        &None,
    );
    f.contract_client.deposit(&lender, &f.usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    f.contract_client.borrow(&borrower, &f.usdc_pool_address, &i128::MAX, &None);

    f.e.ledger().with_mut(|li| li.timestamp += 5 * SECONDS_IN_YEAR);
    f.contract_client.refresh_pool(&f.usdc_pool_address);
    f.contract_client.distribute_all_pools_fees();

    let debt = debt_of(&f, &f.users[0]);
    f.contract_client.liquidate(
        &liquidator,
        &borrower,
        &f.usdc_pool_address,
        &f.gold_pool_address,
        &debt.fixed_mul_ceil(90, 100).unwrap(),
        &DEFAULT_DEPOSIT_AMOUNT,
    );

    (f, borrower, lender)
}

/// Two borrowers left with bad debt in the same pool, each with a request recorded and approved.
/// Settling one reprices the debt shares, so the second write-off need not equal what was approved.
fn two_open_requests() -> (TestMarketFixture<'static>, ObligationKey, ObligationKey, i128, i128) {
    let f = TestMarketFixture::new();
    let first = ObligationKey::new(f.users[0].clone());
    let second = ObligationKey::new(f.users[1].clone());
    let lender = ObligationKey::new(f.users[2].clone());
    let liquidator = f.users[3].clone();

    f.contract_client.set_take_rate_fees_beneficiaries(
        &f.usdc_pool_address,
        &smap![&f.e, (f.insurance_fund.clone(), 10_000)],
    );
    f.contract_client.add_collateral(
        &first,
        &f.gold_pool_address,
        &(10 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    f.contract_client.add_collateral(&second, &f.gold_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    f.contract_client.deposit(&lender, &f.usdc_pool_address, &(20 * DEFAULT_DEPOSIT_AMOUNT), &None);
    f.contract_client.borrow(&first, &f.usdc_pool_address, &i128::MAX, &None);
    f.contract_client.borrow(&second, &f.usdc_pool_address, &i128::MAX, &None);

    f.e.ledger().with_mut(|li| li.timestamp += 15 * SECONDS_IN_YEAR);
    f.contract_client.refresh_pool(&f.usdc_pool_address);
    f.contract_client.distribute_pool_fees(&f.usdc_pool_address);

    for (key, user, collateral) in [
        (&second, f.users[1].clone(), DEFAULT_DEPOSIT_AMOUNT),
        (&first, f.users[0].clone(), 10 * DEFAULT_DEPOSIT_AMOUNT),
    ] {
        let debt = debt_of(&f, &user);
        f.contract_client.liquidate(
            &liquidator,
            key,
            &f.usdc_pool_address,
            &f.gold_pool_address,
            &debt.fixed_mul_ceil(98, 100).unwrap(),
            &collateral,
        );
    }

    let approved_second = debt_of(&f, &f.users[1]);
    f.contract_client.issue_cover_bad_debt(&second);
    let approved_first = debt_of(&f, &f.users[0]);
    f.contract_client.issue_cover_bad_debt(&first);

    f.controlled_insurance_fund_client.mark_ready(&0, &approved_second);
    f.controlled_insurance_fund_client.mark_ready(&1, &approved_first);

    (f, first, second, approved_first, approved_second)
}

#[test]
fn prop_each_bad_debt_cover_gate_reads_its_own_map() {
    let (f, borrower, lender) = bad_debt_recorded();

    assert!(
        f.contract_client.get_user_obligation(&lender).borrows.is_empty(),
        "the lender held a debt, so the borrow gate proves nothing"
    );
    assert_eq!(
        f.contract_client.try_issue_cover_bad_debt(&lender),
        Err(Ok(MCError::BadDebtCoverageCriterionIsNotMet)),
        "an obligation with no debt was not refused by the borrow gate"
    );

    f.contract_client.issue_cover_bad_debt(&borrower);
    assert!(
        !f.contract_client.get_user_obligation(&borrower).insurance_fund_requests_ids.is_empty(),
        "no request was recorded, so the request gate proves nothing"
    );
    assert_eq!(
        f.contract_client.try_issue_cover_bad_debt(&borrower),
        Err(Ok(MCError::ObligationContainsOpenCoverBadDebtRequests)),
        "a second cover was allowed while a request was still open"
    );
    assert_eq!(
        f.contract_client.try_repay(&borrower, &f.usdc_pool_address, &100, &None),
        Err(Ok(MCError::ObligationContainsOpenCoverBadDebtRequests))
    );
}

#[test]
fn prop_a_cover_is_refused_on_an_obligation_with_no_borrow() {
    let (f, _borrower, lender) = bad_debt_recorded();

    let before =
        f.contract_client.get_user_obligation(&lender).deposits.get(f.usdc_pool_address.clone());
    let before = before.unwrap();
    assert!(before.j_tokens > 0, "the lender held nothing, so the bound proves nothing");

    assert_eq!(
        f.contract_client.try_issue_cover_bad_debt(&lender),
        Err(Ok(MCError::BadDebtCoverageCriterionIsNotMet))
    );

    let after = f
        .contract_client
        .get_user_obligation(&lender)
        .deposits
        .get(f.usdc_pool_address.clone())
        .unwrap();
    assert_eq!(after.j_tokens, before.j_tokens, "a refused cover burned a lender's shares");
    assert_eq!(after.collateral, before.collateral);
}

#[test]
fn prop_a_stranger_cannot_cover_a_position_that_still_holds_collateral() {
    // Plain collateral, supply shares, and both in two pools: the criterion values each kind.
    for case in ["plain", "shares", "both"] {
        let f = TestMarketFixture::new();
        let borrower = ObligationKey::new(f.users[0].clone());
        let lender = ObligationKey::new(f.users[1].clone());

        if case != "shares" {
            f.contract_client.add_collateral(
                &borrower,
                &f.gold_pool_address,
                &DEFAULT_DEPOSIT_AMOUNT,
                &None,
            );
        }
        if case != "plain" {
            let pool = if case == "both" { &f.btc_pool_address } else { &f.gold_pool_address };
            f.contract_client.deposit(&borrower, pool, &DEFAULT_DEPOSIT_AMOUNT, &None);
        }
        f.contract_client.deposit(&lender, &f.usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
        f.contract_client.borrow(
            &borrower,
            &f.usdc_pool_address,
            &(DEFAULT_DEPOSIT_AMOUNT / 4),
            &None,
        );
        // Underwater yet holding collateral, so only the collateral criterion refuses.
        // Feed order is [GOLD, BTC, USDC].
        f.oracle_client.set_price_stable(&soroban_sdk::vec![
            &f.e,
            1_00000000000000 / 10,
            1_00000000000000 / 10,
            1_00000000000000
        ]);

        let value = compute_user_obligation_collateral_value(&f.e, &f.contract_client, &f.users[0]);
        let debt = compute_user_obligation_debt_value(&f.e, &f.contract_client, &f.users[0]);
        assert!(value > 0, "the {case} position carried no value, so the refusal proves nothing");
        assert!(
            value < debt,
            "the {case} position covered its debt, so the insolvency criterion refuses it anyway"
        );
        let before = f.contract_client.get_user_obligation(&borrower);

        assert_eq!(
            f.contract_client.try_issue_cover_bad_debt(&borrower),
            Err(Ok(MCError::BadDebtCoverageCriterionIsNotMet)),
            "a stranger closed out a {case} position that still held collateral"
        );

        let after = f.contract_client.get_user_obligation(&borrower);
        assert_eq!(after.deposits, before.deposits, "a refused cover moved the collateral");
        assert_eq!(after.borrows, before.borrows, "a refused cover moved the debt");

        crate::certora_props_cover_and_pricing::set_oracle_decimals(&f, 39);
        assert_eq!(
            f.contract_client.try_issue_cover_bad_debt(&borrower),
            Err(Ok(MCError::OracleDecimalsUnsupported)),
            "past 38 oracle decimals the {case} position's floor read did not refuse first"
        );
    }
}

#[test]
fn prop_a_settled_cover_never_credits_more_than_the_debt() {
    let (f, first, second, approved_first, approved_second) = two_open_requests();
    let mut strictly_capped = 0;

    for (key, user, approved) in [
        (&second, f.users[1].clone(), approved_second),
        (&first, f.users[0].clone(), approved_first),
    ] {
        let debt = debt_of(&f, &user);
        let available_before = f.contract_client.get_pool(&f.usdc_pool_address).total_available;
        let balance_before = f.usdc_token_client.balance(&f.contract_id);

        f.contract_client.claim_cover_bad_debt_results(key);

        let credited =
            f.contract_client.get_pool(&f.usdc_pool_address).total_available - available_before;
        let received = f.usdc_token_client.balance(&f.contract_id) - balance_before;

        assert_eq!(received, approved, "the fund did not send what it approved");
        assert!(credited >= 0, "a settlement debited the pool by {credited}");
        assert!(credited <= debt, "a settlement credited {credited} against a debt of {debt}");
        assert!(credited <= received, "a settlement credited more than it received");
        if credited < received {
            strictly_capped += 1;
        }
    }

    assert!(strictly_capped > 0, "the cap never bound, so the bound proves nothing");

    // The trust assumption's edge: a fund approving nothing writes the debt off and credits nothing.
    let (f, borrower, _) = bad_debt_recorded();
    f.contract_client.issue_cover_bad_debt(&borrower);
    f.controlled_insurance_fund_client.mark_ready(&0, &0);
    let before = f.contract_client.get_pool(&f.usdc_pool_address);
    f.contract_client.claim_cover_bad_debt_results(&borrower);
    let after = f.contract_client.get_pool(&f.usdc_pool_address);
    assert_eq!(after.total_available, before.total_available, "a zero approval credited the pool");
    assert!(after.total_borrowed < before.total_borrowed, "a zero approval wrote nothing off");
}

#[test]
fn prop_a_settlement_never_raises_the_pool_debt() {
    let (f, first, second, _, _) = two_open_requests();
    let mut fell = 0;

    for (key, user) in [(&second, f.users[1].clone()), (&first, f.users[0].clone())] {
        let before = f.contract_client.get_pool(&f.usdc_pool_address);
        let (debt, shares) = (debt_of(&f, &user), debt_shares_of(&f, &user));
        f.contract_client.claim_cover_bad_debt_results(key);
        let after = f.contract_client.get_pool(&f.usdc_pool_address);

        assert_eq!(after.total_borrowed, before.total_borrowed - debt, "not the borrower's debt");
        assert_eq!(
            after.total_d_tokens,
            before.total_d_tokens - shares,
            "not the borrower's shares"
        );
        assert_eq!(
            after.total_j_tokens, before.total_j_tokens,
            "a settlement moved the supply shares"
        );
        if after.total_borrowed < before.total_borrowed {
            fell += 1;
        }
    }

    assert_eq!(fell, 2, "no debt was written off, so the bound proves nothing");
}

#[test]
fn prop_the_bad_debt_lock_clears_exactly_when_the_last_request_is_settled() {
    let (f, first, second, _, _) = two_open_requests();
    let locked = f.contract_client.get_pool(&f.usdc_pool_address);
    assert_eq!(locked.bad_debt_request_count, 2, "the pool held no requests to settle");
    assert!(locked.bad_debt_lock_d > 0, "the pool was never locked, so the bound proves nothing");

    f.contract_client.claim_cover_bad_debt_results(&second);
    let midway = f.contract_client.get_pool(&f.usdc_pool_address);
    assert_eq!(midway.bad_debt_request_count, 1);
    assert_eq!(
        midway.bad_debt_lock_d, locked.bad_debt_lock_d,
        "the lock lifted with a request still open"
    );

    f.contract_client.claim_cover_bad_debt_results(&first);
    let cleared = f.contract_client.get_pool(&f.usdc_pool_address);
    assert_eq!(cleared.bad_debt_request_count, 0);
    assert_eq!(cleared.bad_debt_lock_d, 0, "the lock survived the last settlement");
}

/// Whether `key`'s request on the USDC pool is gone, the obligation with it or not.
fn request_settled(f: &TestMarketFixture, key: &ObligationKey) -> bool {
    match f.contract_client.try_get_user_obligation(key) {
        Ok(Ok(obligation)) => obligation
            .insurance_fund_requests_ids
            .keys()
            .iter()
            .all(|(pool, _)| pool != f.usdc_pool_address),
        _ => true,
    }
}

/// A borrower whose recorded request the fund still holds as pending, well inside its deadline.
fn a_pending_request() -> (TestMarketFixture<'static>, ObligationKey) {
    let (f, borrower, _) = bad_debt_recorded();
    f.contract_client.issue_cover_bad_debt(&borrower);
    assert!(!request_settled(&f, &borrower), "no request was recorded");
    (f, borrower)
}

#[test]
fn prop_a_settled_cover_never_credits_more_than_the_debt_when_its_request_settles() {
    let (f, first, second, _, _) = two_open_requests();
    for (key, user) in [(&second, f.users[1].clone()), (&first, f.users[0].clone())] {
        let debt = debt_of(&f, &user);
        let available_before = f.contract_client.get_pool(&f.usdc_pool_address).total_available;
        f.contract_client.claim_cover_bad_debt_results(key);
        assert!(request_settled(&f, key), "the approved request stayed open");
        let credited =
            f.contract_client.get_pool(&f.usdc_pool_address).total_available - available_before;
        assert!(0 <= credited && credited <= debt, "credited {credited} against {debt}");
    }
}

#[test]
fn prop_a_settled_cover_never_credits_more_than_the_debt_when_its_request_stays_open() {
    let (f, borrower) = a_pending_request();
    let available_before = f.contract_client.get_pool(&f.usdc_pool_address).total_available;
    f.contract_client.claim_cover_bad_debt_results(&borrower);
    assert!(!request_settled(&f, &borrower), "a pending request was settled");
    let credited =
        f.contract_client.get_pool(&f.usdc_pool_address).total_available - available_before;
    assert_eq!(credited, 0, "a pass that settled nothing credited the pool");
}

#[test]
fn prop_a_settlement_never_raises_the_pool_debt_when_its_request_settles() {
    let (f, first, second, _, _) = two_open_requests();
    for (key, user) in [(&second, f.users[1].clone()), (&first, f.users[0].clone())] {
        let before = f.contract_client.get_pool(&f.usdc_pool_address);
        let (debt, shares) = (debt_of(&f, &user), debt_shares_of(&f, &user));
        f.contract_client.claim_cover_bad_debt_results(key);
        assert!(request_settled(&f, key), "the approved request stayed open");
        let after = f.contract_client.get_pool(&f.usdc_pool_address);
        assert_eq!(after.total_borrowed, before.total_borrowed - debt);
        assert_eq!(after.total_d_tokens, before.total_d_tokens - shares);
        assert_eq!(after.total_j_tokens, before.total_j_tokens);
    }
}

/// **A settlement writes off the position's debt shares and their ceiling worth**
/// (`a_settlement_never_raises_the_pool_debt_when_its_request_settles_over_modular`) at 533 304 308 010 107 460
/// borrowed over 4 620 856 729 383 210 087 shares, for a position of 2^54 shares.
#[test]
fn test_a_settlement_at_wide_totals_writes_off_the_positions_shares() {
    let (f, borrower) = a_pending_request();
    let pool_address = f.usdc_pool_address.clone();
    let (total_borrowed, total_d_tokens, d_tokens) =
        (533_304_308_010_107_460_i128, 4_620_856_729_383_210_087_i128, 1_i128 << 54);
    f.e.as_contract(&f.contract_id, || {
        let mut pool = Pool::try_get(&f.e, &pool_address).unwrap();
        pool.total_borrowed = total_borrowed;
        pool.total_d_tokens = total_d_tokens;
        pool.total_j_tokens = i64::MAX as i128;
        pool.set(&f.e);

        let held = Obligation::try_get(&f.e, &borrower).unwrap();
        let mut obligation = Obligation::new(&f.e);
        obligation
            .borrows
            .set(pool_address.clone(), BorrowPosition { d_tokens, ..Default::default() });
        obligation.insurance_fund_requests_ids = held.insurance_fund_requests_ids;
        obligation.positions_count = 1;
        obligation.set(&f.e, &borrower);
    });
    f.controlled_insurance_fund_client.mark_ready(&0, &0);

    let before = f.contract_client.get_pool(&pool_address);
    assert_eq!((before.total_borrowed, before.total_d_tokens), (total_borrowed, total_d_tokens));
    f.contract_client.claim_cover_bad_debt_results(&borrower);
    assert!(request_settled(&f, &borrower), "the approved request stayed open");
    let after = f.contract_client.get_pool(&pool_address);

    // ceil(2^54 · 533304308010107460 / 4620856729383210087), computed outside the contract's math.
    let debt = 2_079_085_523_302_940;
    assert_eq!(after.total_d_tokens, total_d_tokens - d_tokens, "not the position's shares");
    assert_eq!(after.total_borrowed, total_borrowed - debt, "not the position's debt");
    assert_eq!(after.total_j_tokens, before.total_j_tokens);
}

#[test]
fn prop_a_settlement_never_raises_the_pool_debt_when_its_request_stays_open() {
    let (f, borrower) = a_pending_request();
    let before = f.contract_client.get_pool(&f.usdc_pool_address);
    f.contract_client.claim_cover_bad_debt_results(&borrower);
    assert!(!request_settled(&f, &borrower), "a pending request was settled");
    let after = f.contract_client.get_pool(&f.usdc_pool_address);
    assert_eq!(after.total_borrowed, before.total_borrowed, "an open request moved the debt");
    assert_eq!(after.total_d_tokens, before.total_d_tokens, "an open request moved the shares");
    assert_eq!(after.total_j_tokens, before.total_j_tokens);
}

#[test]
fn prop_the_bad_debt_lock_clears_exactly_when_the_last_request_is_settled_when_it_settles() {
    let (f, first, second, _, _) = two_open_requests();
    let locked = f.contract_client.get_pool(&f.usdc_pool_address);
    for (key, left) in [(&second, 1), (&first, 0)] {
        f.contract_client.claim_cover_bad_debt_results(key);
        assert!(request_settled(&f, key), "the approved request stayed open");
        let after = f.contract_client.get_pool(&f.usdc_pool_address);
        assert_eq!(after.bad_debt_request_count, left);
        assert_eq!(after.bad_debt_lock_d == 0, left == 0);
        if left > 0 {
            assert_eq!(after.bad_debt_lock_d, locked.bad_debt_lock_d);
        }
    }
}

#[test]
fn prop_the_bad_debt_lock_clears_exactly_when_the_last_request_is_settled_when_it_stays_open() {
    let (f, borrower) = a_pending_request();
    let before = f.contract_client.get_pool(&f.usdc_pool_address);
    assert!(before.bad_debt_request_count >= 1 && before.bad_debt_lock_d > 0);
    f.contract_client.claim_cover_bad_debt_results(&borrower);
    assert!(!request_settled(&f, &borrower), "a pending request was settled");
    let after = f.contract_client.get_pool(&f.usdc_pool_address);
    assert_eq!(after.bad_debt_request_count, before.bad_debt_request_count);
    assert_eq!(
        after.bad_debt_lock_d, before.bad_debt_lock_d,
        "the lock moved under an open request"
    );
}
