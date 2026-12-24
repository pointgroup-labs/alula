//! Native twins of the keeper, view and fee-distribution rules (`keeper_rules.rs`, `view_rules.rs`,
//! `fee_rules.rs`, `fee_parts_rules.rs`).
#![cfg(test)]

use market::{
    error::MCError,
    obligation::ObligationKey,
    pool::{Pool, PoolConfig},
    processors::process_distribute_pool_fees,
};
use soroban_sdk::{
    Address,
    testutils::{Address as _, IssuerFlags, Ledger as _},
};

use crate::{DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture};

/// A pool with a live debt, so a refresh has something to accrue.
fn borrowed_market() -> TestMarketFixture<'static> {
    let f = TestMarketFixture::new();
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

/// `borrowed_market`, and the same with the USDC take-rate claim past the pool's cash, a state accrual reaches once
/// fees outgrow it; the keeper rules hold on both.
fn borrowed_markets() -> [TestMarketFixture<'static>; 2] {
    let over_cash = borrowed_market();
    over_cash.e.as_contract(&over_cash.contract_id, || {
        let mut pool = Pool::try_get(&over_cash.e, &over_cash.usdc_pool_address).unwrap();
        pool.take_rate_fees_sum = pool.total_available + 1;
        pool.set(&over_cash.e);
    });
    [borrowed_market(), over_cash]
}

#[test]
fn prop_a_refresh_issues_no_shares() {
    for f in borrowed_markets() {
        for elapsed in [0u64, 1, 3_600, 30 * 24 * 60 * 60] {
            let before = f.contract_client.get_pool(&f.usdc_pool_address);
            f.e.ledger().with_mut(|li| li.timestamp += elapsed);
            f.contract_client.refresh_pool(&f.usdc_pool_address);
            let after = f.contract_client.get_pool(&f.usdc_pool_address);
            assert_eq!(
                after.total_j_tokens, before.total_j_tokens,
                "a refresh moved supply shares"
            );
            assert_eq!(after.total_d_tokens, before.total_d_tokens, "a refresh moved debt shares");
        }
    }
}

#[test]
fn prop_a_refresh_never_lowers_the_share_rate() {
    for f in borrowed_markets() {
        let mut rose = 0;
        for elapsed in [1u64, 3_600, 30 * 24 * 60 * 60] {
            let before = f.contract_client.get_pool(&f.usdc_pool_address);
            let (supply_before, shares_before) =
                (before.total_supply().unwrap(), before.total_j_tokens);
            f.e.ledger().with_mut(|li| li.timestamp += elapsed);
            f.contract_client.refresh_pool(&f.usdc_pool_address);
            let after = f.contract_client.get_pool(&f.usdc_pool_address);
            let (supply_after, shares_after) =
                (after.total_supply().unwrap(), after.total_j_tokens);
            assert!(
                supply_after * shares_before >= supply_before * shares_after,
                "a refresh over {elapsed}s lowered the share rate"
            );
            if supply_after * shares_before > supply_before * shares_after {
                rose += 1;
            }
        }
        assert!(rose > 0, "the rate never rose, so no interest was accrued");
    }
}

#[test]
fn prop_a_refresh_never_reduces_a_debt() {
    for f in borrowed_markets() {
        for elapsed in [0u64, 1, 86_400] {
            let before = f.contract_client.get_pool(&f.usdc_pool_address).total_borrowed;
            f.e.ledger().with_mut(|li| li.timestamp += elapsed);
            f.contract_client.refresh_pool(&f.usdc_pool_address);
            let after = f.contract_client.get_pool(&f.usdc_pool_address).total_borrowed;
            assert!(after >= before, "a refresh over {elapsed}s reduced the debt");
        }
    }
}

#[test]
fn prop_a_second_refresh_in_one_ledger_changes_nothing() {
    for f in borrowed_markets() {
        f.e.ledger().with_mut(|li| li.timestamp += 30 * 24 * 60 * 60);
        f.contract_client.refresh_pool(&f.usdc_pool_address);
        let once = f.contract_client.get_pool(&f.usdc_pool_address);

        f.contract_client.refresh_pool(&f.usdc_pool_address);
        let twice = f.contract_client.get_pool(&f.usdc_pool_address);

        assert_eq!(twice.total_borrowed, once.total_borrowed, "a second refresh accrued again");
        assert_eq!(twice.take_rate_fees_sum, once.take_rate_fees_sum);
        assert_eq!(twice.total_available, once.total_available);
    }
}

// Twins of `view_rules.rs`.

#[test]
fn prop_simulating_a_withdrawal_moves_no_position() {
    let f = borrowed_market();
    let lender = ObligationKey::new(f.users[1].clone());
    f.e.ledger().with_mut(|li| li.timestamp += 30 * 24 * 60 * 60);

    for amount in [1i128, 1_000, DEFAULT_DEPOSIT_AMOUNT] {
        let before = f
            .contract_client
            .get_user_obligation(&lender)
            .deposits
            .get(f.usdc_pool_address.clone())
            .unwrap();
        let _ =
            f.contract_client.try_simulate_withdraw(&lender, &f.usdc_pool_address, &amount, &None);
        let after = f
            .contract_client
            .get_user_obligation(&lender)
            .deposits
            .get(f.usdc_pool_address.clone())
            .unwrap();
        assert_eq!(after.j_tokens, before.j_tokens, "simulating {amount} moved shares");
        assert_eq!(after.collateral, before.collateral);
    }
}

#[test]
fn prop_refreshing_an_obligation_moves_no_position() {
    let f = borrowed_market();
    let lender = ObligationKey::new(f.users[1].clone());
    f.contract_client.add_collateral(&lender, &f.usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    for elapsed in [0u64, 3_600, 30 * 24 * 60 * 60] {
        f.e.ledger().with_mut(|li| li.timestamp += elapsed);
        let before = f
            .contract_client
            .get_user_obligation(&lender)
            .deposits
            .get(f.usdc_pool_address.clone())
            .unwrap();
        f.contract_client.refresh_obligation(&lender);
        let after = f
            .contract_client
            .get_user_obligation(&lender)
            .deposits
            .get(f.usdc_pool_address.clone())
            .unwrap();
        assert_eq!(after.j_tokens, before.j_tokens, "a refresh moved shares");
        assert!(before.collateral > 0, "no collateral held, so clearing it would go unseen");
        assert_eq!(after.collateral, before.collateral);
    }
}

#[test]
fn prop_refreshing_an_obligation_never_lowers_the_share_rate() {
    let f = borrowed_market();
    let borrower = ObligationKey::new(f.users[2].clone());
    let mut rose = 0;
    for elapsed in [1u64, 3_600, 30 * 24 * 60 * 60] {
        let before = f.contract_client.get_pool(&f.usdc_pool_address);
        let (supply_before, shares_before) =
            (before.total_supply().unwrap(), before.total_j_tokens);
        f.e.ledger().with_mut(|li| li.timestamp += elapsed);
        f.contract_client.refresh_obligation(&borrower);
        let after = f.contract_client.get_pool(&f.usdc_pool_address);
        let (supply_after, shares_after) = (after.total_supply().unwrap(), after.total_j_tokens);
        assert!(
            supply_after * shares_before >= supply_before * shares_after,
            "a refresh over {elapsed}s lowered the share rate"
        );
        if supply_after * shares_before > supply_before * shares_after {
            rose += 1;
        }
    }
    assert!(rose > 0, "the rate never rose, so no interest was accrued");
}

// Twins of `fee_rules.rs`.

/// The distribution the rules run: the keeper's strict entry point, or the setters' tolerant mode, which
/// only the processor exposes.
fn distribute(f: &TestMarketFixture, pool: &Address, tolerant: bool) -> Result<(), MCError> {
    if !tolerant {
        f.contract_client.distribute_pool_fees(pool);
        return Ok(());
    }
    f.e.as_contract(&f.contract_id, || process_distribute_pool_fees(&f.e, pool.clone(), true))
}

#[test]
fn prop_distributing_fees_leaves_the_lenders_claim_alone() {
    for (shares, tolerant) in
        [(&[10_000u32][..], false), (&[3_333, 6_667], false), (&[3_333, 6_667], true)]
    {
        let f = borrowed_market();
        f.e.ledger().with_mut(|li| li.timestamp += 365 * 24 * 60 * 60);
        f.contract_client.refresh_pool(&f.usdc_pool_address);
        let mut beneficiaries = soroban_sdk::Map::new(&f.e);
        for (user, share) in f.users[3..].iter().zip(shares) {
            beneficiaries.set(user.clone(), *share);
        }
        f.contract_client.set_take_rate_fees_beneficiaries(&f.usdc_pool_address, &beneficiaries);

        let before = f.contract_client.get_pool(&f.usdc_pool_address);
        distribute(&f, &f.usdc_pool_address, tolerant).unwrap();
        let after = f.contract_client.get_pool(&f.usdc_pool_address);

        let bucket = before.take_rate_fees_sum;
        assert!(bucket > 0, "no fees had accrued, so the rule proves nothing");
        if shares.len() == 2 {
            let paid: i128 = shares.iter().map(|bps| bucket * *bps as i128 / 10_000).sum();
            assert!(
                paid < bucket,
                "the split paid out the whole bucket, so it tells nothing apart"
            );
        }
        assert_eq!(
            after.total_supply().unwrap(),
            before.total_supply().unwrap(),
            "distributing fees moved the supply base"
        );
        assert_eq!(after.total_j_tokens, before.total_j_tokens);
    }
}

#[test]
fn prop_distributing_fees_never_grows_a_bucket() {
    for tolerant in [false, true] {
        let f = borrowed_market();
        f.e.ledger().with_mut(|li| li.timestamp += 365 * 24 * 60 * 60);
        f.contract_client.refresh_pool(&f.usdc_pool_address);
        f.contract_client.set_take_rate_fees_beneficiaries(
            &f.usdc_pool_address,
            &soroban_sdk::map![&f.e, (f.users[3].clone(), 10_000u32)],
        );

        let before = f.contract_client.get_pool(&f.usdc_pool_address);
        distribute(&f, &f.usdc_pool_address, tolerant).unwrap();
        let after = f.contract_client.get_pool(&f.usdc_pool_address);

        assert!(after.take_rate_fees_sum <= before.take_rate_fees_sum);
        assert!(after.operation_fees_sum <= before.operation_fees_sum);
        assert!(after.take_rate_fees_sum >= 0 && after.operation_fees_sum >= 0);
        assert!(before.take_rate_fees_sum > 0, "no fees had accrued, so the bound proves nothing");
    }
}

/// A GOLD pool owing both kinds of fee, its take rate split between two beneficiaries and its operation
/// fees to the first; every beneficiary is deauthorized on GOLD unless `received`, so a payout to it fails.
fn gold_pool_owing_fees(received: bool) -> (TestMarketFixture<'static>, [Address; 2]) {
    let mut config = PoolConfig::default();
    config.fee_config.borrow_fee_bps = 500;
    let f = TestMarketFixture::new_with_pool_config(config);
    let beneficiaries = [Address::generate(&f.e), Address::generate(&f.e)];
    if !received {
        f.gold_issuer.set_flag(IssuerFlags::RevocableFlag);
        for beneficiary in &beneficiaries {
            f.gold_sac.set_authorized(beneficiary, &false);
        }
    }
    let pool = &f.gold_pool_address;
    f.contract_client.set_take_rate_fees_beneficiaries(
        pool,
        &soroban_sdk::map![
            &f.e,
            (beneficiaries[0].clone(), 3_333u32),
            (beneficiaries[1].clone(), 6_667u32)
        ],
    );
    f.contract_client.set_operation_fees_beneficiaries(
        pool,
        &soroban_sdk::map![&f.e, (beneficiaries[0].clone(), 10_000u32)],
    );

    let (lender, borrower) =
        (ObligationKey::new(f.users[0].clone()), ObligationKey::new(f.users[1].clone()));
    f.contract_client.deposit(&lender, pool, &(100 * DEFAULT_DEPOSIT_AMOUNT), &None);
    f.contract_client.add_collateral(
        &borrower,
        &f.usdc_pool_address,
        &(100 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    f.contract_client.borrow(&borrower, pool, &(10 * DEFAULT_DEPOSIT_AMOUNT), &None);
    f.e.ledger().with_mut(|li| li.timestamp += 365 * 24 * 60 * 60);
    f.contract_client.refresh_pool(pool);
    (f, beneficiaries)
}

#[test]
fn prop_a_distribution_retires_exactly_the_floored_shares_it_pays() {
    for (tolerant, received) in [(false, true), (true, true), (true, false)] {
        let (f, beneficiaries) = gold_pool_owing_fees(received);
        let pool = &f.gold_pool_address;
        let before = f.contract_client.get_pool(pool);
        let (take, operation) = (before.take_rate_fees_sum, before.operation_fees_sum);
        let floors = [take * 3_333 / 10_000, take * 6_667 / 10_000];
        assert!(take > 0 && operation > 0, "a bucket was empty, so the payout proves nothing");
        assert!(floors[0] + floors[1] < take, "the split left no remainder to keep");
        let balances: Vec<i128> =
            beneficiaries.iter().map(|b| f.gold_token_client.balance(b)).collect();

        distribute(&f, pool, tolerant).unwrap();

        let after = f.contract_client.get_pool(pool);
        let (take_paid, operation_paid) =
            if received { (floors[0] + floors[1], operation) } else { (0, 0) };
        assert_eq!(after.take_rate_fees_sum, take - take_paid, "tolerant {tolerant}");
        assert_eq!(after.total_available, before.total_available - take_paid);
        assert_eq!(after.operation_fees_sum, operation - operation_paid);
        let gains: Vec<i128> = beneficiaries
            .iter()
            .zip(&balances)
            .map(|(b, was)| f.gold_token_client.balance(b) - was)
            .collect();
        let expected = if received { [floors[0] + operation, floors[1]] } else { [0, 0] };
        assert_eq!(gains, expected, "a beneficiary was not paid exactly its floored shares");
    }
}

// Twins of the `fee_parts_rules.rs` parts of the rule above. Its twin runs both payout outcomes but only
// the split take-rate map, so the one-beneficiary parts run the split too.

#[test]
fn prop_a_distribution_paying_one_beneficiary_retires_exactly_its_floored_share_over_steps() {
    prop_a_distribution_retires_exactly_the_floored_shares_it_pays();
}

#[test]
fn prop_a_distribution_paying_a_split_retires_exactly_the_floored_shares_over_steps() {
    prop_a_distribution_retires_exactly_the_floored_shares_it_pays();
}

#[test]
fn prop_a_distribution_refused_by_one_beneficiary_retires_nothing_over_steps() {
    prop_a_distribution_retires_exactly_the_floored_shares_it_pays();
}

#[test]
fn prop_a_distribution_refused_by_a_split_retires_nothing_over_steps() {
    prop_a_distribution_retires_exactly_the_floored_shares_it_pays();
}
