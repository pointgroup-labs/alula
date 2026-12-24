//! Native twins of the farms rules (`farm_rules.rs`) and their written-pool forms (`written_pool_rules.rs`),
//! plus three native checks of documented behavior that no rule states, against farms mocks that record or refuse
//! every `set_stake_delegated` push. Auth results read as in `certora_props_auth.rs`; a twin asserting a refresh's
//! `Ok(Ok(()))` with nobody authorized also aborts an admin-gated sibling, which shows the host was enforcing.
#![cfg(test)]

use farms::Delegatee;
use market::{
    error::MCError,
    farms::{self as market_farms, FarmKind},
    obligation::ObligationKey,
    pool::Pool,
};
use soroban_sdk::{
    Address, BytesN, ConversionError, Env, InvokeError, Symbol, Vec as SorobanVec, contract,
    contractimpl, contracttype, symbol_short, testutils::Address as _,
};

use crate::{DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture};

const LOG: Symbol = symbol_short!("LOG");

/// What a generated client reports for a unit-returning call: the inner `Err` is the entry point's
/// own refusal, the outer one a host error such as the `Auth` trap `require_auth` raises.
type TryUnit = Result<Result<(), ConversionError>, Result<MCError, InvokeError>>;
const ABORT: TryUnit = Err(Err(InvokeError::Abort));

#[contracttype]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StakeCall {
    pub owner: Address,
    pub seed: Option<BytesN<32>>,
    pub farm_id: BytesN<32>,
    pub stake: i128,
}

/// A farms contract that accepts every push and remembers it.
#[contract]
pub struct RecordingFarm;

#[contractimpl]
impl RecordingFarm {
    pub fn set_stake_delegated(e: Env, delegatee: Delegatee, farm_id: BytesN<32>, new_stake: i128) {
        let mut log: SorobanVec<StakeCall> =
            e.storage().instance().get(&LOG).unwrap_or(SorobanVec::new(&e));
        log.push_back(StakeCall {
            owner: delegatee.owner,
            seed: delegatee.seed,
            farm_id,
            stake: new_stake,
        });
        e.storage().instance().set(&LOG, &log);
    }
}

/// A farms contract that refuses every push, standing in for an unknown farm id, a frozen farm, or a
/// market that is not the farm's delegate authority.
#[contract]
pub struct RefusingFarm;

#[contractimpl]
impl RefusingFarm {
    pub fn set_stake_delegated(
        _e: Env,
        _delegatee: Delegatee,
        _farm_id: BytesN<32>,
        _new_stake: i128,
    ) {
        panic!("this farm refuses every delegated push");
    }
}

fn pushes(e: &Env, farm: &Address) -> SorobanVec<StakeCall> {
    e.as_contract(farm, || e.storage().instance().get(&LOG).unwrap_or(SorobanVec::new(e)))
}

fn forget_pushes(e: &Env, farm: &Address) {
    e.as_contract(farm, || e.storage().instance().remove(&LOG));
}

fn farm_id(e: &Env, tag: u8) -> BytesN<32> {
    BytesN::from_array(e, &[tag; 32])
}

/// The addresses the last top-level invocation required authorization from.
fn required_auths(e: &Env) -> Vec<Address> {
    e.auths().into_iter().map(|(address, _)| address).collect()
}

fn authorize_nobody(e: &Env) {
    e.mock_auths(&[]);
}

fn authorize_everyone(e: &Env) {
    e.mock_all_auths_allowing_non_root_auth();
}

/// A recording farm wired up after one user already holds a gold supply position and a usdc debt, so
/// nothing has been pushed for those positions yet.
fn wired_fixture<'a>() -> (TestMarketFixture<'a>, Address) {
    let f = TestMarketFixture::new();
    let farm = f.e.register(RecordingFarm, ());

    let user = ObligationKey::new(f.users[0].clone());
    let lender = ObligationKey::new(f.users[1].clone());
    f.contract_client.deposit(&user, &f.gold_pool_address, &(4 * DEFAULT_DEPOSIT_AMOUNT), &None);
    f.contract_client.deposit(&lender, &f.usdc_pool_address, &(4 * DEFAULT_DEPOSIT_AMOUNT), &None);
    f.contract_client.borrow(&user, &f.usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);

    f.contract_client.set_farms_contract(&farm);
    f.contract_client.set_pool_supply_farm(&f.gold_pool_address, &farm_id(&f.e, 1));
    f.contract_client.set_pool_debt_farm(&f.usdc_pool_address, &farm_id(&f.e, 2));
    (f, farm)
}

/// The wired user's position pools.
fn wired_pools(f: &TestMarketFixture) -> SorobanVec<Address> {
    soroban_sdk::vec![&f.e, f.gold_pool_address.clone(), f.usdc_pool_address.clone()]
}

/// **Each setter writes its own field and leaves the other standing.**
#[test]
fn prop_each_farm_setter_writes_only_its_own_field() {
    let f = TestMarketFixture::new();
    let pool = &f.usdc_pool_address;
    let (supply, debt) = (farm_id(&f.e, 1), farm_id(&f.e, 2));

    f.contract_client.set_pool_debt_farm(pool, &debt);
    let mid = f.contract_client.get_pool(pool);
    assert_eq!(mid.farm_debt, Some(debt.clone()), "the debt setter did not write the debt farm");
    assert_eq!(mid.farm_supply, None, "the debt setter stood in for the supply setter");

    f.contract_client.set_pool_supply_farm(pool, &supply);
    let after = f.contract_client.get_pool(pool);
    assert_eq!(after.farm_supply, Some(supply), "the supply setter did not write the supply farm");
    assert_eq!(after.farm_debt, Some(debt), "the supply setter overwrote the debt farm");
}

/// **Clearing a pool's farms clears both and moves nothing else.**
#[test]
fn prop_clearing_a_pools_farms_clears_both_and_touches_nothing_else() {
    let (f, _) = wired_fixture();
    let pool = &f.usdc_pool_address;
    f.contract_client.set_pool_supply_farm(pool, &farm_id(&f.e, 1));

    let before = f.contract_client.get_pool(pool);
    assert!(
        before.farm_supply.is_some() && before.farm_debt.is_some(),
        "no farm was set, so the clear proves nothing"
    );

    f.contract_client.clear_pool_farms(pool);
    let after = f.contract_client.get_pool(pool);
    assert_eq!(after.farm_supply, None, "the supply farm survived the clear");
    assert_eq!(after.farm_debt, None, "the debt farm survived the clear");
    assert_eq!(
        Pool {
            farm_supply: before.farm_supply.clone(),
            farm_debt: before.farm_debt.clone(),
            ..after
        },
        before,
        "the clear moved a pool field other than the two farm ids"
    );
}

/// **A pool farm can be wired before the market has any farms contract.** The id sticks and a deposit
/// still succeeds with no contract to push to, so `get_pool` is no evidence of a live incentive.
#[test]
fn prop_a_pool_farm_can_be_wired_before_the_market_has_a_farms_contract() {
    let f = TestMarketFixture::new();
    assert_eq!(f.contract_client.get_farms_contract(), None, "the market was already wired up");

    f.contract_client.set_pool_supply_farm(&f.gold_pool_address, &farm_id(&f.e, 1));
    assert_eq!(
        f.contract_client.get_pool(&f.gold_pool_address).farm_supply,
        Some(farm_id(&f.e, 1)),
        "the farm id did not stick without a farms contract"
    );

    let user = ObligationKey::new(f.users[0].clone());
    f.contract_client.deposit(&user, &f.gold_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
}

/// **A refresh naming an absent obligation succeeds and creates none, wired or not.** Wired, it pushes
/// a zero stake to the listed pool's supply farm, so a removed position can still be synced.
#[test]
fn prop_refreshing_an_absent_obligation_succeeds_and_creates_none() {
    let f = TestMarketFixture::new();
    let nobody = ObligationKey::new(Address::generate(&f.e));
    let pools = soroban_sdk::vec![&f.e, f.gold_pool_address.clone()];
    assert!(
        f.contract_client.try_get_user_obligation(&nobody).is_err(),
        "the user already had an obligation, so the absent case proves nothing"
    );

    assert_eq!(
        f.contract_client.try_refresh_farm_stakes(&nobody, &pools),
        Ok(Ok(())),
        "an unwired market refused a refresh naming no obligation"
    );

    let farm = f.e.register(RecordingFarm, ());
    f.contract_client.set_farms_contract(&farm);
    f.contract_client.set_pool_supply_farm(&f.gold_pool_address, &farm_id(&f.e, 1));
    assert_eq!(
        f.contract_client.try_refresh_farm_stakes(&nobody, &pools),
        Ok(Ok(())),
        "a wired market refused a refresh naming no obligation"
    );
    assert_eq!(
        pushes(&f.e, &farm),
        soroban_sdk::vec![
            &f.e,
            StakeCall {
                owner: nobody.user.clone(),
                seed: None,
                farm_id: farm_id(&f.e, 1),
                stake: 0
            }
        ],
        "the absent obligation did not push a zero stake"
    );
    assert!(f.contract_client.try_get_user_obligation(&nobody).is_err(), "the refresh created one");
}

/// **Only the admin can set a pool's supply farm.**
#[test]
fn prop_only_the_admin_can_set_a_pools_supply_farm() {
    let f = TestMarketFixture::new();
    let pool = &f.gold_pool_address;

    authorize_nobody(&f.e);
    assert_eq!(
        f.contract_client.try_set_pool_supply_farm(pool, &farm_id(&f.e, 9)),
        ABORT,
        "an unauthorized caller was not refused by the auth gate"
    );
    assert_eq!(
        f.contract_client.get_pool(pool).farm_supply,
        None,
        "the refused call still wired the pool to a farm"
    );

    authorize_everyone(&f.e);
    f.contract_client.set_pool_supply_farm(pool, &farm_id(&f.e, 1));
    assert!(
        required_auths(&f.e).contains(&f.contract_admin),
        "setting a supply farm did not require the stored admin's authorization"
    );
    assert_eq!(f.contract_client.get_pool(pool).farm_supply, Some(farm_id(&f.e, 1)));
}

/// **Only the admin can set a pool's debt farm.**
#[test]
fn prop_only_the_admin_can_set_a_pools_debt_farm() {
    let f = TestMarketFixture::new();
    let pool = &f.usdc_pool_address;

    authorize_nobody(&f.e);
    assert_eq!(
        f.contract_client.try_set_pool_debt_farm(pool, &farm_id(&f.e, 9)),
        ABORT,
        "an unauthorized caller was not refused by the auth gate"
    );
    assert_eq!(
        f.contract_client.get_pool(pool).farm_debt,
        None,
        "the refused call still wired the pool to a farm"
    );

    authorize_everyone(&f.e);
    f.contract_client.set_pool_debt_farm(pool, &farm_id(&f.e, 2));
    assert!(
        required_auths(&f.e).contains(&f.contract_admin),
        "setting a debt farm did not require the stored admin's authorization"
    );
    assert_eq!(f.contract_client.get_pool(pool).farm_debt, Some(farm_id(&f.e, 2)));
}

/// **Only the admin can clear a pool's farms.**
#[test]
fn prop_only_the_admin_can_clear_a_pools_farms() {
    let f = TestMarketFixture::new();
    let pool = &f.usdc_pool_address;
    f.contract_client.set_pool_debt_farm(pool, &farm_id(&f.e, 2));

    authorize_nobody(&f.e);
    assert_eq!(
        f.contract_client.try_clear_pool_farms(pool),
        ABORT,
        "an unauthorized caller was not refused by the auth gate"
    );
    assert_eq!(
        f.contract_client.get_pool(pool).farm_debt,
        Some(farm_id(&f.e, 2)),
        "the refused call still cleared the pool's farms"
    );

    authorize_everyone(&f.e);
    f.contract_client.clear_pool_farms(pool);
    assert!(
        required_auths(&f.e).contains(&f.contract_admin),
        "clearing a pool's farms did not require the stored admin's authorization"
    );
    assert_eq!(f.contract_client.get_pool(pool).farm_debt, None);
}

/// **Only the admin can unpoint the market from its farms contract.**
#[test]
fn prop_only_the_admin_can_unpoint_the_market_from_its_farms_contract() {
    let (f, farm) = wired_fixture();

    authorize_nobody(&f.e);
    assert_eq!(
        f.contract_client.try_clear_farms_contract(),
        ABORT,
        "an unauthorized caller was not refused by the auth gate"
    );
    assert_eq!(
        f.contract_client.get_farms_contract(),
        Some(farm),
        "the refused call still unpointed the market"
    );

    authorize_everyone(&f.e);
    f.contract_client.clear_farms_contract();
    assert!(
        required_auths(&f.e).contains(&f.contract_admin),
        "unpointing the market did not require the stored admin's authorization"
    );
    assert_eq!(f.contract_client.get_farms_contract(), None);
}

/// **A stranger's refresh moves no total of the pools it refreshes.** An aborting admin-gated sibling shows the
/// host was enforcing auth during the refresh.
#[test]
fn prop_a_permissionless_refresh_moves_no_pool_total() {
    let (f, farm) = wired_fixture();
    let pools = [f.gold_pool_address.clone(), f.usdc_pool_address.clone()];
    let before = pools.clone().map(|p| f.contract_client.get_pool(&p));
    let pushed = pushes(&f.e, &farm).len();

    authorize_nobody(&f.e);
    assert_eq!(
        f.contract_client
            .try_refresh_farm_stakes(&ObligationKey::new(f.users[0].clone()), &wired_pools(&f)),
        Ok(Ok(())),
        "the permissionless refresh was refused with nobody authorized"
    );
    assert_eq!(
        f.contract_client.try_clear_farms_contract(),
        ABORT,
        "an admin-gated sibling did not abort, so the auth manager was not enforcing"
    );
    authorize_everyone(&f.e);

    assert!(
        pushes(&f.e, &farm).len() > pushed,
        "the refresh reached no farm, so the bound proves nothing"
    );
    for (pool, before) in pools.iter().zip(before) {
        let after = f.contract_client.get_pool(pool);
        assert_eq!(after.total_j_tokens, before.total_j_tokens, "a refresh issued supply shares");
        assert_eq!(after.total_d_tokens, before.total_d_tokens, "a refresh issued debt shares");
        assert_eq!(after.total_available, before.total_available, "a refresh moved liquidity");
        assert_eq!(after.total_borrowed, before.total_borrowed, "a refresh moved the debt");
        assert_eq!(after.total_collateral, before.total_collateral, "a refresh moved collateral");
        assert_eq!(
            after.last_accrual_timestamp, before.last_accrual_timestamp,
            "a refresh accrued interest"
        );
    }
}

/// **A stranger's refresh moves nothing in the obligation it names, nor its owner's GOLD or USDC.**
#[test]
fn prop_a_permissionless_refresh_moves_no_share_balance() {
    let (f, farm) = wired_fixture();
    let key = ObligationKey::new(f.users[0].clone());
    let before = f.contract_client.get_user_obligation(&key);
    let (gold_before, usdc_before) =
        (f.gold_token_client.balance(&f.users[0]), f.usdc_token_client.balance(&f.users[0]));
    assert!(
        before.deposits.get(f.gold_pool_address.clone()).unwrap().j_tokens > 0
            && before.borrows.get(f.usdc_pool_address.clone()).unwrap().d_tokens > 0,
        "the obligation held no shares, so the bound proves nothing"
    );

    let pushed = pushes(&f.e, &farm).len();
    authorize_nobody(&f.e);
    f.contract_client
        .refresh_farm_stakes(&ObligationKey::new(f.users[0].clone()), &wired_pools(&f));
    authorize_everyone(&f.e);
    assert!(
        pushes(&f.e, &farm).len() > pushed,
        "the refresh reached no farm, so the bound proves nothing"
    );

    assert_eq!(
        f.contract_client.get_user_obligation(&key),
        before,
        "a stranger's refresh rewrote the obligation"
    );
    assert_eq!(f.gold_token_client.balance(&f.users[0]), gold_before, "a refresh moved gold");
    assert_eq!(f.usdc_token_client.balance(&f.users[0]), usdc_before, "a refresh moved usdc");
}

/// Reachability witness: a refresh that reaches a wired farm succeeds and pushes exactly the
/// obligation's own share counts.
#[test]
fn prop_a_permissionless_refresh_that_reaches_a_farm_is_reachable() {
    let (f, farm) = wired_fixture();
    let obligation = f.contract_client.get_user_obligation(&ObligationKey::new(f.users[0].clone()));

    forget_pushes(&f.e, &farm);
    f.contract_client
        .refresh_farm_stakes(&ObligationKey::new(f.users[0].clone()), &wired_pools(&f));

    let pushed = pushes(&f.e, &farm);
    assert_eq!(pushed.len(), 2, "the refresh did not push one stake per farmed position");
    assert_eq!(
        pushed.get_unchecked(0),
        StakeCall {
            owner: f.users[0].clone(),
            seed: None,
            farm_id: farm_id(&f.e, 1),
            stake: obligation.deposits.get(f.gold_pool_address.clone()).unwrap().j_tokens,
        },
        "the supply push did not carry the obligation's j-token count"
    );
    assert_eq!(
        pushed.get_unchecked(1),
        StakeCall {
            owner: f.users[0].clone(),
            seed: None,
            farm_id: farm_id(&f.e, 2),
            stake: obligation.borrows.get(f.usdc_pool_address.clone()).unwrap().d_tokens,
        },
        "the debt push did not carry the obligation's d-token count"
    );
}

/// **Anyone can refresh an obligation's farm stakes**, as `docs/parameters.md` states. No rule states this: with
/// nobody authorized, the refresh pushes two stakes, the first in the obligation owner's name.
#[test]
fn prop_anyone_can_refresh_an_obligations_farm_stakes() {
    let (f, farm) = wired_fixture();
    assert_eq!(pushes(&f.e, &farm).len(), 0, "the positions were already staked");

    authorize_nobody(&f.e);
    assert_eq!(
        f.contract_client
            .try_refresh_farm_stakes(&ObligationKey::new(f.users[0].clone()), &wired_pools(&f)),
        Ok(Ok(())),
        "a refresh with nobody authorized was refused"
    );
    assert_eq!(
        f.contract_client.try_update_market_status(&1),
        ABORT,
        "an admin-gated sibling did not abort, so the auth manager was not enforcing"
    );
    authorize_everyone(&f.e);

    let pushed = pushes(&f.e, &farm);
    assert_eq!(pushed.len(), 2, "no stake was pushed, so the enrollment claim proves nothing");
    assert_eq!(
        pushed.get_unchecked(0).owner,
        f.users[0],
        "the push named someone other than the enrolled user"
    );
}

/// **A seeded obligation is refreshed by its own key.** No rule states this: the refresh pushes the
/// seeded position's own stake under its seed.
#[test]
fn prop_a_seeded_obligation_is_refreshed_by_its_own_key() {
    let (f, farm) = wired_fixture();
    let seeded = ObligationKey::new_with_seed(f.users[2].clone(), farm_id(&f.e, 7));
    f.contract_client.deposit(&seeded, &f.gold_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    let j_tokens = f
        .contract_client
        .get_user_obligation(&seeded)
        .deposits
        .get(f.gold_pool_address.clone())
        .expect("the seeded obligation holds no position, so the refresh proves nothing")
        .j_tokens;
    forget_pushes(&f.e, &farm);

    f.contract_client
        .refresh_farm_stakes(&seeded, &soroban_sdk::vec![&f.e, f.gold_pool_address.clone()]);

    assert_eq!(
        pushes(&f.e, &farm),
        soroban_sdk::vec![
            &f.e,
            StakeCall {
                owner: f.users[2].clone(),
                seed: seeded.seed.clone(),
                farm_id: farm_id(&f.e, 1),
                stake: j_tokens
            }
        ],
        "the seeded key did not push its own stake"
    );
}

/// **Re-pointing or clearing a pool's farm leaves its standing stakes**, as `docs/parameters.md` states. No rule
/// states this: re-pointing, clearing and unpointing the market push nothing, and unpointing keeps the USDC pool's
/// debt farm id.
#[test]
fn prop_retiring_a_pool_farm_leaves_the_standing_stake() {
    let (f, farm) = wired_fixture();
    f.contract_client
        .refresh_farm_stakes(&ObligationKey::new(f.users[0].clone()), &wired_pools(&f));
    let staked = pushes(&f.e, &farm).len();
    assert!(staked > 0, "nothing was staked, so the claim proves nothing");

    f.contract_client.set_pool_supply_farm(&f.gold_pool_address, &farm_id(&f.e, 8));
    assert_eq!(
        pushes(&f.e, &farm).len(),
        staked,
        "re-pointing the supply farm pushed something after all"
    );

    f.contract_client.clear_pool_farms(&f.gold_pool_address);
    assert_eq!(pushes(&f.e, &farm).len(), staked, "the clear pushed something after all");

    f.contract_client.clear_farms_contract();
    assert_eq!(pushes(&f.e, &farm).len(), staked, "unpointing the market pushed something");
    assert_eq!(
        f.contract_client.get_pool(&f.usdc_pool_address).farm_debt,
        Some(farm_id(&f.e, 2)),
        "unpointing the market also cleared the pool-level farm ids"
    );
}

/// **A refusing farm cannot trap a user's funds.** With both farms of a pool refusing, a deposit,
/// withdrawal, borrow, repayment and refresh all go through, and both push steps answer `Ok`.
#[test]
fn prop_a_refusing_farm_cannot_trap_a_users_funds() {
    let f = TestMarketFixture::new();
    let user = ObligationKey::new(f.users[0].clone());
    let borrower = ObligationKey::new(f.users[1].clone());
    f.contract_client.deposit(&user, &f.gold_pool_address, &(4 * DEFAULT_DEPOSIT_AMOUNT), &None);
    f.contract_client.deposit(
        &borrower,
        &f.usdc_pool_address,
        &(4 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );

    let refusing = f.e.register(RefusingFarm, ());
    f.contract_client.set_farms_contract(&refusing);
    f.contract_client.set_pool_supply_farm(&f.gold_pool_address, &farm_id(&f.e, 1));
    f.contract_client.set_pool_debt_farm(&f.gold_pool_address, &farm_id(&f.e, 2));

    assert!(
        f.contract_client.try_deposit(&user, &f.gold_pool_address, &1, &None).is_ok(),
        "a refusing farm blocked a deposit"
    );
    assert!(
        f.contract_client.try_withdraw(&user, &f.gold_pool_address, &1, &None).is_ok(),
        "a refusing farm blocked a withdraw"
    );
    assert!(
        f.contract_client.try_borrow(&borrower, &f.gold_pool_address, &1_000, &None).is_ok(),
        "a refusing farm blocked a borrow"
    );
    assert!(
        f.contract_client.try_repay(&borrower, &f.gold_pool_address, &500, &None).is_ok(),
        "a refusing farm blocked a repayment"
    );
    assert!(
        f.contract_client
            .try_refresh_farm_stakes(&user, &soroban_sdk::vec![&f.e, f.gold_pool_address.clone()])
            .is_ok(),
        "a refusing farm blocked a refresh"
    );

    f.e.as_contract(&f.contract_id, || {
        let pool = Pool::try_get(&f.e, &f.gold_pool_address).unwrap();
        let obligation = market::obligation::Obligation::try_get(&f.e, &borrower).unwrap();
        for kind in [FarmKind::Supply, FarmKind::Debt] {
            assert_eq!(
                market_farms::try_refresh_pool_farm(&f.e, &obligation, &borrower, &pool, kind),
                Ok(())
            );
            assert_eq!(
                market_farms::refresh_pool_farm_stake(
                    &f.e,
                    &refusing,
                    &obligation,
                    &borrower,
                    &pool,
                    kind
                ),
                Ok(())
            );
        }
    });
    assert_eq!(f.contract_client.get_farms_contract(), Some(refusing));
}

/// **The pointer reads back what was written, and clearing empties it.**
#[test]
fn prop_the_farms_pointer_reads_back_what_was_written() {
    let (f, farm) = wired_fixture();
    assert_eq!(
        f.contract_client.get_farms_contract(),
        Some(farm),
        "the fixture did not wire a farm"
    );

    f.contract_client.clear_farms_contract();
    assert_eq!(f.contract_client.get_farms_contract(), None, "clearing left a pointer behind");

    let second = Address::generate(&f.e);
    f.contract_client.set_farms_contract(&second);
    assert_eq!(
        f.contract_client.get_farms_contract(),
        Some(second),
        "the getter did not report the address just written"
    );
}

/// **Reading the pointer moves none of the USDC pool's totals.**
#[test]
fn prop_reading_the_farms_pointer_moves_no_pool_total() {
    let (f, _) = wired_fixture();
    let pool = &f.usdc_pool_address;
    let before = f.contract_client.get_pool(pool);
    assert!(before.total_available > 0, "an empty pool would make the invariant prove nothing");

    assert!(
        f.contract_client.get_farms_contract().is_some(),
        "nothing was read, so nothing is proved"
    );
    let after = f.contract_client.get_pool(pool);

    assert_eq!(after.total_available, before.total_available);
    assert_eq!(after.total_borrowed, before.total_borrowed);
    assert_eq!(after.total_j_tokens, before.total_j_tokens);
    assert_eq!(after.total_d_tokens, before.total_d_tokens);
    assert_eq!(after.total_collateral, before.total_collateral);
}

// Twins of `written_pool_rules.rs`: natively a step reads the stored pool and writes what the next read
// finds, so each reruns a twin above.
#[test]
fn prop_clearing_a_pools_farms_writes_the_pool_it_read_without_its_farms() {
    prop_clearing_a_pools_farms_clears_both_and_touches_nothing_else();
}

#[test]
fn prop_setting_a_supply_farm_writes_the_pool_it_read_with_only_that_farm() {
    prop_each_farm_setter_writes_only_its_own_field();
}

#[test]
fn prop_setting_a_debt_farm_writes_the_pool_it_read_with_only_that_farm() {
    prop_each_farm_setter_writes_only_its_own_field();
}

#[test]
fn prop_a_pool_farm_is_wired_with_no_farms_contract_set() {
    prop_a_pool_farm_can_be_wired_before_the_market_has_a_farms_contract();
}

#[test]
fn prop_a_permissionless_refresh_writes_no_pool_and_no_obligation() {
    prop_a_permissionless_refresh_moves_no_pool_total();
    prop_a_permissionless_refresh_moves_no_share_balance();
}
