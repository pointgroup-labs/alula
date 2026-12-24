//! The flash-borrow batch rules of `batch_rules.rs` one step at a time on the steps builds: the opening flash
//! borrow (`process_batch_opening`, `process_batch_request`) and the request after it, as
//! `process_submit_requests_batch_of` runs them. Each step rule runs one step from the state the step before it
//! asserts, so with the settlement's facts (`modular_risk_rules.rs`) the steps chain into the batch rule they
//! decompose. All but `a_batch_opening_with_a_flash_borrow_holds_it_reserved_and_registered` and the refused
//! second flash borrow run on the modular build, whose share conversions keep their rounding. The share-rate
//! step takes its cross-multiplied claim from `a_deposit_at_its_floor_price_never_lowers_the_share_rate`,
//! proved below on host math.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Address, Env, I256, Map};

use crate::{
    certora_spec::{
        batch_rules::{
            ADD_COLLATERAL, REMOVE_COLLATERAL, WITHDRAW, nondet_amount, rate_not_lowered,
            seeded_batch_market, seeded_supply_side_batch, supply_side_request,
        },
        conversion_rules::{
            a_product_is_its_host_product, a_quotient_is_its_host_quotient, a_sum_is_its_host_sum,
        },
        processor_steps::{ISSUE_BOUND, issue_premise},
        steps::{count_writes, reset, writes},
    },
    error::MCError,
    obligation::ObligationKey,
    oracle::Prices,
    pool::Pool,
    processors::{process_batch_opening, process_batch_request},
    request::{Request, RequestTransfers, StandardRequest},
    storage::{self, MarketStatus},
};

fn flash(amount: i128, pool_address: &Address) -> Request {
    Request::FlashBorrow(StandardRequest { amount, pool_address: pool_address.clone() })
}

fn at_most_one_token(transfers: &Map<Address, i128>) -> bool {
    transfers.len() <= 1
}

/// The transfers a batch holds after its first request, a flash borrow, went through: the batch's own,
/// owing nothing, a flash borrow registered on its pool. The registered amount is not read: no later step
/// depends on it, as the settlement's facts hold for any amount.
fn holds_only_its_flash_borrow(
    transfers: &RequestTransfers,
    key: &ObligationKey,
    pool_address: &Address,
) -> bool {
    let registered = transfers.flash_borrow_request.as_ref().map(|r| r.pool_address.clone());
    transfers.user == key.user
        && transfers.referrer.is_none()
        && transfers.market_transfers.is_empty()
        && transfers.user_transfers.is_empty()
        && transfers.referrer_fee_transfers.is_empty()
        && registered == Some(pool_address.clone())
}

/// `seeded_batch_market`'s market settings still as it wrote them: active, ten positions at most, a zero floor.
fn seeded_settings_kept(e: &Env) -> bool {
    matches!(storage::get_market_status(e), MarketStatus::Active)
        && storage::get_max_positions(e) == 10
        && storage::get_min_collateral_value_cents(e) == 0
}

/// `reset`, and on the modular build every price read cache-first (no claim here compares two price reads) and
/// the accrual pass over the one seeded pool alone, asserted stamped with this ledger
/// (`modular_batch_rules::arm_cached_prices_and_one_fresh_pool`).
fn reset_armed() {
    reset();
    #[cfg(feature = "certora-modular")]
    crate::certora_spec::modular_batch_rules::arm_cached_prices_and_one_fresh_pool();
}

/// `reset_armed`, and on the modular build the deposit's guaranteed tokens `⌊j·(S + a) / (J + j)⌋` answered as on
/// the shares build (`BASIS`): `shares_convert_to_zero_when_there_are_none_and_are_refused_beyond_the_total`
/// proves that answer covers the conversion, and the deposit writes it only to the position's
/// `originally_deposited`, which no pool total reads, so a claim on the totals keeps every path.
fn reset_armed_with_a_free_deposit_basis() {
    reset_armed();
    #[cfg(feature = "certora-modular")]
    {
        use crate::certora_spec::{modular_batch_rules::ONE_FRESH_POOL, processor_steps};
        processor_steps::arm(ONE_FRESH_POOL | processor_steps::BASIS);
    }
}

/// `reset_armed`, and on the modular build the pool record walked in its first slot and the obligation record in
/// its first two (`POOL_ONE | OBLIGATION_TWO`), each write asserting its slot: a second pool or a third
/// obligation fails the rule, and on a path with neither the walks read what the four-slot walks read.
fn reset_armed_on_one_pool() {
    reset_armed();
    #[cfg(feature = "certora-modular")]
    {
        use crate::certora_spec::{
            modular_batch_rules::ONE_FRESH_POOL,
            processor_steps::{self, OBLIGATION_TWO, POOL_ONE},
        };
        processor_steps::arm(ONE_FRESH_POOL | POOL_ONE | OBLIGATION_TWO);
    }
}

/// The state `a_batch_opening_with_a_flash_borrow_holds_it_reserved_and_registered` asserts, laid out on
/// a seeded market: the flash's reservation with the pool's cash covering it, the batch's transfers registering
/// any amount on the pool, and an empty price cache. Returns the registered amount.
fn after_a_flash_borrow<'a>(
    e: &'a Env,
    key: &ObligationKey,
    flashed: i128,
    pool_address: &Address,
) -> (RequestTransfers<'a>, Prices, i128) {
    cvlr_assume!(Pool::try_get(e, pool_address).unwrap().total_available >= flashed);
    storage::set_flash_reserved(e, pool_address, flashed);
    let registered: i128 = nondet();
    let mut transfers = process_batch_opening(e, key, &None);
    transfers.flash_borrow_request =
        Some(StandardRequest { amount: registered, pool_address: pool_address.clone() });
    (transfers, Prices::new(e), registered)
}

/// **A batch whose opening flash borrow goes through holds it reserved at its amount and registered on its pool**,
/// owing nothing else, the pool's cash covering it and no pool, obligation or seeded setting written, on
/// `seeded_batch_market` with nothing reserved and an amount in `1..=i64::MAX`. The first step of
/// `a_batch_leaves_no_flash_reservation`, `a_batch_never_lowers_the_share_rate`,
/// `a_batch_that_flashes_alongside_any_kind_leaves_no_reservation` and
/// `no_request_after_a_flash_borrow_draws_on_the_reserved_principal`, whose seedings this one's contains.
#[rule]
pub fn a_batch_opening_with_a_flash_borrow_holds_it_reserved_and_registered() {
    reset();
    let e = Env::default();
    let (key, pool_address) = seeded_batch_market(&e);
    cvlr_assume!(storage::get_flash_reserved(&e, &pool_address) == 0);
    let flashed: i128 = nondet();
    cvlr_assume!(0 < flashed && flashed <= i64::MAX as i128);

    let mut transfers = process_batch_opening(&e, &key, &None);
    let mut prices = Prices::new(&e);
    count_writes();
    let outcome = process_batch_request(
        &e,
        flash(flashed, &pool_address),
        &key,
        &None,
        &mut transfers,
        &mut prices,
    );

    if outcome.is_ok() {
        cvlr_assert!(holds_only_its_flash_borrow(&transfers, &key, &pool_address));
        cvlr_assert!(prices.is_empty());
        cvlr_assert!(storage::get_flash_reserved(&e, &pool_address) == flashed);
        let (pool_writes, _, obligation_writes) = writes();
        cvlr_assert!(pool_writes == 0 && obligation_writes == 0);
        cvlr_assert!(seeded_settings_kept(&e));
        cvlr_assert!(Pool::try_get(&e, &pool_address).unwrap().total_available >= flashed);
    }
}

/// After a batch's flash borrow, a request on its pool keeps it reserved and registered, the pool's
/// cash covering it, and adds at most one token to each of the batch's transfer maps.
#[inline(always)]
fn after_a_flash_borrow_the_request_keeps_it(
    e: &Env,
    key: &ObligationKey,
    flashed: i128,
    pool_address: &Address,
    request: Request,
) {
    after_a_flash_borrow_the_request_keeps(e, key, flashed, pool_address, request, EVERY_CLAIM);
}

/// The reservation kept at its amount.
const RESERVED: u32 = 1;
/// The pool's cash covering the reservation.
const COVERED: u32 = 2;
/// The registered borrow kept, and at most one token in each transfer map.
const REGISTERED: u32 = 4;
const EVERY_CLAIM: u32 = RESERVED | COVERED | REGISTERED;

/// `after_a_flash_borrow_the_request_keeps_it` asserting the claims in `claims`.
#[inline(always)]
fn after_a_flash_borrow_the_request_keeps(
    e: &Env,
    key: &ObligationKey,
    flashed: i128,
    pool_address: &Address,
    request: Request,
    claims: u32,
) {
    let (mut transfers, mut prices, amount) = after_a_flash_borrow(e, key, flashed, pool_address);
    let registered = claims & REGISTERED != 0;

    if process_batch_request(e, request, key, &None, &mut transfers, &mut prices).is_ok() {
        if registered {
            let held =
                transfers.flash_borrow_request.as_ref().map(|r| (r.amount, r.pool_address.clone()));
            cvlr_assert!(held == Some((amount, pool_address.clone())));
        }
        if claims & RESERVED != 0 {
            cvlr_assert!(storage::get_flash_reserved(e, pool_address) == flashed);
        }
        if claims & COVERED != 0 {
            cvlr_assert!(Pool::try_get(e, pool_address).unwrap().total_available >= flashed);
        }
        if registered {
            cvlr_assert!(at_most_one_token(&transfers.market_transfers));
            cvlr_assert!(at_most_one_token(&transfers.user_transfers));
            cvlr_assert!(at_most_one_token(&transfers.referrer_fee_transfers));
        }
    }
}

/// **A deposit after a batch's flash borrow keeps the borrow reserved and registered**, on the seeding of
/// `a_batch_leaves_no_flash_reservation`, which contains those of
/// `a_batch_that_flashes_alongside_any_kind_leaves_no_reservation` and
/// `no_request_after_a_flash_borrow_draws_on_the_reserved_principal`.
#[rule]
pub fn a_deposit_after_a_flash_borrow_keeps_it_reserved_and_registered() {
    reset_armed();
    let e = Env::default();
    let (key, pool_address) = seeded_batch_market(&e);
    let (flashed, deposited): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 < flashed && flashed <= i64::MAX as i128);
    cvlr_assume!(0 < deposited && deposited <= i64::MAX as i128);
    let deposit =
        Request::Deposit(StandardRequest { amount: deposited, pool_address: pool_address.clone() });

    after_a_flash_borrow_the_request_keeps_it(&e, &key, flashed, &pool_address, deposit);
}

/// **A deposit after a batch's flash borrow never lowers the pool's share rate**, nor its share count, stated
/// as `a_batch_never_lowers_the_share_rate` states it, on its seeding: the step between that rule's opening flash
/// and its settlement. Assumes `a_deposit_at_its_floor_price_never_lowers_the_share_rate` at the totals it reads;
/// the deposit's guaranteed tokens are free (`reset_armed_with_a_free_deposit_basis`).
#[rule]
pub fn a_deposit_after_a_flash_borrow_never_lowers_the_share_rate() {
    reset_armed_with_a_free_deposit_basis();
    let e = Env::default();
    let (key, pool_address) = seeded_batch_market(&e);
    let before = Pool::try_get(&e, &pool_address).unwrap();
    let (supply_before, shares_before) = (before.total_supply().unwrap(), before.total_j_tokens);
    let (flashed, deposited): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 < flashed && flashed <= i64::MAX as i128);
    cvlr_assume!(0 < deposited && deposited <= i64::MAX as i128);
    let (mut transfers, mut prices, _) = after_a_flash_borrow(&e, &key, flashed, &pool_address);
    let deposit =
        Request::Deposit(StandardRequest { amount: deposited, pool_address: pool_address.clone() });

    if process_batch_request(&e, deposit, &key, &None, &mut transfers, &mut prices).is_ok() {
        let after = Pool::try_get(&e, &pool_address).unwrap();
        let (supply_after, shares_after) = (after.total_supply().unwrap(), after.total_j_tokens);
        cvlr_assume!(a_deposit_at_its_floor_price_keeps_the_rate(
            (supply_before, shares_before),
            (supply_after, shares_after),
            deposited
        ));
        cvlr_assert!(shares_after >= shares_before);
        cvlr_assert!(rate_not_lowered(
            (supply_before, shares_before),
            (supply_after, shares_after)
        ));
    }
}

fn signed_host(e: &Env, x: i128) -> I256 {
    I256::from_i128(e, x)
}

/// A `u128` as the non-negative host `I256` of its two words.
fn unsigned_host(e: &Env, x: u128) -> I256 {
    I256::from_parts(e, 0, 0, (x >> 64) as u64, x as u64)
}

/// `a·b` in `u128` as host math, for `a` within `i128`: where `checked_mul` answers, the product's `I256` is the
/// host product of theirs; where it overflows, the host product exceeds `u128::MAX`; the host product cannot trap.
/// `I256`, not `U256`: the prover's `obj_cmp` never equates a small `U256` with an object.
pub(crate) fn an_unsigned_product_is_its_host_product(e: &Env, a: u128, b: u128) -> bool {
    if a > i128::MAX as u128 {
        return true;
    }
    let host = unsigned_host(e, a).mul(&unsigned_host(e, b));
    match a.checked_mul(b) {
        Some(x) => unsigned_host(e, x) == host,
        None => host > unsigned_host(e, u128::MAX),
    }
}

/// **An unsigned product for a factor within `i128` is its host product, fitting or not**,
/// `an_unsigned_product_is_its_host_product` on any operands: one multiplication, as `rate_not_lowered`
/// cross-multiplies totals that are `i128`.
#[rule]
pub fn an_unsigned_product_for_a_factor_within_i128_is_its_host_product_fitting_or_not() {
    let e = Env::default();
    let (a, b): (u128, u128) = (nondet(), nondet());

    cvlr_assert!(an_unsigned_product_is_its_host_product(&e, a, b));
}

/// `⌊J·a / S⌋` for a positive `S`, as the modular build's deposit computes it (`shares::quotient`), not through the
/// crate's `fixed_div_floor`, whose sign test is a bitwise op the prover's integer encoding leaves loose.
fn the_floor_issue(shares: i128, amount: i128, supply: i128) -> Option<i128> {
    if supply <= 0 {
        return None;
    }
    Some(shares.checked_mul(amount)? / supply)
}

/// Whether a deposit of `amount` that issues the floor share count the pool's own conversion issues,
/// `⌊J·a / S⌋`, and leaves the totals at `S + a` and `J` plus that count, keeps `rate_not_lowered`, within the
/// share issue's premise.
pub(crate) fn a_deposit_at_its_floor_price_keeps_the_rate(
    before: (i128, i128),
    after: (i128, i128),
    amount: i128,
) -> bool {
    let (supply, shares) = before;
    if !issue_premise(amount, shares, supply) {
        return true;
    }
    let Some(issued) = the_floor_issue(shares, amount, supply) else {
        return true;
    };
    if supply.checked_add(amount) != Some(after.0) {
        return true;
    }
    if shares.checked_add(issued) != Some(after.1) {
        return true;
    }
    rate_not_lowered(before, after)
}

/// The arithmetic of `a_deposit_at_its_floor_price_keeps_the_rate` as host math: `J·a`, its quotient by `S` and
/// `S·J`, the sums `S + a` and `J + j`, the claim's two unsigned cross products, and their difference
/// `(S + a)·J − S·(J + j) = a·J − S·j`, which is `≥ 0` by the quotient's own bound.
fn assume_the_deposit_rate_links(e: &Env, before: (i128, i128), after: (i128, i128), amount: i128) {
    let (supply, shares) = before;
    cvlr_assume!(a_product_is_its_host_product(e, shares, amount));
    if let Some(paid) = shares.checked_mul(amount) {
        cvlr_assume!(a_quotient_is_its_host_quotient(e, paid, supply));
    }
    cvlr_assume!(a_product_is_its_host_product(e, supply, shares));
    cvlr_assume!(a_sum_is_its_host_sum(e, supply, amount));
    cvlr_assume!(a_sum_is_its_host_sum(e, shares, after.1.wrapping_sub(shares)));
    cvlr_assume!(an_unsigned_product_is_its_host_product(e, supply as u128, after.1 as u128));
    cvlr_assume!(an_unsigned_product_is_its_host_product(e, after.0 as u128, shares as u128));
    cvlr_assume!(a_deposits_cross_products_differ_by_its_increments(
        e,
        before,
        after,
        amount,
        after.1.wrapping_sub(shares)
    ));
}

/// `(S + a)·J − S·(J + j) = a·J − S·j` as host math for `S`, `J`, `a` in `0..=ISSUE_BOUND²` and `j ≥ 0`
/// wherever the totals after are `S + a` and `J + j` there: the ring step of
/// `a_deposit_at_its_floor_price_keeps_the_rate`, no host operation trapping. `j`'s sign is tested past the host
/// calls, and the totals after are compared as host math, as `checked_add` tests with bitwise ops.
pub(crate) fn a_deposits_cross_products_differ_by_its_increments(
    e: &Env,
    (supply, shares): (i128, i128),
    after: (i128, i128),
    amount: i128,
    issued: i128,
) -> bool {
    const BOUND: i128 = ISSUE_BOUND * ISSUE_BOUND;
    if !(0..=BOUND).contains(&supply) {
        return true;
    }
    if !(0..=BOUND).contains(&shares) {
        return true;
    }
    if !(0..=BOUND).contains(&amount) {
        return true;
    }
    let (s, j, a, n) = (
        signed_host(e, supply),
        signed_host(e, shares),
        signed_host(e, amount),
        signed_host(e, issued),
    );
    let (s1, j1) = (signed_host(e, after.0), signed_host(e, after.1));
    if s1 != s.add(&a) || j1 != j.add(&n) {
        return true;
    }
    if issued < 0 {
        return true;
    }
    s1.mul(&j).sub(&s.mul(&j1)) == a.mul(&j).sub(&s.mul(&n))
}

/// **A deposit's cross products differ by those of its increments**,
/// `a_deposits_cross_products_differ_by_its_increments` on any totals, amount and share count.
#[rule]
pub fn a_deposits_cross_products_differ_by_those_of_its_increments() {
    let e = Env::default();
    let (supply, shares, amount, issued): (i128, i128, i128, i128) =
        (nondet(), nondet(), nondet(), nondet());
    let after: (i128, i128) = (nondet(), nondet());

    cvlr_assert!(a_deposits_cross_products_differ_by_its_increments(
        &e,
        (supply, shares),
        after,
        amount,
        issued
    ));
}

/// **A deposit at its floor price never lowers the share rate**: `a_deposit_at_its_floor_price_keeps_the_rate` on
/// any totals, amount and totals after, the arithmetic
/// `a_deposit_after_a_flash_borrow_never_lowers_the_share_rate` assumes. Assumes `assume_the_deposit_rate_links`,
/// which `a_product_that_fits_is_its_host_product`, `a_quotient_that_is_defined_is_its_host_quotient`,
/// `a_sum_that_fits_is_its_host_sum`,
/// `an_unsigned_product_for_a_factor_within_i128_is_its_host_product_fitting_or_not` and
/// `a_deposits_cross_products_differ_by_those_of_its_increments` prove, and
/// `a_deposits_cross_products_are_ordered_within_a_word`, which
/// `a_deposits_cross_products_keep_their_order_within_a_word` proves.
#[rule]
pub fn a_deposit_at_its_floor_price_never_lowers_the_share_rate() {
    let e = Env::default();
    let (supply, shares, amount): (i128, i128, i128) = (nondet(), nondet(), nondet());
    let after: (i128, i128) = (nondet(), nondet());
    assume_the_deposit_rate_links(&e, (supply, shares), after, amount);
    cvlr_assume!(a_deposits_cross_products_are_ordered_within_a_word(
        &e,
        (supply, shares),
        after,
        amount
    ));

    cvlr_assert!(a_deposit_at_its_floor_price_keeps_the_rate((supply, shares), after, amount));
}

/// `S·(J + j) ≤ (S + a)·J ≤ u128::MAX` as host math on the cross products' own `u128` operands, on the paths of
/// `a_deposit_at_its_floor_price_keeps_the_rate` that reach its comparison: the claim's arithmetic without its
/// `u128` products. The premise bounds every operand, so no host product traps.
pub(crate) fn a_deposits_cross_products_are_ordered_within_a_word(
    e: &Env,
    (supply, shares): (i128, i128),
    after: (i128, i128),
    amount: i128,
) -> bool {
    if !issue_premise(amount, shares, supply) {
        return true;
    }
    let Some(issued) = the_floor_issue(shares, amount, supply) else {
        return true;
    };
    if supply.checked_add(amount) != Some(after.0) {
        return true;
    }
    if shares.checked_add(issued) != Some(after.1) {
        return true;
    }
    let right = unsigned_host(e, supply as u128).mul(&unsigned_host(e, after.1 as u128));
    let left = unsigned_host(e, after.0 as u128).mul(&unsigned_host(e, shares as u128));
    right <= left && left <= unsigned_host(e, u128::MAX)
}

/// **A deposit's cross products keep their order within a word**,
/// `a_deposits_cross_products_are_ordered_within_a_word` on any totals, amount and totals after, under the links
/// of `assume_the_deposit_rate_links`.
#[rule]
pub fn a_deposits_cross_products_keep_their_order_within_a_word() {
    let e = Env::default();
    let (supply, shares, amount): (i128, i128, i128) = (nondet(), nondet(), nondet());
    let after: (i128, i128) = (nondet(), nondet());
    assume_the_deposit_rate_links(&e, (supply, shares), after, amount);

    cvlr_assert!(a_deposits_cross_products_are_ordered_within_a_word(
        &e,
        (supply, shares),
        after,
        amount
    ));
}

/// `seeded_supply_side_batch` after its flash borrow, then a request of the given kind on the same pool, both
/// amounts up to 2^60.
#[inline(always)]
fn after_a_flash_borrow_a_supply_side_request_keeps_it(kind: u32) {
    after_a_flash_borrow_a_supply_side_request_keeps(kind, EVERY_CLAIM, false);
}

/// `after_a_flash_borrow_a_supply_side_request_keeps_it` asserting the claims in `claims`, its records walked as
/// `reset_armed_on_one_pool` walks them where `on_one_pool`.
#[inline(always)]
fn after_a_flash_borrow_a_supply_side_request_keeps(kind: u32, claims: u32, on_one_pool: bool) {
    if on_one_pool {
        reset_armed_on_one_pool();
    } else {
        reset_armed();
    }
    let e = Env::default();
    let (key, pool_address) = seeded_supply_side_batch(&e);
    let flashed = nondet_amount();
    let request = supply_side_request(kind, nondet_amount(), &pool_address);

    after_a_flash_borrow_the_request_keeps(&e, &key, flashed, &pool_address, request, claims);
}

/// **A withdrawal after a batch's flash borrow keeps the borrow reserved and registered**, on
/// `seeded_supply_side_batch` with both amounts up to 2^60.
#[rule]
pub fn a_withdrawal_after_a_flash_borrow_keeps_it_reserved_and_registered() {
    after_a_flash_borrow_a_supply_side_request_keeps_it(WITHDRAW);
}

/// **Adding collateral after a batch's flash borrow keeps the borrow reserved and registered**, seeded as the rule
/// above.
#[rule]
pub fn added_collateral_after_a_flash_borrow_keeps_it_reserved_and_registered() {
    after_a_flash_borrow_a_supply_side_request_keeps_it(ADD_COLLATERAL);
}

/// **Removing collateral after a batch's flash borrow keeps the borrow reserved and registered**, seeded as the
/// rules above. Decomposed into two rules on its one seeding and call, each asserting a share of its claims,
/// together all of them.
#[rule]
pub fn removed_collateral_after_a_flash_borrow_keeps_it_reserved_and_registered() {
    after_a_flash_borrow_a_supply_side_request_keeps_it(REMOVE_COLLATERAL);
}

/// **Removing collateral after a batch's flash borrow keeps the borrow reserved, the pool's cash covering it**:
/// Part 1 of 2 of `removed_collateral_after_a_flash_borrow_keeps_it_reserved_and_registered`.
/// Decomposed in turn into its two claims on its one seeding and call, their record walks limited and asserted.
#[rule]
pub fn removed_collateral_after_a_flash_borrow_keeps_it_reserved_and_the_cash_covering_it() {
    after_a_flash_borrow_a_supply_side_request_keeps(REMOVE_COLLATERAL, RESERVED | COVERED, false);
}

/// **Removing collateral after a batch's flash borrow keeps the borrow registered, each transfer map holding at
/// most one token**: Part 2 of 2.
#[rule]
pub fn removed_collateral_after_a_flash_borrow_keeps_it_registered_and_at_most_one_token_a_map() {
    after_a_flash_borrow_a_supply_side_request_keeps(REMOVE_COLLATERAL, REGISTERED, false);
}

/// **Removing collateral after a batch's flash borrow keeps the borrow reserved at its amount**: Part 1 of 2
/// of `removed_collateral_after_a_flash_borrow_keeps_it_reserved_and_the_cash_covering_it`. Its records walk one
/// pool slot and two obligation slots, each write asserting so (`reset_armed_on_one_pool`).
#[rule]
pub fn removed_collateral_after_a_flash_borrow_keeps_it_reserved_at_its_amount() {
    after_a_flash_borrow_a_supply_side_request_keeps(REMOVE_COLLATERAL, RESERVED, true);
}

/// **Removing collateral after a batch's flash borrow keeps the pool's cash covering the reservation**: Part 2
/// of 2, its records walked as in Part 1.
#[rule]
pub fn removed_collateral_after_a_flash_borrow_keeps_the_cash_covering_it() {
    after_a_flash_borrow_a_supply_side_request_keeps(REMOVE_COLLATERAL, COVERED, true);
}

/// Two pools seeded as in `a_batch_holds_at_most_one_flash_borrow`, the second unreserved and able to pay the
/// amount; each rule below seeds the first's state itself.
fn two_payable_pools(e: &Env) -> (ObligationKey, Address, Address, i128) {
    let (key, first) = seeded_batch_market(e);
    let (_, second) = seeded_batch_market(e);
    cvlr_assume!(first != second);
    cvlr_assume!(storage::get_flash_reserved(e, &second) == 0);
    let amount: i128 = nondet();
    let payable = |pool: &Address| Pool::try_get(e, pool).unwrap().payable_available(e).unwrap();
    cvlr_assume!(0 < amount && amount <= payable(&second));
    (key, first, second, amount)
}

/// The first flash borrow of a batch on a pool that can pay it, from `two_payable_pools`; asserts that it goes
/// through where `goes_through`, and where `holds_it` what a borrow that went through leaves.
#[inline(always)]
fn first_flash_borrow_on_a_pool_that_can_pay_it(goes_through: bool, holds_it: bool) {
    reset();
    let e = Env::default();
    let (key, first, second, amount) = two_payable_pools(&e);
    cvlr_assume!(storage::get_flash_reserved(&e, &first) == 0);
    let payable = Pool::try_get(&e, &first).unwrap().payable_available(&e).unwrap();
    cvlr_assume!(amount <= payable);

    let mut transfers = process_batch_opening(&e, &key, &None);
    let mut prices = Prices::new(&e);
    count_writes();
    let outcome =
        process_batch_request(&e, flash(amount, &first), &key, &None, &mut transfers, &mut prices);

    if goes_through {
        cvlr_assert!(outcome.is_ok());
    }
    if holds_it && outcome.is_ok() {
        cvlr_assert!(holds_only_its_flash_borrow(&transfers, &key, &first));
        cvlr_assert!(prices.is_empty());
        cvlr_assert!(storage::get_flash_reserved(&e, &first) == amount);
        cvlr_assert!(storage::get_flash_reserved(&e, &second) == 0);
        let (pool_writes, _, obligation_writes) = writes();
        cvlr_assert!(pool_writes == 0 && obligation_writes == 0);
        cvlr_assert!(seeded_settings_kept(&e));
        cvlr_assert!(Pool::try_get(&e, &first).unwrap().total_available >= amount);
    }
}

/// **A batch's first flash borrow on a pool that can pay it goes through**, from `two_payable_pools` with the
/// first unreserved, holding it reserved and registered, the other pool unreserved and no pool, obligation or seeded
/// setting written. The first step of `a_batch_holds_at_most_one_flash_borrow`. Decomposed into two rules on one
/// seeding and call: it goes through on every path, and on every path where it goes through it holds the rest.
#[rule]
pub fn a_batchs_first_flash_borrow_on_a_pool_that_can_pay_it_goes_through() {
    first_flash_borrow_on_a_pool_that_can_pay_it(true, true);
}

/// **A batch's first flash borrow on a pool that can pay it goes through**: Part 1 of 2 of
/// `a_batchs_first_flash_borrow_on_a_pool_that_can_pay_it_goes_through`.
#[rule]
pub fn a_batchs_first_flash_borrow_on_a_pool_that_can_pay_it_is_never_refused() {
    first_flash_borrow_on_a_pool_that_can_pay_it(true, false);
}

/// **Going through, a batch's first flash borrow holds it reserved and registered, the other pool unreserved and
/// no pool, obligation or seeded setting written**: Part 2 of 2.
#[rule]
pub fn a_batchs_first_flash_borrow_on_a_pool_that_can_pay_it_holds_it_reserved_and_registered() {
    first_flash_borrow_on_a_pool_that_can_pay_it(false, true);
}

/// **A second flash borrow in a batch is refused as already registered**, from the state the first one
/// leaves, on the other pool of `two_payable_pools`. The second step of `a_batch_holds_at_most_one_flash_borrow`.
#[rule]
pub fn a_batchs_second_flash_borrow_is_refused_as_already_registered() {
    reset();
    let e = Env::default();
    let (key, first, second, amount) = two_payable_pools(&e);
    let (mut transfers, mut prices, _) = after_a_flash_borrow(&e, &key, amount, &first);

    let outcome =
        process_batch_request(&e, flash(amount, &second), &key, &None, &mut transfers, &mut prices);

    cvlr_assert!(outcome == Err(MCError::FlashBorrowAlreadyRegistered));
}
