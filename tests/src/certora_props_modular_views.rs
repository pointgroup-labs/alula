//! Native twins of the `certora-modular` view rules (`modular_view_rules.rs`): each twin drives the
//! fixture's real setter or getter through the case its rule fixes.

#![cfg(test)]

use market::{error::MCError, obligation::ObligationKey, pool::PoolConfig};
use soroban_sdk::{Address, Map, map, testutils::Address as _};

use crate::{DEFAULT_COLLATERAL_AMOUNT, DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture};

/// A fixture whose `pool` carries operation fees owed to `outgoing`, the standing map's sole beneficiary.
fn pool_owing_operation_fees<'a>(
    outgoing: impl FnOnce(&TestMarketFixture<'a>) -> Address,
) -> (TestMarketFixture<'a>, Address, Address, i128) {
    let mut config = PoolConfig::default();
    config.fee_config.borrow_fee_bps = 500;
    let f = TestMarketFixture::new_with_pool_config(config);
    let pool = f.gold_pool_address.clone();
    let outgoing = outgoing(&f);
    f.contract_client
        .set_operation_fees_beneficiaries(&pool, &map![&f.e, (outgoing.clone(), 10_000u32)]);
    let (lender, borrower) =
        (ObligationKey::new(f.users[0].clone()), ObligationKey::new(f.users[1].clone()));
    f.contract_client.deposit(&lender, &pool, &(100 * DEFAULT_COLLATERAL_AMOUNT), &None);
    f.contract_client.add_collateral(
        &borrower,
        &f.usdc_pool_address,
        &(100 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    f.contract_client.borrow(&borrower, &pool, &(10 * DEFAULT_COLLATERAL_AMOUNT), &None);
    let standing = f.contract_client.get_pool(&pool).operation_fees_sum;
    assert!(standing > 0, "no operation fees had accrued, so the swap proves nothing");
    (f, pool, outgoing, standing)
}

#[test]
fn prop_redirecting_the_operation_fees_pays_a_receiving_beneficiary_the_whole_bucket_over_modular()
{
    let (f, pool, outgoing, standing) = pool_owing_operation_fees(|f| Address::generate(&f.e));
    let incoming = map![&f.e, (Address::generate(&f.e), 10_000u32)];

    f.contract_client.set_operation_fees_beneficiaries(&pool, &incoming);

    let after = f.contract_client.get_pool(&pool);
    assert_eq!(after.operation_fees_sum, 0, "the incoming map inherited the bucket");
    assert_eq!(f.gold_token_client.balance(&outgoing), standing);
    assert_eq!(after.config.fee_config.operation_fee_beneficiaries, Some(incoming));
}

#[test]
fn prop_redirecting_the_operation_fees_keeps_a_refused_share_in_the_bucket_over_modular() {
    let (f, pool, outgoing, standing) = pool_owing_operation_fees(|f| {
        let outgoing = Address::generate(&f.e);
        f.gold_issuer.set_flag(soroban_sdk::testutils::IssuerFlags::RevocableFlag);
        f.gold_sac.set_authorized(&outgoing, &false);
        outgoing
    });
    let incoming = map![&f.e, (Address::generate(&f.e), 10_000u32)];

    f.contract_client.set_operation_fees_beneficiaries(&pool, &incoming);

    let after = f.contract_client.get_pool(&pool);
    assert_eq!(after.operation_fees_sum, standing, "a share nobody received left the bucket");
    assert_eq!(f.gold_token_client.balance(&outgoing), 0);
    assert_eq!(after.config.fee_config.operation_fee_beneficiaries, Some(incoming));
}

// The two parts of the rule above, one assertion each; both rerun its twin.
#[test]
fn prop_redirecting_the_operation_fees_keeps_a_refused_share_whole_over_modular() {
    prop_redirecting_the_operation_fees_keeps_a_refused_share_in_the_bucket_over_modular();
}

#[test]
fn prop_redirecting_the_operation_fees_past_a_refused_share_stores_the_incoming_map_over_modular() {
    prop_redirecting_the_operation_fees_keeps_a_refused_share_in_the_bucket_over_modular();
}

/// Each map is refused with `InvalidLoanPoolConfig` and leaves the standing map in place; a map that does
/// add up is then accepted, so the refusals are the bound's and not the fixture's.
fn assert_refused_by_both_setters(maps: impl Fn(&TestMarketFixture) -> Vec<Map<Address, u32>>) {
    let f = TestMarketFixture::new();
    let pool = &f.usdc_pool_address;
    let standing: Map<Address, u32> = map![&f.e, (Address::generate(&f.e), 10_000u32)];
    f.contract_client.set_operation_fees_beneficiaries(pool, &standing);
    f.contract_client.set_take_rate_fees_beneficiaries(pool, &standing);

    for shares in maps(&f) {
        assert_eq!(
            f.contract_client.try_set_operation_fees_beneficiaries(pool, &shares),
            Err(Ok(MCError::InvalidLoanPoolConfig))
        );
        assert_eq!(
            f.contract_client.try_set_take_rate_fees_beneficiaries(pool, &shares),
            Err(Ok(MCError::InvalidLoanPoolConfig))
        );
        let config = f.contract_client.get_pool(pool).config.fee_config;
        assert_eq!(config.operation_fee_beneficiaries, Some(standing.clone()));
        assert_eq!(config.take_rate_beneficiaries, Some(standing.clone()));
    }

    let exact: Map<Address, u32> = map![&f.e, (Address::generate(&f.e), 10_000u32)];
    f.contract_client.set_operation_fees_beneficiaries(pool, &exact);
    f.contract_client.set_take_rate_fees_beneficiaries(pool, &exact);
}

#[test]
fn prop_an_empty_operation_fee_map_is_refused_over_modular() {
    assert_refused_by_both_setters(|f| vec![Map::new(&f.e)]);
}

#[test]
fn prop_a_lone_operation_fee_share_short_of_the_whole_is_refused_over_modular() {
    assert_refused_by_both_setters(|f| {
        [0u32, 9_999, 10_001, u32::MAX]
            .into_iter()
            .map(|share| map![&f.e, (Address::generate(&f.e), share)])
            .collect()
    });
}

#[test]
fn prop_two_operation_fee_shares_short_of_the_whole_are_refused_over_modular() {
    assert_refused_by_both_setters(|f| {
        [(5_000u32, 4_999u32), (5_000, 5_001), (u32::MAX, 2)]
            .into_iter()
            .map(|(a, b)| map![&f.e, (Address::generate(&f.e), a), (Address::generate(&f.e), b)])
            .collect()
    });
}

#[test]
fn prop_an_empty_take_rate_map_is_refused_over_modular() {
    prop_an_empty_operation_fee_map_is_refused_over_modular();
}

#[test]
fn prop_a_lone_take_rate_share_short_of_the_whole_is_refused_over_modular() {
    prop_a_lone_operation_fee_share_short_of_the_whole_is_refused_over_modular();
}

#[test]
fn prop_two_take_rate_shares_short_of_the_whole_are_refused_over_modular() {
    prop_two_operation_fee_shares_short_of_the_whole_are_refused_over_modular();
}

/// The `modular_views.rs` entry steps, transcribed here over their callees' originals, value an obligation entry
/// exactly as the contract does, error codes included, on a grid of prices, pools, shares and scalars.
#[test]
fn test_the_exact_entry_steps_value_an_entry_as_the_contract_does() {
    use market::{
        math_utils::MathUtils,
        obligation::{BorrowPosition, DepositPosition, Obligation},
        oracle::Prices,
        pool::Pool,
    };

    let f = TestMarketFixture::new();
    let template = f.contract_client.get_pool(&f.gold_pool_address);
    let mut compared = 0;
    for price in [1_i128, 3, 10_i128.pow(14) + 7, -1] {
        let mut prices = Prices::new(&f.e);
        let token = Address::generate(&f.e);
        prices.set(token.clone(), price);
        for (shares, borrowed, available, fees) in
            [(1_000_000_003, 0, 1_000_000, 0), (3, 1, 5, 1), (7, 999_999_999, 0, 9), (1, 13, 2, 30)]
        {
            // One invocation per pool: the refusals' events would overrun one invocation's budget.
            f.e.as_contract(&f.contract_id, || {
                let pool = Pool {
                    token_address: token.clone(),
                    total_j_tokens: shares,
                    total_d_tokens: shares,
                    total_borrowed: borrowed,
                    total_available: available,
                    take_rate_fees_sum: fees,
                    ..template.clone()
                };
                for owned in [0, 1, 3, shares, shares + 1] {
                    for scalar_bps in [0, 1, 7_500, 10_000] {
                        let borrow = BorrowPosition { d_tokens: owned, originally_borrowed: 0 };
                        let exact = Pool::original_tokens_from_shares_ceil(
                            &f.e,
                            owned,
                            pool.total_d_tokens,
                            pool.total_borrowed,
                        )
                        .and_then(|debt| {
                            Obligation::original_asset_value_scaled_ceil(
                                &f.e,
                                &mut prices,
                                debt,
                                &pool,
                                scalar_bps,
                            )
                        });
                        let contract =
                            Obligation::debt_term(&f.e, &mut prices, &pool, &borrow, scalar_bps);
                        assert_eq!(exact, contract, "debt entry {owned} at {scalar_bps}");

                        let deposit = DepositPosition {
                            j_tokens: owned,
                            collateral: 5,
                            originally_deposited: 0,
                            last_scarcity_withdraw_ts: 0,
                        };
                        let exact = pool
                            .total_supply()
                            .and_then(|supply| {
                                Pool::original_tokens_from_shares_floor(
                                    &f.e,
                                    owned,
                                    pool.total_j_tokens,
                                    supply,
                                )
                            })
                            .and_then(|supply| supply.checked_add(5).map_over_or_underflow())
                            .and_then(|tokens| {
                                Obligation::original_asset_value_scaled_floor(
                                    &f.e,
                                    &mut prices,
                                    tokens,
                                    &pool,
                                    scalar_bps,
                                )
                            });
                        let contract = Obligation::collateral_term(
                            &f.e,
                            &mut prices,
                            &pool,
                            &deposit,
                            scalar_bps,
                        );
                        assert_eq!(exact, contract, "collateral entry {owned} at {scalar_bps}");
                        compared += 1;
                    }
                }
            });
        }
    }
    assert!(compared > 0);
}

/// **The pool data of a pool that may have farms embeds the pool `get_pool` returns, each farm id by its
/// presence.** Natively the whole pool agrees, farm ids included.
#[test]
fn prop_the_pool_data_of_a_farmed_pool_embeds_the_pool_its_farms_by_presence() {
    let f = TestMarketFixture::new();
    f.contract_client.set_pool_supply_farm(
        &f.gold_pool_address,
        &soroban_sdk::BytesN::from_array(&f.e, &[1; 32]),
    );
    f.contract_client
        .set_pool_debt_farm(&f.usdc_pool_address, &soroban_sdk::BytesN::from_array(&f.e, &[2; 32]));

    let mut farmed = 0;
    for pool in [&f.usdc_pool_address, &f.gold_pool_address, &f.btc_pool_address] {
        let (embedded, stored) =
            (f.contract_client.get_pool_data(pool).pool, f.contract_client.get_pool(pool));
        assert_eq!(embedded.farm_supply.is_some(), stored.farm_supply.is_some());
        assert_eq!(embedded.farm_debt.is_some(), stored.farm_debt.is_some());
        assert_eq!(embedded, stored);
        farmed += (stored.farm_supply.is_some() || stored.farm_debt.is_some()) as u32;
    }
    assert_eq!(farmed, 2, "the farms were not set, so the presence proves nothing");
}

/// **A flash reservation above the pool's cash refuses a take-rate redirect with `InternalError` before its share
/// check**, so `view_rules::pool_with_take_rate_fees` seeds none; no transaction boundary holds one
/// (`batch_rules::a_batch_leaves_no_flash_reservation`).
#[test]
fn test_a_stale_flash_reservation_refuses_a_take_rate_redirect_before_its_check() {
    let f = TestMarketFixture::new();
    let pool = &f.usdc_pool_address;
    let standing: Map<Address, u32> = map![&f.e, (Address::generate(&f.e), 10_000u32)];
    f.contract_client.set_take_rate_fees_beneficiaries(pool, &standing);
    let lender = ObligationKey::new(f.users[0].clone());
    f.contract_client.deposit(&lender, pool, &DEFAULT_DEPOSIT_AMOUNT, &None);
    let before = f.contract_client.get_pool(pool);
    assert!(
        before.total_available > before.take_rate_fees_sum,
        "no payout, so no reservation check"
    );
    let cash = before.total_available;
    f.e.as_contract(&f.contract_id, || market::storage::set_flash_reserved(&f.e, pool, cash + 1));

    let shares =
        map![&f.e, (Address::generate(&f.e), 5_000u32), (Address::generate(&f.e), 4_999u32)];
    assert_eq!(
        f.contract_client.try_set_take_rate_fees_beneficiaries(pool, &shares),
        Err(Ok(MCError::InternalError))
    );
}
