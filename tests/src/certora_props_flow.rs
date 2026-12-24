//! Native twins of entry-point flow rules: repayment and withdrawal simulation (`entry_rules.rs`,
//! `modular_money_rules.rs`), batch netting overflow (`batch_rules.rs`), fee distribution (`fee_rules.rs`) and
//! pool and obligation refresh (`keeper_rules.rs`, `keeper_read_rules.rs`).
#![cfg(test)]

use market::{
    contract::{Market as _, MarketContract},
    error::MCError,
    obligation::ObligationKey,
    pool::{Pool, PoolConfig, PoolFeeConfig},
    request::{Request, StandardRequest},
};
use soroban_sdk::testutils::{Address as _, Ledger as _};

use crate::{DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture};

const MONTH: u64 = 30 * 24 * 60 * 60;

/// A market with a live debt in the USDC pool, so a flow below has interest to accrue and a position to
/// move. Its repay and withdraw fees are non-zero, so those identities carry a fee.
fn borrowed_market() -> TestMarketFixture<'static> {
    let config = PoolConfig {
        fee_config: PoolFeeConfig {
            repay_fee_bps: 200,
            withdraw_fee_bps: 300,
            ..Default::default()
        },
        ..Default::default()
    };
    let f = TestMarketFixture::new_with_pool_config(config);
    f.contract_client.deposit(
        &ObligationKey::new(f.users[1].clone()),
        &f.usdc_pool_address,
        &(100 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    let borrower = ObligationKey::new(f.users[2].clone());
    f.contract_client.add_collateral(
        &borrower,
        &f.gold_pool_address,
        &(10 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    f.contract_client.borrow(&borrower, &f.usdc_pool_address, &(2 * DEFAULT_DEPOSIT_AMOUNT), &None);
    f
}

// Twins of `entry_rules.rs`, with the two parts of its simulated-withdrawal rule in `modular_money_rules.rs`.

/// `borrowed_market` with a second borrower sharing the pool's debt, so an over-burning repayment shifts
/// debt onto them and an overpayment booked as repayment lands without driving the pool's debt negative.
fn shared_debt_market() -> TestMarketFixture<'static> {
    let f = borrowed_market();
    let other = ObligationKey::new(f.users[0].clone());
    f.contract_client.add_collateral(
        &other,
        &f.gold_pool_address,
        &(10 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    f.contract_client.borrow(&other, &f.usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    f.pass_time(MONTH);
    f.contract_client.refresh_pool(&f.usdc_pool_address);
    f
}

/// The borrower's debt shares in the USDC pool, and what they owe, rounded up as `repay` rounds it.
fn owed(f: &TestMarketFixture, borrower: &ObligationKey) -> (i128, i128) {
    let shares = f
        .contract_client
        .get_user_obligation(borrower)
        .borrows
        .get(f.usdc_pool_address.clone())
        .map_or(0, |p| p.d_tokens);
    let pool = f.contract_client.get_pool(&f.usdc_pool_address);
    (shares, pool.compute_tokens_from_d_tokens_ceil(&f.e, shares).unwrap())
}

#[test]
fn prop_a_repayment_moves_exactly_the_debt_it_settles() {
    let mut closed = 0;
    for amount in [DEFAULT_DEPOSIT_AMOUNT, 10 * DEFAULT_DEPOSIT_AMOUNT] {
        let f = shared_debt_market();
        let borrower = ObligationKey::new(f.users[2].clone());

        let before = f.contract_client.get_pool(&f.usdc_pool_address);
        let (owed_before, owed_debt) = owed(&f, &borrower);

        f.contract_client.repay(&borrower, &f.usdc_pool_address, &amount, &None);

        let after = f.contract_client.get_pool(&f.usdc_pool_address);
        let (owed_after, _) = owed(&f, &borrower);
        let cleared = before.total_borrowed - after.total_borrowed;

        assert!(
            before.total_borrowed > 0,
            "no debt was outstanding, so the identity proves nothing"
        );
        assert!(owed_before > owed_after, "no debt shares burned, so the identity proves nothing");
        assert!(
            after.total_d_tokens > 0,
            "no other borrower held debt, so the rate proves nothing"
        );
        assert_eq!(
            after.total_available - before.total_available,
            cleared,
            "the pool's cash did not rise by what its debt fell"
        );
        assert_eq!(before.total_d_tokens - after.total_d_tokens, owed_before - owed_after);
        assert!(cleared <= owed_debt, "{amount}: cleared {cleared} of a debt of {owed_debt}");
        if owed_after == 0 {
            assert_eq!(cleared, owed_debt, "a closed position left part of its debt behind");
            closed += 1;
        }
        assert!(
            after.total_borrowed * before.total_d_tokens
                <= before.total_borrowed * after.total_d_tokens,
            "repaying {amount} raised the debt per share of everyone else"
        );
        assert_eq!(after.total_j_tokens, before.total_j_tokens, "a repayment moved supply shares");
        assert_eq!(after.total_collateral, before.total_collateral);
        assert_eq!(after.take_rate_fees_sum, before.take_rate_fees_sum);
    }
    assert_eq!(closed, 1, "the grid did not hold exactly one partial and one full repayment");
}

#[test]
fn prop_an_overpaid_repayment_is_handed_back_not_kept() {
    for by_a_tenth in [true, false] {
        let f = shared_debt_market();
        let borrower = ObligationKey::new(f.users[2].clone());

        let before = f.contract_client.get_pool(&f.usdc_pool_address);
        let (_, owed_debt) = owed(&f, &borrower);
        let wallet_before = f.usdc_token_client.balance(&f.users[2]);
        let market_before = f.usdc_token_client.balance(&f.contract_id);
        let overpayment =
            if by_a_tenth { owed_debt + owed_debt / 10 } else { 40 * before.total_borrowed };

        f.contract_client.repay(&borrower, &f.usdc_pool_address, &overpayment, &None);

        let after = f.contract_client.get_pool(&f.usdc_pool_address);
        let kept = f.usdc_token_client.balance(&f.contract_id) - market_before;
        let fees_booked = after.operation_fees_sum - before.operation_fees_sum;
        let booked = (after.total_available - before.total_available) + fees_booked;

        assert_eq!(owed(&f, &borrower).0, 0, "the overpayment did not close the position");
        assert!(fees_booked > 0, "no fee accrued on the repayment");
        assert_eq!(kept, booked, "the market kept tokens it did not book");
        assert_eq!(wallet_before - f.usdc_token_client.balance(&f.users[2]), kept);
        assert_eq!(
            overpayment - kept,
            overpayment - owed_debt - fees_booked,
            "the refund was not the amount less the debt and its fee"
        );
    }
}

#[test]
fn prop_a_refused_simulation_names_the_gate_the_withdrawal_would_name() {
    let f = borrowed_market();
    let lender = ObligationKey::new(f.users[1].clone());
    let ghost = ObligationKey::new(soroban_sdk::Address::generate(&f.e));
    f.pass_time(MONTH);

    let cases = [
        (lender.clone(), f.usdc_pool_address.clone(), 0i128),
        (ghost, f.usdc_pool_address.clone(), 1_000),
        (lender.clone(), f.btc_pool_address.clone(), 1_000),
        (lender, f.usdc_pool_address.clone(), -1),
    ];
    let mut refused = 0;
    let compare = |key: &ObligationKey, pool: &soroban_sdk::Address, amount: i128| {
        let simulated = f
            .contract_client
            .try_simulate_withdraw(key, pool, &amount, &None)
            .err()
            .map(|e| e.unwrap());
        let real =
            f.contract_client.try_withdraw(key, pool, &amount, &None).err().map(|e| e.unwrap());
        assert_eq!(simulated, real, "the preview and the withdrawal refused on different gates");
        simulated.is_some()
    };
    for (key, pool, amount) in cases {
        if compare(&key, &pool, amount) {
            refused += 1;
        }
    }

    // An open cover request on the lender, then a bad-debt lock, read by a key with no request of its own.
    let lender = ObligationKey::new(f.users[1].clone());
    f.e.as_contract(&f.contract_id, || {
        let mut obligation = market::obligation::Obligation::try_get(&f.e, &lender).unwrap();
        obligation.insurance_fund_requests_ids.set((f.usdc_pool_address.clone(), 7u64), 42u64);
        obligation.set(&f.e, &lender);
    });
    if compare(&lender, &f.usdc_pool_address, 1_000) {
        refused += 1;
    }
    f.e.as_contract(&f.contract_id, || {
        let mut pool = Pool::try_get(&f.e, &f.usdc_pool_address).unwrap();
        pool.bad_debt_lock_d = f.e.ledger().timestamp() + 100;
        pool.set(&f.e);
    });
    if compare(&ObligationKey::new(f.users[2].clone()), &f.usdc_pool_address, 1_000) {
        refused += 1;
    }
    assert_eq!(refused, 6, "a case was not refused, so the agreement proves nothing there");
}

#[test]
fn prop_a_simulated_withdrawal_reports_exactly_what_a_withdrawal_moves() {
    let f = borrowed_market();
    let lender = ObligationKey::new(f.users[1].clone());
    f.pass_time(MONTH);

    for amount in [1_000i128, DEFAULT_DEPOSIT_AMOUNT, 10 * DEFAULT_DEPOSIT_AMOUNT] {
        let simulated =
            f.contract_client.simulate_withdraw(&lender, &f.usdc_pool_address, &amount, &None);
        let before = f.contract_client.get_pool(&f.usdc_pool_address);
        let wallet_before = f.usdc_token_client.balance(&f.users[1]);
        f.contract_client.withdraw(&lender, &f.usdc_pool_address, &amount, &None);
        let after = f.contract_client.get_pool(&f.usdc_pool_address);

        assert!(simulated.j_tokens_to_burn > 0, "the preview burned nothing, so it proves nothing");
        assert!(simulated.operation_fees.fee_sum > 0, "the preview charged no fee");
        assert_eq!(
            before.total_available - after.total_available,
            simulated.deposit_decrease,
            "the withdrawal moved a different amount than the preview promised"
        );
        assert_eq!(before.total_j_tokens - after.total_j_tokens, simulated.j_tokens_to_burn);
        assert_eq!(
            after.operation_fees_sum - before.operation_fees_sum,
            simulated.operation_fees.fee_sum
        );
        assert_eq!(
            f.usdc_token_client.balance(&f.users[1]) - wallet_before,
            simulated.withdrawer_to_receive,
            "the withdrawal paid out a different amount than the preview quoted"
        );
    }
}

/// Checks a small second lender's simulated withdrawals against the real ones, for amounts that cover the
/// floor worth of its shares when `whole` and amounts that fall short otherwise; at least one must qualify.
fn simulated_withdrawals_taking(whole: bool) {
    let f = borrowed_market();
    let lender = ObligationKey::new(f.users[3].clone());
    f.contract_client.deposit(&lender, &f.usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    f.pass_time(MONTH);

    let mut met = 0;
    for amount in [1_000i128, DEFAULT_DEPOSIT_AMOUNT / 2, 10 * DEFAULT_DEPOSIT_AMOUNT] {
        let simulated =
            f.contract_client.simulate_withdraw(&lender, &f.usdc_pool_address, &amount, &None);
        let all_deposit = f.e.as_contract(&f.contract_id, || {
            let held = market::obligation::Obligation::try_get(&f.e, &lender).unwrap();
            let j_tokens = held.deposits.get(f.usdc_pool_address.clone()).unwrap().j_tokens;
            let pool = Pool::try_get(&f.e, &f.usdc_pool_address).unwrap();
            pool.compute_tokens_from_j_tokens_floor(&f.e, j_tokens).unwrap()
        });
        let before = f.contract_client.get_pool(&f.usdc_pool_address);
        let wallet_before = f.usdc_token_client.balance(&f.users[3]);
        f.contract_client.withdraw(&lender, &f.usdc_pool_address, &amount, &None);
        let after = f.contract_client.get_pool(&f.usdc_pool_address);
        if (amount >= all_deposit) != whole {
            continue;
        }
        met += 1;
        assert!(simulated.operation_fees.fee_sum > 0, "the preview charged no fee");
        assert_eq!(before.total_available - after.total_available, simulated.deposit_decrease);
        assert_eq!(before.total_j_tokens - after.total_j_tokens, simulated.j_tokens_to_burn);
        assert_eq!(
            after.operation_fees_sum - before.operation_fees_sum,
            simulated.operation_fees.fee_sum
        );
        assert_eq!(
            f.usdc_token_client.balance(&f.users[3]) - wallet_before,
            simulated.withdrawer_to_receive
        );
    }
    assert!(met > 0, "no withdrawal fell in this part");
}

#[test]
fn prop_a_simulated_withdrawal_reports_exactly_what_a_withdrawal_moves_taking_the_whole_deposit() {
    simulated_withdrawals_taking(true);
}

#[test]
fn prop_a_simulated_withdrawal_reports_exactly_what_a_withdrawal_moves_taking_part_of_the_deposit()
{
    simulated_withdrawals_taking(false);
}

#[test]
fn prop_a_simulation_moves_only_the_accrual() {
    let f = borrowed_market();
    let lender = ObligationKey::new(f.users[1].clone());
    f.pass_time(MONTH);

    let before = f.contract_client.get_pool(&f.usdc_pool_address);
    f.contract_client.simulate_withdraw(&lender, &f.usdc_pool_address, &1_000, &None);
    let after = f.contract_client.get_pool(&f.usdc_pool_address);

    assert!(
        after.total_borrowed > before.total_borrowed,
        "nothing accrued, so the scoping proves nothing"
    );
    assert_eq!(after.total_available, before.total_available, "a preview moved the pool's cash");
    assert_eq!(after.total_j_tokens, before.total_j_tokens);
    assert_eq!(after.total_d_tokens, before.total_d_tokens);
    assert_eq!(after.total_collateral, before.total_collateral);
    assert_eq!(after.operation_fees_sum, before.operation_fees_sum);
    assert_eq!(after.last_accrual_timestamp, f.e.ledger().timestamp());
}

#[test]
fn prop_a_simulation_moves_no_supply_side_total() {
    let f = borrowed_market();
    f.pass_time(MONTH);
    let lender = ObligationKey::new(f.users[1].clone());
    let no_deposit = ObligationKey::new(f.users[2].clone());

    for (key, refused) in [(&no_deposit, true), (&lender, false)] {
        let before = f.contract_client.get_pool(&f.usdc_pool_address);
        let outcome =
            f.contract_client.try_simulate_withdraw(key, &f.usdc_pool_address, &1_000, &None);
        assert_eq!(outcome.is_err(), refused, "the simulation's outcome is not the one staged");
        let after = f.contract_client.get_pool(&f.usdc_pool_address);

        assert_eq!(after.total_available, before.total_available);
        assert_eq!(after.total_j_tokens, before.total_j_tokens);
        assert_eq!(after.total_d_tokens, before.total_d_tokens);
        assert_eq!(after.total_collateral, before.total_collateral);
        assert_eq!(after.operation_fees_sum, before.operation_fees_sum);
    }
}

#[test]
fn prop_a_successful_simulation_leaves_the_pool_accrued_to_now() {
    let f = borrowed_market();
    let lender = ObligationKey::new(f.users[1].clone());
    f.pass_time(MONTH);

    let stamp = f.contract_client.get_pool(&f.usdc_pool_address).last_accrual_timestamp;
    f.contract_client.simulate_withdraw(&lender, &f.usdc_pool_address, &1_000, &None);
    let after = f.contract_client.get_pool(&f.usdc_pool_address);

    assert!(stamp < f.e.ledger().timestamp(), "the pool was already accrued to now");
    assert_eq!(after.last_accrual_timestamp, f.e.ledger().timestamp());
}

#[test]
fn prop_a_repayment_that_clears_the_whole_debt_is_reachable() {
    let f = borrowed_market();
    let borrower = ObligationKey::new(f.users[2].clone());
    f.pass_time(MONTH);
    f.contract_client.refresh_pool(&f.usdc_pool_address);

    let owed_before = f
        .contract_client
        .get_user_obligation(&borrower)
        .borrows
        .get(f.usdc_pool_address.clone())
        .unwrap()
        .d_tokens;
    let debt = f.contract_client.get_pool(&f.usdc_pool_address).total_borrowed;

    f.contract_client.repay(&borrower, &f.usdc_pool_address, &(2 * debt), &None);

    assert!(owed_before > 0, "there was no debt to clear");
    assert!(
        f.contract_client
            .get_user_obligation(&borrower)
            .borrows
            .get(f.usdc_pool_address.clone())
            .is_none(),
        "the borrow position survived a repayment that covered the whole debt"
    );
}

#[test]
fn prop_a_simulation_that_previews_a_full_exit_is_reachable() {
    let f = borrowed_market();
    let lender = ObligationKey::new(f.users[1].clone());
    f.pass_time(MONTH);

    // Clear the debt first: a preview of `i128::MAX` is capped by the pool's payable cash.
    let borrower = ObligationKey::new(f.users[2].clone());
    f.contract_client.refresh_pool(&f.usdc_pool_address);
    let debt = f.contract_client.get_pool(&f.usdc_pool_address).total_borrowed;
    f.contract_client.repay(&borrower, &f.usdc_pool_address, &(2 * debt), &None);

    let held = f
        .contract_client
        .get_user_obligation(&lender)
        .deposits
        .get(f.usdc_pool_address.clone())
        .unwrap()
        .j_tokens;
    let simulated =
        f.contract_client.simulate_withdraw(&lender, &f.usdc_pool_address, &i128::MAX, &None);

    assert!(held > 0, "the lender held nothing, so the preview proves nothing");
    assert_eq!(simulated.j_tokens_to_burn, held, "a full exit did not preview burning every share");
}

// Twins of `batch_rules.rs`.

#[test]
fn prop_a_batch_whose_netted_transfers_overflow_is_refused() {
    let repay_then_deposit = |amount: i128, deposited: i128| {
        let f = borrowed_market();
        let borrower = ObligationKey::new(f.users[2].clone());
        let requests = soroban_sdk::vec![
            &f.e,
            Request::Repay(StandardRequest { amount, pool_address: f.usdc_pool_address.clone() }),
            Request::Deposit(StandardRequest {
                amount: deposited,
                pool_address: f.usdc_pool_address.clone(),
            }),
        ];
        f.contract_client
            .try_submit_requests_batch(&borrower, &requests, &None)
            .err()
            .map(|e| e.unwrap())
    };

    let reference = borrowed_market();
    let pool = reference.contract_client.get_pool(&reference.usdc_pool_address);
    let debt = pool.total_borrowed;
    assert!(debt > 0, "there was no debt, so neither batch below carries a repayment");
    assert_eq!(
        repay_then_deposit(2 * debt, 1_000),
        None,
        "the same batch shape is refused when the sum fits, so the sum is not what refuses it"
    );
    // The rule's deposits run from the pool's whole supply up to `i64::MAX`; the grid takes both ends and 1 000.
    for deposited in [1_000, pool.total_supply().unwrap(), i64::MAX as i128] {
        assert_eq!(
            repay_then_deposit(i128::MAX, deposited),
            Some(MCError::OverOrUnderflow),
            "a deposit of {deposited} after an overflowing repayment"
        );
    }
}

#[test]
fn prop_a_batch_refused_by_its_own_accumulator_is_reachable() {
    let f = borrowed_market();
    let borrower = ObligationKey::new(f.users[2].clone());
    let requests = soroban_sdk::vec![
        &f.e,
        Request::Repay(StandardRequest {
            amount: i128::MAX,
            pool_address: f.usdc_pool_address.clone(),
        }),
        Request::Deposit(StandardRequest {
            amount: 1_000,
            pool_address: f.usdc_pool_address.clone(),
        }),
    ];

    assert_eq!(
        f.contract_client
            .try_submit_requests_batch(&borrower, &requests, &None)
            .err()
            .map(|e| e.unwrap()),
        Some(MCError::OverOrUnderflow),
        "the batch was refused by something other than its own accumulator"
    );
}

// Twins of `fee_rules.rs`.

#[test]
fn prop_distributing_fees_without_beneficiaries_reports_success_and_moves_nothing() {
    let f = borrowed_market();
    f.pass_time(365 * 24 * 60 * 60);
    f.contract_client.refresh_pool(&f.usdc_pool_address);

    let before = f.contract_client.get_pool(&f.usdc_pool_address);
    assert!(before.config.fee_config.take_rate_beneficiaries.is_none());
    assert!(before.config.fee_config.operation_fee_beneficiaries.is_none());
    assert!(before.take_rate_fees_sum > 0, "no fees had accrued, so the silence proves nothing");

    assert!(f.contract_client.try_distribute_pool_fees(&f.usdc_pool_address).is_ok());
    assert!(f.contract_client.try_distribute_all_pools_fees().is_ok());
    let tolerant = f.e.as_contract(&f.contract_id, || {
        market::processors::process_distribute_pool_fees(&f.e, f.usdc_pool_address.clone(), true)
    });
    assert_eq!(tolerant, Ok(()), "the setters' tolerant mode did not report success");

    let after = f.contract_client.get_pool(&f.usdc_pool_address);
    assert_eq!(
        after.take_rate_fees_sum, before.take_rate_fees_sum,
        "a success that moved nothing still moved the take-rate bucket"
    );
    assert_eq!(after.operation_fees_sum, before.operation_fees_sum);
    assert_eq!(after.total_available, before.total_available);
}

// Twins of `keeper_rules.rs`.

#[test]
fn prop_a_refresh_of_an_unlisted_pool_is_refused() {
    let f = borrowed_market();
    let stranger = soroban_sdk::Address::generate(&f.e);

    assert_eq!(
        f.contract_client.try_refresh_pool(&stranger).err().map(|e| e.unwrap()),
        Some(MCError::PoolDoesNotExist)
    );
    assert!(
        f.contract_client.try_refresh_pool(&f.usdc_pool_address).is_ok(),
        "a listed pool was refused too, so the lookup is not what refused the stranger"
    );
}

#[test]
fn prop_a_refresh_is_refused_when_the_ledger_clock_is_behind_the_pool() {
    let f = borrowed_market();
    f.pass_time(3_600);
    f.contract_client.refresh_pool(&f.usdc_pool_address);
    let stamp = f.contract_client.get_pool(&f.usdc_pool_address).last_accrual_timestamp;
    f.e.ledger().with_mut(|li| li.timestamp -= 1);

    assert!(f.e.ledger().timestamp() < stamp, "the clock was not behind, so nothing is proven");
    assert_eq!(
        f.contract_client.try_refresh_pool(&f.usdc_pool_address).err().map(|e| e.unwrap()),
        Some(MCError::InternalError)
    );

    // Driven inside the contract: the host reverts a failed client call's writes, which would hide an advanced
    // stamp.
    let written = f.e.as_contract(&f.contract_id, || {
        let outcome = MarketContract::refresh_pool(f.e.clone(), f.usdc_pool_address.clone());
        (outcome, Pool::try_get(&f.e, &f.usdc_pool_address).unwrap().last_accrual_timestamp)
    });
    assert_eq!(written.0, Err(MCError::InternalError));
    assert_eq!(written.1, stamp, "the refused refresh advanced the pool's stamp anyway");

    // A take-rate claim past the cash leaves a clock ahead of the stamp unrefused.
    f.e.ledger().with_mut(|li| li.timestamp += 3_600);
    let refreshed = f.e.as_contract(&f.contract_id, || {
        let mut pool = Pool::try_get(&f.e, &f.usdc_pool_address).unwrap();
        pool.take_rate_fees_sum = pool.total_available + 1;
        pool.set(&f.e);
        MarketContract::refresh_pool(f.e.clone(), f.usdc_pool_address.clone())
    });
    assert_eq!(refreshed, Ok(()));
}

// The next two twin `keeper_read_rules.rs`: natively the pool the refresh reads is the stored one, so its rules
// reuse the twins above.
#[test]
fn prop_a_refresh_is_refused_as_a_missing_pool_exactly_when_its_read_fails() {
    prop_a_refresh_of_an_unlisted_pool_is_refused();
}

#[test]
fn prop_a_refresh_behind_the_pool_it_read_is_refused_and_writes_no_pool() {
    prop_a_refresh_is_refused_when_the_ledger_clock_is_behind_the_pool();
}

#[test]
fn prop_refreshing_an_obligation_the_market_does_not_hold_is_refused() {
    let f = borrowed_market();
    let ghost = ObligationKey::new(soroban_sdk::Address::generate(&f.e));
    let held = ObligationKey::new(f.users[1].clone());

    assert_eq!(
        f.contract_client.try_refresh_obligation(&ghost).err().map(|e| e.unwrap()),
        Some(MCError::ObligationDoesNotExist)
    );
    assert!(
        f.contract_client.try_refresh_obligation(&held).is_ok(),
        "a held obligation was refused too, so the lookup is not what refused the ghost"
    );
}
