//! Native twins of the standalone flash-loan rules (`flash_loan_rules.rs`, `flash_read_rules.rs`) and a
//! re-entrancy probe. While the tokens are out, the accounting counts tokens the market does not hold; the host
//! refuses re-entry into the market meanwhile (probed with a read, a deposit and a withdrawal), so this path
//! needs no reservation of its own.
#![cfg(test)]

use std::panic::{AssertUnwindSafe, catch_unwind};

use market::{
    constants::{
        POOL_STATUS_ADD_COLLATERAL_ENABLED, POOL_STATUS_ALL_ENABLED, POOL_STATUS_BORROW_ENABLED,
        POOL_STATUS_DEPOSIT_ENABLED, POOL_STATUS_FLASH_LOAN_ENABLED,
    },
    contract::MarketClient,
    error::MCError,
    obligation::ObligationKey,
    pool::Pool,
    processors::{process_flash_borrow, process_flash_loan},
    request::StandardRequest,
};
use soroban_sdk::{
    Address, Env, Symbol, contract, contractimpl, symbol_short, testutils::Address as _,
    token::TokenClient,
};

use crate::{DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture};

const MARKET: Symbol = symbol_short!("market");
const POOL: Symbol = symbol_short!("pool");
const MODE: Symbol = symbol_short!("mode");
const AVAIL: Symbol = symbol_short!("avail");
const FEES: Symbol = symbol_short!("fees");
const BAL: Symbol = symbol_short!("bal");
const RESERVED: Symbol = symbol_short!("reserved");
const REACHED: Symbol = symbol_short!("reached");

/// Repay and nothing else — the receiver the gate twins use.
const MODE_QUIET: u32 = 0;
/// Record the market's balance and accounting mid-callback, without calling back into it.
const MODE_OBSERVE: u32 = 1;
const MODE_READ: u32 = 2;
const MODE_DEPOSIT: u32 = 3;
const MODE_WITHDRAW: u32 = 4;

/// A flash-loan receiver that writes what it saw mid-callback into its own storage, and in the
/// re-entrant modes calls back into the market before repaying.
#[contract]
pub struct ProbingTaker;

#[contractimpl]
impl ProbingTaker {
    pub fn __constructor(e: Env, market: Address, pool: Address, mode: u32) {
        e.storage().instance().set(&MARKET, &market);
        e.storage().instance().set(&POOL, &pool);
        e.storage().instance().set(&MODE, &mode);
    }

    pub fn exec_op(e: Env, _initiator: Address, token: Address, amount: i128, fee: i128) {
        let market: Address = e.storage().instance().get(&MARKET).unwrap();
        let pool: Address = e.storage().instance().get(&POOL).unwrap();
        let mode: u32 = e.storage().instance().get(&MODE).unwrap();
        let me = e.current_contract_address();

        if mode == MODE_OBSERVE {
            e.storage().instance().set(&BAL, &TokenClient::new(&e, &token).balance(&market));
            // A test-host read of the market's own storage: no contract could make this call.
            let (available, fees, reserved) = e.as_contract(&market, || {
                let stored = Pool::try_get(&e, &pool).unwrap();
                (
                    stored.total_available,
                    stored.operation_fees_sum,
                    market::storage::get_flash_reserved(&e, &pool),
                )
            });
            e.storage().instance().set(&AVAIL, &available);
            e.storage().instance().set(&FEES, &fees);
            e.storage().instance().set(&RESERVED, &reserved);
        }

        let market_client = MarketClient::new(&e, &market);
        match mode {
            MODE_READ => {
                market_client.get_pool(&pool);
            }
            MODE_DEPOSIT => {
                market_client.deposit(&ObligationKey::new(me.clone()), &pool, &amount, &None);
            }
            MODE_WITHDRAW => {
                market_client.withdraw(&ObligationKey::new(me.clone()), &pool, &amount, &None);
            }
            _ => {}
        }
        e.storage().instance().set(&REACHED, &mode);

        TokenClient::new(&e, &token).approve(
            &me,
            &market,
            &(amount + fee),
            &(e.ledger().sequence() + 1),
        );
    }
}

fn observation(e: &Env, taker: &Address, key: &Symbol) -> Option<i128> {
    e.as_contract(taker, || e.storage().instance().get(key))
}

fn callback_finished(e: &Env, taker: &Address) -> bool {
    e.as_contract(taker, || e.storage().instance().has(&REACHED))
}

/// A market with one lender's liquidity and a receiver funded far beyond any amount a twin flashes,
/// so a loan that clears the gates is never refused for the receiver's inability to repay.
fn funded_market<'a>(mode: u32) -> (TestMarketFixture<'a>, Address) {
    let f = TestMarketFixture::new();
    f.contract_client.deposit(
        &ObligationKey::new(f.users[1].clone()),
        &f.usdc_pool_address,
        &(100 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    let taker =
        f.e.register(ProbingTaker, (f.contract_id.clone(), f.usdc_pool_address.clone(), mode));
    f.usdc_sac.mint(&taker, &(2_000 * DEFAULT_DEPOSIT_AMOUNT));
    (f, taker)
}

/// The processor, run inside the market's own frame: the twins read state a refused call would have
/// written, and the host reverts the writes of a failed invocation.
fn flash_loan(
    f: &TestMarketFixture<'_>,
    taker: &Address,
    pool: &Address,
    amount: i128,
) -> Result<(), MCError> {
    let TestMarketFixture { e, contract_id, users, .. } = f;
    let initiator = users[0].clone();
    e.as_contract(contract_id, || process_flash_loan(e, &initiator, taker, pool, amount))
}

fn flash_borrow(f: &TestMarketFixture<'_>, pool: &Address, amount: i128) -> Result<(), MCError> {
    let TestMarketFixture { e, contract_id, users, .. } = f;
    let user = users[0].clone();
    e.as_contract(contract_id, || {
        process_flash_borrow(e, &user, StandardRequest { amount, pool_address: pool.clone() })
            .map(|_| ())
    })
}

fn set_take_rate_fees(f: &TestMarketFixture<'_>, pool: &Address, fees: i128) {
    let TestMarketFixture { e, contract_id, .. } = f;
    e.as_contract(contract_id, || {
        let mut stored = Pool::try_get(e, pool).unwrap();
        stored.take_rate_fees_sum = fees;
        stored.set(e);
    });
}

fn set_reserved(f: &TestMarketFixture<'_>, pool: &Address, amount: i128) {
    let TestMarketFixture { e, contract_id, .. } = f;
    e.as_contract(contract_id, || market::storage::set_flash_reserved(e, pool, amount));
}

fn payable(f: &TestMarketFixture<'_>, pool: &Address) -> i128 {
    let TestMarketFixture { e, contract_id, .. } = f;
    e.as_contract(contract_id, || Pool::try_get(e, pool).unwrap().payable_available(e).unwrap())
}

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

/// The panic message of a failed top-level invocation, which is where the host puts its own errors:
/// a re-entry refusal is not an `MCError` and never reaches `try_flash_loan`'s error channel.
fn entry_point_failure(f: &TestMarketFixture<'_>, taker: &Address, amount: i128) -> Option<String> {
    let caller = f.users[0].clone();
    catch_unwind(AssertUnwindSafe(|| {
        f.contract_client.flash_loan(taker, &caller, &f.usdc_pool_address, &amount);
    }))
    .err()
    .map(|payload| {
        payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(|message| (*message).to_string()))
            .unwrap_or_else(|| "<non-string panic payload>".to_string())
    })
}

// The re-entrancy probe.

/// **The host, not the contract, closes the window**: it refuses `get_pool`, `deposit` and `withdraw` called
/// back into the market from inside `exec_op`, so none of them sees the accounting the next test records.
#[test]
fn a_flash_loan_receiver_cannot_re_enter_the_market() {
    for (mode, label) in
        [(MODE_READ, "get_pool"), (MODE_DEPOSIT, "deposit"), (MODE_WITHDRAW, "withdraw")]
    {
        let (f, taker) = funded_market(mode);
        let balance_before = f.usdc_token_client.balance(&f.contract_id);

        let failure = entry_point_failure(&f, &taker, DEFAULT_DEPOSIT_AMOUNT)
            .unwrap_or_else(|| panic!("{label}: the re-entrant flash loan completed"));

        assert!(
            failure.contains("Contract re-entry is not allowed"),
            "{label}: refused for some other reason: {failure}"
        );
        assert!(!callback_finished(&f.e, &taker), "{label}: the callback ran past the re-entry");
        assert_eq!(
            f.usdc_token_client.balance(&f.contract_id),
            balance_before,
            "{label}: the aborted loan left tokens outside the market"
        );
    }

    // Control: a callback that does not re-enter completes, so the refusals above are about re-entry.
    let (f, taker) = funded_market(MODE_QUIET);
    assert_eq!(
        entry_point_failure(&f, &taker, DEFAULT_DEPOSIT_AMOUNT),
        None,
        "a non-re-entrant receiver could not take a flash loan either"
    );
}

/// **Mid-callback `total_available` is unchanged and the reservation zero while the tokens are gone**, so the
/// bridge `balance >= total_available + operation_fees_sum - flash_reserved` falls short by exactly the loan.
#[test]
fn the_market_is_short_the_loaned_tokens_while_the_callback_runs() {
    let (f, taker) = funded_market(MODE_OBSERVE);
    let amount = DEFAULT_DEPOSIT_AMOUNT;
    let balance_before = f.usdc_token_client.balance(&f.contract_id);
    let available_before = f.contract_client.get_pool(&f.usdc_pool_address).total_available;

    f.contract_client.flash_loan(&taker, &f.users[0], &f.usdc_pool_address, &amount);
    assert!(callback_finished(&f.e, &taker), "the callback never ran");

    let seen_balance = observation(&f.e, &taker, &BAL).expect("no balance recorded");
    let seen_available = observation(&f.e, &taker, &AVAIL).expect("no accounting recorded");
    let seen_fees = observation(&f.e, &taker, &FEES).expect("no fee sum recorded");
    let seen_reserved = observation(&f.e, &taker, &RESERVED).expect("no reservation recorded");

    assert_eq!(balance_before - seen_balance, amount, "the tokens did not leave the market");
    assert_eq!(seen_available, available_before, "the accounting moved during the callback");
    assert_eq!(seen_reserved, 0, "the standalone path left a reservation after all");
    assert_eq!(
        seen_available + seen_fees - seen_reserved - seen_balance,
        amount,
        "the balance-to-accounting bridge was not short by exactly the loan"
    );
}

// Twins of `flash_loan_rules.rs`.

#[test]
fn prop_a_flash_loan_of_a_non_positive_amount_is_refused() {
    let (f, taker) = funded_market(MODE_QUIET);
    let mut refused = 0;
    for amount in [i128::MIN, -DEFAULT_DEPOSIT_AMOUNT, -1, 0] {
        assert_eq!(
            flash_loan(&f, &taker, &f.usdc_pool_address, amount),
            Err(MCError::InvalidInputAmount),
            "amount {amount} was not refused as an input"
        );
        refused += 1;
    }
    assert_eq!(refused, 4, "the non-positive grid did not run");

    assert_ne!(
        flash_loan(&f, &taker, &f.usdc_pool_address, DEFAULT_DEPOSIT_AMOUNT),
        Err(MCError::InvalidInputAmount),
        "a positive amount was refused as an input"
    );
}

#[test]
fn prop_a_flash_loan_on_a_pool_that_does_not_exist_is_refused() {
    let (f, taker) = funded_market(MODE_QUIET);
    let mut refused = 0;
    for _ in 0..3 {
        let ghost = Address::generate(&f.e);
        assert_eq!(
            flash_loan(&f, &taker, &ghost, DEFAULT_DEPOSIT_AMOUNT),
            Err(MCError::PoolDoesNotExist),
            "an address naming no pool was accepted"
        );
        refused += 1;
    }
    assert_eq!(refused, 3, "no unknown address was tried");

    assert_ne!(
        flash_loan(&f, &taker, &f.usdc_pool_address, DEFAULT_DEPOSIT_AMOUNT),
        Err(MCError::PoolDoesNotExist),
        "a pool that exists was refused as missing"
    );
}

#[test]
fn prop_a_flash_loan_is_refused_when_the_pool_forbids_it() {
    let (mut enabled, mut withheld) = (0, 0);
    for flags in status_flags() {
        let (f, taker) = funded_market(MODE_QUIET);
        f.full_contract_client.update_pool_status(&f.usdc_pool_address, &flags);

        let outcome = flash_loan(&f, &taker, &f.usdc_pool_address, DEFAULT_DEPOSIT_AMOUNT);
        let flash_enabled = flags & POOL_STATUS_FLASH_LOAN_ENABLED > 0;

        assert_eq!(
            outcome == Err(MCError::OperationForbiddenOnPool),
            !flash_enabled,
            "flags {flags:#06b}: flash_enabled={flash_enabled} but the outcome was {outcome:?}"
        );
        if flash_enabled {
            enabled += 1;
        } else {
            withheld += 1;
        }
    }
    assert!(enabled > 0 && withheld > 0, "the status grid never crossed the flash bit");
}

#[test]
fn prop_a_flash_loan_is_refused_while_the_pool_is_bad_debt_locked() {
    let (f, taker) = funded_market(MODE_QUIET);
    assert!(
        flash_loan(&f, &taker, &f.usdc_pool_address, DEFAULT_DEPOSIT_AMOUNT).is_ok(),
        "an unlocked pool refused a flash loan, so the lock cannot be the reason below"
    );
    let now = f.e.ledger().timestamp();

    let mut locked = 0;
    for (count, lock_until) in [(1u32, 0u64), (0, now + 1), (2, now + 100)] {
        let (f, taker) = funded_market(MODE_QUIET);
        let TestMarketFixture { e, contract_id, usdc_pool_address, .. } = &f;
        e.as_contract(contract_id, || {
            let mut pool = Pool::try_get(e, usdc_pool_address).unwrap();
            pool.bad_debt_request_count = count;
            pool.bad_debt_lock_d = lock_until;
            pool.set(e);
        });

        assert_eq!(
            flash_loan(&f, &taker, usdc_pool_address, DEFAULT_DEPOSIT_AMOUNT),
            Err(MCError::PoolBadDebtLocked),
            "count {count}, lock until {lock_until}: a locked pool allowed a flash loan"
        );
        locked += 1;
    }
    assert_eq!(locked, 3, "the lock grid did not run");
}

#[test]
fn prop_a_flash_loan_beyond_what_is_payable_is_refused() {
    let (mut accepted, mut rejected) = (0, 0);
    for fees in [0i128, 1, 10_000] {
        for reservation in [0i128, 1, DEFAULT_DEPOSIT_AMOUNT] {
            for delta in [-1i128, 0, 1] {
                let (f, taker) = funded_market(MODE_QUIET);
                set_take_rate_fees(&f, &f.usdc_pool_address, fees);
                set_reserved(&f, &f.usdc_pool_address, reservation);

                let limit = payable(&f, &f.usdc_pool_address);
                let amount = limit + delta;
                let outcome = flash_loan(&f, &taker, &f.usdc_pool_address, amount);

                assert_eq!(
                    outcome == Err(MCError::NotEnoughPoolFunds),
                    amount > limit,
                    "fees {fees}, reserved {reservation}, amount {amount} against a payable \
                     figure of {limit}: {outcome:?}"
                );
                if amount > limit {
                    rejected += 1;
                } else {
                    accepted += 1;
                }
            }
        }
    }
    assert!(accepted > 0 && rejected > 0, "the boundary was never crossed in both directions");
}

#[test]
fn prop_the_two_flash_paths_agree_on_the_liquidity_gate() {
    let (mut agreed_refused, mut agreed_allowed) = (0, 0);
    for fees in [0i128, 1, 10_000] {
        for reservation in [0i128, 1, DEFAULT_DEPOSIT_AMOUNT] {
            for delta in [-1i128, 0, 1] {
                let (f, taker) = funded_market(MODE_QUIET);
                set_take_rate_fees(&f, &f.usdc_pool_address, fees);
                set_reserved(&f, &f.usdc_pool_address, reservation);

                let limit = payable(&f, &f.usdc_pool_address);
                let amount = limit + delta;

                let standalone = flash_loan(&f, &taker, &f.usdc_pool_address, amount)
                    == Err(MCError::NotEnoughPoolFunds);

                // Reset the gate's inputs: a standalone loan that lands books its fee onto the pool.
                set_take_rate_fees(&f, &f.usdc_pool_address, fees);
                set_reserved(&f, &f.usdc_pool_address, reservation);
                assert_eq!(
                    payable(&f, &f.usdc_pool_address),
                    limit,
                    "the state was not restored, so nothing below compares"
                );

                let batch = flash_borrow(&f, &f.usdc_pool_address, amount)
                    == Err(MCError::NotEnoughPoolFunds);

                assert_eq!(
                    standalone, batch,
                    "fees {fees}, reserved {reservation}, amount {amount} against {limit}: the \
                     standalone path said {standalone} and the batch path said {batch}"
                );
                if standalone {
                    agreed_refused += 1;
                } else {
                    agreed_allowed += 1;
                }
            }
        }
    }
    assert!(
        agreed_refused > 0 && agreed_allowed > 0,
        "the two paths were never compared on both sides of their gate"
    );
}

#[test]
fn prop_a_market_wide_freeze_does_not_stop_a_flash_loan() {
    let (f, taker) = funded_market(MODE_QUIET);
    // 5 = Frozen and 6 = FrozenByAdmin, the two market-wide freezes.
    for status in [5u32, 6] {
        f.contract_client.update_market_status(&status);

        // Control: without it this would pass just as well on a market that was never frozen.
        assert_eq!(
            f.contract_client
                .try_borrow(
                    &ObligationKey::new(f.users[0].clone()),
                    &f.usdc_pool_address,
                    &1,
                    &None
                )
                .err(),
            Some(Ok(MCError::BorrowForbiddenOnMarket)),
            "the freeze is not in force, so what follows would prove nothing"
        );

        let outcome = flash_loan(&f, &taker, &f.usdc_pool_address, DEFAULT_DEPOSIT_AMOUNT);
        assert_eq!(outcome, Ok(()), "status {status} stopped a standalone flash loan: {outcome:?}");
    }
}

// Twins of `flash_read_rules.rs`: natively the pool a step reads is the stored one, so its rules reuse the
// twins above.

#[test]
fn prop_a_flash_loan_of_a_non_positive_amount_is_refused_on_any_pool() {
    prop_a_flash_loan_of_a_non_positive_amount_is_refused();
}

#[test]
fn prop_a_flash_loan_is_refused_as_a_missing_pool_exactly_when_its_read_fails() {
    prop_a_flash_loan_on_a_pool_that_does_not_exist_is_refused();
}

#[test]
fn prop_a_flash_loan_is_refused_when_the_pool_it_read_forbids_it() {
    prop_a_flash_loan_is_refused_when_the_pool_forbids_it();
}

#[test]
fn prop_a_flash_loan_is_refused_while_the_pool_it_read_is_bad_debt_locked() {
    prop_a_flash_loan_is_refused_while_the_pool_is_bad_debt_locked();
}

#[test]
fn prop_a_flash_loan_beyond_what_the_pool_it_read_can_pay_is_refused() {
    prop_a_flash_loan_beyond_what_is_payable_is_refused();
}

#[test]
fn prop_a_market_wide_freeze_does_not_stop_a_flash_loan_on_any_pool() {
    prop_a_market_wide_freeze_does_not_stop_a_flash_loan();
}
