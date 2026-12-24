//! Native twins of the bad-debt cover issuance rules (`bad_debt_rules.rs`) and of the take-rate
//! share, status-word and `apply_pool_set` rules (`view_rules.rs`, `admin_gate_rules.rs`).
#![cfg(test)]

use market::{
    constants::{
        POOL_STATUS_ADD_COLLATERAL_ENABLED, POOL_STATUS_BORROW_ENABLED,
        POOL_STATUS_DEPOSIT_ENABLED, POOL_STATUS_FLASH_LOAN_ENABLED, SECONDS_IN_YEAR,
    },
    contract::{Market as _, MarketContract},
    error::MCError,
    obligation::{DepositPosition, Obligation, ObligationKey},
    pool::{Pool, PoolConfig, PoolFeeConfig, PoolStatus},
    processors::process_issue_cover_bad_debt,
};
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::{
    Address, InvokeError, Map, map,
    testutils::{Address as _, Ledger as _},
};

use crate::{DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture, get_obligation_d_tokens_as_tokens};

/// Drives a borrower to bad debt and liquidates all its collateral, so `issue_cover_bad_debt` passes its
/// borrow and collateral criteria.
fn ready_to_cover() -> (TestMarketFixture<'static>, ObligationKey) {
    let f = TestMarketFixture::new();
    let borrower = ObligationKey::new(f.users[0].clone());
    let lender = ObligationKey::new(f.users[1].clone());
    let liquidator = f.users[2].clone();

    f.contract_client.set_take_rate_fees_beneficiaries(
        &f.usdc_pool_address,
        &map![&f.e, (f.insurance_fund.clone(), 10_000u32)],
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

    let debt = get_obligation_d_tokens_as_tokens(
        &f.e,
        &f.contract_client,
        &f.users[0],
        &f.usdc_pool_address,
    )
    .unwrap();
    f.contract_client.liquidate(
        &liquidator,
        &borrower,
        &f.usdc_pool_address,
        &f.gold_pool_address,
        &debt.fixed_mul_ceil(90, 100).unwrap(),
        &DEFAULT_DEPOSIT_AMOUNT,
    );

    (f, borrower)
}

/// **A debt-free obligation is refused `BadDebtCoverageCriterionIsNotMet` with or without an open request**,
/// its request map unchanged. The entry points cannot reach a cover request against a debt-free obligation,
/// so the test builds one inside the contract.
#[test]
fn prop_a_cover_refused_for_a_missing_borrow_never_names_the_open_request() {
    let (f, _) = ready_to_cover();
    f.e.cost_estimate().budget().reset_unlimited();

    f.e.as_contract(&f.contract_id, || {
        for filed in [0u32, 1] {
            let key = ObligationKey::new(Address::generate(&f.e));
            let mut obligation = Obligation::new(&f.e);
            if filed == 1 {
                obligation
                    .insurance_fund_requests_ids
                    .set((f.usdc_pool_address.clone(), 7u64), 42u64);
            }
            obligation.set(&f.e, &key);
            assert_eq!(
                Obligation::try_get(&f.e, &key).unwrap().insurance_fund_requests_ids.len(),
                filed,
                "the request map was not what the case under test needs"
            );
            assert!(
                Obligation::try_get(&f.e, &key).unwrap().borrows.is_empty(),
                "the obligation held a debt, so the borrow criterion proves nothing"
            );

            assert_eq!(
                process_issue_cover_bad_debt(&f.e, key.clone()),
                Err(MCError::BadDebtCoverageCriterionIsNotMet),
                "an obligation with no debt was refused on the wrong criterion"
            );
            assert_eq!(
                Obligation::try_get(&f.e, &key).unwrap().insurance_fund_requests_ids.len(),
                filed,
                "a refused cover rewrote the request map"
            );
        }
    });
}

/// **On the `ready_to_cover` borrower, the open-request criterion refuses exactly when a request stands**:
/// the empty map passes, and the request that pass files refuses the next cover, unless past 38 oracle decimals
/// the floor's refusal comes first.
#[test]
fn prop_the_open_request_gate_answers_only_for_the_request_map() {
    let (f, borrower) = ready_to_cover();

    assert!(
        f.contract_client.get_user_obligation(&borrower).insurance_fund_requests_ids.is_empty(),
        "a request already stood, so the empty half proves nothing"
    );
    assert_eq!(
        f.contract_client.try_issue_cover_bad_debt(&borrower),
        Ok(Ok(())),
        "the criterion refused an obligation whose request map was empty"
    );

    assert_eq!(
        f.contract_client.get_user_obligation(&borrower).insurance_fund_requests_ids.len(),
        1,
        "no request was filed, so the non-empty half proves nothing"
    );
    assert_eq!(
        f.contract_client.try_issue_cover_bad_debt(&borrower),
        Err(Ok(MCError::ObligationContainsOpenCoverBadDebtRequests)),
        "a second cover was allowed while a request was still open"
    );

    crate::certora_props_cover_and_pricing::set_oracle_decimals(&f, 39);
    assert_eq!(
        f.contract_client.try_issue_cover_bad_debt(&borrower),
        Err(Ok(MCError::OracleDecimalsUnsupported))
    );
}

#[test]
fn prop_the_open_request_gate_passes_a_borrower_without_a_request() {
    let (f, borrower) = ready_to_cover();
    assert!(
        f.contract_client.get_user_obligation(&borrower).insurance_fund_requests_ids.is_empty()
    );
    assert_ne!(
        f.contract_client.try_issue_cover_bad_debt(&borrower),
        Err(Ok(MCError::ObligationContainsOpenCoverBadDebtRequests)),
        "the criterion refused an obligation whose request map was empty"
    );
}

#[test]
fn prop_the_open_request_gate_refuses_a_borrower_with_a_request() {
    let (f, borrower) = ready_to_cover();
    assert_eq!(f.contract_client.try_issue_cover_bad_debt(&borrower), Ok(Ok(())));
    assert_eq!(
        f.contract_client.get_user_obligation(&borrower).insurance_fund_requests_ids.len(),
        1
    );
    assert_eq!(
        f.contract_client.try_issue_cover_bad_debt(&borrower),
        Err(Ok(MCError::ObligationContainsOpenCoverBadDebtRequests)),
        "a second cover was allowed while a request was still open"
    );
}

/// **Issuing a cover writes off nothing**: the pool's borrowed, debt-share, cash, supply-share and
/// collateral totals and the borrower's debt shares stay; the pool counts one request and locks until now
/// plus the lock duration, the deadline of the one claim filed.
#[test]
fn prop_a_recorded_cover_writes_off_nothing_and_only_shuts_the_pool() {
    // The fund numbers requests from 0; one unrelated request first puts the borrower's at id 1.
    for prior_requests in [0, 1] {
        let (f, borrower) = ready_to_cover();
        for _ in 0..prior_requests {
            f.insurance_fund_client.request_coverage(&f.usdc_token_address, &1);
        }
        let before = f.contract_client.get_pool(&f.usdc_pool_address);
        let debt_before = f
            .contract_client
            .get_user_obligation(&borrower)
            .borrows
            .get(f.usdc_pool_address.clone());
        let debt_before = debt_before.expect("the borrower held no debt to cover").d_tokens;
        assert!(
            before.total_borrowed > 0 && before.total_d_tokens > 0 && debt_before > 0,
            "the pool carried no debt, so an unmoved total proves nothing"
        );
        assert_eq!(before.bad_debt_request_count, 0);
        assert_eq!(before.bad_debt_lock_d, 0);

        f.contract_client.issue_cover_bad_debt(&borrower);

        let after = f.contract_client.get_pool(&f.usdc_pool_address);
        assert_eq!(after.total_borrowed, before.total_borrowed, "issuing wrote off debt");
        assert_eq!(after.total_d_tokens, before.total_d_tokens, "issuing burned debt shares");
        assert_eq!(after.total_available, before.total_available, "issuing credited the pool");
        assert_eq!(after.total_j_tokens, before.total_j_tokens);
        assert_eq!(after.total_collateral, before.total_collateral);

        assert_eq!(after.bad_debt_request_count, 1);
        let duration = f.contract_client.get_global_state().bad_debt_lock_d;
        assert!(duration > 0, "the market had no lock duration, so the deadline proves nothing");
        assert_eq!(after.bad_debt_lock_d, f.e.ledger().timestamp() + duration);

        let obligation = f.contract_client.get_user_obligation(&borrower);
        assert_eq!(
            obligation.borrows.get(f.usdc_pool_address.clone()).unwrap().d_tokens,
            debt_before,
            "issuing moved the borrower's debt shares"
        );
        assert_eq!(obligation.insurance_fund_requests_ids.len(), 1);
        assert_eq!(obligation.insurance_fund_requests_ids.keys().get(0).unwrap().1, prior_requests);
        assert_eq!(
            obligation.insurance_fund_requests_ids.values().get(0).unwrap(),
            after.bad_debt_lock_d,
            "the filed claim outlives the pool lock raised for it"
        );
        assert_eq!(
            obligation.insurance_fund_requests_ids.iter().next().map(|(_, deadline)| deadline),
            Some(after.bad_debt_lock_d),
            "the iterator's one entry is not the values' first"
        );
    }
}

/// **Issuing a cover shuts the pool's exit without repricing a share.**
#[test]
fn prop_an_issued_cover_shuts_the_pool_without_repricing_a_share() {
    let (f, borrower) = ready_to_cover();
    let lender = ObligationKey::new(f.users[1].clone());
    assert!(
        f.contract_client.try_withdraw(&lender, &f.usdc_pool_address, &1, &None).is_ok(),
        "the pool was already shut, so the lock below proves nothing"
    );

    let before = f.contract_client.get_pool(&f.usdc_pool_address);
    let supply_before = before.total_supply().unwrap();
    assert!(
        before.total_j_tokens > 0 && supply_before > 0,
        "the pool held no supply, so an unmoved rate proves nothing"
    );

    f.contract_client.issue_cover_bad_debt(&borrower);

    let after = f.contract_client.get_pool(&f.usdc_pool_address);
    assert_eq!(
        after.total_supply().unwrap(),
        supply_before,
        "issuing a cover repriced the lenders' claim"
    );
    assert_eq!(after.total_j_tokens, before.total_j_tokens);
    assert_eq!(
        f.contract_client.try_withdraw(&lender, &f.usdc_pool_address, &1, &None),
        Err(Ok(MCError::PoolBadDebtLocked)),
        "an open cover request left the pool's exit open"
    );
}

/// **Take-rate shares that do not sum to exactly 10 000 bps are refused, and the standing map
/// survives.**
#[test]
fn prop_take_rate_shares_must_add_up_to_the_whole() {
    let f = TestMarketFixture::new();
    let pool = &f.usdc_pool_address;
    let (first, second) = (Address::generate(&f.e), Address::generate(&f.e));

    let standing: Map<Address, u32> = map![&f.e, (first.clone(), 10_000u32)];
    f.contract_client.set_take_rate_fees_beneficiaries(pool, &standing);

    for shares in [
        Map::<Address, u32>::new(&f.e),
        map![&f.e, (second.clone(), 9_999u32)],
        map![&f.e, (second.clone(), 10_001u32)],
        map![&f.e, (first.clone(), 5_000u32), (second.clone(), 4_000u32)],
        map![&f.e, (first.clone(), u32::MAX), (second.clone(), 2u32)],
    ] {
        assert_eq!(
            f.contract_client.try_set_take_rate_fees_beneficiaries(pool, &shares),
            Err(Ok(MCError::InvalidLoanPoolConfig)),
            "an out-of-range share map was accepted"
        );
        assert_eq!(
            f.contract_client.get_pool(pool).config.fee_config.take_rate_beneficiaries,
            Some(standing.clone()),
            "a refused call still rewrote the standing beneficiary map"
        );
    }

    // The setter distributes before it validates, so a client call hides what the refused path wrote.
    f.e.as_contract(&f.contract_id, || {
        let outcome = MarketContract::set_take_rate_fees_beneficiaries(
            f.e.clone(),
            pool.clone(),
            Map::new(&f.e),
        );
        assert_eq!(outcome, Err(MCError::InvalidLoanPoolConfig));
        assert_eq!(
            Pool::try_get(&f.e, pool).unwrap().config.fee_config.take_rate_beneficiaries,
            Some(standing.clone()),
            "the refused call rewrote the map it had already distributed under"
        );
    });

    let exact: Map<Address, u32> = map![&f.e, (first, 5_000u32), (second, 5_000u32)];
    f.contract_client.set_take_rate_fees_beneficiaries(pool, &exact);
    assert_eq!(
        f.contract_client.get_pool(pool).config.fee_config.take_rate_beneficiaries,
        Some(exact),
        "a map summing to exactly 10 000 was refused, so the refusals above prove nothing"
    );
}

/// **`update_pool_status` stores the word verbatim, and the bits above bit 3 decide no deposit or borrow**:
/// the deposit bit with every bit above bit 3 set answers both like the deposit bit alone.
#[test]
fn prop_a_pool_status_word_is_stored_verbatim_and_its_unknown_bits_decide_nothing() {
    let f = TestMarketFixture::new();
    let pool = &f.usdc_pool_address;
    let lender = ObligationKey::new(f.users[1].clone());
    let borrower = ObligationKey::new(f.users[0].clone());
    f.contract_client.add_collateral(
        &borrower,
        &f.gold_pool_address,
        &DEFAULT_DEPOSIT_AMOUNT,
        &None,
    );

    for flags in [0u32, 0x10, 0x8000_0000, 0xffff_fff0, u32::MAX] {
        f.full_contract_client.update_pool_status(pool, &flags);
        assert_eq!(
            f.contract_client.get_pool(pool).config.status.flags,
            flags,
            "the status setter did not store the word it was given"
        );
    }

    let known = POOL_STATUS_DEPOSIT_ENABLED
        | POOL_STATUS_BORROW_ENABLED
        | POOL_STATUS_ADD_COLLATERAL_ENABLED
        | POOL_STATUS_FLASH_LOAN_ENABLED;
    let wide = !known | POOL_STATUS_DEPOSIT_ENABLED;
    let narrow = POOL_STATUS_DEPOSIT_ENABLED;
    assert_ne!(wide, narrow, "the two words did not differ, so the comparison proves nothing");

    let mut answers = std::vec::Vec::new();
    for flags in [wide, narrow] {
        f.full_contract_client.update_pool_status(pool, &flags);
        assert_eq!(f.contract_client.get_pool(pool).config.status.flags, flags);
        answers.push((
            f.contract_client.try_deposit(&lender, pool, &1_000, &None).is_ok(),
            f.contract_client.try_borrow(&borrower, pool, &1, &None).err().map(|e| e.unwrap()),
        ));
    }
    assert_eq!(answers[0], answers[1], "28 bits no gate reads changed what the pool admits");
    assert!(answers[0].0, "the deposit bit did not admit a deposit, so the agreement is empty");
    assert_eq!(
        answers[0].1,
        Some(MCError::OperationForbiddenOnPool),
        "the cleared borrow bit did not refuse, so the agreement is empty"
    );

    let unlisted = Address::generate(&f.e);
    assert_eq!(
        f.full_contract_client.try_update_pool_status(&unlisted, &1),
        Err(Ok(MCError::PoolDoesNotExist)),
        "the only refusal the setter has is the pool lookup"
    );
}

/// **An apply replays the admin's queued config once.** A positive control under `mock_auths(&[])`
/// shows the auth gate enforcing, so the unsigned apply is a stranger's.
#[test]
fn prop_an_apply_replays_the_admins_queued_config_exactly_once() {
    let f = TestMarketFixture::new();
    let pool = &f.usdc_pool_address;
    let delay = f.contract_client.get_global_state().update_in_queue_period;

    let queued = PoolConfig {
        fee_config: PoolFeeConfig { borrow_fee_bps: 7, ..Default::default() },
        status: PoolStatus { flags: 0xffff_fff0 },
        ..Default::default()
    };
    assert_ne!(
        f.contract_client.get_pool(pool).config,
        queued,
        "the queued config already matched the live one"
    );
    f.contract_client.queue_in_pool_set(pool, &queued);
    f.e.ledger().with_mut(|li| li.timestamp += delay);

    f.e.mock_auths(&[]);
    assert_eq!(
        f.full_contract_client.try_update_pool_status(pool, &0),
        Err(Err(InvokeError::Abort)),
        "the auth manager was not enforcing, so the apply below proves nothing"
    );
    assert_eq!(
        f.contract_client.try_apply_pool_set(pool),
        Ok(Ok(())),
        "an unsigned apply was refused, so the bound below is not about a stranger"
    );

    let landed = f.contract_client.get_pool(pool).config.clone();
    assert_eq!(landed, queued, "the apply landed something other than the queued config");

    assert_eq!(
        f.contract_client.try_apply_pool_set(pool),
        Err(Ok(MCError::PoolDoesNotHaveQueuedPoolSet)),
        "the same arming was worth a second replay"
    );
    assert_eq!(
        f.contract_client.get_pool(pool).config,
        landed,
        "the refused repeat moved the live config anyway"
    );
    assert_eq!(
        f.contract_client.get_global_state().admin,
        f.contract_admin,
        "a permissionless apply moved the admin"
    );

    // Re-arming is admin-only, so a stranger cannot buy a second replay either.
    assert_eq!(
        f.contract_client.try_queue_in_pool_set(pool, &queued),
        Err(Err(InvokeError::Abort)),
        "a stranger could re-arm the apply"
    );
}

/// **The accrual pass answers before any cover criterion**: an obligation with no debt but an open request is
/// refused `PoolDoesNotExist` on its unlisted pool.
#[test]
fn prop_the_accrual_pass_answers_before_any_cover_criterion() {
    let (f, _) = ready_to_cover();
    f.e.cost_estimate().budget().reset_unlimited();
    let ghost = Address::generate(&f.e);

    f.e.as_contract(&f.contract_id, || {
        assert!(
            market::storage::get_pool(&f.e, &ghost).is_none(),
            "the market held the pool, so the refusal proves nothing"
        );
        let key = ObligationKey::new(Address::generate(&f.e));
        let mut obligation = Obligation::new(&f.e);
        obligation.deposits.set(ghost.clone(), DepositPosition::default());
        obligation.insurance_fund_requests_ids.set((f.usdc_pool_address.clone(), 7u64), 42u64);
        obligation.positions_count = 1;
        obligation.set(&f.e, &key);
        assert!(
            obligation.borrows.is_empty() && !obligation.insurance_fund_requests_ids.is_empty(),
            "the obligation did not also fail the two criteria it is meant to outrank"
        );

        assert_eq!(
            process_issue_cover_bad_debt(&f.e, key),
            Err(MCError::PoolDoesNotExist),
            "a criterion answered ahead of the accrual pass"
        );
    });
}
