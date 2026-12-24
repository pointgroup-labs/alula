#![cfg(test)]
//! Native twins of the borrower-pricing rules (`borrower_pricing_rules.rs`,
//! `borrower_pricing_parts_rules.rs`, `modular_pricing_rules.rs`) and the bad-debt cover rules
//! (`dust_cover_rules.rs`, `dust_settle_fact_rules.rs`, `modular_cover_rules.rs`, `share_sum_rules.rs`):
//! the price a borrower's new deposit needs, the dust write-off, the cover step and criteria, the cover's
//! share sums, and the fee claim's cap.

use insurance_fund_interface::{InsuranceFundClient, IssueRequestResult};
use market::{
    constants::{BPS_FACTOR, POOL_STATUS_ALL_ENABLED, SECONDS_PER_DAY},
    error::MCError,
    obligation::{
        BorrowPosition, DepositPosition, Obligation, ObligationKey,
        compute_min_collateral_threshold_scaled,
    },
    oracle::Prices,
    pool::{Pool, PoolConfig, PoolStatus},
    processors::{
        issue_cover_borrow, process_claim_cover_bad_debt_results, process_deposit,
        process_submit_requests_batch,
    },
    request::{Request, StandardRequest},
};
use sep_40_oracle::{Asset, PriceData};
use soroban_sdk::{
    Address, Env, String as SorobanString, Symbol, Vec, contract, contractimpl, map as smap,
    testutils::{Address as _, Ledger},
    vec as svec,
};

use crate::{
    DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture,
    bad_debt::{ONE, set_5_usd_dust_threshold},
    certora_props_modular_admin::every_entry,
};

/// A dollar at the feed's 14 decimals.
const DOLLAR: i128 = 1_00000000000000;

/// A feed that prices only the assets it was told about, so one pool can go unpriced while the
/// others keep their prices; the fixture's feed prices all three together.
#[contract]
pub struct PartialFeed;

#[contractimpl]
impl PartialFeed {
    pub fn know(e: Env, asset: Address, price: i128) {
        e.storage().instance().set(&asset, &price);
    }
    pub fn decimals(_e: Env) -> u32 {
        14
    }
    pub fn lastprice(e: Env, asset: Asset) -> Option<PriceData> {
        let Asset::Stellar(address) = asset else { return None };
        e.storage()
            .instance()
            .get::<_, i128>(&address)
            .map(|price| PriceData { price, timestamp: e.ledger().timestamp() })
    }
    pub fn resolution(_e: Env) -> u32 {
        300
    }
    pub fn base(e: Env) -> Asset {
        Asset::Other(Symbol::new(&e, "USD"))
    }
    pub fn assets(e: Env) -> Vec<Asset> {
        svec![&e]
    }
}

fn flat<T>(
    outcome: Result<
        Result<T, soroban_sdk::ConversionError>,
        Result<MCError, soroban_sdk::InvokeError>,
    >,
) -> Result<T, MCError> {
    match outcome {
        Ok(Ok(value)) => Ok(value),
        Err(Ok(error)) => Err(error),
        Ok(Err(error)) => panic!("conversion error {error:?}"),
        Err(Err(error)) => panic!("invoke error {error:?}"),
    }
}

/// GOLD, BTC and USDC prices in the fixture feed's order, a second later so the stamps are fresh.
fn set_prices(f: &TestMarketFixture, gold: i128, btc: i128, usdc: i128) {
    f.oracle_client.set_price_stable(&svec![&f.e, gold, btc, usdc]);
    f.e.ledger().with_mut(|li| li.timestamp += 1);
}

struct Scene<'a> {
    f: TestMarketFixture<'a>,
    borrower: ObligationKey,
    lender: ObligationKey,
}

/// A borrower owing USDC against GOLD, a lender owing nothing, and a feed that has forgotten BTC.
fn unpriced_btc() -> Scene<'static> {
    let f = TestMarketFixture::new();
    let (borrower, lender) =
        (ObligationKey::new(f.users[0].clone()), ObligationKey::new(f.users[1].clone()));
    let c = &f.contract_client;
    c.deposit(&lender, &f.usdc_pool_address, &(10 * DEFAULT_DEPOSIT_AMOUNT), &None);
    c.add_collateral(&borrower, &f.gold_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    c.borrow(&borrower, &f.usdc_pool_address, &(DEFAULT_DEPOSIT_AMOUNT / 2), &None);

    let feed = f.e.register(PartialFeed, ());
    let known = PartialFeedClient::new(&f.e, &feed);
    known.know(&f.gold_pool_address, &DOLLAR);
    known.know(&f.usdc_pool_address, &DOLLAR);
    f.e.as_contract(&f.contract_id, || market::storage::set_oracle(&f.e, &feed));

    Scene { f, borrower, lender }
}

#[test]
fn prop_the_pricing_gate_reads_a_price_exactly_when_the_obligation_borrows() {
    let s = unpriced_btc();
    let (e, id) = (&s.f.e, &s.f.contract_id);

    for (key, borrows) in [(&s.borrower, true), (&s.lender, false)] {
        for (pool_address, priced) in
            [(&s.f.btc_pool_address, false), (&s.f.usdc_pool_address, true)]
        {
            let outcome = e.as_contract(id, || {
                let obligation = Obligation::try_get(e, key).unwrap();
                let pool = Pool::try_get(e, pool_address).unwrap();
                obligation.require_priced_if_borrowing(e, &mut Prices::new(e), &pool)
            });
            let want =
                if borrows && !priced { Err(MCError::OracleDoesNotKnowAssetPrice) } else { Ok(()) };
            assert_eq!(outcome, want, "borrows {borrows}, priced {priced}");
        }
    }
}

#[test]
fn prop_a_borrowers_deposit_is_refused_while_its_pool_has_no_price() {
    let s = unpriced_btc();
    let btc = &s.f.btc_pool_address;

    assert_eq!(
        flat(s.f.contract_client.try_deposit(&s.borrower, btc, &1_000, &None)),
        Err(MCError::OracleDoesNotKnowAssetPrice)
    );
    assert_eq!(flat(s.f.contract_client.try_deposit(&s.lender, btc, &1_000, &None)), Ok(()));
}

#[test]
fn prop_a_borrowers_added_collateral_is_refused_while_its_pool_has_no_price() {
    let s = unpriced_btc();
    let btc = &s.f.btc_pool_address;

    assert_eq!(
        flat(s.f.contract_client.try_add_collateral(&s.borrower, btc, &1_000, &None)),
        Err(MCError::OracleDoesNotKnowAssetPrice)
    );
    assert_eq!(flat(s.f.contract_client.try_add_collateral(&s.lender, btc, &1_000, &None)), Ok(()));
}

#[test]
fn prop_a_borrowers_batch_leg_is_refused_while_its_pool_has_no_price() {
    let s = unpriced_btc();
    let leg = || StandardRequest { amount: 1_000, pool_address: s.f.btc_pool_address.clone() };

    for request in [Request::Deposit(leg()), Request::AddCollateral(leg())] {
        assert_eq!(
            flat(s.f.contract_client.try_submit_requests_batch(
                &s.borrower,
                &svec![&s.f.e, request],
                &None
            )),
            Err(MCError::OracleDoesNotKnowAssetPrice)
        );
    }
    assert_eq!(
        flat(s.f.contract_client.try_submit_requests_batch(
            &s.lender,
            &svec![&s.f.e, Request::Deposit(leg())],
            &None
        )),
        Ok(())
    );
}

/// A borrower left with a dust debt and no collateral, in a pool whose take-rate claim a week of
/// accrual lifts above its cash: the state the dust branch of `issue_cover_bad_debt` settles.
fn dust_wipe_out(f: &TestMarketFixture) -> (ObligationKey, ObligationKey) {
    set_5_usd_dust_threshold(f);
    let (borrower, lender) =
        (ObligationKey::new(f.users[0].clone()), ObligationKey::new(f.users[1].clone()));
    let (usdc, gold) = (&f.usdc_pool_address, &f.gold_pool_address);
    let c = &f.contract_client;
    c.set_take_rate_fees_beneficiaries(usdc, &smap![&f.e, (f.users[4].clone(), 10_000)]);
    c.add_collateral(&borrower, gold, &(10 * ONE), &None);
    c.deposit(&lender, usdc, &DEFAULT_DEPOSIT_AMOUNT, &None);
    c.borrow(&borrower, usdc, &i128::MAX, &None);
    c.withdraw(&lender, usdc, &i128::MAX, &None);
    f.e.ledger().with_mut(|li| li.timestamp += 7 * SECONDS_PER_DAY);
    c.refresh_pool(usdc);
    // A ten-thousandth of a cent per GOLD: a 100-stroop repay then seizes all the collateral.
    set_prices(f, 100_000_000, DOLLAR, DOLLAR);
    c.liquidate(&f.users[2], &borrower, usdc, gold, &100, &0);

    (borrower, lender)
}

#[test]
fn prop_a_dust_debt_is_written_off_with_no_coverage_and_no_lock() {
    let f = TestMarketFixture::new();
    let (borrower, _) = dust_wipe_out(&f);
    let before = f.contract_client.get_pool(&f.usdc_pool_address);
    assert!(before.total_borrowed > 0, "the scene left no debt to write off");

    f.contract_client.issue_cover_bad_debt(&borrower);

    let after = f.contract_client.get_pool(&f.usdc_pool_address);
    assert_eq!(after.bad_debt_request_count, 0, "the fund was asked for a dust debt");
    assert_eq!(after.bad_debt_lock_d, 0, "a dust write-off shut the pool");
    assert_eq!(after.total_available, before.total_available, "coverage was credited");
    assert_eq!(after.total_borrowed, 0, "the debt was not written off");
    assert_eq!(after.total_d_tokens, 0, "the debt shares outlived the write-off");
    assert!(
        f.contract_client.try_get_user_obligation(&borrower).is_err(),
        "the obligation outlived the write-off that emptied it"
    );
}

/// Covers the above-floor and unpriceable cases; the floor-0 case is
/// `prop_a_recorded_cover_writes_off_nothing_and_only_shuts_the_pool`.
#[test]
fn prop_a_debt_the_floor_does_not_cover_goes_to_the_fund() {
    // Above the floor: 6 dollars of debt against 4 dollars of collateral, at a 5-dollar floor.
    let f = TestMarketFixture::new();
    set_5_usd_dust_threshold(&f);
    let (lender, borrower) =
        (ObligationKey::new(f.users[0].clone()), ObligationKey::new(f.users[1].clone()));
    let c = &f.contract_client;
    c.deposit(&lender, &f.usdc_pool_address, &(100 * ONE), &None);
    c.add_collateral(&borrower, &f.gold_pool_address, &(20 * ONE), &None);
    c.borrow(&borrower, &f.usdc_pool_address, &(6 * ONE), &None);
    set_prices(&f, 20_000_000_000_000, DOLLAR, DOLLAR);
    // The cover accrues its pools first; refreshing now leaves it nothing to add.
    c.refresh_pool(&f.usdc_pool_address);
    let before = c.get_pool(&f.usdc_pool_address);

    c.issue_cover_bad_debt(&borrower);

    let after = c.get_pool(&f.usdc_pool_address);
    assert_eq!(after.bad_debt_request_count, before.bad_debt_request_count + 1);
    assert!(after.bad_debt_lock_d > f.e.ledger().timestamp());
    assert_eq!(after.total_borrowed, before.total_borrowed, "a filed claim wrote debt off");
    assert_eq!(after.total_available, before.total_available);

    // Unpriceable: a dust-sized debt the feed will not price still goes to the fund.
    let f = TestMarketFixture::new();
    set_5_usd_dust_threshold(&f);
    let (lender, borrower) =
        (ObligationKey::new(f.users[0].clone()), ObligationKey::new(f.users[1].clone()));
    let c = &f.contract_client;
    c.deposit(&lender, &f.usdc_pool_address, &(100 * ONE), &None);
    c.add_collateral(&borrower, &f.gold_pool_address, &(10 * ONE), &None);
    c.borrow(&borrower, &f.usdc_pool_address, &ONE, &None);
    set_prices(&f, 1, DOLLAR, 0);
    c.refresh_pool(&f.usdc_pool_address);
    let before = c.get_pool(&f.usdc_pool_address);

    c.issue_cover_bad_debt(&borrower);

    let after = c.get_pool(&f.usdc_pool_address);
    assert_eq!(after.bad_debt_request_count, 1, "an unpriceable debt was taken for dust");
    assert_eq!(after.total_borrowed, before.total_borrowed, "a filed claim wrote debt off");
    assert!(after.bad_debt_lock_d > 0);
}

#[test]
fn prop_a_cover_write_off_leaves_the_fee_claim_within_the_backing() {
    let f = TestMarketFixture::new();
    let (borrower, _) = dust_wipe_out(&f);
    let before = f.contract_client.get_pool(&f.usdc_pool_address);

    f.contract_client.issue_cover_bad_debt(&borrower);

    let after = f.contract_client.get_pool(&f.usdc_pool_address);
    assert!(before.take_rate_fees_sum > after.total_available, "the cap was never needed");
    assert!(after.take_rate_fees_sum <= after.total_available + after.total_borrowed);
    assert!(after.take_rate_fees_sum <= before.take_rate_fees_sum);
}

#[test]
fn prop_capping_the_fee_claim_keeps_it_within_the_pools_backing() {
    let f = TestMarketFixture::new();
    let (lender, borrower) =
        (ObligationKey::new(f.users[0].clone()), ObligationKey::new(f.users[1].clone()));
    let c = &f.contract_client;
    c.deposit(&lender, &f.usdc_pool_address, &(10 * DEFAULT_DEPOSIT_AMOUNT), &None);
    c.add_collateral(&borrower, &f.gold_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    c.borrow(&borrower, &f.usdc_pool_address, &(DEFAULT_DEPOSIT_AMOUNT / 2), &None);
    let pool = c.get_pool(&f.usdc_pool_address);
    let backing = pool.total_available + pool.total_borrowed;
    assert!(backing > 1, "the pool holds nothing, so the cap has no room to measure");

    for claim in [0, 1, backing - 1, backing, backing + 1, i128::MAX] {
        let mut capped = pool.clone();
        capped.take_rate_fees_sum = claim;

        assert_eq!(capped.cap_take_rate_fees_at_backing(), Ok(()));

        assert_eq!(capped.take_rate_fees_sum, claim.min(backing), "claim {claim}");
        assert!(capped.take_rate_fees_sum <= claim);
        assert_eq!(capped.total_available, pool.total_available);
        assert_eq!(capped.total_borrowed, pool.total_borrowed);
        assert_eq!(capped.total_j_tokens, pool.total_j_tokens);
        assert_eq!(capped.total_d_tokens, pool.total_d_tokens);
        assert_eq!(capped.total_collateral, pool.total_collateral);
        assert_eq!(capped.operation_fees_sum, pool.operation_fees_sum);
        assert_eq!(capped.bad_debt_request_count, pool.bad_debt_request_count);
        assert_eq!(capped.bad_debt_lock_d, pool.bad_debt_lock_d);
    }

    let mut overflowing = pool.clone();
    overflowing.total_available = i128::MAX;
    overflowing.total_borrowed = 1;
    assert_eq!(overflowing.cap_take_rate_fees_at_backing(), Err(MCError::OverOrUnderflow));
}

#[test]
fn prop_a_settlement_leaves_the_fee_claim_within_the_backing() {
    let f = TestMarketFixture::new();
    let (borrower, lender) =
        (ObligationKey::new(f.users[0].clone()), ObligationKey::new(f.users[1].clone()));
    let (usdc, gold) = (&f.usdc_pool_address, &f.gold_pool_address);
    let c = &f.contract_client;
    let _ = &lender;
    c.set_take_rate_fees_beneficiaries(usdc, &smap![&f.e, (f.users[4].clone(), 10_000)]);
    c.add_collateral(&borrower, gold, &(2 * DEFAULT_DEPOSIT_AMOUNT), &None);
    c.deposit(&lender, usdc, &DEFAULT_DEPOSIT_AMOUNT, &None);
    c.borrow(&borrower, usdc, &i128::MAX, &None);
    c.withdraw(&lender, usdc, &i128::MAX, &None);
    f.e.ledger().with_mut(|li| li.timestamp += 7 * SECONDS_PER_DAY);
    c.refresh_pool(usdc);
    set_prices(&f, 1_00000000000, DOLLAR, DOLLAR);
    c.liquidate(&f.users[2], &borrower, usdc, gold, &100, &0);
    let before = c.get_pool(usdc);

    c.issue_cover_bad_debt(&borrower);
    assert_eq!(c.get_pool(usdc).bad_debt_request_count, 1, "the claim was never filed");
    f.controlled_insurance_fund_client.mark_ready(&0, &0);
    c.claim_cover_bad_debt_results(&borrower);

    let after = c.get_pool(usdc);
    assert!(
        before.take_rate_fees_sum > after.total_available + after.total_borrowed,
        "the cap was never needed"
    );
    assert!(after.take_rate_fees_sum <= after.total_available + after.total_borrowed);
}

/// The rule's own seeding: a `nondet_pool`-shaped pool with a pending request, debt shares and a fee claim that
/// the write-off may leave above the backing, and one borrow whose expired request the fund no longer holds, so the
/// claim pass settles it at zero. Each settlement reaches its write and leaves the claim within the backing.
#[test]
fn prop_a_settlement_leaves_the_fee_claim_within_the_backing_as_seeded() {
    for (requests, fees) in [(1u32, 50i128), (1, 900), (3, 900)] {
        let f = TestMarketFixture::new();
        f.e.as_contract(&f.contract_id, || {
            let e = &f.e;
            let now = e.ledger().timestamp();
            market::storage::set_insurance_fund(e, &f.insurance_fund);
            let address = Address::generate(e);
            // Stamped now, so the claim pass's accrual hands the seeded totals to the settlement.
            let pool = Pool {
                pool_address: address.clone(),
                token_address: address.clone(),
                token_symbol: SorobanString::from_str(e, "S"),
                token_decimals: 7,
                total_borrowed: 1_000,
                total_d_tokens: 1_000,
                total_j_tokens: 0,
                total_available: 100,
                total_collateral: 0,
                name: SorobanString::from_str(e, "N"),
                config: PoolConfig {
                    status: PoolStatus { flags: POOL_STATUS_ALL_ENABLED },
                    ..Default::default()
                },
                last_accrual_timestamp: now,
                borrow_apr_bps: 0,
                supply_apr_bps: 0,
                operation_fees_sum: 0,
                take_rate_fees_sum: fees,
                interest_rate_modifier_bps: 0,
                farm_supply: None,
                farm_debt: None,
                bad_debt_lock_d: now + 3_600,
                bad_debt_request_count: requests,
            };
            market::storage::set_pool(e, &address, &pool);

            let mut obligation = Obligation::new(e);
            obligation
                .borrows
                .set(address.clone(), BorrowPosition { d_tokens: 400, ..Default::default() });
            obligation.insurance_fund_requests_ids.set((address.clone(), 0u64), now);
            obligation.positions_count = 1;
            let key = ObligationKey::new(Address::generate(e));
            obligation.set(e, &key);

            assert_eq!(process_claim_cover_bad_debt_results(e, key), Ok(()));

            let after = Pool::try_get(e, &address).unwrap();
            let backing = after.total_available + after.total_borrowed;
            assert_eq!(after.bad_debt_request_count, requests - 1, "the settlement never wrote");
            assert_eq!(backing, 700);
            assert_eq!(after.take_rate_fees_sum, fees.min(backing));
        });
    }
}

#[test]
fn prop_the_pricing_gate_returns_a_borrowers_price_read() {
    let s = unpriced_btc();
    let (e, id) = (&s.f.e, &s.f.contract_id);

    for (pool_address, priced) in [(&s.f.btc_pool_address, false), (&s.f.usdc_pool_address, true)] {
        let (outcome, read) = e.as_contract(id, || {
            let obligation = Obligation::try_get(e, &s.borrower).unwrap();
            let pool = Pool::try_get(e, pool_address).unwrap();
            let read = market::oracle::get_asset_price(e, &mut Prices::new(e), &pool.token_address);
            (obligation.require_priced_if_borrowing(e, &mut Prices::new(e), &pool), read)
        });
        assert_eq!(outcome, read.map(|_| ()), "priced {priced}");
        assert_eq!(outcome.is_ok(), priced);
    }
}

#[test]
fn prop_the_pricing_gate_admits_a_debt_free_obligation() {
    let s = unpriced_btc();
    let (e, id) = (&s.f.e, &s.f.contract_id);

    for pool_address in [&s.f.btc_pool_address, &s.f.usdc_pool_address] {
        let outcome = e.as_contract(id, || {
            let obligation = Obligation::try_get(e, &s.lender).unwrap();
            let pool = Pool::try_get(e, pool_address).unwrap();
            obligation.require_priced_if_borrowing(e, &mut Prices::new(e), &pool)
        });
        assert_eq!(outcome, Ok(()));
    }
}

#[test]
fn prop_a_borrowers_deposit_into_an_unpriced_pool_is_refused() {
    let s = unpriced_btc();
    assert_eq!(
        flat(s.f.contract_client.try_deposit(&s.borrower, &s.f.btc_pool_address, &1_000, &None)),
        Err(MCError::OracleDoesNotKnowAssetPrice)
    );
}

#[test]
fn prop_a_debt_free_deposit_into_an_unpriced_pool_is_not_refused_for_its_price() {
    let s = unpriced_btc();
    assert_eq!(
        flat(s.f.contract_client.try_deposit(&s.lender, &s.f.btc_pool_address, &1_000, &None)),
        Ok(())
    );
}

#[test]
fn prop_a_borrowers_collateral_into_an_unpriced_pool_is_refused() {
    let s = unpriced_btc();
    assert_eq!(
        flat(s.f.contract_client.try_add_collateral(
            &s.borrower,
            &s.f.btc_pool_address,
            &1_000,
            &None
        )),
        Err(MCError::OracleDoesNotKnowAssetPrice)
    );
}

#[test]
fn prop_debt_free_collateral_into_an_unpriced_pool_is_not_refused_for_its_price() {
    let s = unpriced_btc();
    assert_eq!(
        flat(s.f.contract_client.try_add_collateral(
            &s.lender,
            &s.f.btc_pool_address,
            &1_000,
            &None
        )),
        Ok(())
    );
}

fn batch_leg_outcome(collateral: bool) -> Result<(), MCError> {
    let s = unpriced_btc();
    let leg = StandardRequest { amount: 1_000, pool_address: s.f.btc_pool_address.clone() };
    let request = if collateral { Request::AddCollateral(leg) } else { Request::Deposit(leg) };
    flat(s.f.contract_client.try_submit_requests_batch(&s.borrower, &svec![&s.f.e, request], &None))
}

#[test]
fn prop_a_borrowers_batch_deposit_leg_into_an_unpriced_pool_is_refused() {
    assert_eq!(batch_leg_outcome(false), Err(MCError::OracleDoesNotKnowAssetPrice));
}

#[test]
fn prop_a_borrowers_batch_collateral_leg_into_an_unpriced_pool_is_refused() {
    assert_eq!(batch_leg_outcome(true), Err(MCError::OracleDoesNotKnowAssetPrice));
}

/// What a borrower's refused call into `pool_address` could have written: its obligation and that pool.
fn stored(s: &Scene, pool_address: &Address) -> (Obligation, Pool) {
    s.f.e.as_contract(&s.f.contract_id, || {
        (
            Obligation::try_get(&s.f.e, &s.borrower).unwrap(),
            Pool::try_get(&s.f.e, pool_address).unwrap(),
        )
    })
}

/// The borrower's pricing gate on the unpriced BTC pool, asked inside the market.
fn btc_gate(s: &Scene) -> Result<(), MCError> {
    let (e, btc) = (&s.f.e, &s.f.btc_pool_address);
    e.as_contract(&s.f.contract_id, || {
        let obligation = Obligation::try_get(e, &s.borrower).unwrap();
        let pool = Pool::try_get(e, btc).unwrap();
        obligation.require_priced_if_borrowing(e, &mut Prices::new(e), &pool)
    })
}

/// **The pricing gate reads only whether its obligation borrows, its pool's token and its price
/// map.** Two borrowing obligations and two pools sharing a token, the second at another address,
/// stamp and config, answer alike under an empty and a priced map, and the stored obligation and pool
/// stay as they were.
#[test]
fn prop_the_pricing_gate_reads_only_its_borrow_flag_token_and_map_and_writes_nothing() {
    let s = unpriced_btc();
    let (e, id) = (&s.f.e, &s.f.contract_id);

    for pool_address in [&s.f.btc_pool_address, &s.f.usdc_pool_address] {
        let before = stored(&s, pool_address);
        e.as_contract(id, || {
            let borrower = Obligation::try_get(e, &s.borrower).unwrap();
            let mut other = Obligation::new(e);
            other.borrows.set(s.f.gold_pool_address.clone(), BorrowPosition::default());
            let pool = Pool::try_get(e, pool_address).unwrap();
            let mut moved = pool.clone();
            moved.pool_address = Address::generate(e);
            moved.last_accrual_timestamp = pool.last_accrual_timestamp + 86_400;
            moved.config.status.flags = 0;
            moved.config.health_config.open_ltv_bps = 0;
            moved.config.fee_config.deposit_fee_bps = 9_999;
            for map in [Prices::new(e), smap![e, (pool.token_address.clone(), DOLLAR)]] {
                assert_eq!(
                    borrower.require_priced_if_borrowing(e, &mut map.clone(), &pool),
                    other.require_priced_if_borrowing(e, &mut map.clone(), &moved),
                );
            }
        });
        assert_eq!(stored(&s, pool_address), before);
    }
}

/// **The pricing gate leaves every entry the contract holds**: the borrower's and an empty obligation's gate on the
/// unpriced BTC pool and the priced USDC one, under an empty and a priced map.
#[test]
fn prop_the_pricing_gate_leaves_every_market_entry_as_it_was() {
    let s = unpriced_btc();
    let (e, id) = (&s.f.e, &s.f.contract_id);
    let before = e.as_contract(id, || every_entry(e));
    let mut refused = 0;
    e.as_contract(id, || {
        for obligation in [Obligation::try_get(e, &s.borrower).unwrap(), Obligation::new(e)] {
            for pool_address in [&s.f.btc_pool_address, &s.f.usdc_pool_address] {
                let pool = Pool::try_get(e, pool_address).unwrap();
                for map in [Prices::new(e), smap![e, (pool.token_address.clone(), DOLLAR)]] {
                    let outcome =
                        obligation.require_priced_if_borrowing(e, &mut map.clone(), &pool);
                    refused += outcome.is_err() as u32;
                }
            }
        }
    });
    assert_eq!(e.as_contract(id, || every_entry(e)), before);
    assert!(refused > 0, "no gate refused, so no refusal's frame was checked");
}

// Runs inside the market: a client refusal would roll back any write made before the gate.
#[test]
fn prop_a_borrowers_deposit_answers_its_pricing_gates_refusal_before_writing() {
    let s = unpriced_btc();
    let (e, btc) = (&s.f.e, &s.f.btc_pool_address);
    let gate = btc_gate(&s);
    assert_eq!(gate, Err(MCError::OracleDoesNotKnowAssetPrice));
    let before = stored(&s, btc);

    let outcome = e.as_contract(&s.f.contract_id, || {
        process_deposit(e, &mut Prices::new(e), &s.borrower, btc, 1_000, &None).err()
    });

    assert_eq!(outcome, gate.err());
    assert_eq!(stored(&s, btc), before, "the deposit wrote before its gate refused");
}

fn batch_leg_answers_the_gate(collateral: bool) {
    let s = unpriced_btc();
    let (e, btc) = (&s.f.e, &s.f.btc_pool_address);
    let gate = btc_gate(&s);
    assert_eq!(gate, Err(MCError::OracleDoesNotKnowAssetPrice));
    let before = stored(&s, btc);
    let leg = StandardRequest { amount: 1_000, pool_address: btc.clone() };
    let request = if collateral { Request::AddCollateral(leg) } else { Request::Deposit(leg) };

    let outcome = e.as_contract(&s.f.contract_id, || {
        process_submit_requests_batch(e, &svec![e, request], &s.borrower, &None)
    });

    assert_eq!(outcome, gate);
    assert_eq!(stored(&s, btc), before, "the leg wrote before its gate refused");
}

#[test]
fn prop_a_borrowers_batch_deposit_leg_answers_its_pricing_gates_refusal_before_writing() {
    batch_leg_answers_the_gate(false);
}

#[test]
fn prop_a_borrowers_batch_collateral_leg_answers_its_pricing_gates_refusal_before_writing() {
    batch_leg_answers_the_gate(true);
}

/// What one cover step on a position left, run inside the market as `issue_cover_bad_debt` runs it:
/// its outcome, the obligation, the removal list, and the pool before and after.
struct StepRun {
    outcome: Result<(), MCError>,
    obligation: Obligation,
    queued: Vec<Address>,
    before: Pool,
    after: Pool,
    dust: bool,
}

fn run_cover_step(
    f: &TestMarketFixture,
    borrower: &ObligationKey,
    pool_address: &Address,
    cached: bool,
) -> StepRun {
    run_cover_step_at(f, borrower, pool_address, cached, None)
}

/// `run_cover_step` handed `floor`, or the processor's own for `None`.
fn run_cover_step_at(
    f: &TestMarketFixture,
    borrower: &ObligationKey,
    pool_address: &Address,
    cached: bool,
    floor: Option<i128>,
) -> StepRun {
    let e = &f.e;
    e.as_contract(&f.contract_id, || {
        let mut obligation = Obligation::try_get(e, borrower).unwrap();
        let position = obligation.borrows.get(pool_address.clone()).unwrap();
        let before = Pool::try_get(e, pool_address).unwrap();
        let floor = floor.unwrap_or_else(|| compute_min_collateral_threshold_scaled(e).unwrap());
        let debt = before.compute_tokens_from_d_tokens_ceil(e, position.d_tokens).unwrap();
        let value = market::oracle::get_asset_value_ceil(
            e,
            &mut Prices::new(e),
            debt,
            &before.token_address,
            before.token_decimals,
        );
        let dust = floor > 0 && matches!(value, Ok(value) if value <= floor);
        let mut prices = Prices::new(e);
        if cached {
            let _ = market::oracle::get_asset_price(e, &mut prices, &before.token_address);
        }
        let client = InsuranceFundClient::new(e, &market::storage::get_insurance_fund(e));
        let mut queued = Vec::new(e);
        let outcome = issue_cover_borrow(
            e,
            borrower.clone(),
            &mut obligation,
            &client,
            &mut prices,
            floor,
            pool_address.clone(),
            position,
            &mut queued,
        );
        let after = Pool::try_get(e, pool_address).unwrap();
        StepRun { outcome, obligation, queued, before, after, dust }
    })
}

/// A borrower owing 6 dollars against 4 of GOLD at a 5-dollar floor, accrued to this ledger.
fn above_the_floor(f: &TestMarketFixture) -> ObligationKey {
    set_5_usd_dust_threshold(f);
    let (lender, borrower) =
        (ObligationKey::new(f.users[0].clone()), ObligationKey::new(f.users[1].clone()));
    let c = &f.contract_client;
    c.deposit(&lender, &f.usdc_pool_address, &(100 * ONE), &None);
    c.add_collateral(&borrower, &f.gold_pool_address, &(20 * ONE), &None);
    c.borrow(&borrower, &f.usdc_pool_address, &(6 * ONE), &None);
    set_prices(f, 20_000_000_000_000, DOLLAR, DOLLAR);
    c.refresh_pool(&f.usdc_pool_address);
    borrower
}

/// A dust-sized debt the feed will not price, at a 5-dollar floor.
fn unpriceable_debt(f: &TestMarketFixture) -> ObligationKey {
    set_5_usd_dust_threshold(f);
    let (lender, borrower) =
        (ObligationKey::new(f.users[0].clone()), ObligationKey::new(f.users[1].clone()));
    let c = &f.contract_client;
    c.deposit(&lender, &f.usdc_pool_address, &(100 * ONE), &None);
    c.add_collateral(&borrower, &f.gold_pool_address, &(10 * ONE), &None);
    c.borrow(&borrower, &f.usdc_pool_address, &ONE, &None);
    set_prices(f, 1, DOLLAR, 0);
    c.refresh_pool(&f.usdc_pool_address);
    borrower
}

#[test]
fn prop_a_dust_cover_step_writes_the_debt_off_with_no_coverage_and_no_lock() {
    for cached in [false, true] {
        let f = TestMarketFixture::new();
        let (borrower, _) = dust_wipe_out(&f);
        let run = run_cover_step(&f, &borrower, &f.usdc_pool_address, cached);
        wrote_the_debt_off(&f, &run);
    }
}

fn wrote_the_debt_off(f: &TestMarketFixture, run: &StepRun) {
    assert!(run.dust, "the scene's debt is not dust");
    assert_eq!(run.outcome, Ok(()));

    let debt = run.before.total_borrowed - run.after.total_borrowed;
    assert!(debt > 0, "the debt was not written off");
    assert_eq!(run.after.bad_debt_request_count, run.before.bad_debt_request_count);
    assert_eq!(run.after.bad_debt_lock_d, run.before.bad_debt_lock_d);
    assert_eq!(run.after.total_available, run.before.total_available);
    assert_eq!(run.after.total_d_tokens, 0);
    assert_eq!(run.queued, svec![&f.e, f.usdc_pool_address.clone()]);
    assert!(run.obligation.insurance_fund_requests_ids.is_empty());
}

/// The ceiling value of the USDC debt `scene` leaves its borrower, as the dust test reads it.
fn debt_value(scene: fn(&TestMarketFixture) -> ObligationKey) -> i128 {
    let f = TestMarketFixture::new();
    let borrower = scene(&f);
    let e = &f.e;
    e.as_contract(&f.contract_id, || {
        let d_tokens =
            Obligation::try_get(e, &borrower).unwrap().borrows.get(f.usdc_pool_address.clone());
        let pool = Pool::try_get(e, &f.usdc_pool_address).unwrap();
        let debt = pool.compute_tokens_from_d_tokens_ceil(e, d_tokens.unwrap().d_tokens).unwrap();
        market::oracle::get_asset_value_ceil(
            e,
            &mut Prices::new(e),
            debt,
            &pool.token_address,
            pool.token_decimals,
        )
        .unwrap()
    })
}

fn dust_borrower(f: &TestMarketFixture) -> ObligationKey {
    dust_wipe_out(f).0
}

/// One step on a fresh `scene` at `floor`, or at the processor's own for `None`.
fn step_at(
    scene: fn(&TestMarketFixture) -> ObligationKey,
    floor: Option<i128>,
) -> (TestMarketFixture<'static>, StepRun) {
    let f = TestMarketFixture::new();
    let borrower = scene(&f);
    let run = run_cover_step_at(&f, &borrower, &f.usdc_pool_address, false, floor);
    (f, run)
}

#[test]
fn prop_a_dust_cover_step_at_any_floor_writes_the_debt_off_with_no_coverage_and_no_lock() {
    let value = debt_value(dust_borrower);
    assert!(value > 0);
    for floor in [None, Some(value), Some(i128::MAX)] {
        let (f, run) = step_at(dust_borrower, floor);
        wrote_the_debt_off(&f, &run);
    }
}

#[test]
fn prop_a_cover_step_the_floor_does_not_cover_files_a_claim_and_writes_nothing_off() {
    for (scene, cached) in [
        (above_the_floor as fn(&TestMarketFixture) -> ObligationKey, false),
        (above_the_floor, true),
        (unpriceable_debt, false),
    ] {
        let f = TestMarketFixture::new();
        let borrower = scene(&f);
        let run = run_cover_step(&f, &borrower, &f.usdc_pool_address, cached);
        filed_a_claim(&f, &run);
    }
}

fn filed_a_claim(f: &TestMarketFixture, run: &StepRun) {
    assert!(!run.dust, "the scene's debt is dust");
    assert_eq!(run.outcome, Ok(()));

    assert_eq!(run.after.bad_debt_request_count, run.before.bad_debt_request_count + 1);
    assert!(run.after.bad_debt_lock_d > f.e.ledger().timestamp());
    assert_eq!(run.after.total_available, run.before.total_available);
    assert_eq!(run.after.total_borrowed, run.before.total_borrowed);
    assert_eq!(run.after.total_d_tokens, run.before.total_d_tokens);
    assert!(run.queued.is_empty());
    assert_eq!(run.obligation.insurance_fund_requests_ids.len(), 1);
}

#[test]
fn prop_a_priced_cover_step_the_floor_does_not_cover_files_a_claim_and_writes_nothing_off() {
    let value = debt_value(above_the_floor);
    for floor in [None, Some(value - 1), Some(0), Some(-1)] {
        let (f, run) = step_at(above_the_floor, floor);
        filed_a_claim(&f, &run);
    }
    // At a floor of zero nothing is dust, the dust scene's debt included.
    let (f, run) = step_at(dust_borrower, Some(0));
    filed_a_claim(&f, &run);
}

#[test]
fn prop_an_unpriceable_cover_step_files_a_claim_and_writes_nothing_off() {
    for floor in [None, Some(i128::MAX)] {
        let (f, run) = step_at(unpriceable_debt, floor);
        filed_a_claim(&f, &run);
    }
}

#[test]
fn prop_a_cover_step_leaves_the_fee_claim_within_the_backing() {
    let f = TestMarketFixture::new();
    let (borrower, _) = dust_wipe_out(&f);
    let run = run_cover_step(&f, &borrower, &f.usdc_pool_address, false);
    assert!(run.before.take_rate_fees_sum > run.after.total_available, "the cap was never needed");
    kept_the_fee_claim_within_the_backing(&run);
}

fn kept_the_fee_claim_within_the_backing(run: &StepRun) {
    assert_eq!(run.outcome, Ok(()));
    assert!(run.after.take_rate_fees_sum <= run.after.total_available + run.after.total_borrowed);
    assert!(run.after.take_rate_fees_sum <= run.before.take_rate_fees_sum);
}

#[test]
fn prop_a_dust_cover_step_leaves_the_fee_claim_within_the_backing() {
    for floor in [None, Some(i128::MAX)] {
        let (_, run) = step_at(dust_borrower, floor);
        assert!(run.dust);
        assert!(
            run.before.take_rate_fees_sum > run.after.total_available,
            "the cap was never needed"
        );
        kept_the_fee_claim_within_the_backing(&run);
    }
}

#[test]
fn prop_a_priced_cover_step_above_its_floor_leaves_the_fee_claim_within_the_backing() {
    for (scene, floor) in [
        (dust_borrower as fn(&TestMarketFixture) -> ObligationKey, Some(0)),
        (above_the_floor, None),
    ] {
        let (_, run) = step_at(scene, floor);
        assert!(!run.dust);
        kept_the_fee_claim_within_the_backing(&run);
    }
}

#[test]
fn prop_an_unpriceable_cover_step_leaves_the_fee_claim_within_the_backing() {
    for floor in [None, Some(i128::MAX)] {
        let (_, run) = step_at(unpriceable_debt, floor);
        assert!(!run.dust);
        kept_the_fee_claim_within_the_backing(&run);
    }
}

#[test]
fn prop_a_single_borrow_cover_keeps_exactly_what_its_one_step_left() {
    // Dust: the step queues the position and files nothing, so the obligation goes.
    let f = TestMarketFixture::new();
    let (borrower, _) = dust_wipe_out(&f);
    let held = f.contract_client.get_user_obligation(&borrower);
    assert_eq!(held.borrows.len(), 1);
    assert!(held.deposits.is_empty());
    f.contract_client.issue_cover_bad_debt(&borrower);
    assert!(f.contract_client.try_get_user_obligation(&borrower).is_err());

    // Above the floor: the step keeps the position and files one request, which the obligation keeps.
    let f = TestMarketFixture::new();
    let borrower = above_the_floor(&f);
    let held = f.contract_client.get_user_obligation(&borrower);
    let position = held.borrows.get(f.usdc_pool_address.clone()).unwrap();
    let run = {
        let twin = TestMarketFixture::new();
        let twin_borrower = above_the_floor(&twin);
        let run = run_cover_step(&twin, &twin_borrower, &twin.usdc_pool_address, false);
        (run.after, run.obligation.insurance_fund_requests_ids.len())
    };
    f.contract_client.issue_cover_bad_debt(&borrower);
    let after = f.contract_client.get_pool(&f.usdc_pool_address);
    assert_eq!(after.bad_debt_request_count, run.0.bad_debt_request_count);
    assert_eq!(after.bad_debt_lock_d, run.0.bad_debt_lock_d);
    assert_eq!(after.total_available, run.0.total_available);
    assert_eq!(after.total_borrowed, run.0.total_borrowed);
    assert_eq!(after.total_d_tokens, run.0.total_d_tokens);
    assert_eq!(after.take_rate_fees_sum, run.0.take_rate_fees_sum);
    let kept = f.contract_client.get_user_obligation(&borrower);
    assert_eq!(kept.borrows.get(f.usdc_pool_address.clone()), Some(position));
    assert_eq!(kept.insurance_fund_requests_ids.len(), run.1);
}

/// A fund that covers every request at once with nothing, so a debt is written off whatever its price.
#[contract]
pub struct ImmediateZeroFund;

#[contractimpl]
impl ImmediateZeroFund {
    pub fn request_coverage(_e: Env, _token: Address, _amount: i128) -> IssueRequestResult {
        IssueRequestResult::Immediate(0)
    }
}

fn unpriceable_debt_with_an_immediate_fund(f: &TestMarketFixture) -> ObligationKey {
    let borrower = unpriceable_debt(f);
    let fund = f.e.register(ImmediateZeroFund, ());
    f.e.as_contract(&f.contract_id, || market::storage::set_insurance_fund(&f.e, &fund));
    borrower
}

/// Covers `scene`'s borrower and returns whether the obligation closed, checked against one step on
/// a twin fixture: the pool's request count, lock, cash, debt totals and fee claim match, and the
/// obligation closes exactly when the step queued the position and filed nothing.
fn a_cover_kept_what_its_step_left(scene: fn(&TestMarketFixture) -> ObligationKey) -> bool {
    let (_, step) = step_at(scene, None);
    assert_eq!(step.outcome, Ok(()));
    let closes = !step.queued.is_empty() && step.obligation.insurance_fund_requests_ids.is_empty();

    let f = TestMarketFixture::new();
    let borrower = scene(&f);
    let usdc = f.usdc_pool_address.clone();
    let held = f.contract_client.get_user_obligation(&borrower).borrows.get(usdc.clone());
    f.contract_client.issue_cover_bad_debt(&borrower);

    let after = f.contract_client.get_pool(&usdc);
    assert_eq!(after.bad_debt_request_count, step.after.bad_debt_request_count);
    assert_eq!(after.bad_debt_lock_d, step.after.bad_debt_lock_d);
    assert_eq!(after.total_available, step.after.total_available);
    assert_eq!(after.total_borrowed, step.after.total_borrowed);
    assert_eq!(after.total_d_tokens, step.after.total_d_tokens);
    assert_eq!(after.take_rate_fees_sum, step.after.take_rate_fees_sum);
    match f.contract_client.try_get_user_obligation(&borrower) {
        Ok(Ok(kept)) => {
            assert!(!closes, "the step closed the obligation, the cover kept it");
            assert_eq!(
                kept.insurance_fund_requests_ids.len(),
                step.obligation.insurance_fund_requests_ids.len()
            );
            assert_eq!(kept.borrows.get(usdc), if step.queued.is_empty() { held } else { None });
        }
        _ => assert!(closes, "the step kept the obligation, the cover removed it"),
    }
    closes
}

#[test]
fn prop_a_priced_single_borrow_cover_closing_the_obligation_keeps_what_its_step_left() {
    assert!(a_cover_kept_what_its_step_left(dust_borrower));
}

#[test]
fn prop_a_priced_single_borrow_cover_keeping_the_obligation_keeps_what_its_step_left() {
    assert!(!a_cover_kept_what_its_step_left(above_the_floor));
}

#[test]
fn prop_an_unpriceable_single_borrow_cover_closing_the_obligation_keeps_what_its_step_left() {
    assert!(a_cover_kept_what_its_step_left(unpriceable_debt_with_an_immediate_fund));
}

#[test]
fn prop_an_unpriceable_single_borrow_cover_keeping_the_obligation_keeps_what_its_step_left() {
    assert!(!a_cover_kept_what_its_step_left(unpriceable_debt));
}

#[test]
fn prop_a_cover_step_writes_only_its_own_pool_and_its_request_map() {
    for scene in [above_the_floor as fn(&TestMarketFixture) -> ObligationKey, unpriceable_debt] {
        let f = TestMarketFixture::new();
        let borrower = scene(&f);
        let others = [f.gold_pool_address.clone(), f.btc_pool_address.clone()];
        let untouched: std::vec::Vec<Pool> =
            others.iter().map(|pool| f.contract_client.get_pool(pool)).collect();
        let held = f.contract_client.get_user_obligation(&borrower);

        let run = run_cover_step(&f, &borrower, &f.usdc_pool_address, false);

        assert_eq!(run.outcome, Ok(()));
        for (pool, before) in others.iter().zip(untouched) {
            assert_eq!(f.contract_client.get_pool(pool), before, "the step wrote another pool");
        }
        assert_eq!(
            f.contract_client.get_user_obligation(&borrower),
            held,
            "the step wrote the obligation"
        );
        assert_eq!(run.obligation.borrows, held.borrows);
        assert_eq!(run.obligation.deposits, held.deposits);
        assert_eq!(run.obligation.positions_count, held.positions_count);
        assert!(run.queued.is_empty() || run.queued == svec![&f.e, f.usdc_pool_address.clone()]);
    }
}

/// A fund that answers every request at once and pays nothing: the step then writes the debt off whole.
#[contract]
pub struct ImmediateNothingFund;

#[contractimpl]
impl ImmediateNothingFund {
    pub fn request_coverage(_e: Env, _token: Address, _amount: i128) -> IssueRequestResult {
        IssueRequestResult::Immediate(0)
    }
}

#[test]
fn prop_a_cover_step_writes_off_exactly_the_debt_shares_of_the_position_it_drops() {
    let mut queued = [false; 2];
    // Scenes 0-2: dust, a filed claim, and an immediate answer from the fund.
    for scene in 0..3 {
        let f = TestMarketFixture::new();
        let borrower = if scene == 0 { dust_wipe_out(&f).0 } else { above_the_floor(&f) };
        if scene == 2 {
            let fund = f.e.register(ImmediateNothingFund, ());
            f.e.as_contract(&f.contract_id, || market::storage::set_insurance_fund(&f.e, &fund));
        }
        let held = f.contract_client.get_user_obligation(&borrower);
        let d_tokens = held.borrows.get(f.usdc_pool_address.clone()).unwrap().d_tokens;
        let run = run_cover_step(&f, &borrower, &f.usdc_pool_address, false);
        assert_eq!(run.outcome, Ok(()), "scene {scene}");
        let written_off = run.before.total_d_tokens - run.after.total_d_tokens;
        assert_eq!(written_off, if run.queued.is_empty() { 0 } else { d_tokens }, "scene {scene}");
        assert_eq!(run.after.total_j_tokens, run.before.total_j_tokens);
        assert_eq!(run.after.total_collateral, run.before.total_collateral);
        queued[usize::from(run.queued.is_empty())] = true;
    }
    assert_eq!(queued, [true, true], "a branch was never reached");
}

/// One cover step on a fresh `scene`, checked as the share-sum step rule states it; answers
/// whether the step queued the position.
fn a_step_wrote_off_what_it_dropped(scene: fn(&TestMarketFixture) -> ObligationKey) -> bool {
    let f = TestMarketFixture::new();
    let borrower = scene(&f);
    let held = f.contract_client.get_user_obligation(&borrower);
    let d_tokens = held.borrows.get(f.usdc_pool_address.clone()).unwrap().d_tokens;
    let run = run_cover_step(&f, &borrower, &f.usdc_pool_address, false);
    assert_eq!(run.outcome, Ok(()));
    let written_off = run.before.total_d_tokens - run.after.total_d_tokens;
    assert_eq!(written_off, if run.queued.is_empty() { 0 } else { d_tokens });
    assert_eq!(run.after.total_j_tokens, run.before.total_j_tokens);
    assert_eq!(run.after.total_collateral, run.before.total_collateral);
    !run.queued.is_empty()
}

#[test]
fn prop_a_priced_cover_step_dropping_the_position_writes_off_exactly_its_debt_shares() {
    assert!(a_step_wrote_off_what_it_dropped(dust_borrower));
}

#[test]
fn prop_a_priced_cover_step_keeping_the_position_writes_off_none_of_its_debt_shares() {
    assert!(!a_step_wrote_off_what_it_dropped(above_the_floor));
}

#[test]
fn prop_an_unpriceable_cover_step_dropping_the_position_writes_off_exactly_its_debt_shares() {
    assert!(a_step_wrote_off_what_it_dropped(unpriceable_debt_with_an_immediate_fund));
}

#[test]
fn prop_an_unpriceable_cover_step_keeping_the_position_writes_off_none_of_its_debt_shares() {
    assert!(!a_step_wrote_off_what_it_dropped(unpriceable_debt));
}

#[test]
fn prop_a_cover_retires_the_deposits_shares_and_collateral_from_its_pool_one_for_one() {
    a_cover_retired_the_deposit(dust_borrower);
}

#[test]
fn prop_a_cover_closing_the_obligation_retires_the_deposits_shares_and_collateral_one_for_one() {
    assert!(a_cover_retired_the_deposit(dust_borrower).0);
}

#[test]
fn prop_a_cover_keeping_the_obligation_retires_the_deposits_shares_and_collateral_one_for_one() {
    assert!(!a_cover_retired_the_deposit(above_the_floor).0);
}

#[test]
fn prop_a_cover_keeping_the_debt_position_retires_the_deposits_shares_and_collateral_one_for_one() {
    assert_eq!(a_cover_retired_the_deposit(above_the_floor), (false, false));
}

/// **A dropped debt position closes the obligation**, in each of four single-borrow scenes. The step
/// drops it only as dust or on the fund's immediate answer, filing no request, so a single-borrow
/// cover never reaches the rule's request-left case.
#[test]
fn prop_a_cover_dropping_the_debt_position_with_a_request_left_retires_the_deposits_shares_and_collateral_one_for_one()
 {
    let scenes = [
        dust_borrower as fn(&TestMarketFixture) -> ObligationKey,
        above_the_floor,
        unpriceable_debt,
        unpriceable_debt_with_an_immediate_fund,
    ];
    let mut dropped_any = false;
    for scene in scenes {
        let (closed, dropped) = a_cover_retired_the_deposit(scene);
        assert!(!dropped || closed, "a dropped position left the obligation open");
        dropped_any |= dropped;
    }
    assert!(dropped_any, "no scene dropped the debt position");
}

/// Covers `scene`'s borrower with a small BTC deposit, checked as the deposit-side rule states it;
/// answers whether the cover closed the obligation and whether it dropped the USDC debt position.
fn a_cover_retired_the_deposit(scene: fn(&TestMarketFixture) -> ObligationKey) -> (bool, bool) {
    let f = TestMarketFixture::new();
    let borrower = scene(&f);
    let (btc, c) = (&f.btc_pool_address, &f.contract_client);
    // A deposit worth under the floor, so the cover still passes, beside a second lender's.
    c.deposit(&ObligationKey::new(f.users[3].clone()), btc, &(100 * ONE), &None);
    c.deposit(&borrower, btc, &1_000, &None);
    c.add_collateral(&borrower, btc, &500, &None);
    let held = c.get_user_obligation(&borrower).deposits.get(btc.clone()).unwrap();
    assert!(held.j_tokens > 0 && held.collateral > 0);
    let before = c.get_pool(btc);

    c.issue_cover_bad_debt(&borrower);

    let after = c.get_pool(btc);
    let kept = c.try_get_user_obligation(&borrower).ok().and_then(|o| o.ok());
    let closed = kept.is_none();
    let dropped =
        kept.as_ref().is_none_or(|o| !o.borrows.contains_key(f.usdc_pool_address.clone()));
    assert!(kept.is_none_or(|o| {
        !o.deposits.contains_key(btc.clone()) && !o.borrows.contains_key(btc.clone())
    }));
    assert_eq!(before.total_j_tokens - after.total_j_tokens, held.j_tokens);
    assert_eq!(before.total_collateral - after.total_collateral, held.collateral);
    assert_eq!(after.total_available - before.total_available, held.collateral);
    assert_eq!(after.total_d_tokens, before.total_d_tokens);
    (closed, dropped)
}

#[test]
fn prop_a_pinned_price_reads_alike_through_an_empty_or_answered_map() {
    let f = TestMarketFixture::new();
    let e = &f.e;
    e.as_contract(&f.contract_id, || {
        let token = Pool::try_get(e, &f.usdc_pool_address).unwrap().token_address;
        let mut prices = Prices::new(e);
        let price = market::oracle::get_asset_price(e, &mut prices, &token).unwrap();
        assert!(price > 0, "the fixture's feed quotes a positive price");
        assert_eq!(prices.get(token.clone()), Some(price), "the read left nothing cached");

        assert_eq!(market::oracle::get_asset_price(e, &mut prices, &token), Ok(price));
        assert_eq!(prices.get(token), Some(price));
    });
}

/// The dust borrower's obligation, stripped of every deposit by the liquidation, as stored.
fn depositless_debtor(f: &TestMarketFixture) -> (ObligationKey, Obligation) {
    let borrower = dust_borrower(f);
    let obligation =
        f.e.as_contract(&f.contract_id, || Obligation::try_get(&f.e, &borrower).unwrap());
    assert!(obligation.deposits.is_empty() && !obligation.borrows.is_empty());
    (borrower, obligation)
}

#[test]
fn prop_with_no_deposits_the_collateral_criterion_answers_its_floor_read() {
    let f = TestMarketFixture::new();
    let (borrower, obligation) = depositless_debtor(&f);
    let pool = f.contract_client.get_pool(&f.usdc_pool_address);
    let e = &f.e;
    e.as_contract(&f.contract_id, || {
        let mut prices = Prices::new(e);
        assert_eq!(
            obligation.require_no_liquidatable_collateral_exists(e, &mut prices),
            compute_min_collateral_threshold_scaled(e).map(|_| ())
        );
        assert!(prices.is_empty(), "the criterion read a price");
    });
    assert_eq!(f.contract_client.get_pool(&f.usdc_pool_address), pool);
    assert_eq!(f.contract_client.get_user_obligation(&borrower), obligation);
}

/// **With no deposits, the insolvency criterion is its one debt valuation.** It leaves the price
/// map exactly as one `compute_debt_value` call does.
#[test]
fn prop_with_no_deposits_the_insolvency_criterion_is_its_one_debt_valuation() {
    let f = TestMarketFixture::new();
    let (_, obligation) = depositless_debtor(&f);
    let e = &f.e;
    e.as_contract(&f.contract_id, || {
        let (mut criterion, mut valuation) = (Prices::new(e), Prices::new(e));
        assert_eq!(obligation.require_insolvent(e, &mut criterion), Ok(()));
        let _ = obligation.compute_debt_value(e, &mut valuation);
        assert!(!valuation.is_empty(), "the valuation read no price");
        assert_eq!(criterion, valuation);
    });
}

#[test]
fn prop_the_cover_criteria_write_no_pool_and_no_obligation() {
    let f = TestMarketFixture::new();
    let (borrower, _) = depositless_debtor(&f);
    let (btc, c) = (&f.btc_pool_address, &f.contract_client);
    c.deposit(&borrower, btc, &1_000, &None);
    let obligation = c.get_user_obligation(&borrower);
    assert_eq!(obligation.deposits.len(), 1);
    let pools = (c.get_pool(&f.usdc_pool_address), c.get_pool(btc));
    let e = &f.e;
    e.as_contract(&f.contract_id, || {
        let mut prices = Prices::new(e);
        let _ = obligation.require_no_liquidatable_collateral_exists(e, &mut prices);
        let unvalued = obligation.compute_debt_value(e, &mut prices.clone()).is_err();
        let insolvency = obligation.require_insolvent(e, &mut prices);
        assert!(!unvalued || insolvency.is_ok());
    });
    assert_eq!((c.get_pool(&f.usdc_pool_address), c.get_pool(btc)), pools);
    assert_eq!(c.get_user_obligation(&borrower), obligation);
}

/// **The criterion's per-pool term writes nothing**: each of the fixture's three pools, funded by a lender, valued for
/// a deposit of plain collateral and one of shares, at three scales, answers and leaves every entry the contract holds.
#[test]
fn prop_the_criterion_term_writes_nothing() {
    let f = TestMarketFixture::new();
    let (e, id) = (&f.e, &f.contract_id);
    let pools = [&f.gold_pool_address, &f.btc_pool_address, &f.usdc_pool_address];
    let lender = ObligationKey::new(f.users[1].clone());
    for pool_address in pools {
        f.contract_client.deposit(&lender, pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    }
    let before = e.as_contract(id, || every_entry(e));
    let mut answered = 0;
    e.as_contract(id, || {
        for pool_address in pools {
            let pool = Pool::try_get(e, pool_address).unwrap();
            for (j_tokens, collateral) in [(0, 1_000), (1_000, 0)] {
                let position = DepositPosition { j_tokens, collateral, ..Default::default() };
                for scale in [0, 8_500, BPS_FACTOR] {
                    let term = Obligation::collateral_term(
                        e,
                        &mut Prices::new(e),
                        &pool,
                        &position,
                        scale,
                    );
                    answered += term.is_ok() as u32;
                }
            }
        }
    });
    assert_eq!(e.as_contract(id, || every_entry(e)), before);
    assert_eq!(answered, 18, "a term refused");
}

/// The fixture's feed at `decimals`, over its three pools at equal prices, as the fixture sets it.
pub(crate) fn set_oracle_decimals(f: &TestMarketFixture, decimals: u32) {
    use sep_40_oracle::testutils::Asset;
    f.oracle_client.set_data(
        &f.contract_admin,
        &Asset::Other(soroban_sdk::Symbol::new(&f.e, "USD")),
        &soroban_sdk::vec![
            &f.e,
            Asset::Stellar(f.gold_pool_address.clone()),
            Asset::Stellar(f.btc_pool_address.clone()),
            Asset::Stellar(f.usdc_pool_address.clone()),
        ],
        &decimals,
        &123,
    );
    crate::make_oracle_prices_equal(&f.e, &f.oracle_client);
}

#[test]
fn prop_the_floor_refuses_exactly_past_38_oracle_decimals() {
    for decimals in [0, 14, 38, 39, u32::MAX] {
        let f = TestMarketFixture::new();
        set_oracle_decimals(&f, decimals);
        f.e.as_contract(&f.contract_id, || {
            let floor = compute_min_collateral_threshold_scaled(&f.e);
            assert_eq!(
                floor == Err(MCError::OracleDecimalsUnsupported),
                decimals > 38,
                "the floor at {decimals} decimals answered {floor:?}"
            );
        });
    }
}

/// **The floor is one answer per stored cents and oracle decimals, and refuses only by overflow**: at
/// the fixture's decimals, four cents values each answer alike when re-stored, and `i128::MAX` overflows.
#[test]
fn prop_the_floor_answers_alike_for_one_cents_and_decimals_and_refuses_only_by_overflow() {
    let f = TestMarketFixture::new();
    let e = &f.e;
    e.as_contract(&f.contract_id, || {
        for cents in [0, 500, i128::MAX / 100, i128::MAX] {
            market::storage::set_min_collateral_value_cents(e, cents);
            let first = compute_min_collateral_threshold_scaled(e);
            market::storage::set_min_collateral_value_cents(
                e,
                market::storage::get_min_collateral_value_cents(e),
            );
            assert_eq!(compute_min_collateral_threshold_scaled(e), first);
            assert!(first.is_ok() || first == Err(MCError::OverOrUnderflow));
        }
        market::storage::set_min_collateral_value_cents(e, i128::MAX);
        assert_eq!(compute_min_collateral_threshold_scaled(e), Err(MCError::OverOrUnderflow));
    });
}

/// **The floor is the stored cents scaled by the oracle's decimals**: at five decimals answers and four cents values,
/// `OracleDecimalsUnsupported` past 38 decimals, else `cents · 10^decimals / 100` or an overflow.
#[test]
fn prop_the_floor_is_a_function_of_its_cents_and_decimals_alone() {
    for decimals in [0, 14, 38, 39, u32::MAX] {
        let f = TestMarketFixture::new();
        set_oracle_decimals(&f, decimals);
        f.e.as_contract(&f.contract_id, || {
            for cents in [0, 500, i128::MAX / 100, i128::MAX] {
                market::storage::set_min_collateral_value_cents(&f.e, cents);
                let expected = match 10_i128.checked_pow(decimals) {
                    None => Err(MCError::OracleDecimalsUnsupported),
                    Some(scale) => cents
                        .checked_mul(scale)
                        .map(|scaled| scaled / 100)
                        .ok_or(MCError::OverOrUnderflow),
                };
                assert_eq!(
                    compute_min_collateral_threshold_scaled(&f.e),
                    expected,
                    "{cents} cents at {decimals} decimals"
                );
            }
        });
    }
}

#[test]
fn prop_with_no_deposits_the_insolvency_criterion_passes() {
    let f = TestMarketFixture::new();
    let (borrower, obligation) = depositless_debtor(&f);
    let pool = f.contract_client.get_pool(&f.usdc_pool_address);
    let e = &f.e;
    e.as_contract(&f.contract_id, || {
        assert_eq!(obligation.require_insolvent(e, &mut Prices::new(e)), Ok(()));
    });
    assert_eq!(f.contract_client.get_pool(&f.usdc_pool_address), pool);
    assert_eq!(f.contract_client.get_user_obligation(&borrower), obligation);
}
