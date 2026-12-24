//! Native twins of the error-branch rules (`error_branch_rules.rs`) and the price-read facts
//! (`price_read_fact_rules.rs`).
#![cfg(test)]

use market::{
    constants::DEFAULT_UPDATE_POOL_CONFIG_IN_QUEUE_SECONDS, error::MCError,
    obligation::ObligationKey, pool::Pool, storage::MarketStatus,
};
use soroban_sdk::{
    Address,
    testutils::{Address as _, Ledger},
};

use crate::{DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture};

/// Price feeds built to fail one way each. The oracle address is written in the constructor and no
/// entry point changes it, so these go in through storage.
mod probe_feeds {
    use market::constants::MAX_ORACLE_PRICE_AGE_SECONDS;
    use sep_40_oracle::{Asset, PriceData};
    use soroban_sdk::{Env, Vec, contract, contractimpl};

    const PRICE: i128 = 100_000_000_000_000;

    #[contract]
    pub struct SilentFeed;

    #[contractimpl]
    impl SilentFeed {
        pub fn decimals(_e: Env) -> u32 {
            14
        }
        pub fn lastprice(_e: Env, _asset: Asset) -> Option<PriceData> {
            None
        }
        pub fn resolution(_e: Env) -> u32 {
            1
        }
        pub fn base(e: Env) -> Asset {
            Asset::Stellar(e.current_contract_address())
        }
        pub fn assets(e: Env) -> Vec<Asset> {
            soroban_sdk::vec![&e]
        }
    }

    #[contract]
    pub struct StaleFeed;

    #[contractimpl]
    impl StaleFeed {
        pub fn decimals(_e: Env) -> u32 {
            14
        }
        pub fn lastprice(e: Env, _asset: Asset) -> Option<PriceData> {
            let timestamp = e.ledger().timestamp() - MAX_ORACLE_PRICE_AGE_SECONDS - 1;
            Some(PriceData { price: PRICE, timestamp })
        }
        pub fn resolution(_e: Env) -> u32 {
            1
        }
        pub fn base(e: Env) -> Asset {
            Asset::Stellar(e.current_contract_address())
        }
        pub fn assets(e: Env) -> Vec<Asset> {
            soroban_sdk::vec![&e]
        }
    }

    #[contract]
    pub struct FutureFeed;

    #[contractimpl]
    impl FutureFeed {
        pub fn decimals(_e: Env) -> u32 {
            14
        }
        pub fn lastprice(e: Env, _asset: Asset) -> Option<PriceData> {
            Some(PriceData { price: PRICE, timestamp: e.ledger().timestamp() + 1 })
        }
        pub fn resolution(_e: Env) -> u32 {
            1
        }
        pub fn base(e: Env) -> Asset {
            Asset::Stellar(e.current_contract_address())
        }
        pub fn assets(e: Env) -> Vec<Asset> {
            soroban_sdk::vec![&e]
        }
    }
}

/// A borrower with GOLD collateral and a USDC debt, and a liquidator with nothing to do yet.
struct LiquidationInputs {
    fixture: TestMarketFixture<'static>,
    borrower: ObligationKey,
    liquidator: Address,
}

impl LiquidationInputs {
    fn new() -> Self {
        let fixture = TestMarketFixture::new();
        let borrower = ObligationKey::new(fixture.users[0].clone());
        let liquidator = fixture.users[2].clone();

        fixture.contract_client.deposit(
            &ObligationKey::new(fixture.users[1].clone()),
            &fixture.usdc_pool_address,
            &(2 * DEFAULT_DEPOSIT_AMOUNT),
            &None,
        );
        fixture.contract_client.add_collateral(
            &borrower,
            &fixture.gold_pool_address,
            &DEFAULT_DEPOSIT_AMOUNT,
            &None,
        );
        fixture.contract_client.borrow(
            &borrower,
            &fixture.usdc_pool_address,
            &(DEFAULT_DEPOSIT_AMOUNT / 3),
            &None,
        );

        Self { fixture, borrower, liquidator }
    }

    fn liquidate(&self, borrow_pool: &Address, collateral_pool: &Address) -> Option<MCError> {
        match self.fixture.contract_client.try_liquidate(
            &self.liquidator,
            &self.borrower,
            borrow_pool,
            collateral_pool,
            &1,
            &0,
        ) {
            Err(Ok(error)) => Some(error),
            _ => None,
        }
    }
}

#[test]
fn prop_a_price_already_read_in_the_invocation_is_returned_with_no_further_checks() {
    let TestMarketFixture { e, contract_client, contract_id, usdc_pool_address, .. } =
        TestMarketFixture::new();

    let feed = e.register(probe_feeds::SilentFeed, ());
    e.as_contract(&contract_id, || market::storage::set_oracle(&e, &feed));

    // Prices no feed here returns, zero and negative included, so an `Ok` can only come from the price map.
    let mut prices = market::oracle::Prices::new(&e);
    for seeded in [424_242_424_242_424_i128, 0, -1] {
        prices.set(usdc_pool_address.clone(), seeded);
        assert_eq!(
            e.as_contract(&contract_id, || {
                market::oracle::get_asset_price(&e, &mut prices, &usdc_pool_address)
            }),
            Ok(seeded),
            "a price of {seeded} in the price map was not handed back verbatim"
        );
    }

    // Anti-vacuity: the feed behind the map refuses, so the `Ok` above bypassed it.
    e.ledger().with_mut(|li| li.timestamp += 1);
    assert_eq!(
        contract_client.try_get_pool_asset_oracle_price(&usdc_pool_address),
        Err(Ok(MCError::OracleDoesNotKnowAssetPrice)),
        "the feed answered, so the map read proves nothing"
    );
}

#[test]
fn prop_a_price_from_the_feed_is_cached_only_after_it_is_validated() {
    // Indexed by feed: silent, stale, future, zero, then the fixture's 10^14 quote.
    let expected = [
        Err(MCError::OracleDoesNotKnowAssetPrice),
        Err(MCError::OracleStalePrice),
        Err(MCError::OracleStalePrice),
        Err(MCError::NonPositiveOraclePrice),
        Ok(1_00000000000000i128),
    ];
    for (which, want) in expected.into_iter().enumerate() {
        let TestMarketFixture { e, contract_id, usdc_pool_address, oracle_client, .. } =
            TestMarketFixture::new();
        match which {
            0 => {
                let feed = e.register(probe_feeds::SilentFeed, ());
                e.as_contract(&contract_id, || market::storage::set_oracle(&e, &feed));
            }
            1 => {
                let feed = e.register(probe_feeds::StaleFeed, ());
                e.as_contract(&contract_id, || market::storage::set_oracle(&e, &feed));
            }
            2 => {
                let feed = e.register(probe_feeds::FutureFeed, ());
                e.as_contract(&contract_id, || market::storage::set_oracle(&e, &feed));
            }
            3 => crate::make_oracle_prices_zero(&e, &oracle_client),
            _ => {}
        }
        e.ledger().with_mut(|li| li.timestamp += 1);
        let mut prices = market::oracle::Prices::new(&e);

        // Anti-vacuity: with no entry in the map the read really goes to the feed.
        assert_eq!(
            prices.get(usdc_pool_address.clone()),
            None,
            "feed {which}: the map already held a price, so nothing crossed the feed"
        );

        // Called below the invocation boundary, where the map lives, as the rule calls it.
        let outcome = e.as_contract(&contract_id, || {
            market::oracle::get_asset_price(&e, &mut prices, &usdc_pool_address)
        });
        let after = prices.get(usdc_pool_address.clone());
        assert_eq!(outcome, want, "feed {which}: the answer was not judged by what it said");
        match outcome {
            Ok(price) => {
                assert!(price > 0, "feed {which}: a non-positive price was accepted");
                assert_eq!(after, Some(price), "feed {which}: the map was not filled");
            }
            Err(error) => {
                assert!(
                    matches!(
                        error,
                        MCError::OracleDoesNotKnowAssetPrice
                            | MCError::OracleStalePrice
                            | MCError::NonPositiveOraclePrice
                    ),
                    "feed {which}: refused with {error:?}, which is not an oracle error"
                );
                assert_eq!(after, None, "feed {which}: a refused price was put in the map anyway");
            }
        }
    }
}

/// Reads USDC's price past a cache holding GOLD's at 7, on the feed `which` picks: the outcome, what the cache
/// then holds for USDC, GOLD and BTC.
fn read_past_a_cached_gold_price(
    which: usize,
) -> (Result<i128, MCError>, Option<i128>, Option<i128>, Option<i128>) {
    let TestMarketFixture {
        e,
        contract_id,
        usdc_pool_address,
        gold_pool_address,
        btc_pool_address,
        oracle_client,
        ..
    } = TestMarketFixture::new();
    let feed = match which {
        0 => Some(e.register(probe_feeds::SilentFeed, ())),
        1 => Some(e.register(probe_feeds::StaleFeed, ())),
        2 => Some(e.register(probe_feeds::FutureFeed, ())),
        _ => None,
    };
    if let Some(feed) = feed {
        e.as_contract(&contract_id, || market::storage::set_oracle(&e, &feed));
    }
    if which == 3 {
        crate::make_oracle_prices_zero(&e, &oracle_client);
    }
    e.ledger().with_mut(|li| li.timestamp += 1);
    let mut prices = market::oracle::Prices::new(&e);
    prices.set(gold_pool_address.clone(), 7);
    let outcome = e.as_contract(&contract_id, || {
        market::oracle::get_asset_price(&e, &mut prices, &usdc_pool_address)
    });
    (
        outcome,
        prices.get(usdc_pool_address),
        prices.get(gold_pool_address),
        prices.get(btc_pool_address),
    )
}

#[test]
fn prop_a_refused_price_read_leaves_the_cache_as_it_was() {
    let expected = [
        MCError::OracleDoesNotKnowAssetPrice,
        MCError::OracleStalePrice,
        MCError::OracleStalePrice,
        MCError::NonPositiveOraclePrice,
    ];
    for (which, want) in expected.into_iter().enumerate() {
        let (outcome, usdc, gold, btc) = read_past_a_cached_gold_price(which);
        assert_eq!(
            outcome,
            Err(want),
            "feed {which}: the read did not refuse as the feed answered"
        );
        assert_eq!(
            (usdc, gold, btc),
            (None, Some(7), None),
            "feed {which}: a refusal changed the cache"
        );
    }
}

#[test]
fn prop_an_answered_price_read_caches_exactly_its_answer() {
    let (outcome, usdc, gold, btc) = read_past_a_cached_gold_price(4);
    let price = outcome.unwrap();
    assert_eq!(price, 1_00000000000000, "the fixture's feed quotes a dollar");
    assert_eq!(
        (usdc, gold, btc),
        (Some(price), Some(7), None),
        "the answer was not cached alone beside GOLD's price"
    );
}

#[test]
fn prop_a_liquidation_is_refused_when_the_collateral_pool_cannot_be_seized() {
    let test = LiquidationInputs::new();
    let (usdc, gold) =
        (test.fixture.usdc_pool_address.clone(), test.fixture.gold_pool_address.clone());

    // Control: with a close LTV set, the liquidation is not refused as unseizable.
    assert_ne!(
        test.liquidate(&usdc, &gold),
        Some(MCError::AssetCannotBeUsedAsCollateral),
        "a seizable collateral pool was refused as unseizable"
    );

    let mut config = test.fixture.contract_client.get_pool(&gold).config;
    config.health_config.open_ltv_bps = 0;
    config.health_config.close_ltv_bps = 0;
    test.fixture.contract_client.queue_in_pool_set(&gold, &config);
    test.fixture.pass_time(DEFAULT_UPDATE_POOL_CONFIG_IN_QUEUE_SECONDS);
    test.fixture.contract_client.apply_pool_set(&gold);

    // Anti-vacuity: the pool really is configured unseizable, not merely queued to be.
    assert_eq!(
        test.fixture.contract_client.get_pool(&gold).config.health_config.close_ltv_bps,
        0,
        "the zero close LTV never landed, so the refusal proves nothing"
    );
    assert_eq!(
        test.liquidate(&usdc, &gold),
        Some(MCError::AssetCannotBeUsedAsCollateral),
        "a pool with no close LTV was still seizable"
    );
}

#[test]
fn prop_a_liquidation_naming_an_unknown_pool_is_refused_for_that_pool() {
    let test = LiquidationInputs::new();
    let (usdc, gold) =
        (test.fixture.usdc_pool_address.clone(), test.fixture.gold_pool_address.clone());
    let nowhere = Address::generate(&test.fixture.e);

    // Anti-vacuity: the address really is not a pool.
    assert_eq!(
        test.fixture.contract_client.try_get_pool(&nowhere).err(),
        Some(Ok(MCError::PoolDoesNotExist)),
        "the address was a pool, so the refusals below prove nothing"
    );

    assert_eq!(
        test.liquidate(&nowhere, &gold),
        Some(MCError::BorrowPoolDoesNotExist),
        "a missing borrow pool was not named as such"
    );
    assert_eq!(
        test.liquidate(&usdc, &nowhere),
        Some(MCError::CollateralPoolDoesNotExist),
        "a missing collateral pool was not named as such"
    );
    let both = test.liquidate(&usdc, &gold);
    assert_ne!(both, Some(MCError::BorrowPoolDoesNotExist));
    assert_ne!(both, Some(MCError::CollateralPoolDoesNotExist));
}

#[test]
fn prop_a_pool_that_already_exists_cannot_be_initialized_again() {
    let fixture = TestMarketFixture::new();
    let TestMarketFixture { e, contract_client, contract_id, usdc_pool_address, .. } = &fixture;

    assert_eq!(
        e.as_contract(contract_id, || Pool::require_does_not_exist(e, usdc_pool_address)),
        Err(MCError::InvalidInitialization),
        "a live pool passed the initialization guard"
    );
    let fresh = Address::generate(e);
    assert_eq!(
        e.as_contract(contract_id, || Pool::require_does_not_exist(e, &fresh)),
        Ok(()),
        "an address that is no pool was refused"
    );

    // Over a live pool the only caller updates rather than initializes, so no public route reaches the guard
    // with one.
    let config = contract_client.get_pool(usdc_pool_address).config;
    contract_client.queue_in_pool_set(usdc_pool_address, &config);
    fixture.pass_time(DEFAULT_UPDATE_POOL_CONFIG_IN_QUEUE_SECONDS);
    assert_eq!(
        contract_client.try_apply_pool_set(usdc_pool_address),
        Ok(Ok(())),
        "applying a set over a live pool reached the initializer"
    );
}

#[test]
fn prop_the_market_freeze_gate_refuses_exactly_the_two_frozen_statuses() {
    let TestMarketFixture { e, contract_id, .. } = TestMarketFixture::new();
    let (mut refusals, mut passes) = (0, 0);

    for (index, status) in [
        MarketStatus::Active,
        MarketStatus::BorrowFrozen,
        MarketStatus::BorrowFrozenByAdmin,
        MarketStatus::DepositFrozen,
        MarketStatus::DepositFrozenByAdmin,
        MarketStatus::Frozen,
        MarketStatus::FrozenByAdmin,
    ]
    .into_iter()
    .enumerate()
    {
        e.as_contract(&contract_id, || market::storage::set_market_status(&e, &status));
        let outcome = e.as_contract(&contract_id, || market::misc::require_market_not_frozen(&e));
        let expected = if index >= 5 { Err(MCError::MarketIsFrozen) } else { Ok(()) };
        assert_eq!(outcome, expected, "status {index} read the wrong way");
        if index >= 5 {
            refusals += 1;
        } else {
            passes += 1;
        }
    }

    // Anti-vacuity: the sweep saw both sides, so the biconditional is not one-sided.
    assert_eq!((refusals, passes), (2, 5));
}

/// **A collateral value floor shrinks the borrowing headroom**: a borrow of 69 % of the collateral passes with no
/// floor and is refused as unhealthy at 10 000 cents. No code path raises `MinCollateralValueIsNotMet`.
#[test]
fn test_a_collateral_value_floor_shrinks_the_borrowing_headroom() {
    for cents in [0_i128, 10_000] {
        let fixture = TestMarketFixture::new();
        let borrower = ObligationKey::new(fixture.users[0].clone());

        fixture.contract_client.deposit(
            &ObligationKey::new(fixture.users[1].clone()),
            &fixture.usdc_pool_address,
            &(4 * DEFAULT_DEPOSIT_AMOUNT),
            &None,
        );
        fixture.contract_client.add_collateral(
            &borrower,
            &fixture.gold_pool_address,
            &DEFAULT_DEPOSIT_AMOUNT,
            &None,
        );

        if cents > 0 {
            fixture.contract_client.queue_in_market_update(
                &market::constants::DEFAULT_MAX_POSITIONS,
                &cents,
                &market::constants::DEFAULT_BAD_DEBT_LOCK_D,
            );
            fixture.pass_time(DEFAULT_UPDATE_POOL_CONFIG_IN_QUEUE_SECONDS);
            fixture.contract_client.apply_market_update();
        }
        assert_eq!(fixture.contract_client.get_global_state().min_collateral_value_cents, cents);

        let outcome = fixture.contract_client.try_borrow(
            &borrower,
            &fixture.usdc_pool_address,
            &((DEFAULT_DEPOSIT_AMOUNT * 69) / 100),
            &None,
        );
        let expected = if cents == 0 { Ok(Ok(())) } else { Err(Ok(MCError::UnhealthyOperation)) };
        assert_eq!(outcome, expected, "the floor at {cents} cents left the headroom unchanged");
    }
}
