//! Farm wiring: `refresh_farm_stakes` is permissionless, the setters are not. A farm id is an incentive pointer,
//! not an accounting entry, so no rule here sees a total move. The cross-contract `set_stake_delegated` is
//! modeled as a nondeterministic refusal (`external::stake_push_refused`), so the rules hold whatever it answers.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::{Address, BytesN, Env, vec};

use crate::{
    certora_spec::auth_model::is_auth,
    contract::{Market as _, MarketContract},
    farms::{self, FarmKind},
    obligation::{BorrowPosition, DepositPosition, Obligation, ObligationKey},
    pool::Pool,
    spec_helpers::{nondet_address, nondet_pool},
    storage,
};

fn farm_id(e: &Env, tag: u8) -> BytesN<32> {
    BytesN::from_array(e, &[tag; 32])
}

/// The admin the market stores. The setter rules assume it signed, since they test what the setters write; the
/// `only_the_admin_*` rules assert it.
fn seeded_admin(e: &Env) -> Address {
    let admin = nondet_address(e);
    storage::set_admin(e, &admin);
    storage::set_is_owned(e, nondet());
    admin
}

/// A pool whose two farm fields are each independently present or absent, so "leaves the other standing" is not
/// a statement about `None`.
fn seeded_pool(e: &Env) -> Address {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.last_accrual_timestamp = e.ledger().timestamp();
    if nondet() {
        pool.farm_supply = Some(farm_id(e, 3));
    }
    if nondet() {
        pool.farm_debt = Some(farm_id(e, 4));
    }
    storage::set_pool(e, &pool.pool_address, &pool);
    pool.pool_address
}

/// A market wired to a farms contract, with one pool carrying both farms and one obligation holding
/// a supply and a debt position in it. Returns the pool and the obligation's user.
fn seeded_position(e: &Env) -> (Address, Address) {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.last_accrual_timestamp = e.ledger().timestamp();
    pool.farm_supply = Some(farm_id(e, 1));
    pool.farm_debt = Some(farm_id(e, 2));
    storage::set_pool(e, &pool.pool_address, &pool);
    storage::set_farms_contract(e, &nondet_address(e));

    let user = nondet_address(e);
    let mut obligation = Obligation::new(e);
    obligation.deposits.set(
        pool.pool_address.clone(),
        DepositPosition {
            j_tokens: nondet(),
            collateral: nondet(),
            originally_deposited: nondet(),
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation.borrows.set(
        pool.pool_address.clone(),
        BorrowPosition { d_tokens: nondet(), originally_borrowed: nondet() },
    );
    obligation.positions_count = 2;
    storage::set_obligation(e, &ObligationKey::new(user.clone()), &obligation);

    (pool.pool_address, user)
}

/// `set_pool_supply_farm` and `set_pool_debt_farm` each write their own farm field and leave the other standing.
#[rule]
pub fn each_farm_setter_writes_only_its_own_field() {
    let e = Env::default();
    let admin = seeded_admin(&e);
    cvlr_assume!(is_auth(&admin));
    let (pool_address, one, two) = (seeded_pool(&e), farm_id(&e, 1), farm_id(&e, 2));

    let before = Pool::try_get(&e, &pool_address).unwrap();
    cvlr_assume!(
        MarketContract::set_pool_supply_farm(e.clone(), pool_address.clone(), one.clone()).is_ok()
    );

    let mid = Pool::try_get(&e, &pool_address).unwrap();
    cvlr_assert!(mid.farm_supply == Some(one));
    cvlr_assert!(mid.farm_debt == before.farm_debt);

    cvlr_assume!(
        MarketContract::set_pool_debt_farm(e.clone(), pool_address.clone(), two.clone()).is_ok()
    );

    let after = Pool::try_get(&e, &pool_address).unwrap();
    cvlr_assert!(after.farm_debt == Some(two));
    cvlr_assert!(after.farm_supply == mid.farm_supply);
}

/// Clearing a pool's farms, at least one of them set, clears both and leaves the pool's seven totals, status bits,
/// stamp, bad-debt lock and request count as they were.
#[rule]
pub fn clearing_a_pools_farms_clears_both_and_touches_nothing_else() {
    let e = Env::default();
    let admin = seeded_admin(&e);
    cvlr_assume!(is_auth(&admin));
    let pool_address = seeded_pool(&e);

    let before = Pool::try_get(&e, &pool_address).unwrap();
    cvlr_assume!(before.farm_supply.is_some() || before.farm_debt.is_some());
    cvlr_assume!(MarketContract::clear_pool_farms(e.clone(), pool_address.clone()).is_ok());

    let after = Pool::try_get(&e, &pool_address).unwrap();
    cvlr_assert!(after.farm_supply.is_none() && after.farm_debt.is_none());
    cvlr_assert!(after.total_j_tokens == before.total_j_tokens);
    cvlr_assert!(after.total_d_tokens == before.total_d_tokens);
    cvlr_assert!(after.total_available == before.total_available);
    cvlr_assert!(after.total_borrowed == before.total_borrowed);
    cvlr_assert!(after.total_collateral == before.total_collateral);
    cvlr_assert!(after.operation_fees_sum == before.operation_fees_sum);
    cvlr_assert!(after.take_rate_fees_sum == before.take_rate_fees_sum);
    cvlr_assert!(after.config.status.flags == before.config.status.flags);
    cvlr_assert!(after.last_accrual_timestamp == before.last_accrual_timestamp);
    cvlr_assert!(after.bad_debt_lock_d == before.bad_debt_lock_d);
    cvlr_assert!(after.bad_debt_request_count == before.bad_debt_request_count);
}

/// A pool's supply farm can be wired before the market has any farms contract, and the id sticks, so `get_pool`
/// is not evidence of a live incentive.
#[rule]
pub fn a_pool_farm_can_be_wired_before_the_market_has_a_farms_contract() {
    let e = Env::default();
    let admin = seeded_admin(&e);
    cvlr_assume!(is_auth(&admin));
    let (pool_address, one) = (seeded_pool(&e), farm_id(&e, 1));
    cvlr_assume!(storage::get_farms_contract(&e).is_none());

    cvlr_assert!(
        MarketContract::set_pool_supply_farm(e.clone(), pool_address.clone(), one.clone()).is_ok()
    );
    cvlr_assert!(Pool::try_get(&e, &pool_address).unwrap().farm_supply == Some(one));
}

/// **A refresh naming an absent obligation and no pool succeeds and creates no obligation, wired or not**:
/// `refresh_farm_stakes` reads the obligation as empty, so a removed position can still be synced.
#[rule]
pub fn refreshing_an_absent_obligation_succeeds_and_creates_none() {
    let e = Env::default();
    let key = ObligationKey::new(nondet_address(&e));
    // The prover's initial storage is arbitrary, so the absent obligation and pointer have to be said.
    cvlr_assume!(Obligation::try_get(&e, &key).is_err());
    if nondet() {
        storage::set_farms_contract(&e, &nondet_address(&e));
    } else {
        cvlr_assume!(storage::get_farms_contract(&e).is_none());
    }

    // No pool listed: one would only add its decode; the push itself is the next rule's.
    let outcome = MarketContract::refresh_farm_stakes(e.clone(), key.clone(), vec![&e]);

    cvlr_assert!(outcome.is_ok());
    cvlr_assert!(Obligation::try_get(&e, &key).is_err());
}

/// **A farm push answers `Ok` and leaves the market wired whatever the farm answers, so a refusing farm cannot
/// trap a user's funds**: every money path that pushes a stake does so through `try_refresh_pool_farm`, the cover
/// through the `refresh_pool_farm_stake` it wraps, each with `?`. Both kinds run on one path, the debt push first.
#[rule]
pub fn a_refusing_farm_cannot_trap_a_users_funds() {
    let e = Env::default();
    let farms_contract = nondet_address(&e);
    storage::set_farms_contract(&e, &farms_contract);
    // Held in memory, as the money paths hand them over: no pool or obligation decode.
    let mut pool = nondet_pool(&e);
    pool.farm_supply = Some(farm_id(&e, 1));
    pool.farm_debt = Some(farm_id(&e, 2));
    let mut obligation = Obligation::new(&e);
    obligation.deposits.set(
        pool.pool_address.clone(),
        DepositPosition {
            j_tokens: nondet(),
            collateral: nondet(),
            originally_deposited: nondet(),
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation.borrows.set(
        pool.pool_address.clone(),
        BorrowPosition { d_tokens: nondet(), originally_borrowed: nondet() },
    );
    let key = ObligationKey::new(nondet_address(&e));

    let debt = farms::try_refresh_pool_farm(&e, &obligation, &key, &pool, FarmKind::Debt);
    let supply = farms::try_refresh_pool_farm(&e, &obligation, &key, &pool, FarmKind::Supply);

    cvlr_assert!(
        debt.is_ok() && supply.is_ok() && storage::get_farms_contract(&e) == Some(farms_contract)
    );
}

/// Reachability: the debt push answers `Ok` for a borrower with a cover request open on the pool, a request whose
/// key its bad-debt scan decodes and matches to the pool.
#[rule]
pub fn a_debt_farm_push_under_a_bad_debt_request_is_reachable() {
    let e = Env::default();
    storage::set_farms_contract(&e, &nondet_address(&e));
    let mut pool = nondet_pool(&e);
    pool.farm_debt = Some(farm_id(&e, 2));
    let mut obligation = Obligation::new(&e);
    obligation.borrows.set(
        pool.pool_address.clone(),
        BorrowPosition { d_tokens: nondet(), originally_borrowed: nondet() },
    );
    obligation.insurance_fund_requests_ids.set((pool.pool_address.clone(), nondet()), nondet());
    let key = ObligationKey::new(nondet_address(&e));

    cvlr_satisfy!(
        farms::try_refresh_pool_farm(&e, &obligation, &key, &pool, FarmKind::Debt).is_ok()
    );
}

/// **Only the admin can set a pool's supply farm.** The market pushes every lender's share balance to it, and a
/// lender never signs for that push.
#[rule]
pub fn only_the_admin_can_set_a_pools_supply_farm() {
    let e = Env::default();
    let admin = seeded_admin(&e);
    let pool_address = seeded_pool(&e);

    let _ = MarketContract::set_pool_supply_farm(e.clone(), pool_address, farm_id(&e, 1));

    cvlr_assert!(is_auth(&admin));
}

/// **Only the admin can set a pool's debt farm.** Same push, keyed on the borrower's debt shares.
#[rule]
pub fn only_the_admin_can_set_a_pools_debt_farm() {
    let e = Env::default();
    let admin = seeded_admin(&e);
    let pool_address = seeded_pool(&e);

    let _ = MarketContract::set_pool_debt_farm(e.clone(), pool_address, farm_id(&e, 2));

    cvlr_assert!(is_auth(&admin));
}

/// **Only the admin can clear a pool's farms**, which stops the market pushing its users' stakes; those already
/// pushed stay on the farm.
#[rule]
pub fn only_the_admin_can_clear_a_pools_farms() {
    let e = Env::default();
    let admin = seeded_admin(&e);
    let pool_address = seeded_pool(&e);

    let _ = MarketContract::clear_pool_farms(e.clone(), pool_address);

    cvlr_assert!(is_auth(&admin));
}

/// **Only the admin can unpoint the market from its farms contract**, the market-wide kill switch for the
/// integration.
#[rule]
pub fn only_the_admin_can_unpoint_the_market_from_its_farms_contract() {
    let e = Env::default();
    let admin = seeded_admin(&e);
    storage::set_farms_contract(&e, &nondet_address(&e));

    let _ = MarketContract::clear_farms_contract(e.clone());

    cvlr_assert!(is_auth(&admin));
}

/// A stranger's successful refresh of `seeded_position`'s pool leaves its share counts, cash, debt and collateral as
/// they were: it is the one farm entry point anyone may call on anyone's position.
#[rule]
pub fn a_permissionless_refresh_moves_no_pool_total() {
    let e = Env::default();
    let (pool_address, user) = seeded_position(&e);

    let before = Pool::try_get(&e, &pool_address).unwrap();
    cvlr_assume!(
        MarketContract::refresh_farm_stakes(
            e.clone(),
            ObligationKey::new(user),
            vec![&e, pool_address.clone()],
        )
        .is_ok()
    );

    let after = Pool::try_get(&e, &pool_address).unwrap();
    cvlr_assert!(after.total_j_tokens == before.total_j_tokens);
    cvlr_assert!(after.total_d_tokens == before.total_d_tokens);
    cvlr_assert!(after.total_available == before.total_available);
    cvlr_assert!(after.total_borrowed == before.total_borrowed);
    cvlr_assert!(after.total_collateral == before.total_collateral);
}

/// A stranger's successful refresh of `seeded_position`'s pool leaves the obligation's positive supply and debt share
/// balances, and its position count, as they were; the stake it pushes is read from those balances.
#[rule]
pub fn a_permissionless_refresh_moves_no_share_balance() {
    let e = Env::default();
    let (pool_address, user) = seeded_position(&e);
    let key = ObligationKey::new(user.clone());

    let before = Obligation::try_get(&e, &key).unwrap();
    let j_before = before.deposits.get(pool_address.clone()).unwrap().j_tokens;
    let d_before = before.borrows.get(pool_address.clone()).unwrap().d_tokens;
    cvlr_assume!(j_before > 0 && d_before > 0);

    cvlr_assume!(
        MarketContract::refresh_farm_stakes(
            e.clone(),
            ObligationKey::new(user),
            vec![&e, pool_address.clone()],
        )
        .is_ok()
    );

    let after = Obligation::try_get(&e, &key).unwrap();
    cvlr_assert!(after.deposits.get(pool_address.clone()).unwrap().j_tokens == j_before);
    cvlr_assert!(after.borrows.get(pool_address).unwrap().d_tokens == d_before);
    cvlr_assert!(after.positions_count == before.positions_count);
}

/// `seeded_position` with every pool total and position balance pinned to the native witness's small numbers.
fn seeded_small_position(e: &Env) -> (Address, Address) {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.last_accrual_timestamp = e.ledger().timestamp();
    (pool.total_borrowed, pool.total_d_tokens, pool.total_j_tokens) = (5, 5, 10);
    (pool.total_available, pool.total_collateral) = (5, 0);
    (pool.operation_fees_sum, pool.take_rate_fees_sum) = (0, 0);
    pool.farm_supply = Some(farm_id(e, 1));
    pool.farm_debt = Some(farm_id(e, 2));
    storage::set_pool(e, &pool.pool_address, &pool);
    storage::set_farms_contract(e, &nondet_address(e));

    let user = nondet_address(e);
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

    (pool.pool_address, user)
}

/// Reachability: a refresh that pushes to both wired farms of a position of 10 supply and 5 debt shares succeeds.
/// That position is one `seeded_position` draws, so the two rules above are not vacuous.
#[rule]
pub fn a_permissionless_refresh_that_reaches_a_farm_is_reachable() {
    let e = Env::default();
    let (pool_address, user) = seeded_small_position(&e);

    cvlr_satisfy!(
        MarketContract::refresh_farm_stakes(
            e.clone(),
            ObligationKey::new(user),
            vec![&e, pool_address.clone()],
        )
        .is_ok()
    );
}

/// **The farms pointer reads back exactly what the admin wrote, and clearing it empties it.**
#[rule]
pub fn the_farms_pointer_reads_back_what_was_written() {
    let e = Env::default();
    let wanted = nondet_address(&e);

    storage::set_admin(&e, &nondet_address(&e));
    storage::set_is_owned(&e, nondet());
    let _ = MarketContract::set_farms_contract(e.clone(), wanted.clone());
    cvlr_assert!(MarketContract::get_farms_contract(e.clone()) == Some(wanted));

    let _ = MarketContract::clear_farms_contract(e.clone());
    cvlr_assert!(MarketContract::get_farms_contract(e.clone()).is_none());
}

/// **Reading the farms pointer moves none of a pool's cash, debt, share or collateral totals.** The getter is one
/// storage read; the rule guards against it growing a write.
#[rule]
pub fn reading_the_farms_pointer_moves_no_pool_total() {
    let e = Env::default();
    let mut pool = nondet_pool(&e);
    pool.token_address = pool.pool_address.clone();
    storage::set_pool(&e, &pool.pool_address, &pool);

    let before = Pool::try_get(&e, &pool.pool_address).unwrap();
    let _ = MarketContract::get_farms_contract(e.clone());
    let after = Pool::try_get(&e, &pool.pool_address).unwrap();

    cvlr_assert!(after.total_available == before.total_available);
    cvlr_assert!(after.total_borrowed == before.total_borrowed);
    cvlr_assert!(after.total_j_tokens == before.total_j_tokens);
    cvlr_assert!(after.total_d_tokens == before.total_d_tokens);
    cvlr_assert!(after.total_collateral == before.total_collateral);
}
