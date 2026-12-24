//! Batch composition. The rules assert only the contract's own answers and state, since a batch ends in token
//! transfers. Their batches run the batch's own body over their requests (`process_submit_requests_batch_of`, written
//! out step by step in `a_batch_of_any_supply_side_kinds_never_lowers_the_share_rate`); the shipped batch runs it
//! over the vector's decoding, which the host answers exactly and the prover with an arbitrary kind.
//! Every batch rule starts with nothing reserved on the pools its requests name, but for the liquidation rule's
//! collateral pool. Every assertion rule but `an_empty_batch_changes_nothing` also runs on the modular build as
//! `*_over_modular` (`modular_batch_rules.rs`).

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{
    constants::POOL_STATUS_ALL_ENABLED,
    obligation::{Obligation, ObligationKey},
    oracle::Prices,
    pool::{Pool, PoolConfig, PoolStatus},
    processors::{
        process_batch_opening, process_batch_request, process_deposit,
        process_submit_requests_batch_of,
    },
    request::{Request, StandardRequest},
    spec_helpers::{nondet_address, nondet_pool},
    storage::{self, MarketStatus},
};

/// An active market of ten positions at most and a zero collateral floor, and one `nondet_pool`, its token at its
/// own address, with no supply cap, its share total in `1..=i64::MAX` and its take-rate claim within its cash; the
/// key's obligation is arbitrary. The fixed operation fees are zero (deposit and flash set here, the rest by
/// default) and accrual is already stamped to this ledger, as in every batch rule in this file.
pub(crate) fn seeded_batch_market(e: &Env) -> (ObligationKey, soroban_sdk::Address) {
    storage::set_market_status(e, &MarketStatus::Active);
    storage::set_max_positions(e, 10);
    storage::set_min_collateral_value_cents(e, 0);

    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.config.health_config.supply_limit = 0;
    pool.config.fee_config.deposit_fee_bps = 0;
    pool.config.fee_config.flash_loan_fee_bps = 0;
    pool.last_accrual_timestamp = e.ledger().timestamp();
    cvlr_assume!(pool.total_j_tokens > 0 && pool.total_j_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.take_rate_fees_sum <= pool.total_available);
    storage::set_pool(e, &pool.pool_address, &pool);

    (ObligationKey::new(nondet_address(e)), pool.pool_address)
}

/// Whether a pool's share rate did not fall, `supply / shares` before and after, without dividing: the two
/// products in `u128`, where an overflowing left side exceeds any right side and an overflowing right side,
/// or a negative total, fails, so no path is dropped by an `i128` product trapping.
pub(crate) fn rate_not_lowered(before: (i128, i128), after: (i128, i128)) -> bool {
    let (Ok(supply_before), Ok(shares_before), Ok(supply_after), Ok(shares_after)) = (
        u128::try_from(before.0),
        u128::try_from(before.1),
        u128::try_from(after.0),
        u128::try_from(after.1),
    ) else {
        return false;
    };
    match supply_before.checked_mul(shares_after) {
        None => false,
        Some(right) => supply_after.checked_mul(shares_before).is_none_or(|left| left >= right),
    }
}

/// **A batch of a flash borrow and then a deposit on one pool leaves no flash reservation behind**, on
/// `seeded_batch_market` with both amounts in `1..=i64::MAX`. A reservation outliving its transaction would floor
/// the pool's payouts for good, as only its own batch's settlement clears it. Decomposed into the opening flash
/// borrow and the deposit after it (`batch_parts_rules.rs`) and the settlement's facts (`modular_risk_rules.rs`).
#[rule]
pub fn a_batch_leaves_no_flash_reservation() {
    let e = Env::default();
    let (key, pool_address) = seeded_batch_market(&e);
    cvlr_assume!(storage::get_flash_reserved(&e, &pool_address) == 0);

    let flashed: i128 = nondet();
    let deposited: i128 = nondet();
    cvlr_assume!(0 < flashed && flashed <= i64::MAX as i128);
    cvlr_assume!(0 < deposited && deposited <= i64::MAX as i128);

    let requests = [
        Request::FlashBorrow(StandardRequest {
            amount: flashed,
            pool_address: pool_address.clone(),
        }),
        Request::Deposit(StandardRequest { amount: deposited, pool_address: pool_address.clone() }),
    ];

    cvlr_assume!(process_submit_requests_batch_of(&e, requests, &key, &None).is_ok());

    cvlr_assert!(storage::get_flash_reserved(&e, &pool_address) == 0);
}

/// **A batch of a flash borrow and then a deposit on one pool lowers neither its share rate nor its share
/// count**, stated without division so no rounding slips in. Seeded and decomposed as the rule above.
#[rule]
pub fn a_batch_never_lowers_the_share_rate() {
    let e = Env::default();
    let (key, pool_address) = seeded_batch_market(&e);
    cvlr_assume!(storage::get_flash_reserved(&e, &pool_address) == 0);

    let before = Pool::try_get(&e, &pool_address).unwrap();
    let (supply_before, shares_before) = (before.total_supply().unwrap(), before.total_j_tokens);

    let flashed: i128 = nondet();
    let deposited: i128 = nondet();
    cvlr_assume!(0 < flashed && flashed <= i64::MAX as i128);
    cvlr_assume!(0 < deposited && deposited <= i64::MAX as i128);

    let requests = [
        Request::FlashBorrow(StandardRequest {
            amount: flashed,
            pool_address: pool_address.clone(),
        }),
        Request::Deposit(StandardRequest { amount: deposited, pool_address: pool_address.clone() }),
    ];

    cvlr_assume!(process_submit_requests_batch_of(&e, requests, &key, &None).is_ok());

    let after = Pool::try_get(&e, &pool_address).unwrap();
    let (supply_after, shares_after) = (after.total_supply().unwrap(), after.total_j_tokens);

    cvlr_assert!(shares_after >= shares_before);
    cvlr_assert!(rate_not_lowered((supply_before, shares_before), (supply_after, shares_after)));
}

/// **A batch of flash borrows on two pools is refused with `FlashBorrowAlreadyRegistered`**, on two distinct
/// `seeded_batch_market` pools. With both able to pay the amount and neither reserved, no pool gate can refuse either
/// flash, so the refusal is the batch's own register; on one pool the reservation answers first
/// (`a_second_flash_borrow_on_the_same_pool_is_refused`). Decomposed into the first flash borrow and the second.
#[rule]
pub fn a_batch_holds_at_most_one_flash_borrow() {
    let e = Env::default();
    let (key, first) = seeded_batch_market(&e);
    let (_, second) = seeded_batch_market(&e);
    cvlr_assume!(first != second);
    cvlr_assume!(storage::get_flash_reserved(&e, &first) == 0);
    cvlr_assume!(storage::get_flash_reserved(&e, &second) == 0);

    let payable = |pool: &soroban_sdk::Address| {
        Pool::try_get(&e, pool).unwrap().payable_available(&e).unwrap()
    };
    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= payable(&first) && amount <= payable(&second));

    let requests = [
        Request::FlashBorrow(StandardRequest { amount, pool_address: first }),
        Request::FlashBorrow(StandardRequest { amount, pool_address: second }),
    ];

    match process_submit_requests_batch_of(&e, requests, &key, &None) {
        Err(error) => {
            cvlr_assert!(error == crate::error::MCError::FlashBorrowAlreadyRegistered)
        }
        Ok(_) => cvlr_assert!(false),
    }
}

/// **An empty batch from a key with no obligation creates none and leaves the pool's cash and supply-share total
/// as they were**, on `seeded_batch_market`.
#[rule]
pub fn an_empty_batch_changes_nothing() {
    let e = Env::default();
    let (key, pool_address) = seeded_batch_market(&e);
    cvlr_assume!(Obligation::try_get(&e, &key).is_err());
    let before = Pool::try_get(&e, &pool_address).unwrap();
    let requests = [];

    cvlr_assume!(process_submit_requests_batch_of(&e, requests, &key, &None).is_ok());

    let after = Pool::try_get(&e, &pool_address).unwrap();
    cvlr_assert!(after.total_available == before.total_available);
    cvlr_assert!(after.total_j_tokens == before.total_j_tokens);
    cvlr_assert!(Obligation::try_get(&e, &key).is_err());
}

/// Reachability: a batch that flashes 100 000 and then deposits 100 000 on one pool goes through, so
/// `a_batch_leaves_no_flash_reservation` and `a_batch_never_lowers_the_share_rate` are not vacuous. Laid out at its
/// native witness's state, which `seeded_batch_market` admits.
#[rule]
pub fn a_flashing_batch_is_reachable() {
    let e = Env::default();
    let key = ObligationKey::new(nondet_address(&e));
    let pool = batch_market_pool(&e, 1_000_000, 0, 0, 1_000_000);
    lay_out_native_batch(&e, &key, &pool, None);

    let amount = 100_000;
    let requests = [
        Request::FlashBorrow(StandardRequest { amount, pool_address: pool.pool_address.clone() }),
        Request::Deposit(StandardRequest { amount, pool_address: pool.pool_address }),
    ];

    cvlr_satisfy!(process_submit_requests_batch_of(&e, requests, &key, &None).is_ok());
}

/// `seeded_batch_market` with the key owing into its pool, so a batch can carry a repayment: a positive borrowed
/// total, debt shares in `1..=i64::MAX`, collateral and operation fees in `0..=i64::MAX`, and the key owing
/// between one and all of the debt shares, its only position.
fn seeded_batch_borrower(e: &Env) -> (ObligationKey, soroban_sdk::Address) {
    let (key, pool_address) = seeded_batch_market(e);

    let pool = Pool::try_get(e, &pool_address).unwrap();
    cvlr_assume!(pool.total_borrowed > 0);
    cvlr_assume!(pool.total_d_tokens > 0 && pool.total_d_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.total_collateral >= 0 && pool.total_collateral <= i64::MAX as i128);
    cvlr_assume!(pool.operation_fees_sum >= 0 && pool.operation_fees_sum <= i64::MAX as i128);
    storage::set_pool(e, &pool.pool_address, &pool);

    let mut obligation = Obligation::new(e);
    let d_tokens: i128 = nondet();
    cvlr_assume!(0 < d_tokens && d_tokens <= pool.total_d_tokens);
    obligation.borrows.set(
        pool_address.clone(),
        crate::obligation::BorrowPosition { d_tokens, originally_borrowed: d_tokens },
    );
    obligation.positions_count = 1;
    obligation.set(e, &key);

    (key, pool_address)
}

/// **A batch of a repayment and then a deposit whose amounts overflow `i128` together is refused with
/// `OverOrUnderflow`**: `process_repay` books the provided amount and refunds the excess, so two requests that each
/// pass alone can overflow the netting. On `seeded_batch_borrower`, with the deposit from the pool's supply up to
/// `i64::MAX` so that alone it buys at least one share, the `OverOrUnderflow` is the accumulator's.
#[rule]
pub fn a_batch_whose_netted_transfers_overflow_is_refused() {
    let e = Env::default();
    let (key, pool_address) = seeded_batch_borrower(&e);
    cvlr_assume!(storage::get_flash_reserved(&e, &pool_address) == 0);
    let supply = Pool::try_get(&e, &pool_address).unwrap().total_supply().unwrap();

    let repaid: i128 = nondet();
    let deposited: i128 = nondet();
    cvlr_assume!(repaid > 0 && supply <= deposited && deposited <= i64::MAX as i128);
    cvlr_assume!(repaid.checked_add(deposited).is_none());

    let requests = [
        Request::Repay(StandardRequest { amount: repaid, pool_address: pool_address.clone() }),
        Request::Deposit(StandardRequest { amount: deposited, pool_address: pool_address.clone() }),
    ];

    cvlr_assert!(
        process_submit_requests_batch_of(&e, requests, &key, &None)
            == Err(crate::error::MCError::OverOrUnderflow)
    );
}

/// Reachability: a batch repaying `i128::MAX` and then depositing 1 is refused with `OverOrUnderflow`. Laid out at
/// its native witness's state, which `seeded_batch_borrower` admits; a deposit of 1 lies below the pool's supply,
/// outside the draws of `a_batch_whose_netted_transfers_overflow_is_refused`.
#[rule]
pub fn a_batch_refused_by_its_own_accumulator_is_reachable() {
    let e = Env::default();
    let key = ObligationKey::new(nondet_address(&e));
    let pool = batch_market_pool(&e, 1_000_000, 1_000_000, 1_000_000, 2_000_000);
    let mut obligation = Obligation::new(&e);
    obligation.borrows.set(
        pool.pool_address.clone(),
        crate::obligation::BorrowPosition { d_tokens: 500_000, originally_borrowed: 500_000 },
    );
    obligation.positions_count = 1;
    lay_out_native_batch(&e, &key, &pool, Some(obligation));

    let requests = [
        Request::Repay(StandardRequest {
            amount: i128::MAX,
            pool_address: pool.pool_address.clone(),
        }),
        Request::Deposit(StandardRequest { amount: 1, pool_address: pool.pool_address }),
    ];

    cvlr_satisfy!(
        process_submit_requests_batch_of(&e, requests, &key, &None)
            == Err(crate::error::MCError::OverOrUnderflow)
    );
}

/// Amounts and totals stay inside 2^60 so the cross-multiplied share-rate comparison cannot overflow
/// the rule's own arithmetic. It bounds the spec, not the contract.
const COMPOSED_BOUND: i128 = 1 << 60;

/// The kinds an obligation with no borrow anywhere can apply to its own pool and still owe nothing.
const SUPPLY_SIDE_KINDS: u32 = 5;

pub(crate) const DEPOSIT: u32 = 0;
pub(crate) const WITHDRAW: u32 = 1;
pub(crate) const ADD_COLLATERAL: u32 = 2;
pub(crate) const REMOVE_COLLATERAL: u32 = 3;
#[cfg(feature = "certora-modular")]
pub(crate) const FLASH_BORROW: u32 = 4;

/// A request of the kind the tag names. None of these five reads a price while the obligation holds
/// no borrow, which is what keeps the rules over them off the modeled oracle.
#[inline(always)]
pub(crate) fn supply_side_request(
    kind: u32,
    amount: i128,
    pool_address: &soroban_sdk::Address,
) -> Request {
    let standard = StandardRequest { amount, pool_address: pool_address.clone() };
    match kind {
        DEPOSIT => Request::Deposit(standard),
        WITHDRAW => Request::Withdraw(standard),
        ADD_COLLATERAL => Request::AddCollateral(standard),
        REMOVE_COLLATERAL => Request::RemoveCollateral(standard),
        _ => Request::FlashBorrow(standard),
    }
}

/// A kind tag below `kinds` and a positive amount the rule's own arithmetic can hold.
fn nondet_kind_and_amount(kinds: u32) -> (u32, i128) {
    let kind: u32 = nondet();
    cvlr_assume!(kind < kinds);
    (kind, nondet_amount())
}

/// A positive amount the rule's own arithmetic can hold.
pub(crate) fn nondet_amount() -> i128 {
    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= COMPOSED_BOUND);
    amount
}

/// `seeded_batch_market` with the pool's totals in `0..=2^60` and the key holding a supply-only position there,
/// positive shares and non-negative collateral, neither above the pool's total, so `borrow_exists()` stays false on
/// every path.
pub(crate) fn seeded_supply_side_batch(e: &Env) -> (ObligationKey, soroban_sdk::Address) {
    let (key, pool_address) = seeded_batch_market(e);

    let pool = Pool::try_get(e, &pool_address).unwrap();
    cvlr_assume!(pool.total_j_tokens <= COMPOSED_BOUND);
    cvlr_assume!(pool.total_available <= COMPOSED_BOUND && pool.total_borrowed <= COMPOSED_BOUND);
    cvlr_assume!(pool.total_collateral >= 0 && pool.total_collateral <= COMPOSED_BOUND);
    cvlr_assume!(pool.total_d_tokens >= 0 && pool.total_d_tokens <= COMPOSED_BOUND);
    cvlr_assume!(pool.operation_fees_sum >= 0 && pool.operation_fees_sum <= COMPOSED_BOUND);

    let (j_tokens, collateral): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 < j_tokens && j_tokens <= pool.total_j_tokens);
    cvlr_assume!(0 <= collateral && collateral <= pool.total_collateral);

    let mut obligation = Obligation::new(e);
    obligation.deposits.set(
        pool_address.clone(),
        crate::obligation::DepositPosition {
            j_tokens,
            collateral,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation.positions_count = 1;
    obligation.set(e, &key);

    (key, pool_address)
}

/// **A batch of two supply-side requests on the key's pool, each of any of the five kinds, never lowers its share
/// rate unless the first leaves no supply shares**, on `seeded_supply_side_batch` with amounts up to 2^60. Such a
/// first leg leaves no rate to keep; the next deposit then mints one share per token (the native
/// `a_sole_lenders_exit_and_redeposit_resets_the_share_rate`), as
/// `a_deposit_into_a_pool_with_no_shares_left_mints_one_share_per_token` states. The batch's body is written
/// out as `process_submit_requests_batch_of` runs it, opening, two legs and settlement, to read the pool between legs.
#[rule]
pub fn a_batch_of_any_supply_side_kinds_never_lowers_the_share_rate() {
    a_batch_of_any_supply_side_kinds_never_lowers_the_share_rate_opening_with(None);
}

/// `a_batch_of_any_supply_side_kinds_never_lowers_the_share_rate`, on batches whose first request is of the
/// given kind if any: the five parts, one per kind, are exactly that rule.
pub(crate) fn a_batch_of_any_supply_side_kinds_never_lowers_the_share_rate_opening_with(
    first_kind: Option<u32>,
) {
    let e = Env::default();
    let (key, pool_address) = seeded_supply_side_batch(&e);
    cvlr_assume!(storage::get_flash_reserved(&e, &pool_address) == 0);

    let before = Pool::try_get(&e, &pool_address).unwrap();
    let (supply_before, shares_before) = (before.total_supply().unwrap(), before.total_j_tokens);

    let (first, a) = nondet_kind_and_amount(SUPPLY_SIDE_KINDS);
    cvlr_assume!(first_kind.is_none_or(|kind| first == kind));
    let (second, b) = nondet_kind_and_amount(SUPPLY_SIDE_KINDS);

    let mut transfers = process_batch_opening(&e, &key, &None);
    let mut prices = Prices::new(&e);
    let first = supply_side_request(first, a, &pool_address);
    cvlr_assume!(
        process_batch_request(&e, first, &key, &None, &mut transfers, &mut prices).is_ok()
    );
    let emptied = Pool::try_get(&e, &pool_address).unwrap().total_j_tokens == 0;
    let second = supply_side_request(second, b, &pool_address);
    cvlr_assume!(
        process_batch_request(&e, second, &key, &None, &mut transfers, &mut prices).is_ok()
    );
    cvlr_assume!(transfers.execute_transfers(&e).is_ok());

    let after = Pool::try_get(&e, &pool_address).unwrap();
    let (supply_after, shares_after) = (after.total_supply().unwrap(), after.total_j_tokens);

    cvlr_assert!(
        emptied || rate_not_lowered((supply_before, shares_before), (supply_after, shares_after))
    );
}

/// **A successful deposit into a pool with no supply shares mints one share per token**: its depositor holds every
/// share, and the pool's supply is what it held plus the deposit. Fee-free and uncapped, up to `i64::MAX`, from a key
/// with no obligation into an accrued pool whose take-rate claim is within its cash, on `seeded_batch_market`'s
/// market. The last withdrawal's ceiling burn can leave less than one share's worth behind, in cash or owed by a
/// borrower.
#[rule]
pub fn a_deposit_into_a_pool_with_no_shares_left_mints_one_share_per_token() {
    let e = Env::default();
    storage::set_market_status(&e, &MarketStatus::Active);
    storage::set_max_positions(&e, 10);
    storage::set_min_collateral_value_cents(&e, 0);

    let mut pool = nondet_pool(&e);
    pool.token_address = pool.pool_address.clone();
    pool.config.health_config.supply_limit = 0;
    pool.config.fee_config.deposit_fee_bps = 0;
    pool.last_accrual_timestamp = e.ledger().timestamp();
    pool.total_j_tokens = 0;
    cvlr_assume!(pool.take_rate_fees_sum <= pool.total_available);
    storage::set_pool(&e, &pool.pool_address, &pool);
    let held = pool.total_supply().unwrap();

    let key = ObligationKey::new(nondet_address(&e));
    cvlr_assume!(Obligation::try_get(&e, &key).is_err());
    let deposited: i128 = nondet();
    cvlr_assume!(0 < deposited && deposited <= i64::MAX as i128);

    let mut prices = Prices::new(&e);
    let outcome = process_deposit(&e, &mut prices, &key, &pool.pool_address, deposited, &None);

    if outcome.is_ok() {
        let after = Pool::try_get(&e, &pool.pool_address).unwrap();
        let position = Obligation::try_get(&e, &key).unwrap().deposits.get(pool.pool_address);
        cvlr_assert!(after.total_j_tokens == deposited);
        cvlr_assert!(position.is_some_and(|p| p.j_tokens == deposited));
        cvlr_assert!(after.total_supply().unwrap() == held + deposited);
    }
}

/// A request naming either the pool the obligation supplies or the pool it owes into. `Repay` is the
/// only kind here that moves a debt total, and it is legal only on the debt pool.
fn funding_or_repaying_request(
    kind: u32,
    amount: i128,
    supply_pool: &soroban_sdk::Address,
    debt_pool: &soroban_sdk::Address,
) -> Request {
    match kind {
        0 => Request::Deposit(StandardRequest { amount, pool_address: supply_pool.clone() }),
        1 => Request::AddCollateral(StandardRequest { amount, pool_address: supply_pool.clone() }),
        2 => Request::Repay(StandardRequest { amount, pool_address: debt_pool.clone() }),
        3 => Request::FlashBorrow(StandardRequest { amount, pool_address: supply_pool.clone() }),
        _ => Request::FlashBorrow(StandardRequest { amount, pool_address: debt_pool.clone() }),
    }
}

/// `seeded_supply_side_batch` and a second, distinct `seeded_batch_market` pool the key owes into, its totals
/// within 2^60, its borrowed and debt-share totals positive and the key owing between one and all of those shares.
/// Both positions are needed at once because `Deposit` and `Repay` are refused on the same pool by opposite gates.
fn seeded_two_pool_batch(e: &Env) -> (ObligationKey, soroban_sdk::Address, soroban_sdk::Address) {
    let (key, supply_pool) = seeded_supply_side_batch(e);
    let (_, debt_pool) = seeded_batch_market(e);
    cvlr_assume!(supply_pool != debt_pool);

    let pool = Pool::try_get(e, &debt_pool).unwrap();
    cvlr_assume!(pool.total_borrowed > 0 && pool.total_borrowed <= COMPOSED_BOUND);
    cvlr_assume!(pool.total_d_tokens > 0 && pool.total_d_tokens <= COMPOSED_BOUND);
    cvlr_assume!(pool.total_j_tokens <= COMPOSED_BOUND);
    cvlr_assume!(pool.total_available <= COMPOSED_BOUND);
    cvlr_assume!(pool.total_collateral >= 0 && pool.total_collateral <= COMPOSED_BOUND);
    cvlr_assume!(pool.operation_fees_sum >= 0 && pool.operation_fees_sum <= COMPOSED_BOUND);

    let d_tokens: i128 = nondet();
    cvlr_assume!(0 < d_tokens && d_tokens <= pool.total_d_tokens);

    let mut obligation = Obligation::try_get(e, &key).unwrap();
    obligation.borrows.set(
        debt_pool.clone(),
        crate::obligation::BorrowPosition { d_tokens, originally_borrowed: d_tokens },
    );
    obligation.positions_count = 2;
    obligation.set(e, &key);

    (key, supply_pool, debt_pool)
}

/// **A batch of two requests, each a deposit or added collateral on the supply pool, a repayment on the debt pool
/// or a flash borrow on either, lowers neither pool's share rate**, on `seeded_two_pool_batch` with amounts up to
/// 2^60. `Repay`, which returns cash to `total_available` while it retires `total_borrowed` and `total_d_tokens`,
/// is the one kind that could lower a share rate by netting the two.
#[rule]
pub fn a_batch_that_repays_while_it_funds_a_pool_never_lowers_either_share_rate() {
    let e = Env::default();
    let (key, supply_pool, debt_pool) = seeded_two_pool_batch(&e);
    cvlr_assume!(storage::get_flash_reserved(&e, &supply_pool) == 0);
    cvlr_assume!(storage::get_flash_reserved(&e, &debt_pool) == 0);

    let supply_before = Pool::try_get(&e, &supply_pool).unwrap();
    let debt_before = Pool::try_get(&e, &debt_pool).unwrap();
    let (s0, j0) = (supply_before.total_supply().unwrap(), supply_before.total_j_tokens);
    let (d0, k0) = (debt_before.total_supply().unwrap(), debt_before.total_j_tokens);

    let (first, a) = nondet_kind_and_amount(SUPPLY_SIDE_KINDS);
    let (second, b) = nondet_kind_and_amount(SUPPLY_SIDE_KINDS);

    let requests = [
        funding_or_repaying_request(first, a, &supply_pool, &debt_pool),
        funding_or_repaying_request(second, b, &supply_pool, &debt_pool),
    ];

    cvlr_assume!(process_submit_requests_batch_of(&e, requests, &key, &None).is_ok());

    let supply_after = Pool::try_get(&e, &supply_pool).unwrap();
    let debt_after = Pool::try_get(&e, &debt_pool).unwrap();

    let supply_after = (supply_after.total_supply().unwrap(), supply_after.total_j_tokens);
    let debt_after = (debt_after.total_supply().unwrap(), debt_after.total_j_tokens);
    cvlr_assert!(rate_not_lowered((s0, j0), supply_after));
    cvlr_assert!(rate_not_lowered((d0, k0), debt_after));
}

/// **A request after a batch's flash borrow is not paid out of the flashed principal**: the pool's cash ends the
/// batch at no less than the flashed amount. Over the reservation the batch itself creates, for one request of
/// any of the four non-flash supply-side kinds on `seeded_supply_side_batch` with amounts up to 2^60;
/// `a_borrow_never_dips_into_the_flash_reservation` holds a borrow to the same floor, and Swap and Liquidate pay
/// nothing out of a pool's cash. Decomposed into the opening flash borrow, each kind's request after it and the
/// settlement's facts.
#[rule]
pub fn no_request_after_a_flash_borrow_draws_on_the_reserved_principal() {
    let e = Env::default();
    let (key, pool_address) = seeded_supply_side_batch(&e);
    cvlr_assume!(storage::get_flash_reserved(&e, &pool_address) == 0);

    let flashed: i128 = nondet();
    cvlr_assume!(0 < flashed && flashed <= COMPOSED_BOUND);
    let (kind, amount) = nondet_kind_and_amount(SUPPLY_SIDE_KINDS - 1);

    let requests = [
        Request::FlashBorrow(StandardRequest {
            amount: flashed,
            pool_address: pool_address.clone(),
        }),
        supply_side_request(kind, amount, &pool_address),
    ];

    cvlr_assume!(process_submit_requests_batch_of(&e, requests, &key, &None).is_ok());

    cvlr_assert!(Pool::try_get(&e, &pool_address).unwrap().total_available >= flashed);
}

/// **A batch of a flash borrow and then a request of any of the four non-flash supply-side kinds leaves no
/// reservation behind**, seeded as the rule above: `a_batch_leaves_no_flash_reservation` past a deposit, on a
/// narrower seeding. A flash ahead of a liquidation, which flushes the batch's transfers mid-way, is
/// `a_liquidation_in_a_batch_credits_the_batchs_own_obligation`'s; no rule covers one ahead of a borrow, a repayment
/// or a swap. Decomposed as the rule above.
#[rule]
pub fn a_batch_that_flashes_alongside_any_kind_leaves_no_reservation() {
    let e = Env::default();
    let (key, pool_address) = seeded_supply_side_batch(&e);
    cvlr_assume!(storage::get_flash_reserved(&e, &pool_address) == 0);

    let flashed: i128 = nondet();
    cvlr_assume!(0 < flashed && flashed <= COMPOSED_BOUND);
    let (kind, amount) = nondet_kind_and_amount(SUPPLY_SIDE_KINDS - 1);

    let requests = [
        Request::FlashBorrow(StandardRequest {
            amount: flashed,
            pool_address: pool_address.clone(),
        }),
        supply_side_request(kind, amount, &pool_address),
    ];

    cvlr_assume!(process_submit_requests_batch_of(&e, requests, &key, &None).is_ok());

    cvlr_assert!(storage::get_flash_reserved(&e, &pool_address) == 0);
}

/// **A batch that deposits and then withdraws, from a key with no obligation, leaves the pool's cash and share
/// total no smaller.** On `seeded_batch_market` the deposit is up to 2^60 and the withdrawal asks for any amount up
/// to 2^60 or `i128::MAX`, so both the full exit (`i128::MAX`, or more than the deposit) and a partial one with its
/// ceiling burn are covered.
#[rule]
pub fn a_deposit_and_its_immediate_withdrawal_never_drain_the_pool() {
    let e = Env::default();
    let (key, pool_address) = seeded_batch_market(&e);
    cvlr_assume!(storage::get_flash_reserved(&e, &pool_address) == 0);
    cvlr_assume!(Obligation::try_get(&e, &key).is_err());

    let before = Pool::try_get(&e, &pool_address).unwrap();

    let (deposited, withdrawn): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 < deposited && deposited <= COMPOSED_BOUND);
    cvlr_assume!(0 < withdrawn && (withdrawn <= COMPOSED_BOUND || withdrawn == i128::MAX));

    let requests = [
        Request::Deposit(StandardRequest { amount: deposited, pool_address: pool_address.clone() }),
        Request::Withdraw(StandardRequest {
            amount: withdrawn,
            pool_address: pool_address.clone(),
        }),
    ];

    cvlr_assume!(process_submit_requests_batch_of(&e, requests, &key, &None).is_ok());

    let after = Pool::try_get(&e, &pool_address).unwrap();
    cvlr_assert!(after.total_available >= before.total_available);
    cvlr_assert!(after.total_j_tokens >= before.total_j_tokens);
}

/// A `nondet_pool`, its token at its own address, at one token per debt share and two per supply share (a million
/// of each against a million idle and a million lent), with no collateral, fee claim, supply cap, deposit fee or
/// flash fee, at the given LTVs and a price drawn in `1..=10_000_000` and pinned, and already accrued.
fn unit_rate_batch_pool(e: &Env, open_ltv_bps: i128, close_ltv_bps: i128) -> soroban_sdk::Address {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.token_decimals = 7;
    pool.config.health_config.open_ltv_bps = open_ltv_bps;
    pool.config.health_config.close_ltv_bps = close_ltv_bps;
    pool.config.health_config.supply_limit = 0;
    pool.config.fee_config.deposit_fee_bps = 0;
    pool.config.fee_config.flash_loan_fee_bps = 0;
    pool.total_j_tokens = 1_000_000;
    pool.total_d_tokens = 1_000_000;
    pool.total_available = 1_000_000;
    pool.total_borrowed = 1_000_000;
    pool.total_collateral = 0;
    pool.take_rate_fees_sum = 0;
    pool.operation_fees_sum = 0;
    pool.last_accrual_timestamp = e.ledger().timestamp();

    let price: i128 = nondet();
    cvlr_assume!(0 < price && price <= 10_000_000);
    crate::certora_spec::external::pin_price(e, &pool.token_address, price);
    storage::set_pool(e, &pool.pool_address, &pool);
    pool.pool_address
}

/// A request naming either the pool the obligation owes into or the pool backing it.
fn borrowing_request(
    kind: u32,
    amount: i128,
    borrow_pool: &soroban_sdk::Address,
    collateral_pool: &soroban_sdk::Address,
) -> Request {
    match kind {
        0 => Request::Borrow(StandardRequest { amount, pool_address: borrow_pool.clone() }),
        1 => Request::Repay(StandardRequest { amount, pool_address: borrow_pool.clone() }),
        2 => Request::Deposit(StandardRequest { amount, pool_address: collateral_pool.clone() }),
        3 => Request::AddCollateral(StandardRequest {
            amount,
            pool_address: collateral_pool.clone(),
        }),
        4 => Request::FlashBorrow(StandardRequest { amount, pool_address: borrow_pool.clone() }),
        _ => {
            Request::FlashBorrow(StandardRequest { amount, pool_address: collateral_pool.clone() })
        }
    }
}

/// An active market of four positions at most, an insolvency LTV of 9 500 bps and a zero collateral floor, and a
/// key holding supply shares, no collateral, in a `unit_rate_batch_pool` at 8 000/8 500 bps open/close LTV and debt
/// shares in another at 0/8 500, each `1..=1_000_000`. At zero cents the minimum-collateral threshold is zero
/// whatever decimals the modeled read answers.
fn seeded_borrowing_batch(e: &Env) -> (ObligationKey, soroban_sdk::Address, soroban_sdk::Address) {
    storage::set_market_status(e, &MarketStatus::Active);
    storage::set_max_positions(e, 4);
    storage::set_min_collateral_value_cents(e, 0);
    storage::set_insolvency_ltv_bps(e, 9_500);

    let collateral_pool = unit_rate_batch_pool(e, 8_000, 8_500);
    let borrow_pool = unit_rate_batch_pool(e, 0, 8_500);
    cvlr_assume!(collateral_pool != borrow_pool);

    let key = ObligationKey::new(nondet_address(e));
    let (j_tokens, d_tokens): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 < j_tokens && j_tokens <= 1_000_000);
    cvlr_assume!(0 < d_tokens && d_tokens <= 1_000_000);

    let mut obligation = Obligation::new(e);
    obligation.deposits.set(
        collateral_pool.clone(),
        crate::obligation::DepositPosition {
            j_tokens,
            collateral: 0,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation.borrows.set(
        borrow_pool.clone(),
        crate::obligation::BorrowPosition { d_tokens, originally_borrowed: d_tokens },
    );
    obligation.positions_count = 2;
    obligation.set(e, &key);

    (key, borrow_pool, collateral_pool)
}

/// **A batch of two requests, each a borrow or repayment on the debt pool, a deposit or added collateral on the
/// collateral pool or a flash borrow on either, lowers neither pool's share rate**, on `seeded_borrowing_batch` with
/// amounts up to a million. Modeled oracle: a borrow always crosses `compute_min_collateral_threshold_scaled`,
/// whose decimals read has no cache.
#[rule]
pub fn a_batch_that_borrows_alongside_another_kind_never_lowers_the_share_rate() {
    let e = Env::default();
    let (key, borrow_pool, collateral_pool) = seeded_borrowing_batch(&e);
    cvlr_assume!(storage::get_flash_reserved(&e, &borrow_pool) == 0);
    cvlr_assume!(storage::get_flash_reserved(&e, &collateral_pool) == 0);

    let before = Pool::try_get(&e, &borrow_pool).unwrap();
    let (supply_before, shares_before) = (before.total_supply().unwrap(), before.total_j_tokens);
    let backing = Pool::try_get(&e, &collateral_pool).unwrap();
    let (backing_supply, backing_shares) =
        (backing.total_supply().unwrap(), backing.total_j_tokens);

    let (first, second): (u32, u32) = (nondet(), nondet());
    let (a, b): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(first < 6 && second < 6);
    cvlr_assume!(0 < a && a <= 1_000_000);
    cvlr_assume!(0 < b && b <= 1_000_000);

    let requests = [
        borrowing_request(first, a, &borrow_pool, &collateral_pool),
        borrowing_request(second, b, &borrow_pool, &collateral_pool),
    ];

    cvlr_assume!(process_submit_requests_batch_of(&e, requests, &key, &None).is_ok());

    let after = Pool::try_get(&e, &borrow_pool).unwrap();
    cvlr_assert!(
        after.total_supply().unwrap() * shares_before >= supply_before * after.total_j_tokens
    );
    let backing_after = Pool::try_get(&e, &collateral_pool).unwrap();
    cvlr_assert!(
        backing_after.total_supply().unwrap() * backing_shares
            >= backing_supply * backing_after.total_j_tokens
    );
}

/// The supply shares an obligation holds in a pool, zero once the obligation itself is gone.
fn held_supply_shares(e: &Env, key: &ObligationKey, pool: &soroban_sdk::Address) -> i128 {
    Obligation::try_get(e, key)
        .ok()
        .and_then(|o| o.deposits.get(pool.clone()))
        .map_or(0, |d| d.j_tokens)
}

/// An active market of four positions at most, an insolvency LTV of 9 500 bps and a zero collateral floor; a
/// borrower with `1..=1_000_000` supply shares, no collateral, in one `unit_rate_batch_pool` and `1..=1_000_000` debt
/// shares in another, both at a zero open and 8 500 bps close LTV; and a liquidator other than the borrower whose
/// batch is keyed with a seed, so the obligation the batch names can be told apart from the plain one.
fn seeded_batch_liquidation(
    e: &Env,
) -> (ObligationKey, ObligationKey, ObligationKey, soroban_sdk::Address, soroban_sdk::Address) {
    storage::set_market_status(e, &MarketStatus::Active);
    storage::set_max_positions(e, 4);
    storage::set_min_collateral_value_cents(e, 0);
    storage::set_insolvency_ltv_bps(e, 9_500);

    let borrow_pool = unit_rate_batch_pool(e, 0, 8_500);
    let collateral_pool = unit_rate_batch_pool(e, 0, 8_500);
    cvlr_assume!(borrow_pool != collateral_pool);

    let borrower = ObligationKey::new(nondet_address(e));
    let (j_tokens, d_tokens): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 < j_tokens && j_tokens <= 1_000_000);
    cvlr_assume!(0 < d_tokens && d_tokens <= 1_000_000);

    let mut obligation = Obligation::new(e);
    obligation.deposits.set(
        collateral_pool.clone(),
        crate::obligation::DepositPosition {
            j_tokens,
            collateral: 0,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation.borrows.set(
        borrow_pool.clone(),
        crate::obligation::BorrowPosition { d_tokens, originally_borrowed: 0 },
    );
    obligation.positions_count = 2;
    obligation.set(e, &borrower);

    let liquidator = nondet_address(e);
    cvlr_assume!(liquidator != borrower.user);
    let batch_key = ObligationKey::new_with_seed(
        liquidator.clone(),
        soroban_sdk::BytesN::from_array(e, &[1u8; 32]),
    );

    (borrower, batch_key, ObligationKey::new(liquidator), borrow_pool, collateral_pool)
}

/// **A successful liquidation batch credits the batch's own obligation with exactly the collateral-pool shares the
/// borrower loses, leaves the liquidator's plain obligation with the shares it had, and leaves the debt pool
/// unreserved**, on `seeded_batch_liquidation` with amounts up to 1 000 000: the liquidation alone or behind a
/// flash borrow of the debt asset, settled after the liquidation flushes the batch's transfers. Modeled oracle,
/// for the same threshold read as the borrow rule.
#[rule]
pub fn a_liquidation_in_a_batch_credits_the_batchs_own_obligation() {
    let e = Env::default();
    let (borrower, batch_key, plain_key, borrow_pool, collateral_pool) =
        seeded_batch_liquidation(&e);
    cvlr_assume!(storage::get_flash_reserved(&e, &borrow_pool) == 0);

    let batch_before = held_supply_shares(&e, &batch_key, &collateral_pool);
    let plain_before = held_supply_shares(&e, &plain_key, &collateral_pool);
    let borrower_before = held_supply_shares(&e, &borrower, &collateral_pool);

    let (repay_amount, demanded): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 < repay_amount && repay_amount <= 1_000_000);
    cvlr_assume!(0 <= demanded && demanded <= 1_000_000);

    let liquidate = Request::Liquidate(crate::request::LiquidateRequest {
        borrower_obligation_key: borrower.clone(),
        borrow_pool_address: borrow_pool.clone(),
        collateral_pool_address: collateral_pool.clone(),
        repay_amount,
        min_demanded_collateral_amount: demanded,
    });
    let flashed: i128 = nondet();
    cvlr_assume!(0 <= flashed && flashed <= 1_000_000);
    let submitted = if flashed > 0 {
        let flash = StandardRequest { amount: flashed, pool_address: borrow_pool.clone() };
        process_submit_requests_batch_of(
            &e,
            [Request::FlashBorrow(flash), liquidate],
            &batch_key,
            &None,
        )
    } else {
        process_submit_requests_batch_of(&e, [liquidate], &batch_key, &None)
    };

    cvlr_assume!(submitted.is_ok());

    cvlr_assert!(storage::get_flash_reserved(&e, &borrow_pool) == 0);

    cvlr_assert!(held_supply_shares(&e, &plain_key, &collateral_pool) == plain_before);
    cvlr_assert!(
        held_supply_shares(&e, &batch_key, &collateral_pool) - batch_before
            == borrower_before - held_supply_shares(&e, &borrower, &collateral_pool)
    );
}

/// Reachability: a batch is a sequence, not a set. On a pool at its supply limit, from a key holding all its
/// 1 000 000 shares, `[Deposit, Withdraw]` of 500 000 each is refused and `[Withdraw, Deposit]` goes through. The
/// scene is laid out again between the two calls, so both start from one state.
#[rule]
pub fn a_batch_whose_two_orders_disagree_on_admission_is_reachable() {
    let e = Env::default();
    let key = ObligationKey::new(nondet_address(&e));

    let mut pool = literal_pool(&e, 1_000_000, 0, 0, 1_000_000);
    pool.config.health_config.supply_limit = 1_000_000;
    pool.config.fee_config.deposit_fee_bps = 0;
    pool.config.fee_config.withdraw_fee_bps = 0;

    // `Request` is not `Clone`, so each order builds its own pair.
    let deposit = |p: &soroban_sdk::Address| {
        Request::Deposit(StandardRequest { amount: 500_000, pool_address: p.clone() })
    };
    let withdraw = |p: &soroban_sdk::Address| {
        Request::Withdraw(StandardRequest { amount: 500_000, pool_address: p.clone() })
    };
    let address = pool.pool_address.clone();
    let held = || Some(supply_only_obligation(&e, &address, 1_000_000));

    lay_out_native_batch(&e, &key, &pool, held());
    let deposit_first =
        process_submit_requests_batch_of(&e, [deposit(&address), withdraw(&address)], &key, &None);

    lay_out_native_batch(&e, &key, &pool, held());
    let withdraw_first =
        process_submit_requests_batch_of(&e, [withdraw(&address), deposit(&address)], &key, &None);

    cvlr_satisfy!(deposit_first.is_err() && withdraw_first.is_ok());
}

/// Reachability: a batch carries two different supply-side kinds through on `seeded_supply_side_batch`, so
/// `a_batch_of_any_supply_side_kinds_never_lowers_the_share_rate` is not vacuous. The witness below also witnesses
/// it: each of its paths is one of this rule's at kinds 0 and 2.
#[rule]
pub fn a_batch_mixing_two_kinds_on_one_pool_is_reachable() {
    let e = Env::default();
    let (first, a) = nondet_kind_and_amount(SUPPLY_SIDE_KINDS);
    let (second, b) = nondet_kind_and_amount(SUPPLY_SIDE_KINDS);
    cvlr_assume!(first != second);

    cvlr_satisfy!(a_supply_side_pair_goes_through(&e, (first, a), (second, b)));
}

/// Reachability: a batch of a deposit of 1 000 and then 500 of added collateral goes through on one pool, from a
/// key holding 1 000 of its 1 000 000 shares: `a_batch_mixing_two_kinds_on_one_pool_is_reachable` at kinds 0 and 2.
/// Its clock and the two cells it clears are values that rule's ledger and initial storage may hold, so each of its
/// paths is one of that rule's.
#[rule]
pub fn a_batch_of_a_deposit_and_added_collateral_on_one_pool_is_reachable() {
    let e = Env::default();
    let key = ObligationKey::new(nondet_address(&e));
    let pool = batch_market_pool(&e, 1_000_000, 0, 0, 1_000_000);
    let held = supply_only_obligation(&e, &pool.pool_address, 1_000);
    lay_out_native_batch(&e, &key, &pool, Some(held));

    let requests = [
        supply_side_request(DEPOSIT, 1_000, &pool.pool_address),
        supply_side_request(ADD_COLLATERAL, 500, &pool.pool_address),
    ];

    cvlr_satisfy!(process_submit_requests_batch_of(&e, requests, &key, &None).is_ok());
}

/// Two supply-side requests on `seeded_supply_side_batch`'s pool, nothing reserved, admitted as a batch.
#[inline(always)]
fn a_supply_side_pair_goes_through(e: &Env, first: (u32, i128), second: (u32, i128)) -> bool {
    let (key, pool_address) = seeded_supply_side_batch(e);
    cvlr_assume!(storage::get_flash_reserved(e, &pool_address) == 0);

    let requests = [
        supply_side_request(first.0, first.1, &pool_address),
        supply_side_request(second.0, second.1, &pool_address),
    ];

    process_submit_requests_batch_of(e, requests, &key, &None).is_ok()
}

/// The clock of the native witnesses (`certora_witnesses.rs`): `TestMarketFixture::new`'s, past its three
/// pool timelocks.
const NATIVE_NOW: u64 = 1_591_228_800;

/// `nondet_pool` at a drawn address and these totals, no collateral or fee claim, its token at its own address
/// and accrued to `NATIVE_NOW`: written as literals, no field is a draw the prover pins through a decode.
fn literal_pool(e: &Env, available: i128, borrowed: i128, d_tokens: i128, j_tokens: i128) -> Pool {
    let pool_address = nondet_address(e);
    Pool {
        token_address: pool_address.clone(),
        pool_address,
        token_symbol: soroban_sdk::String::from_bytes(e, b"S"),
        token_decimals: 7,
        total_borrowed: borrowed,
        total_d_tokens: d_tokens,
        total_j_tokens: j_tokens,
        total_available: available,
        total_collateral: 0,
        name: soroban_sdk::String::from_bytes(e, b"N"),
        config: PoolConfig {
            status: PoolStatus { flags: POOL_STATUS_ALL_ENABLED },
            ..Default::default()
        },
        last_accrual_timestamp: NATIVE_NOW,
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

/// `seeded_batch_market`'s pool at these totals: no supply limit, no deposit or flash fee.
fn batch_market_pool(
    e: &Env,
    available: i128,
    borrowed: i128,
    d_tokens: i128,
    j_tokens: i128,
) -> Pool {
    let mut pool = literal_pool(e, available, borrowed, d_tokens, j_tokens);
    pool.config.health_config.supply_limit = 0;
    pool.config.fee_config.deposit_fee_bps = 0;
    pool.config.fee_config.flash_loan_fee_bps = 0;
    pool
}

/// `j_tokens` supply shares in one pool and nothing else: `seeded_supply_side_batch`'s position at no collateral.
fn supply_only_obligation(
    e: &Env,
    pool_address: &soroban_sdk::Address,
    j_tokens: i128,
) -> Obligation {
    let mut obligation = Obligation::new(e);
    obligation.deposits.set(
        pool_address.clone(),
        crate::obligation::DepositPosition {
            j_tokens,
            collateral: 0,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation.positions_count = 1;
    obligation
}

/// Writes every cell a batch on `pool` reads: `seeded_batch_market`'s market, the pool, `obligation` (or none)
/// under the key, nothing reserved, no farms contract, the clock at `NATIVE_NOW`. Laid out twice, it starts
/// two calls from one state.
fn lay_out_native_batch(e: &Env, key: &ObligationKey, pool: &Pool, obligation: Option<Obligation>) {
    cvlr_assume!(e.ledger().timestamp() == NATIVE_NOW);
    storage::set_market_status(e, &MarketStatus::Active);
    storage::set_max_positions(e, 10);
    storage::set_min_collateral_value_cents(e, 0);
    storage::clear_flash_reserved(e, &pool.pool_address);
    storage::clear_farms_contract(e);
    storage::set_pool(e, &pool.pool_address, pool);
    match obligation {
        Some(obligation) => obligation.set(e, key),
        None => storage::remove_obligation(e, key),
    }
}
