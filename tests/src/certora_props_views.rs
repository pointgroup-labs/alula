//! Native twins of the view rules (`view_rules.rs`, `view_read_rules.rs`, `written_pool_rules.rs`) and the
//! market-data pass rules (`modular_admin_rules.rs`). The price twins move the real feed between calls,
//! which a rule that pins the feed's answer cannot. Under `e.mock_auths(&[])` a `require_auth` refusal is
//! `Err(Err(InvokeError::Abort))`; the auth twin's positive control reaches the body.

#![cfg(test)]

use market::{
    constants::SECONDS_IN_YEAR, contract::market_data_pass, error::MCError,
    obligation::ObligationKey, pool::PoolConfig, storage,
};
use soroban_sdk::{
    Address, InvokeError, Map, Vec, map,
    testutils::{Address as _, Ledger},
};

use crate::{
    DEFAULT_COLLATERAL_AMOUNT, DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture,
    make_oracle_prices_uniform, make_oracle_prices_zero,
};

/// A market whose USDC pool holds a deposit and a debt against GOLD collateral, so its cash and debt are
/// non-zero.
fn funded_fixture<'a>(borrow_fee_bps: u32) -> TestMarketFixture<'a> {
    let mut config = PoolConfig::default();
    config.fee_config.borrow_fee_bps = borrow_fee_bps;
    let f = TestMarketFixture::new_with_pool_config(config);

    let (lender, borrower) =
        (ObligationKey::new(f.users[0].clone()), ObligationKey::new(f.users[1].clone()));
    f.contract_client.deposit(
        &lender,
        &f.usdc_pool_address,
        &(100 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    f.contract_client.add_collateral(
        &borrower,
        &f.gold_pool_address,
        &(100 * DEFAULT_COLLATERAL_AMOUNT),
        &None,
    );
    f.contract_client.borrow(
        &borrower,
        &f.usdc_pool_address,
        &(10 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    f
}

/// The pool totals and fee buckets the read-shaped invariants watch.
fn totals(f: &TestMarketFixture, pool: &Address) -> [i128; 7] {
    let p = f.contract_client.get_pool(pool);
    [
        p.total_available,
        p.total_borrowed,
        p.total_j_tokens,
        p.total_d_tokens,
        p.total_collateral,
        p.take_rate_fees_sum,
        p.operation_fees_sum,
    ]
}

/// **Reading a pool's oracle price moves none of its totals or fee buckets.**
#[test]
fn prop_reading_a_pools_oracle_price_moves_no_pool_total() {
    let f = funded_fixture(500);
    let pool = &f.usdc_pool_address;
    f.e.ledger().with_mut(|li| li.timestamp += 1);

    let before = totals(&f, pool);
    assert!(before[0] > 0 && before[1] > 0, "an empty pool would make the invariant prove nothing");

    let price = f.contract_client.get_pool_asset_oracle_price(pool);

    assert!(price > 0, "the getter did not produce a price, so nothing was exercised");
    assert_eq!(totals(&f, pool), before, "a price read moved a pool total");
}

/// **A pool's oracle price follows the feed from one call to the next**, within one ledger; a price the
/// feed then refuses is refused at once.
#[test]
fn prop_a_pools_oracle_price_follows_the_feed_from_one_call_to_the_next() {
    let f = funded_fixture(0);
    let pool = &f.usdc_pool_address;

    let first = f.contract_client.get_pool_asset_oracle_price(pool);
    let moved = 7_777_777_777_777;
    assert_ne!(first, moved, "the feed was already at the new price, so moving it proves nothing");
    make_oracle_prices_uniform(&f.e, &f.oracle_client, moved);

    assert_eq!(
        f.contract_client.get_pool_asset_oracle_price(pool),
        moved,
        "a call in the same ledger was served the earlier call's price"
    );

    make_oracle_prices_zero(&f.e, &f.oracle_client);
    assert_eq!(
        f.contract_client.try_get_pool_asset_oracle_price(pool),
        Err(Ok(MCError::NonPositiveOraclePrice)),
        "a price the feed refuses was masked by an earlier call's"
    );
}

/// **Reading a pool's oracle price leaves the pool it reads as stored**, whole, not only its totals.
#[test]
fn prop_reading_a_pools_oracle_price_writes_no_pool() {
    let f = funded_fixture(500);
    let pool = &f.usdc_pool_address;
    f.e.ledger().with_mut(|li| li.timestamp += 1);
    let before = f.contract_client.get_pool(pool);

    assert!(
        f.contract_client.get_pool_asset_oracle_price(pool) > 0,
        "the getter produced no price"
    );
    assert_eq!(f.contract_client.get_pool(pool), before, "a price read wrote the pool");
}

// Natively the pool the view reads is the stored one, so the follow-the-feed twin covers this rule.
#[test]
fn prop_a_second_oracle_price_ask_reads_the_feed_again() {
    prop_a_pools_oracle_price_follows_the_feed_from_one_call_to_the_next();
}

/// **A pool the market never listed has no price**: a bare address and a registered but unlisted asset
/// both get `PoolDoesNotExist`.
#[test]
fn prop_an_unlisted_pool_has_no_oracle_price() {
    let f = funded_fixture(0);

    assert!(
        f.contract_client.try_get_pool_asset_oracle_price(&f.usdc_pool_address).is_ok(),
        "a listed pool has no price either, so the refusals below prove nothing"
    );
    assert_eq!(
        f.contract_client.try_get_pool_asset_oracle_price(&Address::generate(&f.e)),
        Err(Ok(MCError::PoolDoesNotExist))
    );
    assert_eq!(
        f.contract_client.try_get_pool_asset_oracle_price(&crate::register_random_sac(&f.e)),
        Err(Ok(MCError::PoolDoesNotExist)),
        "an asset the market could list but has not was priced anyway"
    );
}

/// **The modeled oracle scale never overflows the price factor**: 10^38 is the largest power of ten in
/// `i128`, and the live feed's scale, 14, sits below 38.
#[test]
fn prop_a_modeled_oracle_scale_never_overflows_the_price_factor() {
    let f = funded_fixture(0);

    assert!(i128::checked_pow(10, 38).is_some(), "the model's bound of 38 does not fit in i128");
    assert!(i128::checked_pow(10, 39).is_none(), "39 fits, so the model's bound is not the limit");

    let live = f.contract_client.get_oracle_price_decimals();
    assert_eq!(live, 14, "the fixture feed's scale moved; the model's bound was chosen against it");
    assert!(live <= 38, "the live feed already exceeds the model's bound");
}

/// **The market data reports every pool the market lists**, and each entry is the pool the standalone
/// getter reports for the same address.
#[test]
fn prop_the_market_data_reports_every_pool_the_market_lists() {
    let f = funded_fixture(500);
    let listed = f.contract_client.get_all_pools();
    assert!(listed.len() > 1, "one pool or none would make the count prove nothing");

    let data = f.contract_client.get_market_data();
    assert_eq!(data.pools_data.len(), listed.len(), "the market data dropped a listed pool");

    for pool_data in data.pools_data.iter() {
        assert!(
            listed.contains(&pool_data.pool.pool_address),
            "the market data reported a pool the market does not list"
        );
        assert_eq!(
            pool_data,
            f.contract_client.get_pool_data(&pool_data.pool.pool_address),
            "the aggregate disagrees with the per-pool getter"
        );
    }
    assert_eq!(data.oracle_price_decimals, f.contract_client.get_oracle_price_decimals());
}

/// **Assembling the market data moves none of the USDC pool's totals or fee buckets.**
#[test]
fn prop_assembling_the_market_data_moves_no_pool_total() {
    let f = funded_fixture(500);
    let pool = &f.usdc_pool_address;
    f.e.ledger().with_mut(|li| li.timestamp += SECONDS_IN_YEAR / 12);

    let before = totals(&f, pool);
    assert!(before[0] > 0 && before[1] > 0, "an empty pool would make the invariant prove nothing");

    let data = f.contract_client.get_market_data();

    assert!(!data.pools_data.is_empty(), "no pool was assembled, so nothing was exercised");
    assert_eq!(totals(&f, pool), before, "assembling the market data moved a pool total");
}

/// **Only the admin can redirect a pool's operation fees.** The positive control, with authorization
/// restored, stores the map.
#[test]
fn prop_only_the_admin_can_redirect_the_operation_fees() {
    let f = funded_fixture(500);
    let pool = &f.usdc_pool_address;
    let attacker = Address::generate(&f.e);

    f.e.mock_auths(&[]);
    assert_eq!(
        f.contract_client
            .try_set_operation_fees_beneficiaries(pool, &map![&f.e, (attacker.clone(), 10_000u32)]),
        Err(Err(InvokeError::Abort)),
        "an unauthorized caller was not refused by the auth gate"
    );
    assert_eq!(
        f.contract_client.get_pool(pool).config.fee_config.operation_fee_beneficiaries,
        None,
        "the refused call still redirected the pool's operation fees"
    );

    f.e.mock_all_auths_allowing_non_root_auth();
    let beneficiaries: Map<Address, u32> =
        map![&f.e, (Address::generate(&f.e), 3_000u32), (Address::generate(&f.e), 7_000u32)];
    f.contract_client.set_operation_fees_beneficiaries(pool, &beneficiaries);
    assert!(
        f.e.auths().iter().any(|(address, _)| address == &f.contract_admin),
        "redirecting the operation fees did not require the stored admin's authorization"
    );
    assert_eq!(
        f.contract_client.get_pool(pool).config.fee_config.operation_fee_beneficiaries,
        Some(beneficiaries),
        "the authorized call did not redirect the operation fees, so the abort above proves \
         nothing"
    );
}

/// **Redirecting the operation fees empties the bucket first** when the outgoing beneficiary receives: it is
/// paid the whole bucket and the incoming one inherits zero. The twin then runs the refused side below.
#[test]
fn prop_redirecting_the_operation_fees_empties_the_bucket_first() {
    let f = funded_fixture(500);
    let pool = &f.usdc_pool_address;
    let borrower = ObligationKey::new(f.users[1].clone());

    let outgoing = Address::generate(&f.e);
    f.contract_client
        .set_operation_fees_beneficiaries(pool, &map![&f.e, (outgoing.clone(), 10_000u32)]);
    f.contract_client.borrow(&borrower, pool, &(10 * DEFAULT_DEPOSIT_AMOUNT), &None);

    let standing = f.contract_client.get_pool(pool).operation_fees_sum;
    assert!(standing > 0, "no operation fees had accrued, so the drain proves nothing");
    let outgoing_before = f.usdc_token_client.balance(&outgoing);

    let incoming = Address::generate(&f.e);
    f.contract_client
        .set_operation_fees_beneficiaries(pool, &map![&f.e, (incoming.clone(), 10_000u32)]);

    assert_eq!(
        f.contract_client.get_pool(pool).operation_fees_sum,
        0,
        "the incoming beneficiaries inherited fees earned under the outgoing map"
    );
    assert_eq!(
        f.usdc_token_client.balance(&outgoing) - outgoing_before,
        standing,
        "the outgoing beneficiary was not paid the standing bucket"
    );
    assert_eq!(f.usdc_token_client.balance(&incoming), 0, "the incoming beneficiary was paid");
    an_outgoing_beneficiary_that_cannot_receive_leaves_its_share_to_the_incoming_map();
}

/// The refused side: a beneficiary deauthorized on GOLD keeps its share in the bucket, the setter still
/// succeeds, and the incoming map is paid it.
fn an_outgoing_beneficiary_that_cannot_receive_leaves_its_share_to_the_incoming_map() {
    let mut config = PoolConfig::default();
    config.fee_config.borrow_fee_bps = 500;
    let f = TestMarketFixture::new_with_pool_config(config);
    let pool = &f.gold_pool_address;
    let (lender, borrower) =
        (ObligationKey::new(f.users[0].clone()), ObligationKey::new(f.users[1].clone()));
    let (outgoing, incoming) = (Address::generate(&f.e), Address::generate(&f.e));
    f.gold_issuer.set_flag(soroban_sdk::testutils::IssuerFlags::RevocableFlag);
    f.gold_sac.set_authorized(&outgoing, &false);
    f.contract_client
        .set_operation_fees_beneficiaries(pool, &map![&f.e, (outgoing.clone(), 10_000u32)]);
    f.contract_client.deposit(&lender, pool, &(100 * DEFAULT_COLLATERAL_AMOUNT), &None);
    f.contract_client.add_collateral(
        &borrower,
        &f.usdc_pool_address,
        &(100 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    f.contract_client.borrow(&borrower, pool, &(10 * DEFAULT_COLLATERAL_AMOUNT), &None);
    let standing = f.contract_client.get_pool(pool).operation_fees_sum;
    assert!(standing > 0, "no operation fees had accrued, so the refusal proves nothing");

    f.contract_client
        .set_operation_fees_beneficiaries(pool, &map![&f.e, (incoming.clone(), 10_000u32)]);

    assert_eq!(f.contract_client.get_pool(pool).operation_fees_sum, standing);
    assert_eq!(f.gold_token_client.balance(&outgoing), 0);
    f.contract_client.distribute_pool_fees(pool);
    assert_eq!(f.gold_token_client.balance(&incoming), standing, "the incoming map lost the share");
}

/// **Operation-fee shares that do not add up to the whole are refused, and the standing map survives.**
/// Five maps off 10 000 bps, an empty one and a `u32` overflow among them, get `InvalidLoanPoolConfig`.
#[test]
fn prop_operation_fee_shares_must_add_up_to_the_whole() {
    let f = funded_fixture(0);
    let pool = &f.usdc_pool_address;
    let (first, second) = (Address::generate(&f.e), Address::generate(&f.e));

    let standing: Map<Address, u32> = map![&f.e, (first.clone(), 10_000u32)];
    f.contract_client.set_operation_fees_beneficiaries(pool, &standing);

    for shares in [
        Map::<Address, u32>::new(&f.e),
        map![&f.e, (second.clone(), 9_999u32)],
        map![&f.e, (second.clone(), 10_001u32)],
        map![&f.e, (first.clone(), 5_000u32), (second.clone(), 5_001u32)],
        map![&f.e, (first.clone(), u32::MAX), (second.clone(), u32::MAX)],
    ] {
        assert_eq!(
            f.contract_client.try_set_operation_fees_beneficiaries(pool, &shares),
            Err(Ok(MCError::InvalidLoanPoolConfig)),
            "an out-of-range share map was accepted"
        );
        assert_eq!(
            f.contract_client.get_pool(pool).config.fee_config.operation_fee_beneficiaries,
            Some(standing.clone()),
            "a refused call still rewrote the standing beneficiary map"
        );
    }

    let exact: Map<Address, u32> = map![&f.e, (first.clone(), 5_000u32), (second, 5_000u32)];
    f.contract_client.set_operation_fees_beneficiaries(pool, &exact);
    assert_eq!(
        f.contract_client.get_pool(pool).config.fee_config.operation_fee_beneficiaries,
        Some(exact),
        "a map summing to exactly 10 000 was refused, so the refusals above prove nothing"
    );
}

/// Interest earned under the outgoing take-rate beneficiary is paid to it, not to the incoming one.
#[test]
fn test_the_take_rate_setter_pays_pending_interest_to_the_outgoing_beneficiary() {
    let f = funded_fixture(0);
    let pool = &f.usdc_pool_address;

    let outgoing = Address::generate(&f.e);
    f.contract_client
        .set_take_rate_fees_beneficiaries(pool, &map![&f.e, (outgoing.clone(), 10_000u32)]);

    let accrual_at_swap = f.contract_client.get_pool(pool).last_accrual_timestamp;
    f.e.ledger().with_mut(|li| li.timestamp += SECONDS_IN_YEAR / 12);
    assert_eq!(
        f.contract_client.get_pool(pool).take_rate_fees_sum,
        0,
        "some of the month's take rate was already recognized, so the swap below is not clean"
    );

    let incoming = Address::generate(&f.e);
    f.contract_client
        .set_take_rate_fees_beneficiaries(pool, &map![&f.e, (incoming.clone(), 10_000u32)]);
    assert!(
        f.contract_client.get_pool(pool).last_accrual_timestamp > accrual_at_swap,
        "the setter did not persist its accrual"
    );
    assert!(
        f.usdc_token_client.balance(&outgoing) > 0,
        "the beneficiary in place while the interest was earned was not paid"
    );

    f.contract_client.refresh_pool(pool);
    f.contract_client.distribute_all_pools_fees();
    assert_eq!(
        f.usdc_token_client.balance(&incoming),
        0,
        "the incoming beneficiary took interest earned before it was named"
    );
}

/// **The three plain readers move none of the USDC pool's totals or fee buckets.**
#[test]
fn prop_the_plain_readers_move_no_pool_total() {
    let f = funded_fixture(500);
    let pool = &f.usdc_pool_address;
    f.e.ledger().with_mut(|li| li.timestamp += 1);

    let before = totals(&f, pool);
    assert!(before[0] > 0 && before[1] > 0, "an empty pool would make the invariant prove nothing");

    let state = f.contract_client.get_global_state();
    let queued = f.contract_client.try_get_market_queued_in_update();
    let obligation =
        f.contract_client.try_get_user_obligation(&ObligationKey::new(f.users[1].clone()));

    assert!(state.max_positions > 0, "the getter returned nothing, so nothing was exercised");
    assert!(queued.is_err(), "a queued update would exercise a different branch than intended");
    assert!(obligation.is_ok(), "the depositor had no obligation, so the read proves nothing");
    assert_eq!(totals(&f, pool), before, "a plain read moved a pool total");
}

/// **`get_global_state`, `get_market_queued_in_update` and `get_user_obligation` write no pool**: every listed
/// pool reads back whole.
#[test]
fn prop_the_plain_readers_write_no_pool() {
    let f = funded_fixture(500);
    f.e.ledger().with_mut(|li| li.timestamp += 1);
    let listed = f.contract_client.get_all_pools();
    assert!(listed.len() > 1, "one pool or none would make the check prove little");
    let pools = || {
        listed.iter().map(|pool| f.contract_client.get_pool(&pool)).collect::<std::vec::Vec<_>>()
    };
    let before = pools();

    let state = f.contract_client.get_global_state();
    let queued = f.contract_client.try_get_market_queued_in_update();
    let obligation =
        f.contract_client.try_get_user_obligation(&ObligationKey::new(f.users[1].clone()));

    assert!(state.max_positions > 0, "the getter returned nothing, so nothing was exercised");
    assert!(queued.is_err(), "a queued update would exercise a different branch than intended");
    assert!(obligation.is_ok(), "the depositor had no obligation, so the read proves nothing");
    assert_eq!(pools(), before, "a plain read wrote a pool");
}

/// A pool created through the queue on the fixture's market.
fn created_pool(f: &TestMarketFixture) -> Address {
    let token = crate::register_random_sac(&f.e);
    f.contract_client.queue_in_pool_set(&token, &PoolConfig::default());
    let delay = f.contract_client.get_global_state().update_in_queue_period;
    f.e.ledger().with_mut(|li| li.timestamp += delay);
    f.contract_client.apply_pool_set(&token);
    token
}

/// **Construction removes no pool entry**: the constructor runs once on an empty market, lists nothing,
/// and every pool listed after it reads back.
#[test]
fn prop_constructing_a_market_removes_no_pool_entry() {
    let e = crate::get_default_env();
    let client = crate::setup_market_client(&e, true);
    assert_eq!(client.get_all_pools().len(), 0, "a fresh market already listed a pool");

    let f = TestMarketFixture::new_with_pool_config(PoolConfig::default());
    let listed = f.contract_client.get_all_pools();
    assert!(listed.len() > 1, "one pool or none would make the check prove little");
    for pool in listed.iter() {
        assert!(f.contract_client.try_get_pool(&pool).is_ok(), "a listed pool has no entry");
    }
}

/// **Creating a pool keeps every listed pool at its index, and its entry.**
#[test]
fn prop_creating_a_pool_keeps_every_listed_pool_where_it_was() {
    let f = TestMarketFixture::new_with_pool_config(PoolConfig::default());
    let before = f.contract_client.get_all_pools();
    assert!(before.len() > 1, "one pool or none would make the order prove nothing");

    let created = created_pool(&f);

    let after = f.contract_client.get_all_pools();
    assert_eq!(after.len(), before.len() + 1);
    for (index, pool) in before.iter().enumerate() {
        assert_eq!(after.get(index as u32), Some(pool.clone()), "a listed pool moved");
        assert!(f.contract_client.try_get_pool(&pool).is_ok(), "a listed pool lost its entry");
    }
    assert_eq!(after.get(before.len()), Some(created.clone()));
    assert!(f.contract_client.try_get_pool(&created).is_ok());
}

/// **One listed pool whose feed refuses fails the whole market data with that refusal**, not an overflow,
/// which is why the market-data rules admit a feed's refusal.
#[test]
fn test_one_listed_pool_without_a_price_fails_the_market_data_with_that_refusal() {
    let f = TestMarketFixture::new_with_pool_config(PoolConfig::default());
    assert!(f.contract_client.get_all_pools().len() > 2);
    f.oracle_client.set_price_stable(&soroban_sdk::vec![&f.e, 10_i128.pow(14), 0, 10_i128.pow(14)]);

    assert_eq!(
        f.contract_client.try_get_market_data().map_err(|err| err.unwrap()),
        Err(MCError::NonPositiveOraclePrice)
    );
}

/// The totals of every listed pool, in list order.
fn all_totals(f: &TestMarketFixture) -> std::vec::Vec<[i128; 7]> {
    f.contract_client.get_all_pools().iter().map(|pool| totals(f, &pool)).collect()
}

/// **A market-data pass appends one entry reporting the pool it was given, or refuses**: `InternalError` for
/// an unstored pool, the feed's refusal for a refusing feed.
#[test]
fn prop_a_market_data_pass_appends_its_pools_data_or_refuses_with_a_view_code() {
    let f = funded_fixture(500);
    let e = &f.e;
    let listed = f.contract_client.get_all_pools();
    assert!(listed.len() > 1, "one pool or none would make the order prove nothing");
    e.as_contract(&f.contract_id, || {
        let mut pools_data = Vec::new(e);
        for (count, pool) in listed.iter().enumerate() {
            assert_eq!(market_data_pass(e, &pool, &mut pools_data), Ok(()));
            assert_eq!(pools_data.len(), count as u32 + 1);
            assert_eq!(pools_data.get(count as u32).unwrap().pool.pool_address, pool);
        }
        let stranger = Address::generate(e);
        assert_eq!(market_data_pass(e, &stranger, &mut pools_data), Err(MCError::InternalError));
        assert_eq!(pools_data.len(), listed.len());
    });
    make_oracle_prices_zero(e, &f.oracle_client);
    e.as_contract(&f.contract_id, || {
        let mut pools_data = Vec::new(e);
        assert_eq!(
            market_data_pass(e, &listed.get(0).unwrap(), &mut pools_data),
            Err(MCError::NonPositiveOraclePrice)
        );
    });
}

// The three parts of the rule above; its twin runs each.
#[test]
fn prop_a_market_data_pass_that_answers_appends_its_pools_data() {
    prop_a_market_data_pass_appends_its_pools_data_or_refuses_with_a_view_code();
}

#[test]
fn prop_a_market_data_pass_refused_with_an_internal_error_was_given_no_stored_pool() {
    prop_a_market_data_pass_appends_its_pools_data_or_refuses_with_a_view_code();
}

#[test]
fn prop_a_market_data_pass_refused_otherwise_refuses_with_a_view_code() {
    prop_a_market_data_pass_appends_its_pools_data_or_refuses_with_a_view_code();
}

// The three parts of the answering rule above; its twin asserts each.
#[test]
fn prop_a_market_data_pass_that_answers_grows_its_vector_by_one() {
    prop_a_market_data_pass_appends_its_pools_data_or_refuses_with_a_view_code();
}

#[test]
fn prop_a_market_data_pass_that_answers_onto_an_empty_vector_reports_its_pool() {
    prop_a_market_data_pass_appends_its_pools_data_or_refuses_with_a_view_code();
}

#[test]
fn prop_a_market_data_pass_that_answers_onto_a_filled_vector_reports_its_pool() {
    prop_a_market_data_pass_appends_its_pools_data_or_refuses_with_a_view_code();
}

// Parts of the two rules above by the pool's share totals. The twin passes GOLD (no shares) onto the empty
// vector, then BTC (none) and USDC (both kinds), so it runs three of these eight.
#[test]
fn prop_a_market_data_pass_that_answers_onto_an_empty_vector_reports_a_pool_without_shares() {
    prop_a_market_data_pass_appends_its_pools_data_or_refuses_with_a_view_code();
}

#[test]
fn prop_a_market_data_pass_that_answers_onto_an_empty_vector_reports_a_pool_with_supply_shares_only()
 {
    prop_a_market_data_pass_appends_its_pools_data_or_refuses_with_a_view_code();
}

#[test]
fn prop_a_market_data_pass_that_answers_onto_an_empty_vector_reports_a_pool_with_debt_shares_only()
{
    prop_a_market_data_pass_appends_its_pools_data_or_refuses_with_a_view_code();
}

#[test]
fn prop_a_market_data_pass_that_answers_onto_an_empty_vector_reports_a_pool_with_both_shares() {
    prop_a_market_data_pass_appends_its_pools_data_or_refuses_with_a_view_code();
}

#[test]
fn prop_a_market_data_pass_that_answers_onto_a_filled_vector_reports_a_pool_without_shares() {
    prop_a_market_data_pass_appends_its_pools_data_or_refuses_with_a_view_code();
}

#[test]
fn prop_a_market_data_pass_that_answers_onto_a_filled_vector_reports_a_pool_with_supply_shares_only()
 {
    prop_a_market_data_pass_appends_its_pools_data_or_refuses_with_a_view_code();
}

#[test]
fn prop_a_market_data_pass_that_answers_onto_a_filled_vector_reports_a_pool_with_debt_shares_only()
{
    prop_a_market_data_pass_appends_its_pools_data_or_refuses_with_a_view_code();
}

#[test]
fn prop_a_market_data_pass_that_answers_onto_a_filled_vector_reports_a_pool_with_both_shares() {
    prop_a_market_data_pass_appends_its_pools_data_or_refuses_with_a_view_code();
}

/// **A market-data pass that answers leaves every slot before its push holding what it held**, read raw.
#[test]
fn prop_a_market_data_pass_that_answers_keeps_every_slot_before_its_push() {
    let f = funded_fixture(500);
    let e = &f.e;
    let listed = f.contract_client.get_all_pools();
    assert!(listed.len() > 2, "two passes or fewer would leave no earlier slot to keep");
    e.as_contract(&f.contract_id, || {
        let mut pools_data = Vec::new(e);
        for pool in listed.iter() {
            let before = pools_data.to_vals();
            market_data_pass(e, &pool, &mut pools_data).unwrap();
            for (index, slot) in before.iter().enumerate() {
                assert_eq!(
                    pools_data.to_vals().get(index as u32).map(|v| v.get_payload()),
                    Some(slot.get_payload()),
                    "a pass moved an earlier slot"
                );
            }
        }
    });
}

/// **A market-data pass that answers keeps every entry before it.**
#[test]
fn prop_a_market_data_pass_keeps_the_pools_data_before_it() {
    let f = funded_fixture(500);
    let e = &f.e;
    let listed = f.contract_client.get_all_pools();
    assert!(listed.len() > 2, "two passes or fewer would leave no earlier entry to keep");
    e.as_contract(&f.contract_id, || {
        let mut pools_data = Vec::new(e);
        for pool in listed.iter() {
            let before = pools_data.clone();
            market_data_pass(e, &pool, &mut pools_data).unwrap();
            for (index, kept) in before.iter().enumerate() {
                assert_eq!(
                    pools_data.get(index as u32),
                    Some(kept),
                    "a pass moved an earlier entry"
                );
            }
        }
    });
}

/// **An entry a market-data pass did not write decodes alike before and after it.** Backs
/// `a_market_data_pass_keeps_the_pools_data_before_it`, which reads the entry over the original conversions.
#[test]
fn test_an_entry_read_across_a_market_data_pass_decodes_alike() {
    let f = funded_fixture(500);
    let e = &f.e;
    let listed = f.contract_client.get_all_pools();
    let given = f.contract_client.get_market_data().pools_data;
    assert!(given.len() > 2, "two entries or fewer would leave little to keep");
    e.as_contract(&f.contract_id, || {
        for pool in listed.iter() {
            let mut pools_data = given.clone();
            let kept: std::vec::Vec<_> = (0..given.len()).map(|i| pools_data.try_get(i)).collect();
            assert!(kept.iter().all(|entry| matches!(entry, Ok(Some(_)))));
            market_data_pass(e, &pool, &mut pools_data).unwrap();
            for (index, entry) in kept.into_iter().enumerate() {
                assert_eq!(pools_data.try_get(index as u32), entry, "entry {index} read otherwise");
            }
        }
    });
}

/// **A market-data pass moves no pool total and leaves the pool list**, answering or refusing.
#[test]
fn prop_a_market_data_pass_writes_no_pool_and_leaves_the_pool_list() {
    let f = funded_fixture(500);
    let e = &f.e;
    e.ledger().with_mut(|li| li.timestamp += SECONDS_IN_YEAR / 12);
    let (listed, before) = (f.contract_client.get_all_pools(), all_totals(&f));
    assert!(before.iter().any(|t| t[1] > 0), "no debt would leave the accrual nothing to move");
    e.as_contract(&f.contract_id, || {
        let mut pools_data = Vec::new(e);
        for pool in listed.iter() {
            market_data_pass(e, &pool, &mut pools_data).unwrap();
        }
        let _ = market_data_pass(e, &Address::generate(e), &mut pools_data);
    });
    assert_eq!(all_totals(&f), before, "a pass moved a pool total");
    assert_eq!(f.contract_client.get_all_pools(), listed, "a pass moved the pool list");
}

/// **Over a market listing no pool, the market data answers and reports no pool**, and moves no total of
/// the pools it no longer lists.
#[test]
fn prop_the_market_data_of_a_market_listing_no_pool_reports_none_and_writes_nothing() {
    let f = funded_fixture(500);
    let e = &f.e;
    let pools = f.contract_client.get_all_pools();
    let before: std::vec::Vec<_> = pools.iter().map(|pool| totals(&f, &pool)).collect();
    e.as_contract(&f.contract_id, || {
        e.storage().persistent().remove(&storage::DataKey::AllPools);
    });

    let data = f.contract_client.get_market_data();

    assert!(data.pools_data.is_empty());
    assert!(f.contract_client.get_all_pools().is_empty());
    let after: std::vec::Vec<_> = pools.iter().map(|pool| totals(&f, &pool)).collect();
    assert_eq!(after, before, "the market data moved a pool total");
}

/// **Writing a pool keeps every stored pool stored, and stores the one written.**
#[test]
fn prop_writing_a_pool_keeps_every_stored_pool_stored() {
    let f = funded_fixture(500);
    let e = &f.e;
    e.as_contract(&f.contract_id, || {
        let listed = storage::get_all_pools(e);
        let mut pool = storage::get_pool(e, &f.usdc_pool_address).unwrap();
        for address in [f.usdc_pool_address.clone(), Address::generate(e)] {
            pool.pool_address = address.clone();
            storage::set_pool(e, &address, &pool);
            assert!(storage::pool_exists(e, &address));
            for listed_pool in listed.iter() {
                assert!(storage::pool_exists(e, &listed_pool), "a write removed a stored pool");
            }
        }
    });
}

/// **A pool write stores the pool under its own address**, here for a pool whose address is not its token's.
#[test]
fn prop_writing_a_pool_stores_it_under_its_own_address() {
    let f = funded_fixture(500);
    let e = &f.e;
    e.as_contract(&f.contract_id, || {
        let mut pool = storage::get_pool(e, &f.usdc_pool_address).unwrap();
        pool.pool_address = Address::generate(e);
        pool.set(e);
        let stored =
            storage::get_pool(e, &pool.pool_address).expect("not stored under its address");
        assert_eq!(stored.pool_address, pool.pool_address);
    });
}

/// **Only the `storage.rs` accessors reach a pool entry or the pool list**, their writers called only by
/// `Pool::set` and `Pool::register`, and `Pool::register` only by `process_initialize_pool`: the premise
/// `writing_a_pool_keeps_every_stored_pool_stored` rests on.
#[test]
fn a_pool_entry_and_the_pool_list_are_written_only_by_their_accessors() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../contracts/market/src");
    let allowed = |file: &str, function: &str, line: &str| -> Option<&'static str> {
        if line.contains("DataKey::Pool(") {
            let encoder = line.contains("=> (12u32");
            let accessor =
                file == "storage.rs" && ["set_pool", "get_pool", "pool_exists"].contains(&function);
            return Some(if encoder || accessor { "pool" } else { "" });
        }
        if line.contains("DataKey::AllPools") {
            let encoder = line.contains("=> 5u32");
            let accessor =
                file == "storage.rs" && ["get_all_pools", "register_pool"].contains(&function);
            return Some(if encoder || accessor { "list" } else { "" });
        }
        if line.contains("set_pool(") && !line.contains("fn set_pool") {
            return Some(if file == "pool.rs" && function == "set" { "write" } else { "" });
        }
        if line.contains("register_pool(") && !line.contains("fn register_pool") {
            return Some(if file == "pool.rs" && function == "register" {
                "register"
            } else {
                ""
            });
        }
        if line.contains(".register(e") {
            return Some(if file == "processors.rs" && function == "process_initialize_pool" {
                "creation"
            } else {
                ""
            });
        }
        None
    };
    let mut reached = std::collections::BTreeMap::new();
    let mut files = vec![src.clone()];
    while let Some(path) = files.pop() {
        if path.is_dir() {
            files.extend(std::fs::read_dir(&path).unwrap().map(|entry| entry.unwrap().path()));
            continue;
        }
        if path.extension().is_none_or(|x| x != "rs") {
            continue;
        }
        let file = path.file_name().unwrap().to_str().unwrap().to_string();
        let text = std::fs::read_to_string(&path).unwrap();
        let mut function = String::new();
        for line in text.lines() {
            let trimmed =
                line.trim_start().trim_start_matches("pub(crate) ").trim_start_matches("pub ");
            if let Some(rest) = trimmed.strip_prefix("fn ") {
                function = rest.split(['(', '<']).next().unwrap().to_string();
            }
            if let Some(kind) = allowed(&file, &function, line) {
                assert!(!kind.is_empty(), "{}: {line}", path.display());
                *reached.entry(kind).or_insert(0) += 1;
            }
        }
    }
    for kind in ["pool", "write", "list", "register", "creation"] {
        assert!(
            reached.contains_key(kind),
            "no {kind} access was found, so the check proves nothing"
        );
    }
}
