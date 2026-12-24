//! Concrete runs of the Certora reachability witnesses, each test's doc naming its rule as `<module>::<rule>`. A
//! test pins every free value of its rule inside the rule's assumptions and asserts the rule's `cvlr_satisfy!`
//! condition. Unseeded storage and uncached oracle answers come from the fixture, which the prover's arbitrary
//! ones admit.
#![cfg(test)]

use market::{
    accrual::{Accrual, AccrualModel},
    constants::{
        BPS_FACTOR, MAX_APR_BPS, MAX_IR_MODIFIER, MAX_RESERVES, MIN_BAD_DEBT_LOCK_D,
        MIN_COLLATERAL_VALUE_CENTS, MIN_INSOLVENCY_LTV_BPS, MIN_UPDATE_IN_QUEUE_SECONDS,
        POOL_STATUS_ALL_ENABLED, SCALED_FIXED_POINT_DENOMINATOR,
    },
    contract::{Market as _, MarketContract},
    error::MCError,
    farms::{FarmKind, try_refresh_pool_farm},
    interest_rate_model::{InterestRate, kinked::KinkedIRConfig},
    math_utils::fixed_mul_ceil,
    obligation::{
        BorrowPosition, DepositPosition, DepositResult, Obligation, ObligationKey, OperationFees,
        compute_operation_fees,
    },
    oracle::{self, Prices},
    pool::{Pool, PoolConfig, PoolFeeConfig, PoolHealthConfig, PoolStatus},
    processors::{
        process_add_collateral, process_borrow, process_claim_cover_bad_debt_results,
        process_deposit, process_flash_borrow, process_flash_loan, process_issue_cover_bad_debt,
        process_liquidate, process_remove_collateral, process_repay, process_simulate_withdraw,
        process_submit_requests_batch, process_withdraw,
    },
    request::{Request, StandardRequest},
    storage::{self, DataKey, MarketInitParams, MarketStatus},
};
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::{
    Address, BytesN, Env, Map, String as SorobanString,
    testutils::{Address as _, Ledger as _},
    vec as svec,
};

use crate::{
    TestMarketFixture, certora_props_farms::RecordingFarm, certora_props_flash_loan::ProbingTaker,
};

/// Inside every bound the helpers place on a pinned price.
const PRICE: i128 = 10_000_000;

/// `spec_helpers::nondet_pool` at `address`, its token at the same address, every free total at zero.
fn pool_at(e: &Env, address: &Address) -> Pool {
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
        config: PoolConfig {
            status: PoolStatus { flags: POOL_STATUS_ALL_ENABLED },
            ..Default::default()
        },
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

/// `nondet_pool`'s own assumptions, checked on the pool as stored.
fn store(e: &Env, pool: &Pool) {
    assert!(0 <= pool.total_borrowed && pool.total_borrowed <= i64::MAX as i128);
    assert!(0 <= pool.total_available && pool.total_available <= i64::MAX as i128);
    assert!(pool.take_rate_fees_sum >= 0);
    storage::set_pool(e, &pool.pool_address, pool);
}

fn cache_price(prices: &mut Prices, pool: &Pool, price: i128) {
    prices.set(pool.token_address.clone(), price);
}

/// The fixture feed answering `(price, now)` for USDC, last in its asset list: an entry point builds
/// its own price map, so a seeded price reaches it only from the oracle.
fn feed_usdc_price(f: &TestMarketFixture, price: i128) {
    f.oracle_client.set_price_stable(&svec![&f.e, 1_00000000000000, 1_00000000000000, price]);
}

fn deposit_position(j_tokens: i128, collateral: i128) -> DepositPosition {
    DepositPosition { j_tokens, collateral, originally_deposited: 0, last_scarcity_withdraw_ts: 0 }
}

fn one_deposit(e: &Env, pool_address: &Address, position: DepositPosition) -> Obligation {
    let mut obligation = Obligation::new(e);
    obligation.deposits.set(pool_address.clone(), position);
    obligation.positions_count = 1;
    obligation
}

/// `batch_rules::NATIVE_NOW`, which the batch witnesses pin the clock to.
const NATIVE_NOW: u64 = 1_591_228_800;

/// `batch_rules::batch_market_pool`, with `seeded_batch_market`'s own assumptions checked on it.
fn batch_market_pool(
    e: &Env,
    address: &Address,
    available: i128,
    borrowed: i128,
    d_tokens: i128,
    j_tokens: i128,
) -> Pool {
    let mut pool = pool_at(e, address);
    pool.total_available = available;
    pool.total_borrowed = borrowed;
    pool.total_d_tokens = d_tokens;
    pool.total_j_tokens = j_tokens;
    pool.last_accrual_timestamp = NATIVE_NOW;
    pool.config.health_config.supply_limit = 0;
    pool.config.fee_config.deposit_fee_bps = 0;
    pool.config.fee_config.flash_loan_fee_bps = 0;
    assert!(pool.total_j_tokens > 0 && pool.total_j_tokens <= i64::MAX as i128);
    assert!(pool.take_rate_fees_sum <= pool.total_available);
    pool
}

/// `batch_rules::lay_out_native_batch`; the clock is the fixture's, so it is asserted where the rule assumes.
fn lay_out_native_batch(e: &Env, key: &ObligationKey, pool: &Pool, obligation: Option<Obligation>) {
    assert_eq!(e.ledger().timestamp(), NATIVE_NOW);
    storage::set_market_status(e, &MarketStatus::Active);
    storage::set_max_positions(e, 10);
    storage::set_min_collateral_value_cents(e, 0);
    storage::clear_flash_reserved(e, &pool.pool_address);
    storage::clear_farms_contract(e);
    store(e, pool);
    match obligation {
        Some(obligation) => obligation.set(e, key),
        None => storage::remove_obligation(e, key),
    }
}

/// `batch_rules::a_flashing_batch_is_reachable`; the key is a funded user.
#[test]
fn witness_a_flashing_batch_is_reachable() {
    let f = TestMarketFixture::new();
    f.usdc_sac.mint(&f.contract_id, &1_000_000);
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let key = ObligationKey::new(f.users[0].clone());
        let pool = batch_market_pool(e, &f.usdc_pool_address, 1_000_000, 0, 0, 1_000_000);
        lay_out_native_batch(e, &key, &pool, None);
        let pool_address = pool.pool_address;

        let amount: i128 = 100_000;
        assert!(0 < amount && amount <= i64::MAX as i128);

        let requests = svec![
            e,
            Request::FlashBorrow(StandardRequest { amount, pool_address: pool_address.clone() }),
            Request::Deposit(StandardRequest { amount, pool_address }),
        ];

        assert!(process_submit_requests_batch(e, &requests, &key, &None).is_ok());
    });
}

/// `batch_rules::a_batch_refused_by_its_own_accumulator_is_reachable`
#[test]
fn witness_a_batch_refused_by_its_own_accumulator_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let key = ObligationKey::new(f.users[0].clone());
        let pool =
            batch_market_pool(e, &f.usdc_pool_address, 1_000_000, 1_000_000, 1_000_000, 2_000_000);
        // `seeded_batch_borrower`'s assumptions.
        assert!(pool.total_borrowed > 0);
        assert!(pool.total_d_tokens > 0 && pool.total_d_tokens <= i64::MAX as i128);
        assert!(pool.total_collateral >= 0 && pool.total_collateral <= i64::MAX as i128);
        assert!(pool.operation_fees_sum >= 0 && pool.operation_fees_sum <= i64::MAX as i128);
        let d_tokens = 500_000;
        assert!(0 < d_tokens && d_tokens <= pool.total_d_tokens);
        let mut obligation = Obligation::new(e);
        obligation.borrows.set(
            pool.pool_address.clone(),
            BorrowPosition { d_tokens, originally_borrowed: d_tokens },
        );
        obligation.positions_count = 1;
        lay_out_native_batch(e, &key, &pool, Some(obligation));

        let bound = 1i128 << 60;
        assert!(0 <= pool.total_available && pool.total_available <= bound);
        assert!(0 <= pool.take_rate_fees_sum);
        assert!(pool.total_borrowed <= bound && pool.total_j_tokens <= bound);

        let (repaid, deposited): (i128, i128) = (i128::MAX, 1);
        assert!(repaid > 0 && deposited > 0 && deposited <= bound);
        assert!(repaid.checked_add(deposited).is_none());

        let pool_address = pool.pool_address;
        let requests = svec![
            e,
            Request::Repay(StandardRequest { amount: repaid, pool_address: pool_address.clone() }),
            Request::Deposit(StandardRequest { amount: deposited, pool_address }),
        ];

        assert_eq!(
            process_submit_requests_batch(e, &requests, &key, &None),
            Err(MCError::OverOrUnderflow)
        );
    });
}

/// `batch_rules::a_batch_whose_two_orders_disagree_on_admission_is_reachable`
#[test]
fn witness_a_batch_whose_two_orders_disagree_on_admission_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let key = ObligationKey::new(f.users[0].clone());

        let mut pool = pool_at(e, &f.usdc_pool_address);
        pool.config.health_config.supply_limit = 1_000_000;
        pool.config.fee_config.deposit_fee_bps = 0;
        pool.config.fee_config.withdraw_fee_bps = 0;
        pool.total_j_tokens = 1_000_000;
        pool.total_available = 1_000_000;
        pool.last_accrual_timestamp = NATIVE_NOW;

        let deposit = |p: &Address| {
            Request::Deposit(StandardRequest { amount: 500_000, pool_address: p.clone() })
        };
        let withdraw = |p: &Address| {
            Request::Withdraw(StandardRequest { amount: 500_000, pool_address: p.clone() })
        };
        let address = pool.pool_address.clone();
        let held = || Some(one_deposit(e, &address, deposit_position(1_000_000, 0)));

        lay_out_native_batch(e, &key, &pool, held());
        let deposit_first = process_submit_requests_batch(
            e,
            &svec![e, deposit(&address), withdraw(&address)],
            &key,
            &None,
        );

        lay_out_native_batch(e, &key, &pool, held());
        let withdraw_first = process_submit_requests_batch(
            e,
            &svec![e, withdraw(&address), deposit(&address)],
            &key,
            &None,
        );

        assert!(deposit_first.is_err() && withdraw_first.is_ok());
    });
}

/// `batch_rules::a_batch_mixing_two_kinds_on_one_pool_is_reachable`, at the draws of its witness
/// `a_batch_of_a_deposit_and_added_collateral_on_one_pool_is_reachable`.
#[test]
fn witness_a_batch_mixing_two_kinds_on_one_pool_is_reachable() {
    const COMPOSED_BOUND: i128 = 1 << 60;
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let key = ObligationKey::new(f.users[0].clone());
        let pool = batch_market_pool(e, &f.usdc_pool_address, 1_000_000, 0, 0, 1_000_000);
        // `seeded_supply_side_batch`'s assumptions.
        assert!(pool.total_j_tokens <= COMPOSED_BOUND);
        assert!(pool.total_available <= COMPOSED_BOUND && pool.total_borrowed <= COMPOSED_BOUND);
        assert!(pool.total_collateral >= 0 && pool.total_collateral <= COMPOSED_BOUND);
        assert!(pool.total_d_tokens >= 0 && pool.total_d_tokens <= COMPOSED_BOUND);
        assert!(pool.operation_fees_sum >= 0 && pool.operation_fees_sum <= COMPOSED_BOUND);
        let (j_tokens, collateral) = (1_000, 0);
        assert!(0 < j_tokens && j_tokens <= pool.total_j_tokens);
        assert!(0 <= collateral && collateral <= pool.total_collateral);
        let held = one_deposit(e, &pool.pool_address, deposit_position(j_tokens, collateral));
        lay_out_native_batch(e, &key, &pool, Some(held));
        let pool_address = pool.pool_address;
        assert_eq!(storage::get_flash_reserved(e, &pool_address), 0);

        // Kind tags 0 and 2 of `supply_side_request`.
        let (a, b) = (1_000, 500);
        assert!(0 < a && a <= COMPOSED_BOUND && 0 < b && b <= COMPOSED_BOUND);
        let requests = svec![
            e,
            Request::Deposit(StandardRequest { amount: a, pool_address: pool_address.clone() }),
            Request::AddCollateral(StandardRequest {
                amount: b,
                pool_address: pool_address.clone()
            }),
        ];

        assert!(process_submit_requests_batch(e, &requests, &key, &None).is_ok());
    });
}

/// `borrow_rules::a_borrow_that_moves_liquidity_is_reachable`
#[test]
fn witness_a_borrow_that_moves_liquidity_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let mut prices = Prices::new(e);
        // `seeded_borrow_pool(POOL_STATUS_ALL_ENABLED)`, at the totals and price the rule pins.
        storage::set_market_status(e, &MarketStatus::Active);
        storage::set_max_positions(e, 10);
        storage::set_min_collateral_value_cents(e, 0);
        let mut pool = pool_at(e, &f.usdc_pool_address);
        pool.total_available = 1_000_000;
        pool.total_j_tokens = 1_000_000;
        pool.last_accrual_timestamp = e.ledger().timestamp();
        assert!(pool.total_j_tokens >= 0 && pool.total_j_tokens <= i64::MAX as i128);
        assert!(pool.total_d_tokens >= 0 && pool.total_d_tokens <= i64::MAX as i128);
        cache_price(&mut prices, &pool, PRICE);
        store(e, &pool);
        let pool_address = pool.pool_address;

        // `seeded_value_bearing_pool`
        let mut backing = pool_at(e, &f.gold_pool_address);
        backing.total_collateral = 1_000_000_000;
        backing.config.health_config.open_ltv_bps = 8000;
        backing.config.health_config.close_ltv_bps = 8500;
        backing.total_j_tokens = 1_000_000_000;
        backing.total_available = 1_000_000_000;
        backing.total_borrowed = 0;
        backing.take_rate_fees_sum = 0;
        backing.last_accrual_timestamp = e.ledger().timestamp();
        cache_price(&mut prices, &backing, PRICE);
        store(e, &backing);
        let collateral = backing.pool_address;
        assert!(pool_address != collateral);
        assert!(storage::get_flash_reserved(e, &pool_address) == 0);

        let key = ObligationKey::new(Address::generate(e));
        one_deposit(e, &collateral, deposit_position(0, 1_000_000_000)).set(e, &key);

        let before = Pool::try_get(e, &pool_address).unwrap().total_available;
        let completed = process_borrow(e, &mut prices, &key, &pool_address, 10, &None).is_ok();
        let after = Pool::try_get(e, &pool_address).unwrap().total_available;

        assert!(completed && after < before);
    });
}

/// `view_rules::a_completed_pool_data_read_is_reachable`
#[test]
fn witness_a_completed_pool_data_read_is_reachable() {
    let f = TestMarketFixture::new();
    feed_usdc_price(&f, PRICE);
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        // `priced_pool`
        let mut pool = pool_at(e, &f.usdc_pool_address);
        pool.total_available = 1_000;
        pool.total_j_tokens = 1_000;
        pool.last_accrual_timestamp = e.ledger().timestamp();
        store(e, &pool);

        assert!(MarketContract::get_pool_data(e.clone(), pool.pool_address).is_ok());
    });
}

/// `view_rules::a_completed_market_data_read_is_reachable`
#[test]
fn witness_a_completed_market_data_read_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        // `seeded_market_globals` at the fixture's four roles, so the fixture feed prices both pools.
        storage::set_name(e, &SorobanString::from_str(e, "M"));
        storage::set_market_status(e, &MarketStatus::Active);
        storage::set_is_owned(e, true);
        storage::set_max_positions(e, 4);
        storage::set_min_collateral_value_cents(e, 0);
        storage::set_insolvency_ltv_bps(e, 9_500);
        storage::set_update_in_queue_period(e, 0);
        storage::set_bad_debt_lock_d(e, 0);
        // `priced_pool` twice, each at the feed's 10^14.
        let priced_pool = |address: &Address| {
            let mut pool = pool_at(e, address);
            pool.last_accrual_timestamp = e.ledger().timestamp();
            store(e, &pool);
            pool.pool_address
        };
        let (first, second) =
            (priced_pool(&f.usdc_pool_address), priced_pool(&f.gold_pool_address));
        assert!(first != second);
        // An empty list before they join, so the two are all it lists.
        e.storage().persistent().remove(&DataKey::AllPools);
        storage::register_pool(e, &first);
        storage::register_pool(e, &second);

        assert!(MarketContract::get_market_data(e.clone()).is_ok());
    });
}

/// The incumbent and incoming beneficiaries; neither is the insurance fund, which the rules leave free.
fn beneficiaries(e: &Env) -> (Map<Address, u32>, Map<Address, u32>) {
    let mut incumbent = Map::new(e);
    incumbent.set(Address::generate(e), 10_000);
    let mut incoming = Map::new(e);
    incoming.set(Address::generate(e), 10_000);
    (incumbent, incoming)
}

/// `view_rules::a_redirection_of_the_operation_fees_is_reachable`
#[test]
fn witness_a_redirection_of_the_operation_fees_is_reachable() {
    let f = TestMarketFixture::new();
    f.usdc_sac.mint(&f.contract_id, &1_000);
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        // `pool_with_operation_fees`
        let admin = Address::generate(e);
        storage::set_admin(e, &admin);
        storage::set_insurance_fund(e, &Address::generate(e));
        let mut pool = pool_at(e, &f.usdc_pool_address);
        pool.total_available = 1_000;
        pool.operation_fees_sum = 50;
        pool.last_accrual_timestamp = e.ledger().timestamp();
        assert!(pool.operation_fees_sum >= 0 && pool.operation_fees_sum <= i64::MAX as i128);
        let (incumbent, incoming) = beneficiaries(e);
        pool.config.fee_config.operation_fee_beneficiaries = Some(incumbent);
        store(e, &pool);
        let pool_address = pool.pool_address;

        assert!(
            MarketContract::set_operation_fees_beneficiaries(
                e.clone(),
                pool_address.clone(),
                incoming.clone()
            )
            .is_ok()
                && Pool::try_get(e, &pool_address)
                    .unwrap()
                    .config
                    .fee_config
                    .operation_fee_beneficiaries
                    == Some(incoming)
        );
    });
}

/// `view_rules::a_redirection_of_the_take_rate_fees_is_reachable`
#[test]
fn witness_a_redirection_of_the_take_rate_fees_is_reachable() {
    let f = TestMarketFixture::new();
    f.usdc_sac.mint(&f.contract_id, &1_000);
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        // `pool_with_take_rate_fees`
        let admin = Address::generate(e);
        storage::set_admin(e, &admin);
        storage::set_insurance_fund(e, &Address::generate(e));
        let mut pool = pool_at(e, &f.usdc_pool_address);
        pool.total_available = 1_000;
        pool.take_rate_fees_sum = 100;
        pool.last_accrual_timestamp = e.ledger().timestamp();
        assert!(pool.take_rate_fees_sum <= i64::MAX as i128);
        let (incumbent, incoming) = beneficiaries(e);
        pool.config.fee_config.take_rate_beneficiaries = Some(incumbent);
        store(e, &pool);
        let pool_address = pool.pool_address;

        assert!(
            MarketContract::set_take_rate_fees_beneficiaries(
                e.clone(),
                pool_address.clone(),
                incoming.clone()
            )
            .is_ok()
                && Pool::try_get(e, &pool_address)
                    .unwrap()
                    .config
                    .fee_config
                    .take_rate_beneficiaries
                    == Some(incoming)
        );
    });
}

/// `bad_debt_rules::a_cover_refused_for_a_missing_borrow_is_reachable`
#[test]
fn witness_a_cover_refused_for_a_missing_borrow_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        storage::set_insurance_fund(e, &Address::generate(e));
        storage::set_min_collateral_value_cents(e, 0);
        storage::set_bad_debt_lock_d(e, 0);

        let mut obligation = Obligation::new(e);
        obligation.insurance_fund_requests_ids.set((Address::generate(e), 0u64), 0);
        let key = ObligationKey::new(Address::generate(e));
        obligation.set(e, &key);

        assert!(
            process_issue_cover_bad_debt(e, key.clone())
                == Err(MCError::BadDebtCoverageCriterionIsNotMet)
                && !Obligation::try_get(e, &key).unwrap().insurance_fund_requests_ids.is_empty()
        );
    });
}

/// `bad_debt_rules::a_settled_bad_debt_request_is_reachable`
#[test]
fn witness_a_settled_bad_debt_request_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let now = e.ledger().timestamp();
        // `seeded_open_request` beside a fund that approves nothing negative: it holds no request 0, so the expired
        // request settles at zero.
        let mut pool = pool_at(e, &f.usdc_pool_address);
        pool.total_available = 1_000;
        pool.total_borrowed = 1_000;
        pool.total_d_tokens = 1_000;
        pool.total_j_tokens = 1_000;
        pool.last_accrual_timestamp = now;
        assert!(pool.total_d_tokens > 0 && pool.total_d_tokens <= i64::MAX as i128);
        assert!(pool.total_j_tokens > 0 && pool.total_j_tokens <= i64::MAX as i128);
        assert!(pool.take_rate_fees_sum <= pool.total_available);
        pool.bad_debt_request_count = 1;
        pool.bad_debt_lock_d = now + 3_600;
        assert!(pool.bad_debt_lock_d != 0);
        store(e, &pool);
        storage::set_insurance_fund(e, &f.insurance_fund);

        let d_tokens = 400;
        assert!(0 < d_tokens && d_tokens <= pool.total_d_tokens);
        let mut obligation = Obligation::new(e);
        obligation
            .borrows
            .set(pool.pool_address.clone(), BorrowPosition { d_tokens, ..Default::default() });
        obligation.insurance_fund_requests_ids.set((pool.pool_address.clone(), 0u64), now);
        obligation.positions_count = 1;
        let key = ObligationKey::new(Address::generate(e));
        obligation.set(e, &key);
        let address = pool.pool_address;

        let before = Pool::try_get(e, &address).unwrap();
        assert!(before.bad_debt_request_count == 1);
        assert!(process_claim_cover_bad_debt_results(e, key).is_ok());

        let after = Pool::try_get(e, &address).unwrap();
        assert!(
            after.bad_debt_request_count == 0
                && after.bad_debt_lock_d == 0
                && after.total_borrowed < before.total_borrowed
        );
    });
}

/// `admin_gate_rules::seeded_market`
fn seeded_admin_market(e: &Env, delay: u64) -> Address {
    let admin = Address::generate(e);
    storage::set_admin(e, &admin);
    storage::set_is_owned(e, true);
    storage::set_update_in_queue_period(e, delay);
    let _ = storage::remove_market_config_update(e);
    admin
}

/// `admin_gate_rules::a_fee_redirection_that_empties_a_bucket_is_reachable`
#[test]
fn witness_a_fee_redirection_that_empties_a_bucket_is_reachable() {
    let f = TestMarketFixture::new();
    f.usdc_sac.mint(&f.contract_id, &1_000);
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        // `seeded_pool_owing_fees`
        seeded_admin_market(e, 0);
        storage::set_insurance_fund(e, &Address::generate(e));
        let mut pool = pool_at(e, &f.usdc_pool_address);
        pool.total_available = 1_000;
        pool.take_rate_fees_sum = 100;
        pool.operation_fees_sum = 50;
        pool.last_accrual_timestamp = e.ledger().timestamp();
        assert!(pool.operation_fees_sum >= 0 && pool.operation_fees_sum <= i64::MAX as i128);
        assert!(pool.take_rate_fees_sum <= pool.total_available);
        let (incumbent, incoming) = beneficiaries(e);
        pool.config.fee_config.take_rate_beneficiaries = Some(incumbent.clone());
        pool.config.fee_config.operation_fee_beneficiaries = Some(incumbent);
        store(e, &pool);
        let address = pool.pool_address;

        assert!(Pool::try_get(e, &address).unwrap().take_rate_fees_sum > 0);
        assert!(
            MarketContract::set_take_rate_fees_beneficiaries(e.clone(), address.clone(), incoming)
                .is_ok()
        );

        assert!(Pool::try_get(e, &address).unwrap().take_rate_fees_sum == 0);
    });
}

/// `admin_gate_rules::a_pool_set_a_stranger_can_apply_is_reachable`
#[test]
fn witness_a_pool_set_a_stranger_can_apply_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        // At the seeded pool's stamp: the apply accrues nothing.
        e.ledger().with_mut(|li| li.timestamp = 0);
        seeded_admin_market(e, 0);
        // `seeded_pool`
        let pool = pool_at(e, &f.usdc_pool_address);
        store(e, &pool);
        let address = pool.pool_address;

        let queued = PoolConfig { status: PoolStatus { flags: 0 }, ..Default::default() };
        assert!(Pool::try_get(e, &address).unwrap().config.status.flags != 0);
        assert!(storage::queue_in_pool_set(e, &address, &queued).is_ok());

        assert!(
            MarketContract::apply_pool_set(e.clone(), address.clone()).is_ok()
                && Pool::try_get(e, &address).unwrap().config == queued
        );
    });
}

/// `admin_gate_rules::a_market_update_that_lands_is_reachable`
#[test]
fn witness_a_market_update_that_lands_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        seeded_admin_market(e, 0);
        storage::set_max_positions(e, 2);
        assert!(storage::queue_in_market_config_update(e, MAX_RESERVES, 0, 0).is_ok());

        assert!(MarketContract::apply_market_update(e.clone()).is_ok());

        assert!(storage::get_max_positions(e) == MAX_RESERVES);
    });
}

/// The `seeded_pool` both flash files share, holding 1 000 tokens the market really has.
fn seeded_flash_pool(f: &TestMarketFixture) -> Pool {
    let mut pool = pool_at(&f.e, &f.usdc_pool_address);
    pool.total_available = 1_000;
    store(&f.e, &pool);
    pool
}

/// `flash_borrow_rules::a_flash_borrow_that_reserves_is_reachable`
#[test]
fn witness_a_flash_borrow_that_reserves_is_reachable() {
    let f = TestMarketFixture::new();
    f.usdc_sac.mint(&f.contract_id, &1_000);
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let pool = seeded_flash_pool(&f);
        let pool_address = pool.pool_address.clone();
        let amount = 100;

        let completed = process_flash_borrow(
            e,
            &Address::generate(e),
            StandardRequest { amount, pool_address: pool_address.clone() },
        )
        .is_ok();

        assert!(completed && storage::get_flash_reserved(e, &pool_address) > 0);
    });
}

/// `flash_borrow_rules::a_flash_borrow_under_a_market_wide_freeze_is_reachable`
#[test]
fn witness_a_flash_borrow_under_a_market_wide_freeze_is_reachable() {
    let f = TestMarketFixture::new();
    f.usdc_sac.mint(&f.contract_id, &1_000);
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        storage::set_market_status(e, &MarketStatus::FrozenByAdmin);
        let pool = seeded_flash_pool(&f);
        let amount = 100;

        assert!(
            process_flash_borrow(
                e,
                &Address::generate(e),
                StandardRequest { amount, pool_address: pool.pool_address.clone() }
            )
            .is_ok()
        );
    });
}

/// `flash_loan_rules::flash_loan` with a receiver that repays: the rule's receiver is free.
fn flash_loan(f: &TestMarketFixture, pool_address: &Address, amount: i128) -> Result<(), MCError> {
    let taker = f.e.register(ProbingTaker, (f.contract_id.clone(), pool_address.clone(), 0u32));
    f.usdc_sac.mint(&taker, &1_000);
    f.e.as_contract(&f.contract_id, || {
        process_flash_loan(&f.e, &Address::generate(&f.e), &taker, pool_address, amount)
    })
}

/// `flash_loan_rules::a_flash_loan_past_every_gate_is_reachable`
#[test]
fn witness_a_flash_loan_past_every_gate_is_reachable() {
    let f = TestMarketFixture::new();
    f.usdc_sac.mint(&f.contract_id, &1_000);
    let pool = f.e.as_contract(&f.contract_id, || seeded_flash_pool(&f));
    let amount = 100;

    assert!(flash_loan(&f, &pool.pool_address, amount).is_ok());
}

/// `flash_loan_rules::a_flash_loan_under_a_market_wide_freeze_is_reachable`
#[test]
fn witness_a_flash_loan_under_a_market_wide_freeze_is_reachable() {
    let f = TestMarketFixture::new();
    f.usdc_sac.mint(&f.contract_id, &1_000);
    let pool = f.e.as_contract(&f.contract_id, || {
        storage::set_market_status(&f.e, &MarketStatus::FrozenByAdmin);
        seeded_flash_pool(&f)
    });
    let amount = 100;

    assert!(flash_loan(&f, &pool.pool_address, amount).is_ok());
}

/// `differential_rules::priced_pool_in_storage`, with `nondet_share_pool`'s bounds checked.
fn priced_pool_in_storage(e: &Env, prices: &mut Prices, mut pool: Pool) -> Pool {
    assert!(0 <= pool.total_d_tokens && pool.total_d_tokens <= i64::MAX as i128);
    assert!(0 <= pool.total_j_tokens && pool.total_j_tokens <= i64::MAX as i128);
    assert!(0 <= pool.total_collateral && pool.total_collateral <= i64::MAX as i128);
    pool.token_address = pool.pool_address.clone();
    cache_price(prices, &pool, PRICE);
    store(e, &pool);
    pool
}

/// `differential_rules::a_headroom_above_zero_alongside_a_real_debt_is_reachable`
#[test]
fn witness_a_headroom_above_zero_alongside_a_real_debt_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let mut prices = Prices::new(e);
        storage::set_min_collateral_value_cents(e, 0);

        let mut pool = priced_pool_in_storage(
            e,
            &mut prices,
            Pool {
                total_available: 1_000,
                total_borrowed: 10_000_000,
                total_d_tokens: 10_000_000,
                total_j_tokens: 1_000,
                ..pool_at(e, &f.usdc_pool_address)
            },
        );
        cache_price(&mut prices, &pool, 100_000_000_000_000);
        let scalar_bps: i128 = 5_000;
        assert!(0 < scalar_bps && scalar_bps < BPS_FACTOR);
        pool.config.health_config.open_ltv_bps = scalar_bps;
        pool.config.health_config.liability_factor_bps = scalar_bps;
        store(e, &pool);

        let (collateral, d_tokens): (i128, i128) = (1_000_000_000_000, 10_000_000);
        assert!(0 <= collateral && collateral <= i64::MAX as i128);
        assert!(0 < d_tokens && d_tokens <= pool.total_d_tokens);

        let owed = pool.compute_tokens_from_d_tokens_ceil(e, d_tokens).unwrap_or(0);

        let mut obligation = one_deposit(e, &pool.pool_address, deposit_position(0, collateral));
        obligation
            .borrows
            .set(pool.pool_address.clone(), BorrowPosition { d_tokens, originally_borrowed: 0 });
        obligation.positions_count = 2;

        let freeable = obligation
            .compute_max_healthy_collateral_removed_amount(e, &mut prices, &pool)
            .unwrap_or(0);

        assert!(owed > 0 && freeable > 0);
    });
}

/// `differential_rules::an_advertised_debt_rate_that_rounded_up_is_reachable`
#[test]
fn witness_an_advertised_debt_rate_that_rounded_up_is_reachable() {
    let f = TestMarketFixture::new();
    feed_usdc_price(&f, PRICE);
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let mut prices = Prices::new(e);
        let pool = priced_pool_in_storage(
            e,
            &mut prices,
            Pool {
                total_available: 1_000,
                total_borrowed: 30_001,
                total_d_tokens: 30_000,
                total_j_tokens: 10_000,
                ..pool_at(e, &f.usdc_pool_address)
            },
        );
        assert!(pool.total_j_tokens >= BPS_FACTOR && pool.total_d_tokens >= BPS_FACTOR);
        assert!(pool.compute_tokens_from_j_tokens_floor(e, BPS_FACTOR).is_ok());
        assert!(pool.compute_tokens_from_d_tokens_ceil(e, BPS_FACTOR).is_ok());

        let floor = Pool::compute_tokens_from_shares_floor(
            e,
            BPS_FACTOR,
            pool.total_d_tokens,
            pool.total_borrowed,
        );
        assert!(floor.is_ok());
        let floor = floor.unwrap();

        let rate = pool.get_pool_data(e).map(|data| data.d_token_rate_ceil_bps);
        assert!(rate == Ok(floor + 1));
    });
}

/// `differential_rules::a_debt_valuation_that_rounded_up_is_reachable`
#[test]
fn witness_a_debt_valuation_that_rounded_up_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let mut prices = Prices::new(e);
        let pool = priced_pool_in_storage(
            e,
            &mut prices,
            Pool { total_borrowed: 1, total_d_tokens: 1, ..pool_at(e, &f.usdc_pool_address) },
        );
        cache_price(&mut prices, &pool, 1);
        let d_tokens: i128 = 1;
        assert!(0 < d_tokens && d_tokens <= pool.total_d_tokens);

        let mut obligation = Obligation::new(e);
        obligation
            .borrows
            .set(pool.pool_address.clone(), BorrowPosition { d_tokens, originally_borrowed: 0 });
        obligation.positions_count = 1;
        let debt = pool.compute_tokens_from_d_tokens_ceil(e, d_tokens);
        assert!(debt.is_ok());
        let floor = market::oracle::get_asset_value_floor(
            e,
            &mut prices,
            debt.unwrap(),
            &pool.token_address,
            pool.token_decimals,
        );
        assert!(floor.is_ok());

        assert!(obligation.compute_debt_value(e, &mut prices) == Ok(floor.unwrap() + 1));
    });
}

/// `differential_rules::a_utilization_ratio_that_rounded_up_is_reachable`
#[test]
fn witness_a_utilization_ratio_that_rounded_up_is_reachable() {
    let e = Env::default();
    let pool =
        Pool { total_available: 10_000, total_borrowed: 1, ..pool_at(&e, &Address::generate(&e)) };
    let supply = pool.total_supply();
    assert!(supply.is_ok());
    let supply = supply.unwrap();
    assert!(supply >= BPS_FACTOR);

    let floor = Pool::compute_tokens_from_shares_floor(&e, BPS_FACTOR, supply, pool.total_borrowed);
    assert!(floor.is_ok());

    assert!(pool.compute_utilization_ratio_bps() == Ok(floor.unwrap() + 1));
}

/// `liquidation_rules::unit_rate_pool`
fn unit_rate_pool(
    e: &Env,
    prices: &mut Prices,
    address: &Address,
    close_ltv_bps: i128,
    shares: i128,
    tokens: i128,
) -> Address {
    let mut pool = pool_at(e, address);
    pool.config.health_config.open_ltv_bps = 0;
    pool.config.health_config.close_ltv_bps = close_ltv_bps;
    pool.token_decimals = 7;
    pool.total_j_tokens = shares;
    pool.total_d_tokens = shares;
    pool.total_borrowed = tokens;
    pool.total_available = tokens;
    pool.take_rate_fees_sum = 0;
    cache_price(prices, &pool, PRICE);
    store(e, &pool);
    pool.pool_address
}

/// The borrower the obligation-level liquidation witnesses share: 1 000 shares and 1 000 000 plain
/// collateral against 900 000 debt shares, counted as its two positions.
fn shared_liquidation_obligation(e: &Env, collateral: &Address, borrow: &Address) -> Obligation {
    let mut obligation = Obligation::new(e);
    obligation.deposits.set(collateral.clone(), deposit_position(1_000, 1_000_000));
    obligation
        .borrows
        .set(borrow.clone(), BorrowPosition { d_tokens: 900_000, originally_borrowed: 0 });
    obligation.positions_count = 2;
    obligation
}

/// `liquidation_rules::a_seizing_liquidation_is_reachable`
#[test]
fn witness_a_seizing_liquidation_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let mut prices = Prices::new(e);
        storage::set_min_collateral_value_cents(e, 0);

        let borrow_address =
            unit_rate_pool(e, &mut prices, &f.usdc_pool_address, 8500, 1_000_000, 1_000_000);
        let collateral_address =
            unit_rate_pool(e, &mut prices, &f.gold_pool_address, 8500, 1_000_000, 1_000);
        assert!(borrow_address != collateral_address);

        let borrow_pool = Pool::try_get(e, &borrow_address).unwrap();
        let collateral_pool = Pool::try_get(e, &collateral_address).unwrap();
        let mut obligation = shared_liquidation_obligation(e, &collateral_address, &borrow_address);

        let repay_amount: i128 = 100_000;
        assert!(repay_amount > 0 && repay_amount <= 1_000_000);

        let Ok(result) =
            obligation.liquidate(e, &mut prices, &borrow_pool, &collateral_pool, repay_amount, 0)
        else {
            panic!("the liquidation was refused, so the satisfy is never reached");
        };
        assert!(result.plain_collateral_seized > 0 || result.j_tokens_seized > 0);
    });
}

/// `liquidation_rules::a_refunding_liquidation_at_a_positive_floor_is_reachable`
#[test]
fn witness_a_refunding_liquidation_at_a_positive_floor_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let mut prices = Prices::new(e);
        let cents: i128 = 500;
        assert!(0 < cents && cents <= i64::MAX as i128);
        storage::set_min_collateral_value_cents(e, cents);

        let borrow_address =
            unit_rate_pool(e, &mut prices, &f.usdc_pool_address, 8500, 1_000_000, 1_000_000);
        let collateral_address =
            unit_rate_pool(e, &mut prices, &f.gold_pool_address, 8500, 1_000_000, 1_000);
        assert!(borrow_address != collateral_address);

        let borrow_pool = Pool::try_get(e, &borrow_address).unwrap();
        let collateral_pool = Pool::try_get(e, &collateral_address).unwrap();
        let mut obligation = Obligation::new(e);
        obligation.deposits.set(collateral_address, deposit_position(1_000, 0));
        obligation
            .borrows
            .set(borrow_address, BorrowPosition { d_tokens: 900_000, originally_borrowed: 0 });
        obligation.positions_count = 2;

        let repay_amount: i128 = 1_000;
        assert!(repay_amount > 0 && repay_amount <= 1_000_000);

        let Ok(result) =
            obligation.liquidate(e, &mut prices, &borrow_pool, &collateral_pool, repay_amount, 0)
        else {
            panic!("the liquidation was refused, so the satisfy is never reached");
        };
        assert!(result.amount_to_send_back > 0);
    });
}

/// `liquidation_rules::a_liquidation_honoring_a_non_zero_demand_is_reachable`
#[test]
fn witness_a_liquidation_honoring_a_non_zero_demand_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let mut prices = Prices::new(e);
        storage::set_min_collateral_value_cents(e, 0);

        let borrow_address =
            unit_rate_pool(e, &mut prices, &f.usdc_pool_address, 8500, 1_000_000, 1_000_000);
        let collateral_address =
            unit_rate_pool(e, &mut prices, &f.gold_pool_address, 8500, 1_000_000, 1_000_000);
        assert!(borrow_address != collateral_address);

        let borrow_pool = Pool::try_get(e, &borrow_address).unwrap();
        let collateral_pool = Pool::try_get(e, &collateral_address).unwrap();
        let mut obligation = shared_liquidation_obligation(e, &collateral_address, &borrow_address);

        let demanded: i128 = 1_000;
        assert!(demanded > 0 && demanded <= 1_000);

        assert!(
            obligation
                .liquidate(e, &mut prices, &borrow_pool, &collateral_pool, 10_000, demanded)
                .is_ok()
        );
    });
}

/// `liquidation_rules::a_liquidation_seizing_supply_shares_through_the_entry_point_is_reachable`
#[test]
fn witness_a_liquidation_seizing_supply_shares_through_the_entry_point_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let mut prices = Prices::new(e);
        // `seeded_share_only_liquidation`
        storage::set_min_collateral_value_cents(e, 0);
        storage::set_max_positions(e, 4);
        storage::set_insolvency_ltv_bps(e, 9_500);

        let borrow_address =
            unit_rate_pool(e, &mut prices, &f.usdc_pool_address, 8500, 1_000_000, 1_000_000);
        let collateral_address =
            unit_rate_pool(e, &mut prices, &f.gold_pool_address, 8500, 1_000_000, 1_000_000);
        assert!(borrow_address != collateral_address);
        // `accrued_pool`
        for (address, lent) in [(&borrow_address, 1_300_000), (&collateral_address, 1_000_000)] {
            let mut pool = Pool::try_get(e, address).unwrap();
            pool.last_accrual_timestamp = e.ledger().timestamp();
            pool.total_borrowed = lent;
            storage::set_pool(e, address, &pool);
        }

        let key = ObligationKey::new(Address::generate(e));
        let (j_tokens, d_tokens): (i128, i128) = (500_000, 900_000);
        assert!(0 < j_tokens && j_tokens <= 1_000_000);
        assert!(0 < d_tokens && d_tokens <= 1_000_000);
        let mut obligation = one_deposit(e, &collateral_address, deposit_position(j_tokens, 0));
        obligation
            .borrows
            .set(borrow_address.clone(), BorrowPosition { d_tokens, originally_borrowed: 0 });
        obligation.positions_count = 2;
        obligation.set(e, &key);

        let liquidator = Address::generate(e);
        assert!(liquidator != key.user);
        let liquidator_key = ObligationKey::new(liquidator.clone());

        let repay_amount: i128 = 100_000;
        assert!(repay_amount > 0 && repay_amount <= 1_000_000);
        assert!(
            process_liquidate(
                e,
                &mut prices,
                &liquidator_key,
                &key,
                &borrow_address,
                &collateral_address,
                repay_amount,
                0,
            )
            .is_ok()
        );

        let held = Obligation::try_get(e, &liquidator_key)
            .ok()
            .and_then(|o| o.deposits.get(collateral_address.clone()))
            .map_or(0, |d| d.j_tokens);
        assert!(held > 0);
    });
}

/// `liquidation_rules::a_refused_adjustment_is_reachable`
#[test]
fn witness_a_refused_adjustment_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let mut position = BorrowPosition { d_tokens: 0, originally_borrowed: 0 };
        let delta: i128 = -1;
        assert!(delta < 0 && delta >= -(i64::MAX as i128));

        assert!(position.adjust_d_tokens(&f.e, delta).is_err());
    });
}

/// `modular_liquidation_rules::a_liquidation_position_update_that_answers_is_reachable`, read off
/// `Obligation::liquidate`, where the update is inline: plain collateral covers a seizure of the whole debt.
#[test]
fn witness_a_liquidation_position_update_that_answers_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let mut prices = Prices::new(e);
        storage::set_min_collateral_value_cents(e, 0);

        let borrow_address =
            unit_rate_pool(e, &mut prices, &f.usdc_pool_address, 8500, 1_000_000, 1_000_000);
        let collateral_address =
            unit_rate_pool(e, &mut prices, &f.gold_pool_address, 8500, 1_000_000, 1_000);
        let mut borrow_pool = Pool::try_get(e, &borrow_address).unwrap();
        // The borrower is solvent, so only a full close factor lets the whole debt go at once.
        borrow_pool.config.health_config.liquidation_close_factor_bps = BPS_FACTOR;
        let collateral_pool = Pool::try_get(e, &collateral_address).unwrap();
        let mut obligation = shared_liquidation_obligation(e, &collateral_address, &borrow_address);
        let deposit = obligation.deposits.get(collateral_address.clone()).unwrap();
        let demanded: i128 = 0;
        assert!(demanded >= 0 && collateral_pool.total_j_tokens >= 0);
        assert!(deposit.collateral >= 0 && deposit.j_tokens >= 0);
        let debt = borrow_pool.compute_tokens_from_d_tokens_ceil(e, 900_000).unwrap();

        let outcome =
            obligation.liquidate(e, &mut prices, &borrow_pool, &collateral_pool, debt, demanded);

        let result = outcome.unwrap();
        assert!(result.debt_repaid == debt && result.tokens_from_j_tokens_seized == 0);
        assert!(deposit.collateral >= result.plain_collateral_seized);
    });
}

/// `error_branch_rules::a_liquidation_refused_on_an_unseizable_collateral_pool_is_reachable`
#[test]
fn witness_a_liquidation_refused_on_an_unseizable_collateral_pool_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let mut prices = Prices::new(e);
        let borrow_address = f.usdc_pool_address.clone();
        let collateral_address = f.gold_pool_address.clone();
        assert!(borrow_address != collateral_address);
        // `seeded_pool_at`
        for (address, close_ltv_bps) in
            [(&borrow_address, BPS_FACTOR / 2), (&collateral_address, 0)]
        {
            let mut pool = pool_at(e, address);
            pool.last_accrual_timestamp = e.ledger().timestamp();
            pool.config.health_config.open_ltv_bps = 0;
            pool.config.health_config.close_ltv_bps = close_ltv_bps;
            store(e, &pool);
        }

        // `seeded_empty_obligation`
        let key = ObligationKey::new(Address::generate(e));
        Obligation::new(e).set(e, &key);
        let liquidator = Address::generate(e);
        assert!(liquidator != key.user);
        let repay_amount: i128 = 1;
        assert!(repay_amount > 0);

        let outcome = process_liquidate(
            e,
            &mut prices,
            &ObligationKey::new(liquidator.clone()),
            &key,
            &borrow_address,
            &collateral_address,
            repay_amount,
            0,
        );

        assert!(matches!(outcome, Err(MCError::AssetCannotBeUsedAsCollateral)));
    });
}

/// `error_branch_rules::a_feed_price_reaching_the_cache_is_reachable`
#[test]
fn witness_a_feed_price_reaching_the_cache_is_reachable() {
    let f = TestMarketFixture::new();
    feed_usdc_price(&f, PRICE);
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let asset = f.usdc_token_address.clone();
        let mut prices = Prices::new(e);

        assert!(
            oracle::get_asset_price(e, &mut prices, &asset).is_ok() && prices.get(asset).is_some()
        );
    });
}

/// `error_branch_rules::a_price_moved_between_invocations_is_reachable`
#[test]
fn witness_a_price_moved_between_invocations_is_reachable() {
    let f = TestMarketFixture::new();
    let asset = f.usdc_token_address.clone();
    let read = |prices: &mut Prices| {
        f.e.as_contract(&f.contract_id, || oracle::get_asset_price(&f.e, prices, &asset))
    };
    feed_usdc_price(&f, PRICE);
    let mut prices = Prices::new(&f.e);
    let first = read(&mut prices);
    feed_usdc_price(&f, 2 * PRICE);
    let again = read(&mut prices);
    let next = read(&mut Prices::new(&f.e));

    assert!(first.is_ok() && again == first && next.is_ok() && next != first);
}

/// `farm_rules::a_permissionless_refresh_that_reaches_a_farm_is_reachable`
#[test]
fn witness_a_permissionless_refresh_that_reaches_a_farm_is_reachable() {
    let f = TestMarketFixture::new();
    let farms = f.e.register(RecordingFarm, ());
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        // `seeded_small_position`
        let mut pool = pool_at(e, &f.usdc_pool_address);
        pool.last_accrual_timestamp = e.ledger().timestamp();
        (pool.total_borrowed, pool.total_d_tokens, pool.total_j_tokens) = (5, 5, 10);
        (pool.total_available, pool.total_collateral) = (5, 0);
        (pool.operation_fees_sum, pool.take_rate_fees_sum) = (0, 0);
        pool.farm_supply = Some(BytesN::from_array(e, &[1; 32]));
        pool.farm_debt = Some(BytesN::from_array(e, &[2; 32]));
        store(e, &pool);
        storage::set_farms_contract(e, &farms);

        let user = Address::generate(e);
        let mut obligation = Obligation::new(e);
        obligation.deposits.set(
            pool.pool_address.clone(),
            DepositPosition {
                j_tokens: 10,
                collateral: 0,
                originally_deposited: 10,
                last_scarcity_withdraw_ts: 0,
            },
        );
        obligation
            .borrows
            .set(pool.pool_address.clone(), BorrowPosition { d_tokens: 5, originally_borrowed: 5 });
        obligation.positions_count = 2;
        storage::set_obligation(e, &ObligationKey::new(user.clone()), &obligation);

        let pools = svec![e, pool.pool_address.clone()];
        assert!(
            MarketContract::refresh_farm_stakes(e.clone(), ObligationKey::new(user), pools).is_ok()
        );
    });
}

/// `farm_rules::a_debt_farm_push_under_a_bad_debt_request_is_reachable`
#[test]
fn witness_a_debt_farm_push_under_a_bad_debt_request_is_reachable() {
    let f = TestMarketFixture::new();
    let farms = f.e.register(RecordingFarm, ());
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        storage::set_farms_contract(e, &farms);
        let mut pool = pool_at(e, &f.usdc_pool_address);
        pool.farm_debt = Some(BytesN::from_array(e, &[2; 32]));
        let mut obligation = Obligation::new(e);
        obligation
            .borrows
            .set(pool.pool_address.clone(), BorrowPosition { d_tokens: 5, originally_borrowed: 5 });
        obligation.insurance_fund_requests_ids.set((pool.pool_address.clone(), 7), 1);
        let key = ObligationKey::new(Address::generate(e));

        assert!(try_refresh_pool_farm(e, &obligation, &key, &pool, FarmKind::Debt).is_ok());
    });
}

/// `limit_rules::a_pool_at_its_own_supply_cap_is_reachable`
#[test]
fn witness_a_pool_at_its_own_supply_cap_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        // `seeded_capped_pool`
        storage::set_market_status(e, &MarketStatus::Active);
        storage::set_max_positions(e, MAX_RESERVES);
        let mut pool = pool_at(e, &f.usdc_pool_address);
        pool.total_available = 1_000;
        pool.total_collateral = 200;
        pool.last_accrual_timestamp = e.ledger().timestamp();
        pool.config.health_config.supply_limit = 1_300;
        pool.config.fee_config.deposit_fee_bps = 0;
        assert!(pool.config.health_config.supply_limit >= 0);
        assert!(pool.total_j_tokens >= 0 && pool.total_j_tokens <= i64::MAX as i128);
        assert!(pool.total_collateral >= 0 && pool.total_collateral <= i64::MAX as i128);
        storage::set_flash_reserved(e, &pool.pool_address, 0);
        store(e, &pool);

        let key = ObligationKey::new(Address::generate(e));
        Obligation::new(e).set(e, &key);
        let amount = 100;

        assert!(
            pool.config.health_config.supply_limit > 0
                && pool.total_supply().unwrap() + pool.total_collateral + amount
                    == pool.config.health_config.supply_limit
                && process_add_collateral(
                    e,
                    &mut market::oracle::Prices::new(e),
                    &key,
                    &pool.pool_address,
                    amount,
                    &None
                )
                .is_ok()
        );
    });
}

/// `limit_rules::a_withdrawal_braked_by_scarcity_is_reachable`
#[test]
fn witness_a_withdrawal_braked_by_scarcity_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let mut prices = Prices::new(e);
        // `seeded_scarcity_pool` over `limit_rules::seeded_pool`
        let mut pool = pool_at(e, &f.usdc_pool_address);
        pool.total_available = 1_000;
        pool.total_borrowed = 9_000;
        pool.total_d_tokens = 9_000;
        pool.total_j_tokens = 10_000;
        pool.last_accrual_timestamp = e.ledger().timestamp();
        assert!(pool.total_j_tokens >= 0 && pool.total_j_tokens <= i64::MAX as i128);
        assert!(pool.total_d_tokens >= 0 && pool.total_d_tokens <= i64::MAX as i128);
        assert!(pool.total_collateral >= 0 && pool.total_collateral <= i64::MAX as i128);
        storage::set_flash_reserved(e, &pool.pool_address, 0);
        let health = &mut pool.config.health_config;
        health.utilization_ratio_limit_bps = 9_000;
        health.withdraw_scarcity_limit_bps = 1_000;
        health.withdraw_scarcity_cooldown_s = 0;
        assert!(
            0 <= health.utilization_ratio_limit_bps
                && health.utilization_ratio_limit_bps <= BPS_FACTOR
        );
        assert!(
            0 <= health.withdraw_scarcity_limit_bps
                && health.withdraw_scarcity_limit_bps <= BPS_FACTOR
        );
        assert!(health.withdraw_scarcity_cooldown_s <= 24 * 60 * 60);
        pool.config.fee_config.withdraw_fee_bps = 0;
        assert!(pool.total_supply().unwrap() > 0);
        store(e, &pool);

        // `seeded_lender(&pool, 0)`
        let j_tokens = 10_000;
        assert!(0 < j_tokens && j_tokens <= pool.total_j_tokens);
        let key = ObligationKey::new(Address::generate(e));
        one_deposit(e, &pool.pool_address, deposit_position(j_tokens, 0)).set(e, &key);

        // `nondet_unshadowed_withdrawal`
        let amount: i128 = 500;
        assert!(0 < amount && amount <= i64::MAX as i128);
        assert!(amount <= pool.compute_tokens_from_j_tokens_floor(e, j_tokens).unwrap());
        assert!(amount <= pool.payable_available(e).unwrap());

        let outcome = process_withdraw(e, &mut prices, &key, &pool.pool_address, amount, &None);

        assert!(matches!(outcome, Err(MCError::WithdrawScarcityOverLimit)));
    });
}

/// `entry_rules::seeded_market`, with the pool's free totals written by `totals`.
fn seeded_entry_market(
    f: &TestMarketFixture,
    totals: impl FnOnce(&mut Pool),
) -> (ObligationKey, Pool) {
    let e = &f.e;
    storage::set_market_status(e, &MarketStatus::Active);
    storage::set_max_positions(e, 10);

    let mut pool = pool_at(e, &f.usdc_pool_address);
    totals(&mut pool);
    pool.config.health_config.supply_limit = 0;
    pool.config.fee_config.deposit_fee_bps = 0;
    pool.last_accrual_timestamp = e.ledger().timestamp();
    assert!(pool.total_j_tokens >= 0 && pool.total_j_tokens <= i64::MAX as i128);
    assert!(pool.take_rate_fees_sum <= pool.total_available);
    store(e, &pool);

    (ObligationKey::new(Address::generate(e)), pool)
}

/// `entry_rules::a_successful_deposit_is_reachable`
#[test]
fn witness_a_successful_deposit_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let (key, pool) = seeded_entry_market(&f, |pool| {
            pool.total_available = 1_000;
            pool.total_j_tokens = 1_000;
        });

        let amount: i128 = 100;
        assert!(0 < amount && amount <= i64::MAX as i128);

        assert!(
            process_deposit(
                e,
                &mut market::oracle::Prices::new(e),
                &key,
                &pool.pool_address,
                amount,
                &None
            )
            .is_ok()
        );
    });
}

/// `entry_rules::a_repayment_that_clears_the_whole_debt_is_reachable`
#[test]
fn witness_a_repayment_that_clears_the_whole_debt_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        // `seeded_borrower`
        let (key, mut pool) = seeded_entry_market(&f, |pool| {
            pool.total_borrowed = 1_000;
            pool.total_d_tokens = 1_000;
        });
        let repay_fee_bps: u32 = 0;
        assert!(repay_fee_bps < BPS_FACTOR as u32);
        pool.config.fee_config.repay_fee_bps = repay_fee_bps;
        assert!(pool.total_borrowed > 0);
        assert!(pool.total_d_tokens > 0 && pool.total_d_tokens <= i64::MAX as i128);
        assert!(pool.total_collateral >= 0 && pool.total_collateral <= i64::MAX as i128);
        assert!(pool.operation_fees_sum >= 0 && pool.operation_fees_sum <= i64::MAX as i128);
        store(e, &pool);
        let pool_address = pool.pool_address.clone();

        let d_tokens = 1_000;
        assert!(0 < d_tokens && d_tokens <= pool.total_d_tokens);
        let mut obligation = Obligation::new(e);
        obligation
            .borrows
            .set(pool_address.clone(), BorrowPosition { d_tokens, originally_borrowed: d_tokens });
        obligation.positions_count = 1;
        obligation.set(e, &key);

        let amount: i128 = 2_000;
        assert!(0 < amount && amount <= i64::MAX as i128);
        assert!(process_repay(e, &key, &pool_address, amount, &None).is_ok());

        let owed_shares = Obligation::try_get(e, &key)
            .map_or(0, |o| o.borrows.get(pool_address.clone()).map_or(0, |p| p.d_tokens));
        assert!(owed_shares == 0);
    });
}

/// `entry_rules::a_simulation_that_previews_a_full_exit_is_reachable`
#[test]
fn witness_a_simulation_that_previews_a_full_exit_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        // `entry_rules::seeded_lender`
        let (key, mut pool) = seeded_entry_market(&f, |pool| {
            pool.total_available = 1_000_000;
            pool.total_j_tokens = 1_000_000;
        });
        let withdraw_fee_bps: u32 = 0;
        assert!(withdraw_fee_bps < BPS_FACTOR as u32);
        pool.config.fee_config.withdraw_fee_bps = withdraw_fee_bps;
        pool.config.fee_config.withdraw_max_scarcity_fee_bps = 0;
        pool.last_accrual_timestamp = e.ledger().timestamp();
        assert!(pool.last_accrual_timestamp <= e.ledger().timestamp());
        assert!(pool.total_j_tokens > 0 && pool.total_j_tokens <= i64::MAX as i128);
        assert!(pool.total_d_tokens >= 0 && pool.total_d_tokens <= i64::MAX as i128);
        assert!(pool.total_collateral >= 0 && pool.total_collateral <= i64::MAX as i128);
        assert!(pool.operation_fees_sum >= 0 && pool.operation_fees_sum <= i64::MAX as i128);
        store(e, &pool);
        let pool_address = pool.pool_address.clone();

        let j_tokens = 1_000_000;
        assert!(0 < j_tokens && j_tokens <= pool.total_j_tokens);
        one_deposit(e, &pool_address, deposit_position(j_tokens, 0)).set(e, &key);

        let held = Obligation::try_get(e, &key)
            .unwrap()
            .deposits
            .get(pool_address.clone())
            .unwrap()
            .j_tokens;

        let simulated = process_simulate_withdraw(e, &key, &pool_address, i128::MAX, &None);

        assert!(simulated.is_ok_and(|r| r.j_tokens_to_burn == held));
    });
}

/// `exit_rules::seeded_pool`, with the pool's free totals written by `totals`.
fn seeded_exit_pool(f: &TestMarketFixture, totals: impl FnOnce(&mut Pool)) -> Pool {
    let e = &f.e;
    let mut pool = pool_at(e, &f.usdc_pool_address);
    totals(&mut pool);
    pool.last_accrual_timestamp = e.ledger().timestamp();
    assert!(pool.total_j_tokens >= 0 && pool.total_j_tokens <= i64::MAX as i128);
    assert!(pool.total_d_tokens >= 0 && pool.total_d_tokens <= i64::MAX as i128);
    assert!(pool.total_collateral >= 0 && pool.total_collateral <= i64::MAX as i128);
    assert!(pool.total_supply().unwrap() <= i64::MAX as i128);
    store(e, &pool);
    pool
}

/// `exit_rules::seeded_depositor`, with `originally_deposited` drawn as zero.
fn seeded_depositor(
    e: &Env,
    pool_address: &Address,
    j_tokens: i128,
    collateral: i128,
) -> ObligationKey {
    let key = ObligationKey::new(Address::generate(e));
    one_deposit(e, pool_address, deposit_position(j_tokens, collateral)).set(e, &key);
    key
}

/// `exit_rules::a_successful_collateral_removal_is_reachable`
#[test]
fn witness_a_successful_collateral_removal_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let mut prices = Prices::new(e);
        let pool = seeded_exit_pool(&f, |pool| pool.total_collateral = 1_000);

        let collateral: i128 = 400;
        assert!(0 < collateral && collateral <= pool.total_collateral);
        let key = seeded_depositor(e, &pool.pool_address, 0, collateral);

        let amount: i128 = 100;
        assert!(0 < amount && amount <= i64::MAX as i128);

        assert!(
            process_remove_collateral(e, &mut prices, &key, &pool.pool_address, amount, &None)
                .is_ok()
        );
    });
}

/// `exit_rules::a_successful_withdrawal_is_reachable`
#[test]
fn witness_a_successful_withdrawal_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let mut prices = Prices::new(e);
        let pool = seeded_exit_pool(&f, |pool| {
            pool.total_available = 1_000_000;
            pool.total_j_tokens = 1_000_000;
        });
        let j_tokens: i128 = 500_000;
        assert!(0 < j_tokens && j_tokens <= pool.total_j_tokens);
        let key = seeded_depositor(e, &pool.pool_address, j_tokens, 0);

        let amount: i128 = 100_000;
        assert!(0 < amount && amount <= i64::MAX as i128);

        assert!(process_withdraw(e, &mut prices, &key, &pool.pool_address, amount, &None).is_ok());
    });
}

/// `keeper_rules::an_accruing_refresh_is_reachable`
#[test]
fn witness_an_accruing_refresh_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        // One second past the seeded stamp of 0.
        e.ledger().with_mut(|li| li.timestamp = 1);
        // `seeded_pool`: the modifier inside its band, shares within their bounds
        let mut pool = pool_at(e, &f.usdc_pool_address);
        pool.total_available = 1_000_000_000;
        pool.total_borrowed = 500_000_000;
        pool.total_d_tokens = 500_000_000;
        pool.total_j_tokens = 1_500_000_000;
        pool.interest_rate_modifier_bps = BPS_FACTOR;
        assert!(pool.last_accrual_timestamp == 0);
        storage::set_pool(e, &pool.pool_address, &pool);

        let mut pool = Pool::try_get(e, &f.usdc_pool_address).unwrap();
        assert!(pool.total_borrowed > 0);
        assert!(pool.last_accrual_timestamp < e.ledger().timestamp());
        let borrowed_before = pool.total_borrowed;

        assert!(pool.accrue_interest(e).is_ok());

        assert!(pool.total_borrowed > borrowed_before);
    });
}

/// `pool_accrual_rules::an_accrual_that_moves_the_modifier_is_reachable`
#[test]
fn witness_an_accrual_that_moves_the_modifier_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        // `accruable_pool`
        let mut pool = pool_at(e, &f.usdc_pool_address);
        // The rule's pinned idle pool, one second on.
        (pool.total_borrowed, pool.total_available, pool.take_rate_fees_sum) = (0, 1_000, 0);
        pool.last_accrual_timestamp = e.ledger().timestamp() - 1;
        pool.interest_rate_modifier_bps = BPS_FACTOR;
        pool.config.ir_reactivity_constant = 100;
        pool.config.target_utilization_ratio_bps = 6_500;
        pool.config.fee_config.take_rate_bps = 1_000;
        assert!((BPS_FACTOR / 10..=BPS_FACTOR * 10).contains(&pool.interest_rate_modifier_bps));
        assert!(pool.config.ir_reactivity_constant <= 100);
        assert!((0..=BPS_FACTOR).contains(&pool.config.target_utilization_ratio_bps));
        assert!((pool.config.fee_config.take_rate_bps as i128) < BPS_FACTOR);
        assert!(pool.take_rate_fees_sum <= i64::MAX as i128);

        assert!(pool.last_accrual_timestamp < e.ledger().timestamp());
        assert!(pool.config.ir_reactivity_constant > 0);
        let before = pool.interest_rate_modifier_bps;

        assert!(pool.accrue_interest(e).is_ok());

        assert!(pool.interest_rate_modifier_bps != before);
    });
}

/// `pool_accrual_summarized_rules::an_accrual_that_moves_the_modifier_is_reachable_over_bin_pows_summary`:
/// natively every summary is its original, so the witness above is this one's.
#[test]
fn witness_an_accrual_that_moves_the_modifier_is_reachable_over_bin_pows_summary() {
    witness_an_accrual_that_moves_the_modifier_is_reachable();
}

/// `auth_rules::an_authorized_withdrawal_gets_past_the_gate`
#[test]
fn witness_an_authorized_withdrawal_gets_past_the_gate() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        // The fixture authorizes every address, `owner` among them.
        let owner = Address::generate(e);
        let mut pool = pool_at(e, &f.usdc_pool_address);
        pool.last_accrual_timestamp = e.ledger().timestamp();
        store(e, &pool);

        let amount: i128 = 0;
        let outcome = MarketContract::withdraw(
            e.clone(),
            ObligationKey::new(owner),
            pool.pool_address,
            amount,
            None,
        );

        assert!(outcome.is_err());
    });
}

/// `auth_rules::an_authorized_status_change_is_reachable`
#[test]
fn witness_an_authorized_status_change_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        // `seeded_admin`, owned; the fixture authorizes every address, the admin among them.
        storage::set_admin(e, &Address::generate(e));
        storage::set_is_owned(e, true);

        let new_status: u32 = 1;
        assert!(
            MarketContract::update_market_status(e.clone(), new_status).is_ok()
                && storage::get_market_status(e) as u32 == new_status
        );
    });
}

/// `auth_rules::an_authorized_takeover_is_reachable`
#[test]
fn witness_an_authorized_takeover_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        // `seeded_admin`, owned; the fixture authorizes every address, the nominee among them.
        storage::set_admin(e, &Address::generate(e));
        storage::set_is_owned(e, true);
        let nominee = Address::generate(e);
        storage::set_proposed_admin(e, &nominee);

        assert!(
            MarketContract::accept_proposed_admin(e.clone()).is_ok()
                && storage::get_admin(e) == nominee
        );
    });
}

/// `health_rules::an_unbounded_removal_limit_is_reachable`
#[test]
fn witness_an_unbounded_removal_limit_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let mut prices = Prices::new(e);
        storage::set_min_collateral_value_cents(e, 0);

        // `seeded_priced_pool`
        let mut seeded_priced_pool = |address: &Address, scalar_bps: i128| {
            let mut pool = pool_at(e, address);
            pool.config.health_config.open_ltv_bps = scalar_bps;
            pool.config.health_config.liability_factor_bps = 10_000;
            pool.config.health_config.close_ltv_bps = 8500;
            assert!(pool.total_j_tokens >= 0 && pool.total_d_tokens >= 0);
            cache_price(&mut prices, &pool, PRICE);
            store(e, &pool);
            pool.pool_address
        };
        let backing = seeded_priced_pool(&f.gold_pool_address, 7000);
        let entry = seeded_priced_pool(&f.usdc_pool_address, 0);
        assert!(backing != entry);

        let obligation = one_deposit(e, &backing, deposit_position(0, 1_000_000));

        let pool = Pool::try_get(e, &entry).unwrap();
        let limit = obligation.compute_max_healthy_collateral_removed_amount(e, &mut prices, &pool);

        assert!(limit == Ok(i128::MAX));
    });
}

/// `modeled_health_rules::positive_borrowing_headroom_is_reachable`
#[test]
fn witness_positive_borrowing_headroom_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let mut prices = Prices::new(e);
        storage::set_min_collateral_value_cents(e, 0);

        // `seeded_value_pool`
        let mut seeded_value_pool =
            |address: &Address, open_ltv_bps: i128, shares: i128, tokens: i128| {
                let mut pool = pool_at(e, address);
                pool.config.health_config.open_ltv_bps = open_ltv_bps;
                pool.config.health_config.close_ltv_bps = 8500;
                pool.token_decimals = 7;
                pool.total_j_tokens = shares;
                pool.total_d_tokens = shares;
                pool.total_available = tokens;
                pool.total_borrowed = 0;
                pool.take_rate_fees_sum = 0;
                cache_price(&mut prices, &pool, PRICE);
                store(e, &pool);
                pool.pool_address
            };
        let collateral_address =
            seeded_value_pool(&f.gold_pool_address, 8000, 1_000_000, 1_000_000_000);
        let borrow_address = seeded_value_pool(&f.usdc_pool_address, 8000, 1_000_000, 1_000_000);
        assert!(collateral_address != borrow_address);

        let obligation = one_deposit(e, &collateral_address, deposit_position(1_000_000, 0));

        let pool = Pool::try_get(e, &borrow_address).unwrap();
        let headroom = obligation.compute_max_healthy_debt_added_amount(e, &mut prices, &pool);

        assert!(headroom.is_ok() && headroom.unwrap() > 0);
    });
}

/// `accrual_rules::accrued_interest_is_reachable`
#[test]
fn witness_accrued_interest_is_reachable() {
    let e = Env::default();
    // `nondet_accrual`
    let (apr_bps, seconds): (i128, u64) = (1_000, 365 * 24 * 60 * 60);
    assert!((0..=MAX_APR_BPS * MAX_IR_MODIFIER / BPS_FACTOR).contains(&apr_bps));
    assert!(seconds <= 366 * 24 * 60 * 60);
    assert!(apr_bps > 0 && seconds > 0);

    let multiplier = AccrualModel::Compounded.compute_multiplier(&e, apr_bps, seconds).unwrap();

    assert!(multiplier > SCALED_FIXED_POINT_DENOMINATOR);
}

/// `config_rules::an_accepted_configuration_is_reachable`
#[test]
fn witness_an_accepted_configuration_is_reachable() {
    // `config_with(nondet_health_config())`, every health parameter drawn at its default
    let health_config = PoolHealthConfig::default();
    let config = PoolConfig { health_config, ..Default::default() };

    assert!(config.validate(None).is_ok());
}

/// `conversion_rules::a_borrow_recording_more_debt_than_it_paid_out_is_reachable`
#[test]
fn witness_a_borrow_recording_more_debt_than_it_paid_out_is_reachable() {
    let e = Env::default();
    // `nondet_priced_pool`, a debt share worth two tokens
    let pool = Pool { total_d_tokens: 1, total_borrowed: 2, ..pool_at(&e, &Address::generate(&e)) };
    assert!(0 <= pool.total_d_tokens && pool.total_d_tokens <= i64::MAX as i128);
    assert!(0 <= pool.total_j_tokens && pool.total_j_tokens <= i64::MAX as i128);
    let borrowed: i128 = 1;
    assert!(0 <= borrowed && borrowed <= i64::MAX as i128);

    let issued = pool.compute_d_tokens_from_tokens_ceil(&e, borrowed);
    assert!(issued.is_ok());
    let (_, debt_recorded) = issued.unwrap();

    assert!(debt_recorded > borrowed);
}

/// `conversion_rules::a_rounded_holding_is_reachable`
#[test]
fn witness_a_rounded_holding_is_reachable() {
    let e = Env::default();
    // `nondet_holding`
    let (shares, total_shares, total_tokens): (i128, i128, i128) = (1, 2, 1);
    assert!(0 <= shares && shares <= total_shares);
    assert!(0 < total_shares && 0 <= total_tokens);

    let floor =
        Pool::compute_tokens_from_shares_floor(&e, shares, total_shares, total_tokens).unwrap();
    let ceil =
        Pool::compute_tokens_from_shares_ceil(&e, shares, total_shares, total_tokens).unwrap();

    assert!(ceil == floor + 1);
}

/// `gate_rules::an_enabled_pool_is_reachable`
#[test]
fn witness_an_enabled_pool_is_reachable() {
    let e = Env::default();
    // `nondet_pool_with_flags`, the deposit and borrow bits alone
    let flags: u32 = 1 | 2;
    let mut pool = pool_at(&e, &Address::generate(&e));
    pool.config.status = PoolStatus { flags };

    assert!(pool.require_deposit_enabled().is_ok() && pool.require_borrow_enabled().is_ok());
}

/// `interest_rate_rules::accepted_config_is_reachable`
#[test]
fn witness_accepted_config_is_reachable() {
    let config = KinkedIRConfig::default();
    assert!(config.validate().is_ok());
    assert!(config.base_apr_bps < config.max_apr_bps);

    assert!(config.compute_borrow_apr(BPS_FACTOR).is_ok());
}

/// `lifecycle_rules::a_market_at_the_shortest_timelock_is_reachable`
#[test]
fn witness_a_market_at_the_shortest_timelock_is_reachable() {
    let e = crate::get_default_env();
    let update_in_queue_period = MIN_UPDATE_IN_QUEUE_SECONDS;
    // `sound_params`; registering runs the constructor, and a refusal fails the registration.
    let params = MarketInitParams {
        max_positions: MAX_RESERVES,
        min_collateral_value_cents: MIN_COLLATERAL_VALUE_CENTS,
        insolvency_ltv_bps: MIN_INSOLVENCY_LTV_BPS,
        update_in_queue_period,
        is_owned: true,
        bad_debt_lock_d: MIN_BAD_DEBT_LOCK_D,
    };
    let market = e.register(
        MarketContract,
        (
            SorobanString::from_str(&e, "M"),
            Address::generate(&e),
            Address::generate(&e),
            Address::generate(&e),
            Address::generate(&e),
            params,
        ),
    );

    assert!(
        e.as_contract(&market, || storage::get_update_in_queue_period(&e))
            == MIN_UPDATE_IN_QUEUE_SECONDS
    );
}

/// `obligation_rules::a_charged_fee_is_reachable`
#[test]
fn witness_a_charged_fee_is_reachable() {
    let (original_amount, fee_bps): (i128, u32) = (10_000, 30);
    assert!(original_amount > 0 && original_amount <= i64::MAX as i128);
    assert!(0 < fee_bps && (fee_bps as i128) <= BPS_FACTOR);

    let fees =
        compute_operation_fees(original_amount, fee_bps, &None, &PoolFeeConfig::default()).unwrap();

    assert!(fees.fee_sum > 0);
}

/// `obligation_rules::a_refused_position_adjustment_is_reachable`
#[test]
fn witness_a_refused_position_adjustment_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let (current, delta): (i128, i128) = (0, -1);
        assert!(current >= 0 && delta < 0);
        let mut position = deposit_position(current, 0);

        let outcome = position.adjust_j_tokens(&f.e, delta);

        assert!(outcome == Err(MCError::InternalError));
    });
}

/// `pool_state_rules::a_reserved_pool_is_reachable`
#[test]
fn witness_a_reserved_pool_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let pool = Pool { total_available: 1_000, ..pool_at(e, &f.usdc_pool_address) };
        storage::set_flash_reserved(e, &pool.pool_address, 100);
        let reserved = storage::get_flash_reserved(e, &pool.pool_address);
        assert!(reserved > 0);

        assert!(pool.payable_available(e).unwrap() > 0);
    });
}

/// `pool_writer_rules::a_moving_write_is_reachable`
#[test]
fn witness_a_moving_write_is_reachable() {
    let f = TestMarketFixture::new();
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let mut pool = pool_at(e, &f.usdc_pool_address);
        let deposited: i128 = 100;
        assert!(deposited > 0 && deposited <= i64::MAX as i128);

        let before = pool.total_available;
        let result = DepositResult {
            j_tokens_to_issue: 1,
            deposited,
            operation_fees: OperationFees { fee_sum: 0, referrer_fee: 0 },
        };
        assert!(pool.deposit(e, &result).is_ok());

        assert!(pool.total_available > before);
    });
}

/// `rounding_rules::an_overflowing_fixed_point_product_is_reachable`
#[test]
fn witness_an_overflowing_fixed_point_product_is_reachable() {
    // `nondet_unclamped_operands`
    let (x, y, denominator): (i128, i128, i128) = (i128::MAX, 2, 1);
    assert!(x >= 0 && y >= 0 && denominator > 0);

    assert!(fixed_mul_ceil(x, y, denominator).is_err());
}

/// `rounding_rules::rounding_difference_is_reachable`
#[test]
fn witness_rounding_difference_is_reachable() {
    // `nondet_operands`
    let (x, y, denominator): (i128, i128, i128) = (1, 1, 2);
    assert!(x >= 0 && y >= 0 && denominator > 0);
    assert!(x <= i64::MAX as i128 && y <= i64::MAX as i128);

    let floor = x.fixed_mul_floor(y, denominator);
    assert!(floor.is_some());
    let ceil = fixed_mul_ceil(x, y, denominator).unwrap();

    assert!(ceil == floor.unwrap() + 1);
}

/// `valuation_rules::a_refused_valuation_is_reachable`
#[test]
fn witness_a_refused_valuation_is_reachable() {
    let f = TestMarketFixture::new();
    // `asset_priced_at(100_000_000_000_000)`
    feed_usdc_price(&f, 100_000_000_000_000);
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let mut prices = Prices::new(e);
        let amount: i128 = i128::MAX;
        assert!(amount >= 0);

        assert!(
            oracle::get_asset_value_floor(e, &mut prices, amount, &f.usdc_token_address, 7)
                .is_err()
        );
    });
}

/// `valuation_rules::a_rounded_valuation_is_reachable`
#[test]
fn witness_a_rounded_valuation_is_reachable() {
    let f = TestMarketFixture::new();
    // `priced_asset`, at a price of one
    let price: i128 = 1;
    assert!(0 < price && price <= u64::MAX as i128);
    feed_usdc_price(&f, price);
    f.e.as_contract(&f.contract_id, || {
        let e = &f.e;
        let asset = f.usdc_token_address.clone();
        let mut prices = Prices::new(e);
        let amount: i128 = 1;
        assert!(0 < amount && amount <= i64::MAX as i128);

        let floor = oracle::get_asset_value_floor(e, &mut prices, amount, &asset, 7).unwrap();
        let ceil = oracle::get_asset_value_ceil(e, &mut prices, amount, &asset, 7).unwrap();

        assert!(ceil == floor + 1);
    });
}
