//! Cover rules on the `certora-modular` build: the step of `dust_cover_rules.rs`' three rules on their seeded borrower,
//! on the kept original (`issue_cover_borrow_unsummarized`) and also at any floor in parts; the processor running that
//! step once, over its armed summary; the criterion of `cover_insolvency_rules.rs` over what its callees answer and a
//! cover answering its refusal; and the facts these rules and `modular_cover.rs` rest on. A rule that computes a floor
//! arms the modeled decimals (`modular_cover::modeled_decimals`), so its floor is the processor's.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use insurance_fund_interface::InsuranceFundClient;
use soroban_sdk::{Address, Env, Error, Map, TryFromVal, Val, Vec};

use crate::{
    certora_spec::{
        dust_cover_rules::{is_dust, seeded_dust_borrower},
        external::{pin_price, plan_a_recorded_cover},
        modular_admin_rules::{any_entry, entry_at},
        modular_ceilings::reset_ceilings,
        modular_cover::{
            cover_steps, criterion_calls, criterion_seen, debt_valuations, reset_cover_steps,
            reset_criterion,
        },
        modular_liquidation::{
            CACHED_PRICES, CEILINGS, COVER_STEP, CRITERION, CRITERION_REFUSES, DEBT_WORTH,
            DECIMALS_ANY, DECIMALS_MODEL, FLOOR_DRAWN, NO_DEPOSITS, NOTED_REFUSALS_ONLY, arm,
            reset_valuations,
        },
        modular_risk::{handle, shape},
        processor_steps::{self, ACCRUE_FRESH, ACCRUE_ONE, ACCRUE_THREE, OBLIGATION_TWO},
        spec_helpers::{nondet_address, nondet_pool},
        steps::{any_stored_obligation, any_stored_pool, count_writes, reset, writes},
    },
    error::MCError,
    math_utils,
    obligation::{
        BorrowPosition, DepositPosition, Obligation, ObligationKey,
        compute_min_collateral_threshold_scaled,
    },
    oracle::{self, Prices},
    pool::Pool,
    processors::{issue_cover_borrow_unsummarized, process_issue_cover_bad_debt},
    storage,
};

fn arm_for_a_step() {
    reset();
    reset_valuations();
    arm(DEBT_WORTH | DECIMALS_MODEL);
}

/// What one run of the original step left: its outcome, the obligation, the removal list and the price map.
struct StepRun {
    outcome: Result<(), MCError>,
    obligation: Obligation,
    queued: Vec<Address>,
    prices: Prices,
}

/// The original step on the seeded borrower's one position, handed what `process_issue_cover_bad_debt` hands it
/// there: the obligation as stored, the stored fund, the processor's floor and an empty removal list
/// (`a_single_borrow_cover_keeps_exactly_what_its_one_step_left`); and, unchecked but read from the code, a price map
/// holding nothing or the feed's own validated answer for the debt's token.
fn run_step(e: &Env, key: &ObligationKey, pool: &Pool) -> StepRun {
    run_step_at(e, key, pool, || compute_min_collateral_threshold_scaled(e))
}

/// `run_step` at the floor `floor` answers, asked where `run_step` computes its own.
fn run_step_at(
    e: &Env,
    key: &ObligationKey,
    pool: &Pool,
    floor: impl FnOnce() -> Result<i128, MCError>,
) -> StepRun {
    run_step_on(e, key, pool, handed_prices(e, pool), floor)
}

/// The price map `run_step` hands the step: nothing, or the debt token's price as read: the feed's own answer, or any
/// positive price with `CACHED_PRICES` armed.
fn handed_prices(e: &Env, pool: &Pool) -> Prices {
    let mut prices = Prices::new(e);
    if nondet::<bool>() {
        let _ = oracle::get_asset_price(e, &mut prices, &pool.token_address);
    }
    prices
}

/// `run_step_at` handed the price map `prices`.
fn run_step_on(
    e: &Env,
    key: &ObligationKey,
    pool: &Pool,
    mut prices: Prices,
    floor: impl FnOnce() -> Result<i128, MCError>,
) -> StepRun {
    let mut obligation = Obligation::try_get(e, key).unwrap();
    let position = obligation.borrows.get(pool.pool_address.clone()).unwrap();
    let client = InsuranceFundClient::new(e, &storage::get_insurance_fund(e));
    let mut queued = Vec::new(e);
    let outcome = match floor() {
        Ok(floor) => issue_cover_borrow_unsummarized(
            e,
            key.clone(),
            &mut obligation,
            &client,
            &mut prices,
            floor,
            pool.pool_address.clone(),
            position,
            &mut queued,
        ),
        Err(code) => Err(code),
    };
    StepRun { outcome, obligation, queued, prices }
}

/// **The dust step of `a_dust_debt_is_written_off_with_no_coverage_and_no_lock`**: on its seeding and its
/// premise, a step that answers leaves the pool with no request counted, no lock, no coverage credited, and the
/// debt and its shares gone; it queues the position for removal and files no request.
#[rule]
pub fn a_dust_cover_step_writes_the_debt_off_with_no_coverage_and_no_lock() {
    arm_for_a_step();
    let e = Env::default();
    let (key, address, d_tokens, _) = seeded_dust_borrower(&e, true);
    let before = Pool::try_get(&e, &address).unwrap();
    let debt = before.compute_tokens_from_d_tokens_ceil(&e, d_tokens).unwrap();
    cvlr_assume!(is_dust(&e, &before, d_tokens));

    let run = run_step(&e, &key, &before);
    cvlr_assume!(run.outcome.is_ok());

    wrote_the_debt_off(&e, &run, &before, debt, d_tokens, address);
}

/// The dust step's assertions: no request counted, no lock, no coverage, the debt and its shares gone, the
/// position queued and no request filed.
fn wrote_the_debt_off(
    e: &Env,
    run: &StepRun,
    before: &Pool,
    debt: i128,
    d_tokens: i128,
    address: Address,
) {
    let after = Pool::try_get(e, &address).unwrap();
    cvlr_assert!(after.bad_debt_request_count == before.bad_debt_request_count);
    cvlr_assert!(after.bad_debt_lock_d == before.bad_debt_lock_d);
    cvlr_assert!(after.total_available == before.total_available);
    cvlr_assert!(after.total_borrowed == before.total_borrowed - debt);
    cvlr_assert!(after.total_d_tokens == before.total_d_tokens - d_tokens);
    cvlr_assert!(run.queued.len() == 1 && run.queued.get(0) == Some(address));
    cvlr_assert!(run.obligation.insurance_fund_requests_ids.is_empty());
}

/// **The fund step of `a_debt_the_floor_does_not_cover_goes_to_the_fund`**: on its seeding and its premise, the
/// fund recording the request, a step that answers counts one request, locks the pool until the deadline, leaves
/// the cash, debt and debt shares alone, queues no removal, and files exactly one request.
#[rule]
pub fn a_cover_step_the_floor_does_not_cover_files_a_claim_and_writes_nothing_off() {
    arm_for_a_step();
    let e = Env::default();
    let priced: bool = nondet();
    let (key, address, d_tokens, duration) = seeded_dust_borrower(&e, priced);
    let before = Pool::try_get(&e, &address).unwrap();
    cvlr_assume!(!is_dust(&e, &before, d_tokens));
    plan_a_recorded_cover(&e);

    let run = run_step(&e, &key, &before);
    cvlr_assume!(run.outcome.is_ok());

    filed_a_claim(&e, &run, &before, address, duration);
}

/// The fund step's assertions: one request counted, the pool locked until the deadline, the cash, debt and debt
/// shares unmoved, no removal queued and exactly one request filed.
fn filed_a_claim(e: &Env, run: &StepRun, before: &Pool, address: Address, duration: u64) {
    let after = Pool::try_get(e, &address).unwrap();
    cvlr_assert!(
        Some(after.bad_debt_request_count) == before.bad_debt_request_count.checked_add(1)
    );
    cvlr_assert!(Some(after.bad_debt_lock_d) == e.ledger().timestamp().checked_add(duration));
    cvlr_assert!(after.total_available == before.total_available);
    cvlr_assert!(after.total_borrowed == before.total_borrowed);
    cvlr_assert!(after.total_d_tokens == before.total_d_tokens);
    cvlr_assert!(run.queued.is_empty());
    cvlr_assert!(run.obligation.insurance_fund_requests_ids.len() == 1);
}

/// **The step of `a_cover_write_off_leaves_the_fee_claim_within_the_backing`**: on its seeding, whatever the floor
/// and the fund answer, a step that answers leaves the fee claim within the pool's backing and never raises it.
#[rule]
pub fn a_cover_step_leaves_the_fee_claim_within_the_backing() {
    arm_for_a_step();
    let e = Env::default();
    let priced: bool = nondet();
    let (key, address, _, _) = seeded_dust_borrower(&e, priced);
    let before = Pool::try_get(&e, &address).unwrap();

    let run = run_step(&e, &key, &before);
    cvlr_assume!(run.outcome.is_ok());

    kept_the_fee_claim_within_the_backing(&e, &before, address);
}

/// The fee-claim step's assertions: the claim within the pool's backing, and never raised.
fn kept_the_fee_claim_within_the_backing(e: &Env, before: &Pool, address: Address) {
    let after = Pool::try_get(e, &address).unwrap();
    cvlr_assert!(matches!(after.total_available.checked_add(after.total_borrowed),
            Some(backing) if after.take_rate_fees_sum <= backing));
    cvlr_assert!(after.take_rate_fees_sum <= before.take_rate_fees_sum);
}

/// `dust_cover_rules::is_dust` at a floor the rule draws, read through `prices`: a positive floor and a debt valued
/// at no more than it through the calls the step makes, the debt's tokens assumed to answer.
fn is_dust_at(e: &Env, prices: &mut Prices, pool: &Pool, d_tokens: i128, floor: i128) -> bool {
    let debt = pool.compute_tokens_from_d_tokens_ceil(e, d_tokens).unwrap();
    let value =
        oracle::get_asset_value_ceil(e, prices, debt, &pool.token_address, pool.token_decimals);

    floor > 0 && matches!(value, Ok(value) if value <= floor)
}

/// The step parts' arms: the step rules' plus the ceiling valuation remembered per price, amount and
/// scale (`CEILINGS`, backed by `a_ceiling_valuation_answers_alike_for_one_price_amount_and_scale`), so the
/// dust test the rule states and the step's own read one answer; on the pinned feed, every price read from the
/// cache and any feed answer past a miss (`CACHED_PRICES`), the pin unread.
fn arm_for_a_step_part(priced: bool) {
    reset();
    reset_valuations();
    arm(DEBT_WORTH | DECIMALS_MODEL | CEILINGS | if priced { CACHED_PRICES } else { 0 });
    reset_ceilings();
}

/// The step at `floor` on the runs whose dust test answers `dust`, the test read through the step's own map: before
/// the step when it holds, after it when it fails. An answered read stays cached and a refused one caches nothing, so
/// test and step read one price, or the step read none and files its claim.
fn tested_step(
    e: &Env,
    key: &ObligationKey,
    pool: &Pool,
    d_tokens: i128,
    floor: i128,
    dust: bool,
) -> StepRun {
    if dust {
        let mut prices = handed_prices(e, pool);
        cvlr_assume!(is_dust_at(e, &mut prices, pool, d_tokens, floor));
        run_step_on(e, key, pool, prices, || Ok(floor))
    } else {
        let mut run = run_step_at(e, key, pool, || Ok(floor));
        cvlr_assume!(!is_dust_at(e, &mut run.prices, pool, d_tokens, floor));
        run
    }
}

/// **`a_dust_cover_step_writes_the_debt_off_with_no_coverage_and_no_lock` at any floor**: on its seeding and
/// its premise at a floor the rule draws, the step handed that floor, when it answers, writes the debt off as the
/// rule asserts. The rule is its instance at the floor `run_step` computes.
#[rule]
pub fn a_dust_cover_step_at_any_floor_writes_the_debt_off_with_no_coverage_and_no_lock() {
    arm_for_a_step_part(true);
    let e = Env::default();
    let (key, address, d_tokens, _) = seeded_dust_borrower(&e, true);
    let before = Pool::try_get(&e, &address).unwrap();
    let debt = before.compute_tokens_from_d_tokens_ceil(&e, d_tokens).unwrap();
    let floor: i128 = nondet();

    let run = tested_step(&e, &key, &before, d_tokens, floor, true);
    cvlr_assume!(run.outcome.is_ok());

    wrote_the_debt_off(&e, &run, &before, debt, d_tokens, address);
}

/// `a_cover_step_the_floor_does_not_cover_files_a_claim_and_writes_nothing_off` at one seeding and any floor.
fn claim_step_at_any_floor(priced: bool) {
    arm_for_a_step_part(priced);
    let e = Env::default();
    let (key, address, d_tokens, duration) = seeded_dust_borrower(&e, priced);
    let before = Pool::try_get(&e, &address).unwrap();
    let floor: i128 = nondet();
    plan_a_recorded_cover(&e);

    let run = tested_step(&e, &key, &before, d_tokens, floor, false);
    cvlr_assume!(run.outcome.is_ok());

    filed_a_claim(&e, &run, &before, address, duration);
}

/// **A priced debt the floor does not cover gets a claim filed and nothing written off**, by a step that answers with
/// the fund recording the request: Part 1 of 2 of
/// `a_cover_step_the_floor_does_not_cover_files_a_claim_and_writes_nothing_off`, on its priced seeding at any floor.
#[rule]
pub fn a_priced_cover_step_the_floor_does_not_cover_files_a_claim_and_writes_nothing_off() {
    claim_step_at_any_floor(true);
}

/// **A debt the feed will not price gets a claim filed and nothing written off**, by a step that answers with the fund
/// recording the request: Part 2 of 2: on its silent seeding at any floor.
#[rule]
pub fn an_unpriceable_cover_step_files_a_claim_and_writes_nothing_off() {
    claim_step_at_any_floor(false);
}

/// `a_cover_step_leaves_the_fee_claim_within_the_backing` at one seeding and any floor, its runs limited to
/// a dust test that answers `dust`, or all of them for `None`.
fn fee_claim_step_at_any_floor(priced: bool, dust: Option<bool>) {
    arm_for_a_step_part(priced);
    let e = Env::default();
    let (key, address, d_tokens, _) = seeded_dust_borrower(&e, priced);
    let before = Pool::try_get(&e, &address).unwrap();
    let floor: i128 = nondet();

    let run = match dust {
        Some(dust) => tested_step(&e, &key, &before, d_tokens, floor, dust),
        None => run_step_at(&e, &key, &before, || Ok(floor)),
    };
    cvlr_assume!(run.outcome.is_ok());

    kept_the_fee_claim_within_the_backing(&e, &before, address);
}

/// **A dust step that answers leaves the fee claim within the backing**: Part 1 of 3 of
/// `a_cover_step_leaves_the_fee_claim_within_the_backing`, on its priced seeding, the debt dust at a floor drawn.
#[rule]
pub fn a_dust_cover_step_leaves_the_fee_claim_within_the_backing() {
    fee_claim_step_at_any_floor(true, Some(true));
}

/// **A priced cover step that answers, its debt no dust, leaves the fee claim within the backing**: Part 2 of 3: on
/// its priced seeding, the debt not dust at a floor drawn.
#[rule]
pub fn a_priced_cover_step_above_its_floor_leaves_the_fee_claim_within_the_backing() {
    fee_claim_step_at_any_floor(true, Some(false));
}

/// **An unpriceable cover step that answers leaves the fee claim within the backing**: Part 3 of 3: on its silent
/// seeding at any floor.
#[rule]
pub fn an_unpriceable_cover_step_leaves_the_fee_claim_within_the_backing() {
    fee_claim_step_at_any_floor(false, None);
}

/// **A pinned price reads alike through an empty map and one holding the feed's answer**, and stays cached: the fact
/// behind the step rules' dust test, which `is_dust` reads through a fresh map and the step through the one
/// `handed_prices` hands, on the original read at a positive pinned price.
#[rule]
pub fn a_pinned_price_reads_alike_through_an_empty_or_answered_map() {
    reset();
    let e = Env::default();
    let token = nondet_address(&e);
    let price: i128 = nondet();
    cvlr_assume!(price > 0);
    pin_price(&e, &token, price);
    let mut prices = Prices::new(&e);
    if nondet::<bool>() {
        let _ = oracle::get_asset_price_unsummarized(&e, &mut prices, &token);
    }

    cvlr_assert!(oracle::get_asset_price_unsummarized(&e, &mut prices, &token) == Ok(price));
    cvlr_assert!(prices.get(token) == Some(price));
}

/// The pool fields the step reads.
fn same_for_the_step(read: &Pool, seeded: &Pool) -> bool {
    read.pool_address == seeded.pool_address
        && read.token_address == seeded.token_address
        && read.token_decimals == seeded.token_decimals
        && read.total_borrowed == seeded.total_borrowed
        && read.total_d_tokens == seeded.total_d_tokens
        && read.total_available == seeded.total_available
        && read.take_rate_fees_sum == seeded.take_rate_fees_sum
        && read.bad_debt_request_count == seeded.bad_debt_request_count
        && read.bad_debt_lock_d == seeded.bad_debt_lock_d
}

/// The pool fields the three originals assert.
fn same_as_written(after: &Pool, wrote: &Pool) -> bool {
    after.bad_debt_request_count == wrote.bad_debt_request_count
        && after.bad_debt_lock_d == wrote.bad_debt_lock_d
        && after.total_available == wrote.total_available
        && after.total_borrowed == wrote.total_borrowed
        && after.total_d_tokens == wrote.total_d_tokens
        && after.take_rate_fees_sum == wrote.take_rate_fees_sum
}

/// **On the seeded borrower, a cover that succeeds runs its one step once, on the inputs `run_step` hands it but the
/// price map, and keeps what the step left**: the pool fields the three originals assert (`same_as_written`), and the
/// obligation gone exactly when the step queued the position and left no request, else holding the step's request map
/// and, unless queued, the position's shares. Priced or not, the fund's answer planned or not.
#[rule]
pub fn a_single_borrow_cover_keeps_exactly_what_its_one_step_left() {
    single_borrow_cover(nondet(), None);
}

/// The single-borrow rule's body on one seeding, `priced` or not, its runs limited to a step that closes the
/// obligation (queues the position and leaves no request) exactly when `closes` says, or all of them for
/// `None`.
fn single_borrow_cover(priced: bool, closes: Option<bool>) {
    reset();
    reset_valuations();
    arm(COVER_STEP | DECIMALS_MODEL | DEBT_WORTH | CACHED_PRICES | NO_DEPOSITS | FLOOR_DRAWN);
    // The seeded borrower's one pool, stamped with this ledger: the accrual pass visits it alone, asserted so.
    processor_steps::arm(ACCRUE_ONE | ACCRUE_FRESH);
    reset_cover_steps();
    let e = Env::default();
    let (key, address, d_tokens, duration) = seeded_dust_borrower(&e, priced);
    if nondet::<bool>() {
        plan_a_recorded_cover(&e);
    }
    let before = Pool::try_get(&e, &address).unwrap();
    let floor = compute_min_collateral_threshold_scaled(&e);
    let fund = storage::get_insurance_fund(&e);

    cvlr_assume!(process_issue_cover_bad_debt(&e, key.clone()).is_ok());

    let step = cover_steps();
    if let Some(closes) = closes {
        cvlr_assume!((step.queued && step.requests_empty) == closes);
    }
    cvlr_assert!(step.count == 1);
    cvlr_assert!(step.pool_address == Some(address.clone()));
    cvlr_assert!(step.d_tokens == d_tokens);
    cvlr_assert!(floor == Ok(step.floor));
    cvlr_assert!(step.fund == Some(fund));
    cvlr_assert!(step.lock_duration == duration);
    cvlr_assert!(step.no_request);
    cvlr_assert!(step.read.is_some_and(|read| same_for_the_step(&read, &before)));

    let after = Pool::try_get(&e, &address).unwrap();
    cvlr_assert!(step.wrote.is_some_and(|wrote| same_as_written(&after, &wrote)));
    match Obligation::try_get(&e, &key) {
        Err(_) => cvlr_assert!(step.queued && step.requests_empty),
        Ok(obligation) => {
            cvlr_assert!(!(step.queued && step.requests_empty));
            cvlr_assert!(handle(&e, &obligation.insurance_fund_requests_ids) == step.requests);
            let kept = obligation.borrows.get(address).map(|position| position.d_tokens);
            cvlr_assert!(kept == if step.queued { None } else { Some(d_tokens) });
        }
    }
}

/// **A priced single-borrow cover whose step closes the obligation keeps what the step left**, when it succeeds:
/// Part 1 of 4 of `a_single_borrow_cover_keeps_exactly_what_its_one_step_left`.
#[rule]
pub fn a_priced_single_borrow_cover_closing_the_obligation_keeps_what_its_step_left() {
    single_borrow_cover(true, Some(true));
}

/// **A priced single-borrow cover whose step keeps the obligation keeps what the step left**, when it succeeds:
/// Part 2 of 4.
#[rule]
pub fn a_priced_single_borrow_cover_keeping_the_obligation_keeps_what_its_step_left() {
    single_borrow_cover(true, Some(false));
}

/// **An unpriceable single-borrow cover whose step closes the obligation keeps what the step left**, when it succeeds:
/// Part 3 of 4.
#[rule]
pub fn an_unpriceable_single_borrow_cover_closing_the_obligation_keeps_what_its_step_left() {
    single_borrow_cover(false, Some(true));
}

/// **An unpriceable single-borrow cover whose step keeps the obligation keeps what the step left**, when it succeeds:
/// Part 4 of 4.
#[rule]
pub fn an_unpriceable_single_borrow_cover_keeping_the_obligation_keeps_what_its_step_left() {
    single_borrow_cover(false, Some(false));
}

fn any_prices(e: &Env) -> Prices {
    let handle: u64 = nondet();
    Map::try_from_val(e, &Val::from_payload((handle << 8) | 76)).ok().unwrap()
}

/// **The fact `modular_cover::issue_cover_borrow` grants**: the original step, on any obligation, prices, floor and
/// position, handed an empty removal list, writes no obligation and leaves the obligation's positions and count alone;
/// when it answers, it has written exactly one pool, its own, and queued nothing or its own position.
#[rule]
pub fn a_cover_step_writes_only_its_own_pool_and_its_request_map() {
    reset();
    let e = Env::default();
    let mut obligation = any_stored_obligation(&e);
    let held = shape(&e, &obligation);
    let address = nondet_address(&e);
    let position = BorrowPosition { d_tokens: nondet(), originally_borrowed: nondet() };
    let client = InsuranceFundClient::new(&e, &nondet_address(&e));
    let mut prices = any_prices(&e);
    let mut queued: Vec<Address> = Vec::new(&e);
    count_writes();

    let outcome = issue_cover_borrow_unsummarized(
        &e,
        ObligationKey::new(nondet_address(&e)),
        &mut obligation,
        &client,
        &mut prices,
        nondet(),
        address.clone(),
        position,
        &mut queued,
    );

    let (pool_writes, written, obligation_writes) = writes();
    let left = shape(&e, &obligation);
    cvlr_assert!(obligation_writes == 0);
    cvlr_assert!(left.borrows == held.borrows && left.deposits == held.deposits);
    cvlr_assert!(left.positions_count == held.positions_count);
    if outcome.is_ok() {
        cvlr_assert!(pool_writes == 1 && written == Some(address.clone()));
        cvlr_assert!(queued.is_empty() || (queued.len() == 1 && queued.get(0) == Some(address)));
    }
}

/// **With no deposits the collateral criterion answers its floor read, writes no pool and no obligation and leaves
/// the price map**: the fact `modular_cover::require_no_liquidatable_collateral` grants under `NO_DEPOSITS`, on the
/// original, at the modeled decimals the single-borrow cover arms.
#[rule]
pub fn with_no_deposits_the_collateral_criterion_answers_its_floor_read() {
    reset();
    arm(DECIMALS_MODEL);
    let e = Env::default();
    let obligation = any_stored_obligation(&e);
    cvlr_assume!(obligation.deposits.is_empty());
    let mut prices = any_prices(&e);
    let read = handle(&e, &prices);
    count_writes();

    let outcome =
        obligation.require_no_liquidatable_collateral_exists_unsummarized(&e, &mut prices);

    cvlr_assert!(outcome == compute_min_collateral_threshold_scaled(&e).map(|_| ()));
    cvlr_assert!(handle(&e, &prices) == read);
    let (pool_writes, _, obligation_writes) = writes();
    cvlr_assert!(pool_writes == 0 && obligation_writes == 0);
}

/// **With no deposits the insolvency criterion admits and writes no pool and no obligation**: the fact
/// `modular_cover::require_insolvent` grants under `NO_DEPOSITS`, on the original.
#[rule]
pub fn with_no_deposits_the_insolvency_criterion_passes() {
    reset();
    let e = Env::default();
    let obligation = any_stored_obligation(&e);
    cvlr_assume!(obligation.deposits.is_empty());
    let mut prices = any_prices(&e);
    count_writes();

    cvlr_assert!(obligation.require_insolvent_unsummarized(&e, &mut prices).is_ok());
    let (pool_writes, _, obligation_writes) = writes();
    cvlr_assert!(pool_writes == 0 && obligation_writes == 0);
}

/// **With no deposits the insolvency criterion is its one debt valuation**: the original values the debt exactly
/// once, of its own borrows through the map it is handed, and leaves that map as it was, so the `NO_DEPOSITS`
/// summary's one `compute_debt_value` call is the original's; and it admits, as the summary answers. On this build the
/// valuation (`steps::debt_value`) leaves the map alone, so a map moved after it is the criterion's own write.
#[rule]
pub fn with_no_deposits_the_insolvency_criterion_is_its_one_debt_valuation() {
    reset();
    arm(CRITERION);
    reset_criterion();
    let e = Env::default();
    let obligation = any_stored_obligation(&e);
    cvlr_assume!(obligation.deposits.is_empty());
    let mut prices = any_prices(&e);
    let (map, borrows) = (handle(&e, &prices), handle(&e, &obligation.borrows));

    let outcome = obligation.require_insolvent_unsummarized(&e, &mut prices);

    cvlr_assert!(debt_valuations() == (1, map, borrows));
    cvlr_assert!(handle(&e, &prices) == map);
    cvlr_assert!(outcome.is_ok());
}

/// **On an obligation holding at most one deposit, the cover's two criteria write no pool and no obligation**
/// (`modular_cover::criteria_free`'s fact), on the originals in the processor's order, their per-pool terms free, at
/// the modeled decimals; and the insolvency criterion admits a debt it cannot value.
#[rule]
pub fn the_cover_criteria_write_no_pool_and_no_obligation() {
    reset();
    reset_valuations();
    arm(DECIMALS_MODEL | CRITERION);
    reset_criterion();
    let e = Env::default();
    let obligation = any_stored_obligation(&e);
    cvlr_assume!(obligation.deposits.len() <= 1);
    let mut prices = any_prices(&e);
    count_writes();

    let _ = obligation.require_no_liquidatable_collateral_exists_unsummarized(&e, &mut prices);
    let insolvency = obligation.require_insolvent_unsummarized(&e, &mut prices);

    let (pool_writes, _, obligation_writes) = writes();
    cvlr_assert!(pool_writes == 0 && obligation_writes == 0);
    if matches!(criterion_seen().debt, Some(Err(_))) {
        cvlr_assert!(insolvency.is_ok());
    }
}

/// **The criterion's per-pool term writes nothing**: no pool, no obligation and no market entry (one `any_entry` draws
/// per run), on the original over any stored pool, position, scale and price map, backing
/// `modular_cover::criterion_term`.
#[rule]
pub fn the_criterion_term_writes_nothing() {
    reset();
    let e = Env::default();
    let pool = any_stored_pool(&e);
    let position = DepositPosition {
        j_tokens: nondet(),
        collateral: nondet(),
        originally_deposited: nondet(),
        last_scarcity_withdraw_ts: nondet(),
    };
    let entry = any_entry(&e);
    let held = entry_at(&e, &entry);
    count_writes();

    let _ = Obligation::collateral_term(&e, &mut any_prices(&e), &pool, &position, nondet());

    cvlr_assert!(writes() == (0, None, 0));
    cvlr_assert!(entry_at(&e, &entry) == held);
}

/// **The floor answers alike when asked again after a pool write, and refuses only by overflow**, on the original at
/// the modeled decimals, at most 38, with the cents written back as first read, backing
/// `modular_cover::min_collateral_threshold`.
#[rule]
pub fn the_floor_answers_alike_for_one_cents_and_decimals_and_refuses_only_by_overflow() {
    reset();
    arm(DECIMALS_MODEL);
    let e = Env::default();
    let first = crate::obligation::compute_min_collateral_threshold_scaled_unsummarized(&e);
    let pool = nondet_pool(&e);
    storage::set_pool(&e, &pool.pool_address, &pool);
    storage::set_min_collateral_value_cents(&e, storage::get_min_collateral_value_cents(&e));

    cvlr_assert!(
        crate::obligation::compute_min_collateral_threshold_scaled_unsummarized(&e) == first
    );
    cvlr_assert!(first.is_ok() || first == Err(MCError::OverOrUnderflow));
}

/// **The floor refuses with `OracleDecimalsUnsupported` exactly when the oracle answers more than 38 decimals**, on the
/// original at any one decimals answer (`DECIMALS_ANY`), backing `modular_cover::min_collateral_threshold`.
#[rule]
pub fn the_floor_refuses_exactly_past_38_oracle_decimals() {
    reset();
    arm(DECIMALS_ANY);
    let e = Env::default();
    let decimals = oracle::get_oracle_price_decimals(&e);

    let floor = crate::obligation::compute_min_collateral_threshold_scaled_unsummarized(&e);

    cvlr_assert!((floor == Err(MCError::OracleDecimalsUnsupported)) == (decimals > 38));
}

/// **The floor is a function of the stored cents and the oracle's decimals alone**: on the original at any one
/// decimals answer (`DECIMALS_ANY`) and any stored cents, it answers from those two reads `OracleDecimalsUnsupported`
/// past 38 decimals, else `cents · 10^decimals / 100` or an overflow where the product does not fit. Equal reads thus
/// answer alike whatever was written between, as `modular_cover::min_collateral_threshold` grants.
#[rule]
pub fn the_floor_is_a_function_of_its_cents_and_decimals_alone() {
    reset();
    arm(DECIMALS_ANY);
    let e = Env::default();
    let cents = storage::get_min_collateral_value_cents(&e);
    let decimals = oracle::get_oracle_price_decimals(&e);
    // Operand order matches the floor's: the prover's `__muloti4` is positional, so a commuted product is a new term.
    let expected = if decimals > 38 {
        Err(MCError::OracleDecimalsUnsupported)
    } else {
        cents
            .checked_mul(math_utils::pow10(decimals))
            .and_then(|scaled| scaled.checked_div(100))
            .ok_or(MCError::OverOrUnderflow)
    };

    let floor = crate::obligation::compute_min_collateral_threshold_scaled_unsummarized(&e);

    cvlr_assert!(floor == expected);
}

/// A `nondet_pool` stored and stamped with this ledger, whose collateral is seizable exactly when `seizable`: a
/// positive close LTV, or zero, which `Pool::require_collateral_is_seizable` refuses.
fn criterion_pool(e: &Env, seizable: bool) -> Pool {
    let mut pool = nondet_pool(e);
    pool.last_accrual_timestamp = e.ledger().timestamp();
    let close_ltv_bps: i128 = nondet();
    cvlr_assume!(if seizable { close_ltv_bps > 0 } else { close_ltv_bps == 0 });
    pool.config.health_config.close_ltv_bps = close_ltv_bps;
    storage::set_pool(e, &pool.pool_address, &pool);
    pool
}

/// `a_cover_is_refused_while_the_seizable_collateral_covers_the_debt`'s shape: a deposit in a seizable pool, one
/// in a pool no close LTV backs, and a borrow, in three distinct `criterion_pool`s; every share and collateral
/// amount any.
fn criterion_obligation(e: &Env) -> (Obligation, Address, Address) {
    let (seizable, unseizable, debt_pool) =
        (criterion_pool(e, true), criterion_pool(e, false), criterion_pool(e, true));
    cvlr_assume!(seizable.pool_address != unseizable.pool_address);
    cvlr_assume!(seizable.pool_address != debt_pool.pool_address);
    cvlr_assume!(unseizable.pool_address != debt_pool.pool_address);

    let mut obligation = Obligation::new(e);
    obligation.deposits.set(
        seizable.pool_address.clone(),
        DepositPosition { j_tokens: nondet(), collateral: nondet(), ..Default::default() },
    );
    obligation.deposits.set(
        unseizable.pool_address.clone(),
        DepositPosition { j_tokens: nondet(), collateral: nondet(), ..Default::default() },
    );
    obligation.borrows.set(
        debt_pool.pool_address.clone(),
        BorrowPosition { d_tokens: nondet(), ..Default::default() },
    );
    obligation.positions_count = 3;
    (obligation, seizable.pool_address, unseizable.pool_address)
}

/// **The cover criterion refuses with `BadDebtCoverageCriterionIsNotMet` exactly while its seizable term covers its
/// debt**, and writes no pool and no obligation, on `criterion_obligation` and whatever its callees answer: a valued
/// debt and term give that code exactly when the term is positive and at least the debt, an unvalued debt admits, a
/// term's refusal is the criterion's, and the unseizable pool's term is never asked.
#[rule]
pub fn the_cover_criterion_refuses_exactly_while_its_seizable_terms_cover_its_debt() {
    reset();
    arm(CRITERION | CACHED_PRICES);
    reset_criterion();
    let e = Env::default();
    let (obligation, seizable, unseizable) = criterion_obligation(&e);
    count_writes();

    let outcome = obligation.require_insolvent(&e, &mut Prices::new(&e));

    let (pool_writes, _, obligation_writes) = writes();
    cvlr_assert!(pool_writes == 0 && obligation_writes == 0);
    let seen = criterion_seen();
    cvlr_assert!(seen.term_for(&unseizable).is_none());
    cvlr_assert!(seen.debt.is_some());
    match seen.debt {
        Some(Err(_)) => cvlr_assert!(outcome == Ok(())),
        Some(Ok(debt)) => match seen.term_for(&seizable) {
            Some(Ok(term)) => cvlr_assert!(
                (outcome == Err(MCError::BadDebtCoverageCriterionIsNotMet))
                    == (term > 0 && term >= debt)
            ),
            Some(Err(code)) => cvlr_assert!(outcome.as_ref().err().map(Error::from) == Some(code)),
            None => cvlr_assert!(false),
        },
        None => {}
    }
}

/// **A cover answers its criterion's refusal after one call, with no obligation written**, on `criterion_obligation`
/// with minimum collateral cents in `0..=i64::MAX`, wherever it reaches `require_insolvent` and the armed criterion
/// refuses with a code standing for any of the original's (`NOTED_REFUSALS_ONLY` ends its other runs there). The floor
/// is drawn (`FLOOR_DRAWN`); the accrual's visit to the three stamped pools and two obligation slots is asserted.
#[rule]
pub fn a_cover_answers_its_criterions_refusal_before_any_write_of_its_own() {
    reset();
    reset_valuations();
    arm(CRITERION_REFUSES | NOTED_REFUSALS_ONLY | DECIMALS_MODEL | CACHED_PRICES | FLOOR_DRAWN);
    processor_steps::arm(ACCRUE_THREE | ACCRUE_FRESH | OBLIGATION_TWO);
    reset_criterion();
    let e = Env::default();
    let cents: i128 = nondet();
    cvlr_assume!(cents >= 0 && cents <= i64::MAX as i128);
    storage::set_min_collateral_value_cents(&e, cents);
    let (obligation, _, _) = criterion_obligation(&e);
    let key = ObligationKey::new(nondet_address(&e));
    obligation.set(&e, &key);
    count_writes();

    let outcome = process_issue_cover_bad_debt(&e, key);

    let (calls, code, obligation_writes_before) = criterion_calls();
    cvlr_assume!(code.is_some());
    cvlr_assert!(calls == 1);
    cvlr_assert!(obligation_writes_before == 0);
    cvlr_assert!(writes().2 == 0);
    cvlr_assert!(outcome.as_ref().err().map(Error::from) == code);
}
