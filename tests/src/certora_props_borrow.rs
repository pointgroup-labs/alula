//! Native twins of the borrow rules (`borrow_rules.rs`, `flash_borrow_rules.rs`, `flash_read_rules.rs`) and of
//! the pool-read fact (`summary_rules.rs`). `borrow` gates run through the entry point, whose body is
//! `process_borrow(..)?.execute_transfers(..)`, so a `try_borrow` refusal is the processor's error.
//! `process_flash_borrow` is reachable only inside a batch, which clears its reservation, so its twins call it
//! inside `e.as_contract`.
#![cfg(test)]

use market::{
    constants::{
        BPS_FACTOR, DEFAULT_UPDATE_POOL_CONFIG_IN_QUEUE_SECONDS,
        POOL_STATUS_ADD_COLLATERAL_ENABLED, POOL_STATUS_ALL_ENABLED, POOL_STATUS_BORROW_ENABLED,
        POOL_STATUS_DEPOSIT_ENABLED, POOL_STATUS_FLASH_LOAN_ENABLED,
    },
    error::MCError,
    obligation::{Obligation, ObligationKey},
    pool::{Pool, PoolConfig, PoolHealthConfig},
    request::StandardRequest,
};
use soroban_sdk::{
    Address, Env,
    testutils::{Address as _, Ledger as _},
};

use crate::{DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture};

/// Status-bit grid: all clear, all set, and each bit withheld alone or set alone.
fn status_flags() -> Vec<u32> {
    let mut out = vec![0u32, POOL_STATUS_ALL_ENABLED];
    for bit in [
        POOL_STATUS_DEPOSIT_ENABLED,
        POOL_STATUS_BORROW_ENABLED,
        POOL_STATUS_ADD_COLLATERAL_ENABLED,
        POOL_STATUS_FLASH_LOAN_ENABLED,
    ] {
        out.push(POOL_STATUS_ALL_ENABLED & !bit);
        out.push(bit);
    }
    out
}

/// A market with USDC liquidity and GOLD collateral for users 0 and 2, and no debt.
fn market_with_collateral() -> TestMarketFixture<'static> {
    let fixture = TestMarketFixture::new();
    let TestMarketFixture { contract_client, users, usdc_pool_address, gold_pool_address, .. } =
        &fixture;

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
    fixture
}

/// `market_with_collateral` with user 2's USDC borrow accrued for 30 days, so the share rate is above one.
fn market_with_a_collateralised_borrower() -> TestMarketFixture<'static> {
    let fixture = market_with_collateral();
    let TestMarketFixture { e, contract_client, users, usdc_pool_address, .. } = &fixture;

    // A share rate of exactly one hides every rounding question. A borrow plus elapsed time moves it.
    contract_client.borrow(
        &ObligationKey::new(users[2].clone()),
        usdc_pool_address,
        &(2 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    e.ledger().with_mut(|li| li.timestamp += 30 * 24 * 60 * 60);
    contract_client.refresh_pool(usdc_pool_address);

    fixture
}

fn reserved(e: &Env, contract_id: &Address, pool: &Address) -> i128 {
    e.as_contract(contract_id, || market::storage::get_flash_reserved(e, pool))
}

fn set_reserved(e: &Env, contract_id: &Address, pool: &Address, amount: i128) {
    e.as_contract(contract_id, || market::storage::set_flash_reserved(e, pool, amount));
}

// Twins of `borrow_rules.rs`.

#[test]
fn prop_borrowing_is_refused_on_a_market_that_is_not_active() {
    let fixture = market_with_a_collateralised_borrower();
    let TestMarketFixture { contract_client, users, usdc_pool_address, .. } = &fixture;
    let key = ObligationKey::new(users[0].clone());

    // 0 = Active. `require_borrows_on_market_allowed` admits nothing else.
    let mut refused = 0;
    for status in [1u32, 2, 3] {
        contract_client.update_market_status(&status);
        assert_eq!(
            contract_client
                .try_borrow(&key, usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None)
                .err(),
            Some(Ok(MCError::BorrowForbiddenOnMarket)),
            "market status {status} accepted a borrow"
        );
        refused += 1;
    }
    assert!(refused > 0, "no non-active market status was exercised");

    contract_client.update_market_status(&0);
    assert!(
        contract_client.try_borrow(&key, usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None).is_ok(),
        "an active market refused a borrow, so the gate cannot be the reason above"
    );
}

#[test]
fn prop_borrowing_in_a_pool_the_obligation_supplied_is_refused() {
    let fixture = market_with_a_collateralised_borrower();
    let TestMarketFixture { contract_client, users, usdc_pool_address, gold_pool_address, .. } =
        &fixture;
    let key = ObligationKey::new(users[0].clone());

    // The obligation already supplies gold as collateral; borrowing gold is the refused shape.
    assert_eq!(
        contract_client.try_borrow(&key, gold_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None).err(),
        Some(Ok(MCError::DepositPositionForAssetExists)),
        "a borrow landed in a pool the obligation already supplies"
    );
    assert_ne!(
        contract_client.try_borrow(&key, usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None).err(),
        Some(Ok(MCError::DepositPositionForAssetExists)),
        "a pool with no deposit position was refused as if it had one"
    );
}

#[test]
fn prop_borrowing_is_refused_when_the_pool_forbids_borrowing() {
    let mut checked = 0;
    for flags in status_flags() {
        let fixture = market_with_a_collateralised_borrower();
        let TestMarketFixture {
            contract_client,
            full_contract_client,
            users,
            usdc_pool_address,
            ..
        } = &fixture;
        let key = ObligationKey::new(users[0].clone());
        full_contract_client.update_pool_status(usdc_pool_address, &flags);

        let error = contract_client
            .try_borrow(&key, usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None)
            .err();
        let borrow_enabled = flags & POOL_STATUS_BORROW_ENABLED > 0;

        assert_eq!(
            error == Some(Ok(MCError::OperationForbiddenOnPool)),
            !borrow_enabled,
            "flags {flags:#06b}: borrow_enabled={borrow_enabled} but the error was {error:?}"
        );
        checked += 1;
    }
    assert!(checked > 4, "the status grid did not run");
}

#[test]
fn prop_borrowing_against_no_obligation_is_refused() {
    let fixture = market_with_a_collateralised_borrower();
    let TestMarketFixture { contract_client, users, usdc_pool_address, btc_pool_address, .. } =
        &fixture;

    // No obligation at all, not an empty one: emptying an obligation removes it, so this is the reachable form.
    let key = ObligationKey::new(users[3].clone());
    contract_client.add_collateral(&key, btc_pool_address, &1_000, &None);
    contract_client.remove_collateral(&key, btc_pool_address, &1_000, &None);
    assert!(
        contract_client.try_get_user_obligation(&key).is_err(),
        "the emptied obligation was expected to be removed"
    );

    for amount in [1i128, DEFAULT_DEPOSIT_AMOUNT, i128::MAX] {
        assert_eq!(
            contract_client.try_borrow(&key, usdc_pool_address, &amount, &None).err(),
            Some(Ok(MCError::ObligationDoesNotExist)),
            "a borrow of {amount} against no obligation was not refused"
        );
    }

    let holder = ObligationKey::new(users[0].clone());
    assert_ne!(
        contract_client
            .try_borrow(&holder, usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None)
            .err(),
        Some(Ok(MCError::ObligationDoesNotExist)),
        "an existing obligation was treated as missing"
    );
}

#[test]
fn prop_borrowing_against_a_supply_only_position_is_refused() {
    let fixture = TestMarketFixture::new();
    let TestMarketFixture {
        e, contract_client, users, usdc_pool_address, gold_pool_address, ..
    } = &fixture;

    // A zero open LTV leaves the pool seizable but worth no borrowing power; `PoolConfig::validate` accepts it.
    let supply_only = PoolConfig {
        health_config: PoolHealthConfig { open_ltv_bps: 0, ..Default::default() },
        ..Default::default()
    };
    contract_client.queue_in_pool_set(gold_pool_address, &supply_only);
    e.ledger().with_mut(|li| li.timestamp += DEFAULT_UPDATE_POOL_CONFIG_IN_QUEUE_SECONDS);
    contract_client.apply_pool_set(gold_pool_address);
    assert_eq!(
        contract_client.get_pool(gold_pool_address).config.health_config.open_ltv_bps,
        0,
        "the supply-only config did not apply"
    );

    contract_client.deposit(
        &ObligationKey::new(users[1].clone()),
        usdc_pool_address,
        &(100 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    let key = ObligationKey::new(users[0].clone());
    contract_client.add_collateral(&key, gold_pool_address, &(20 * DEFAULT_DEPOSIT_AMOUNT), &None);

    // The rule's bound on the shares, at its edge: a position holding every share the pool has issued.
    let sole_lender = ObligationKey::new(users[2].clone());
    contract_client.deposit(&sole_lender, gold_pool_address, &(20 * DEFAULT_DEPOSIT_AMOUNT), &None);
    let gold = contract_client.get_pool(gold_pool_address);
    assert_eq!(
        contract_client
            .get_user_obligation(&sole_lender)
            .deposits
            .get(gold_pool_address.clone())
            .unwrap()
            .j_tokens,
        gold.total_j_tokens,
        "the lender did not hold every share of the supply-only pool"
    );

    // Collateral scaled by a zero open LTV is worth zero, so nothing may be borrowed against it, capped or not.
    for who in [&key, &sole_lender] {
        for amount in [1i128, DEFAULT_DEPOSIT_AMOUNT, i128::MAX] {
            assert_eq!(
                contract_client.try_borrow(who, usdc_pool_address, &amount, &None).err(),
                Some(Ok(MCError::UnhealthyOperation)),
                "a borrow of {amount} against a supply-only position was allowed"
            );
        }
    }
}

/// Reservation sizes relative to the pool's idle liquidity: the health headroom is far smaller than the
/// pool, so only a reservation sized against the pool can bind.
type ReservationPlan = (&'static str, fn(i128) -> i128);

const RESERVATION_PLANS: [ReservationPlan; 5] = [
    ("no reservation", |_| 0),
    ("one unit", |_| 1),
    ("half the pool", |available| available / 2),
    ("all but 1 000", |available| available - 1_000),
    ("the whole pool", |available| available),
];

#[test]
fn prop_a_borrow_never_dips_into_the_flash_reservation() {
    let mut moved = 0;
    let mut refused = 0;
    for (label, plan) in RESERVATION_PLANS {
        for amount in [1i128, DEFAULT_DEPOSIT_AMOUNT, 10 * DEFAULT_DEPOSIT_AMOUNT, i128::MAX] {
            let fixture = market_with_a_collateralised_borrower();
            let TestMarketFixture {
                e, contract_client, contract_id, users, usdc_pool_address, ..
            } = &fixture;
            let key = ObligationKey::new(users[0].clone());
            let reservation = plan(contract_client.get_pool(usdc_pool_address).total_available);
            set_reserved(e, contract_id, usdc_pool_address, reservation);

            let before = contract_client.get_pool(usdc_pool_address);
            let reducible_before = before.total_available - reservation;
            let headroom_before = utilization_headroom(e, contract_id, usdc_pool_address);

            if contract_client.try_borrow(&key, usdc_pool_address, &amount, &None).is_err() {
                refused += 1;
                let after = contract_client.get_pool(usdc_pool_address);
                assert_eq!(after.total_available, before.total_available, "a refusal moved funds");
                continue;
            }

            let after = contract_client.get_pool(usdc_pool_address);
            let borrowed = after.total_borrowed - before.total_borrowed;

            assert!(borrowed > 0, "a successful borrow issued no debt");
            assert_eq!(
                borrowed,
                before.total_available - after.total_available,
                "{label}, amount {amount}: the borrow did not shift liquidity one for one"
            );
            assert!(
                after.total_available >= reservation,
                "{label}, amount {amount}: the pool dipped to {} below the reservation of \
                 {reservation}",
                after.total_available
            );
            assert!(
                borrowed <= reducible_before,
                "{label}, amount {amount}: borrowed {borrowed} of a reservation free headroom of \
                 {reducible_before}"
            );
            assert!(
                borrowed <= headroom_before,
                "{label}, amount {amount}: borrowed {borrowed} past a utilization headroom of \
                 {headroom_before}"
            );
            assert_eq!(
                reserved(e, contract_id, usdc_pool_address),
                reservation,
                "the borrow moved the reservation"
            );
            if reservation > 0 {
                moved += 1;
            }
        }
    }
    assert!(moved > 0, "no borrow ever ran against a live reservation");
    assert!(refused > 0, "no borrow was ever refused, so the floor was never the binding limit");

    // A 5% utilization limit on a pool lent at about 2% binds before the health limit.
    let mut capped = 0;
    for amount in [DEFAULT_DEPOSIT_AMOUNT, 10 * DEFAULT_DEPOSIT_AMOUNT, i128::MAX] {
        let fixture = market_with_a_collateralised_borrower();
        let TestMarketFixture { e, contract_client, contract_id, users, usdc_pool_address, .. } =
            &fixture;
        e.as_contract(contract_id, || {
            let mut pool = Pool::try_get(e, usdc_pool_address).unwrap();
            pool.config.health_config.utilization_ratio_limit_bps = 500;
            pool.set(e);
        });
        let key = ObligationKey::new(users[0].clone());
        let before = contract_client.get_pool(usdc_pool_address);
        let headroom_before = utilization_headroom(e, contract_id, usdc_pool_address);

        match contract_client.try_borrow(&key, usdc_pool_address, &amount, &None) {
            Ok(_) => {
                let borrowed = contract_client.get_pool(usdc_pool_address).total_borrowed
                    - before.total_borrowed;
                assert!(
                    borrowed <= headroom_before,
                    "amount {amount}: borrowed {borrowed} past a utilization headroom of \
                     {headroom_before}"
                );
            }
            Err(error) => {
                assert!(amount > headroom_before, "amount {amount} inside the headroom: {error:?}");
                capped += 1;
            }
        }
    }
    assert!(capped > 0, "the utilization cap never refused a borrow, so it never bound");
}

#[test]
fn prop_a_borrow_from_an_over_cash_pool_is_refused() {
    // A take-rate claim past the cash leaves no utilization headroom: with debt, utilization reads the whole; with
    // none, the supply clamps to zero and utilization reads zero. Either way the capped borrow is refused with
    // `NonPositiveSharesAmount`, an exact one with `PoolUtilizationRatioCapExceeded`, and neither moves the pool.
    let markets: [(fn() -> TestMarketFixture<'static>, i128); 2] =
        [(market_with_a_collateralised_borrower, BPS_FACTOR), (market_with_collateral, 0)];
    for (market, utilization) in markets {
        for amount in [1i128, DEFAULT_DEPOSIT_AMOUNT, i128::MAX] {
            let fixture = market();
            let TestMarketFixture {
                e, contract_client, contract_id, users, usdc_pool_address, ..
            } = &fixture;
            e.as_contract(contract_id, || {
                let mut pool = Pool::try_get(e, usdc_pool_address).unwrap();
                pool.take_rate_fees_sum = pool.total_available + 1;
                pool.set(e);
            });
            let before = contract_client.get_pool(usdc_pool_address);
            assert_eq!(before.total_borrowed > 0, utilization > 0);
            assert_eq!(before.compute_utilization_ratio_bps(), Ok(utilization));
            assert_eq!(utilization_headroom(e, contract_id, usdc_pool_address), 0);
            let refusal = if amount == i128::MAX {
                MCError::NonPositiveSharesAmount
            } else {
                MCError::PoolUtilizationRatioCapExceeded
            };
            let key = ObligationKey::new(users[0].clone());
            assert_eq!(
                contract_client.try_borrow(&key, usdc_pool_address, &amount, &None).err(),
                Some(Ok(refusal)),
                "amount {amount} at a utilization of {utilization}"
            );
            assert_eq!(contract_client.get_pool(usdc_pool_address), before, "amount {amount}");
        }
    }
}

fn utilization_headroom(e: &Env, contract_id: &Address, pool: &Address) -> i128 {
    e.as_contract(contract_id, || {
        Pool::try_get(e, pool)
            .unwrap()
            .compute_available_utilization_ratio_capped_borrow(e)
            .unwrap()
    })
}

// Twins of `flash_borrow_rules.rs`, the pool-read fact of `summary_rules.rs` and the capped-borrow clamp of
// `borrow_rules.rs`.

/// Calls the processor the rules call, inside the contract's own storage context, and drops the
/// transfers so the reservation stays observable.
fn flash_borrow(
    fixture: &TestMarketFixture<'_>,
    pool_address: &Address,
    amount: i128,
) -> Result<(), MCError> {
    let TestMarketFixture { e, contract_id, users, .. } = fixture;
    let user = users[0].clone();
    e.as_contract(contract_id, || {
        market::processors::process_flash_borrow(
            e,
            &user,
            StandardRequest { amount, pool_address: pool_address.clone() },
        )
        .map(|_| ())
    })
}

#[test]
fn prop_a_flash_borrow_is_refused_when_the_pool_forbids_it() {
    let mut checked = 0;
    for flags in status_flags() {
        let fixture = market_with_a_collateralised_borrower();
        let TestMarketFixture { full_contract_client, usdc_pool_address, .. } = &fixture;
        full_contract_client.update_pool_status(usdc_pool_address, &flags);

        let outcome = flash_borrow(&fixture, usdc_pool_address, DEFAULT_DEPOSIT_AMOUNT);
        let flash_enabled = flags & POOL_STATUS_FLASH_LOAN_ENABLED > 0;

        assert_eq!(
            outcome == Err(MCError::OperationForbiddenOnPool),
            !flash_enabled,
            "flags {flags:#06b}: flash_enabled={flash_enabled} but the outcome was {outcome:?}"
        );
        checked += 1;
    }
    assert!(checked > 4, "the status grid did not run");
}

#[test]
fn prop_a_flash_borrow_is_refused_while_the_pool_is_bad_debt_locked() {
    let fixture = market_with_a_collateralised_borrower();
    let TestMarketFixture { e, contract_id, usdc_pool_address, .. } = &fixture;

    assert!(
        flash_borrow(&fixture, usdc_pool_address, DEFAULT_DEPOSIT_AMOUNT).is_ok(),
        "an unlocked pool refused a flash borrow, so the lock cannot be the reason below"
    );

    let now = e.ledger().timestamp();
    for (count, lock_until) in [(1u32, 0u64), (0, now + 1), (2, now + 100)] {
        let fixture = market_with_a_collateralised_borrower();
        let TestMarketFixture { e, contract_id, usdc_pool_address, .. } = &fixture;
        e.as_contract(contract_id, || {
            let mut pool = Pool::try_get(e, usdc_pool_address).unwrap();
            pool.bad_debt_request_count = count;
            pool.bad_debt_lock_d = lock_until;
            pool.set(e);
        });

        assert_eq!(
            flash_borrow(&fixture, usdc_pool_address, DEFAULT_DEPOSIT_AMOUNT),
            Err(MCError::PoolBadDebtLocked),
            "count {count}, lock until {lock_until}: a locked pool allowed a flash borrow"
        );
    }
    let _ = (e, contract_id);
}

#[test]
fn prop_a_flash_borrow_beyond_what_is_payable_is_refused() {
    let mut accepted = 0;
    let mut rejected = 0;
    for fees in [0i128, 1, 10_000] {
        for delta in [-1i128, 0, 1] {
            let fixture = market_with_a_collateralised_borrower();
            let TestMarketFixture { e, contract_id, usdc_pool_address, .. } = &fixture;
            e.as_contract(contract_id, || {
                let mut pool = Pool::try_get(e, usdc_pool_address).unwrap();
                pool.take_rate_fees_sum = fees;
                pool.set(e);
            });

            let payable = e.as_contract(contract_id, || {
                Pool::try_get(e, usdc_pool_address).unwrap().payable_available(e).unwrap()
            });
            let amount = payable + delta;

            let outcome = flash_borrow(&fixture, usdc_pool_address, amount);
            assert_eq!(
                outcome == Err(MCError::NotEnoughPoolFunds),
                amount > payable,
                "fees {fees}, amount {amount} against a payable figure of {payable}: {outcome:?}"
            );
            if amount > payable {
                rejected += 1;
            } else {
                accepted += 1;
            }
        }
    }
    assert!(accepted > 0 && rejected > 0, "the boundary was never crossed in both directions");
}

#[test]
fn prop_a_second_flash_borrow_on_the_same_pool_is_refused() {
    let mut seen = 0;
    for reservation in [1i128, 1_000, 10 * DEFAULT_DEPOSIT_AMOUNT] {
        let fixture = market_with_a_collateralised_borrower();
        let TestMarketFixture { e, contract_id, usdc_pool_address, .. } = &fixture;
        set_reserved(e, contract_id, usdc_pool_address, reservation);

        assert_eq!(
            flash_borrow(&fixture, usdc_pool_address, DEFAULT_DEPOSIT_AMOUNT),
            Err(MCError::FlashBorrowAlreadyRegistered),
            "reservation {reservation}: a second flash borrow was registered"
        );
        assert_eq!(
            reserved(e, contract_id, usdc_pool_address),
            reservation,
            "the refused flash borrow overwrote the reservation"
        );
        seen += 1;
    }
    assert!(seen > 0, "no reservation was ever in place");

    let fixture = market_with_a_collateralised_borrower();
    let TestMarketFixture { usdc_pool_address, .. } = &fixture;
    assert_ne!(
        flash_borrow(&fixture, usdc_pool_address, DEFAULT_DEPOSIT_AMOUNT),
        Err(MCError::FlashBorrowAlreadyRegistered),
        "an unreserved pool was refused as if a flash borrow were outstanding"
    );
}

#[test]
fn prop_a_pool_read_fails_only_with_its_summarys_code() {
    let fixture = market_with_a_collateralised_borrower();
    let TestMarketFixture { e, contract_id, usdc_pool_address, .. } = &fixture;
    let (known, unknown) = e.as_contract(contract_id, || {
        (Pool::try_get(e, usdc_pool_address), Pool::try_get(e, &Address::generate(e)))
    });
    assert!(known.is_ok(), "a seeded pool did not read back");
    assert_eq!(unknown.err(), Some(MCError::PoolDoesNotExist));
}

#[test]
fn prop_settling_a_flash_borrow_releases_its_reservation() {
    let mut settled = 0;
    for amount in [1i128, 1_000, DEFAULT_DEPOSIT_AMOUNT] {
        let fixture = market_with_a_collateralised_borrower();
        let TestMarketFixture { e, contract_id, usdc_pool_address, users, .. } = &fixture;
        if flash_borrow(&fixture, usdc_pool_address, amount).is_err() {
            continue;
        }
        assert_eq!(reserved(e, contract_id, usdc_pool_address), amount);
        let outcome = e.as_contract(contract_id, || {
            market::request::RequestTransfers::new(
                e,
                users[0].clone(),
                None,
                soroban_sdk::Map::new(e),
                soroban_sdk::Map::new(e),
                soroban_sdk::Map::new(e),
                Some(StandardRequest { amount, pool_address: usdc_pool_address.clone() }),
            )
            .execute_transfers(e)
        });
        assert!(outcome.is_ok(), "amount {amount}: settlement refused");
        assert_eq!(
            reserved(e, contract_id, usdc_pool_address),
            0,
            "the reservation outlived settlement"
        );
        settled += 1;
    }
    assert!(settled > 0, "no flash borrow was settled, so nothing was compared");
}

/// **A flash borrow leaves its pool as it was**, compared decoded: a native read builds a fresh object, where
/// the rule compares the raw stored entry.
#[test]
fn prop_a_flash_borrow_writes_no_pool() {
    let mut flashed = 0;
    for amount in [1i128, 1_000, DEFAULT_DEPOSIT_AMOUNT, 50 * DEFAULT_DEPOSIT_AMOUNT] {
        let fixture = market_with_a_collateralised_borrower();
        let before = fixture.contract_client.get_pool(&fixture.usdc_pool_address);
        if flash_borrow(&fixture, &fixture.usdc_pool_address, amount).is_err() {
            continue;
        }
        let after = fixture.contract_client.get_pool(&fixture.usdc_pool_address);
        assert_eq!(after, before, "amount {amount}: the flash borrow wrote the pool");
        flashed += 1;
    }
    assert!(flashed > 0, "no flash borrow went through, so nothing was compared");
}

#[test]
fn prop_a_flash_borrow_reserves_without_repricing_shares() {
    let mut rated_above_one = 0;
    for amount in [1i128, 1_000, DEFAULT_DEPOSIT_AMOUNT, 50 * DEFAULT_DEPOSIT_AMOUNT] {
        let fixture = market_with_a_collateralised_borrower();
        let TestMarketFixture { e, contract_id, usdc_pool_address, contract_client, .. } = &fixture;

        let before = contract_client.get_pool(usdc_pool_address);
        let supply_before = before.total_supply().unwrap();
        if before.total_supply().unwrap() > before.total_j_tokens {
            rated_above_one += 1;
        }
        assert_eq!(
            reserved(e, contract_id, usdc_pool_address),
            0,
            "a reservation was already live"
        );

        if flash_borrow(&fixture, usdc_pool_address, amount).is_err() {
            continue;
        }

        let after = contract_client.get_pool(usdc_pool_address);
        assert_eq!(
            after.total_supply().unwrap(),
            supply_before,
            "amount {amount}: the flash borrow repriced the supply base"
        );
        assert_eq!(after.total_j_tokens, before.total_j_tokens, "share count moved");
        assert_eq!(after.total_available, before.total_available, "the raw field was subtracted");
        assert_eq!(after.total_borrowed, before.total_borrowed, "debt moved");
        assert_eq!(after.total_d_tokens, before.total_d_tokens, "debt shares moved");
        assert_eq!(after.total_collateral, before.total_collateral, "collateral moved");
        assert_eq!(after.operation_fees_sum, before.operation_fees_sum, "fees were booked early");
        assert_eq!(after.take_rate_fees_sum, before.take_rate_fees_sum, "take-rate fees moved");
        assert_eq!(
            reserved(e, contract_id, usdc_pool_address),
            amount,
            "amount {amount}: the reservation does not match what was handed out"
        );
    }
    assert!(
        rated_above_one > 0,
        "the share rate was never above one, so the flooring never had a chance to bite"
    );
}

#[test]
fn prop_a_flash_borrow_removes_exactly_its_amount_from_what_is_payable() {
    let mut measured = 0;
    for fees in [0i128, 1, 10_000] {
        for amount in [1i128, 1_000, DEFAULT_DEPOSIT_AMOUNT] {
            let fixture = market_with_a_collateralised_borrower();
            let TestMarketFixture { e, contract_id, usdc_pool_address, .. } = &fixture;
            e.as_contract(contract_id, || {
                let mut pool = Pool::try_get(e, usdc_pool_address).unwrap();
                pool.take_rate_fees_sum = fees;
                pool.set(e);
            });

            let figures = || {
                e.as_contract(contract_id, || {
                    let pool = Pool::try_get(e, usdc_pool_address).unwrap();
                    (pool.payable_available(e).unwrap(), pool.reducible_available(e).unwrap())
                })
            };
            let (payable_before, reducible_before) = figures();

            if flash_borrow(&fixture, usdc_pool_address, amount).is_err() {
                continue;
            }

            let (payable_after, reducible_after) = figures();
            assert_eq!(
                payable_after,
                payable_before - amount,
                "fees {fees}, amount {amount}: the payable figure did not fall by the flashed \
                 amount"
            );
            assert_eq!(
                reducible_after,
                reducible_before - amount,
                "fees {fees}, amount {amount}: the reducible headroom did not fall by the flashed \
                 amount"
            );
            // Reducible exceeds payable by the take-rate fees, capped at reducible; a payable clamp would refuse
            // lendable liquidity.
            assert_eq!(reducible_after - payable_after, fees.min(reducible_after));
            measured += 1;
        }
    }
    assert!(measured > 0, "no flash borrow went through, so no delta was measured");
}

#[test]
fn prop_a_capped_borrow_is_clamped_by_the_reservation_free_field() {
    let mut clamped_by_the_reservation = 0;
    for (label, plan) in RESERVATION_PLANS {
        let fixture = market_with_a_collateralised_borrower();
        let TestMarketFixture { e, contract_client, contract_id, users, usdc_pool_address, .. } =
            &fixture;
        let key = ObligationKey::new(users[0].clone());
        let mut prices = market::oracle::Prices::new(e);
        let reservation = plan(contract_client.get_pool(usdc_pool_address).total_available);
        set_reserved(e, contract_id, usdc_pool_address, reservation);

        let before = contract_client.get_pool(usdc_pool_address);
        let reducible = before.total_available - reservation;
        // Neither the health limit nor the utilization headroom binds first: the clamp is the floor.
        let only_the_reservation_binds = reducible > 0
            && e.as_contract(contract_id, || {
                Obligation::try_get(e, &key)
                    .unwrap()
                    .compute_max_healthy_debt_added_amount(e, &mut prices, &before)
                    .unwrap()
            }) >= reducible
            && utilization_headroom(e, contract_id, usdc_pool_address) >= reducible;
        let outcome = contract_client.try_borrow(&key, usdc_pool_address, &i128::MAX, &None);
        if only_the_reservation_binds {
            assert!(outcome.is_ok(), "{label}: a capped borrow the floor binds was refused");
            assert!(
                before.take_rate_fees_sum > 0,
                "{label}: no take-rate fees, so the payable figure equals the reducible one"
            );
        }
        if outcome.is_err() {
            continue;
        }
        let after = contract_client.get_pool(usdc_pool_address);
        let borrowed = after.total_borrowed - before.total_borrowed;

        assert!(
            borrowed <= before.total_available - reservation,
            "{label}: a capped borrow of {borrowed} reached past the reservation free headroom of \
             {}",
            before.total_available - reservation
        );
        assert!(after.total_available >= reservation, "{label}: the reservation floor broke");
        if only_the_reservation_binds {
            assert_eq!(
                after.total_available, reservation,
                "{label}: a capped borrow stopped short of the reservation"
            );
            clamped_by_the_reservation += 1;
        }
    }
    assert!(
        clamped_by_the_reservation > 0,
        "the reservation was never the binding clamp, so the capped path was not exercised \
         against it"
    );

    let fixture = market_with_a_collateralised_borrower();
    crate::certora_props_cover_and_pricing::set_oracle_decimals(&fixture, 39);
    let key = ObligationKey::new(fixture.users[0].clone());
    assert_eq!(
        fixture.contract_client.try_borrow(&key, &fixture.usdc_pool_address, &i128::MAX, &None),
        Err(Ok(MCError::OracleDecimalsUnsupported))
    );
}

// Twins of `flash_read_rules.rs`: natively the pool a step reads is the stored one, so its rules reuse the
// twins of the stored-pool rules.

#[test]
fn prop_a_flash_borrow_beyond_what_the_pool_it_read_can_pay_is_refused() {
    prop_a_flash_borrow_beyond_what_is_payable_is_refused();
}

#[test]
fn prop_a_flash_borrow_is_refused_when_the_pool_it_read_forbids_it() {
    prop_a_flash_borrow_is_refused_when_the_pool_forbids_it();
}

#[test]
fn prop_a_flash_borrow_is_refused_while_the_pool_it_read_is_bad_debt_locked() {
    prop_a_flash_borrow_is_refused_while_the_pool_is_bad_debt_locked();
}

#[test]
fn prop_a_second_flash_borrow_on_the_pool_it_read_is_refused() {
    prop_a_second_flash_borrow_on_the_same_pool_is_refused();
}

#[test]
fn prop_a_flash_borrow_reserves_exactly_its_amount() {
    prop_a_flash_borrow_reserves_without_repricing_shares();
}

#[test]
fn prop_a_market_wide_freeze_does_not_stop_a_flash_borrow_on_any_pool() {
    crate::certora_props_input_gates::prop_a_market_wide_freeze_does_not_stop_a_flash_borrow();
}
