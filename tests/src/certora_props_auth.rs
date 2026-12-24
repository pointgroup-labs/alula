//! Native twins of the authorization rules (`auth_rules.rs`), run through the real host rather than
//! the prover's `is_auth` oracle. Unauthorized, a gated call must abort (`Err(Err(InvokeError::Abort))`);
//! authorized, it must succeed or be refused by the body (`Err(Ok(MCError::_))`). A pass shows the property
//! under the host's `require_auth`, not that the prover models it as the rules assume (`auth_model.rs`).
#![cfg(test)]

use market::{
    constants::DEFAULT_BAD_DEBT_LOCK_D,
    error::MCError,
    obligation::ObligationKey,
    pool::PoolConfig,
    request::{Request, StandardRequest},
    storage::MarketStatus,
};
use soroban_sdk::{
    Address, Env, IntoVal, InvokeError, Map, Val, Vec as SorobanVec, map,
    testutils::{Address as _, MockAuth, MockAuthInvoke},
};

use crate::{
    DEFAULT_COLLATERAL_AMOUNT, DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture, get_default_env,
    register_random_sac, setup_market_client,
};

/// The addresses the last top-level invocation required authorization from. Read it before any
/// getter: a view call is an invocation and replaces the record.
fn required_auths(e: &Env) -> Vec<Address> {
    e.auths().into_iter().map(|(address, _)| address).collect()
}

/// Leaves mocking mode with no authorization entries, so every `require_auth` fails.
fn authorize_nobody(e: &Env) {
    e.mock_auths(&[]);
}

/// Restores the fixture's default, which authorizes everything.
fn authorize_everyone(e: &Env) {
    e.mock_all_auths_allowing_non_root_auth();
}

/// Authorizes `address` alone for this one invocation, to tell which named party the gate reads.
fn authorize_only(
    e: &Env,
    address: &Address,
    contract: &Address,
    fn_name: &str,
    args: SorobanVec<Val>,
) {
    e.mock_auths(&[MockAuth {
        address,
        invoke: &MockAuthInvoke { contract, fn_name, args, sub_invokes: &[] },
    }]);
}

/// **Only the admin can change the market status.**
#[test]
fn prop_only_the_admin_can_change_the_market_status() {
    let f = TestMarketFixture::new();

    f.contract_client.update_market_status(&(MarketStatus::BorrowFrozen as u32));
    assert!(
        required_auths(&f.e).contains(&f.contract_admin),
        "the status change did not require the stored admin's authorization"
    );
    assert_eq!(f.contract_client.get_global_state().status, MarketStatus::BorrowFrozen as u32);

    authorize_nobody(&f.e);
    assert_eq!(
        f.contract_client.try_update_market_status(&(MarketStatus::Frozen as u32)),
        Err(Err(InvokeError::Abort)),
        "an unauthorized caller was not refused by the auth gate"
    );
    assert_eq!(
        f.contract_client.get_global_state().status,
        MarketStatus::BorrowFrozen as u32,
        "the refused call still moved the market status"
    );
}

/// **An unowned market's status call aborts unauthorized and is refused with `MarketIsNotOwned` authorized**: the
/// unowned half of the ownership flag `only_the_admin_can_change_the_market_status` draws.
#[test]
fn prop_only_the_admin_can_change_the_market_status_on_an_unowned_market() {
    let e = get_default_env();
    let client = setup_market_client(&e, false);

    authorize_nobody(&e);
    assert_eq!(
        client.try_update_market_status(&(MarketStatus::Frozen as u32)),
        Err(Err(InvokeError::Abort)),
        "an unowned market refused for the wrong reason, so the auth gate was never reached"
    );

    authorize_everyone(&e);
    assert_eq!(
        client.try_update_market_status(&(MarketStatus::Frozen as u32)),
        Err(Ok(MCError::MarketIsNotOwned)),
        "the authorized call did not reach the ownership gate, so the abort above proves nothing"
    );
}

/// **The insurance fund's status switch answers to the fund, not to the admin.**
#[test]
fn prop_only_the_insurance_fund_can_use_the_fund_status_switch() {
    let f = TestMarketFixture::new();

    f.contract_client.fund_update_market_status(&(MarketStatus::BorrowFrozen as u32));
    let authorized = required_auths(&f.e);
    assert_eq!(f.contract_client.get_global_state().status, MarketStatus::BorrowFrozen as u32);
    assert!(
        authorized.contains(&f.insurance_fund),
        "the fund switch did not require the stored insurance fund's authorization"
    );
    assert!(
        !authorized.contains(&f.contract_admin),
        "the fund switch required the admin too, so it is not a second, independent role"
    );

    authorize_nobody(&f.e);
    assert_eq!(
        f.contract_client.try_fund_update_market_status(&(MarketStatus::Active as u32)),
        Err(Err(InvokeError::Abort)),
        "an unauthorized caller was not refused by the auth gate"
    );
    assert_eq!(
        f.contract_client.get_global_state().status,
        MarketStatus::BorrowFrozen as u32,
        "the refused call still moved the market status"
    );
}

/// **Only the admin can queue a market update.**
#[test]
fn prop_only_the_admin_can_queue_a_market_update() {
    let f = TestMarketFixture::new();

    f.contract_client.queue_in_market_update(&3, &1, &DEFAULT_BAD_DEBT_LOCK_D);
    assert!(
        required_auths(&f.e).contains(&f.contract_admin),
        "queueing a market update did not require the stored admin's authorization"
    );
    assert_eq!(f.contract_client.get_market_queued_in_update().new_max_positions, 3);

    authorize_nobody(&f.e);
    assert_eq!(
        f.contract_client.try_queue_in_market_update(&7, &2, &DEFAULT_BAD_DEBT_LOCK_D),
        Err(Err(InvokeError::Abort)),
        "an unauthorized caller was not refused by the auth gate"
    );
    assert_eq!(
        f.contract_client.get_market_queued_in_update().new_max_positions,
        3,
        "the refused call still overwrote the queued update"
    );
}

/// **Only the admin can withdraw a queued market update.**
#[test]
fn prop_only_the_admin_can_cancel_a_market_update() {
    let f = TestMarketFixture::new();
    f.contract_client.queue_in_market_update(&3, &1, &DEFAULT_BAD_DEBT_LOCK_D);

    authorize_nobody(&f.e);
    assert_eq!(
        f.contract_client.try_cancel_market_update(),
        Err(Err(InvokeError::Abort)),
        "an unauthorized caller was not refused by the auth gate"
    );
    assert_eq!(
        f.contract_client.get_market_queued_in_update().new_max_positions,
        3,
        "the refused call still canceled the queued update"
    );

    authorize_everyone(&f.e);
    f.contract_client.cancel_market_update();
    assert!(
        required_auths(&f.e).contains(&f.contract_admin),
        "canceling a market update did not require the stored admin's authorization"
    );
    assert_eq!(
        f.contract_client.try_get_market_queued_in_update(),
        Err(Ok(MCError::MarketDoesNotHaveQueuedInConfigUpdate)),
        "the authorized cancel did not remove the queued update"
    );
}

/// **Only the admin can queue a pool configuration.**
#[test]
fn prop_only_the_admin_can_queue_a_pool_configuration() {
    let f = TestMarketFixture::new();
    let new_token = register_random_sac(&f.e);

    authorize_nobody(&f.e);
    assert_eq!(
        f.contract_client.try_queue_in_pool_set(&new_token, &PoolConfig::default()),
        Err(Err(InvokeError::Abort)),
        "an unauthorized caller was not refused by the auth gate"
    );
    assert_eq!(
        f.contract_client.try_get_queued_pool_set(&new_token),
        Err(Ok(MCError::PoolDoesNotHaveQueuedPoolSet)),
        "the refused call still queued a pool configuration"
    );

    authorize_everyone(&f.e);
    f.contract_client.queue_in_pool_set(&new_token, &PoolConfig::default());
    assert!(
        required_auths(&f.e).contains(&f.contract_admin),
        "queueing a pool configuration did not require the stored admin's authorization"
    );
}

/// **Only the admin can withdraw a queued pool configuration.**
#[test]
fn prop_only_the_admin_can_cancel_a_pool_configuration() {
    let f = TestMarketFixture::new();
    let new_token = register_random_sac(&f.e);
    f.contract_client.queue_in_pool_set(&new_token, &PoolConfig::default());

    authorize_nobody(&f.e);
    assert_eq!(
        f.contract_client.try_cancel_pool_set(&new_token),
        Err(Err(InvokeError::Abort)),
        "an unauthorized caller was not refused by the auth gate"
    );
    assert!(
        f.contract_client.try_get_queued_pool_set(&new_token).is_ok(),
        "the refused call still canceled the queued pool configuration"
    );

    authorize_everyone(&f.e);
    f.contract_client.cancel_pool_set(&new_token);
    assert!(
        required_auths(&f.e).contains(&f.contract_admin),
        "canceling a pool configuration did not require the stored admin's authorization"
    );
    assert_eq!(
        f.contract_client.try_get_queued_pool_set(&new_token),
        Err(Ok(MCError::PoolDoesNotHaveQueuedPoolSet)),
        "the authorized cancel did not remove the queued pool configuration"
    );
}

/// **Only the admin can change a pool's status bits.**
#[test]
fn prop_only_the_admin_can_change_a_pool_status() {
    let f = TestMarketFixture::new();
    let pool = &f.usdc_pool_address;

    f.full_contract_client.update_pool_status(pool, &0);
    assert!(
        required_auths(&f.e).contains(&f.contract_admin),
        "changing a pool status did not require the stored admin's authorization"
    );
    assert_eq!(f.contract_client.get_pool(pool).config.status.flags, 0);

    authorize_nobody(&f.e);
    assert_eq!(
        f.full_contract_client.try_update_pool_status(pool, &u32::MAX),
        Err(Err(InvokeError::Abort)),
        "an unauthorized caller was not refused by the auth gate"
    );
    assert_eq!(
        f.contract_client.get_pool(pool).config.status.flags,
        0,
        "the refused call still reopened the pool"
    );
}

/// **Only the admin can nominate a successor.** A refused nomination leaves no nominee, which an
/// authorized `accept_proposed_admin` reports as a named error.
#[test]
fn prop_only_the_admin_can_propose_a_successor() {
    let f = TestMarketFixture::new();
    let attacker = Address::generate(&f.e);

    authorize_nobody(&f.e);
    assert_eq!(
        f.full_contract_client.try_propose_new_admin(&attacker),
        Err(Err(InvokeError::Abort)),
        "an unauthorized caller was not refused by the auth gate"
    );

    authorize_everyone(&f.e);
    assert_eq!(
        f.full_contract_client.try_accept_proposed_admin(),
        Err(Ok(MCError::InvalidMarketConfigOrUpdate)),
        "the refused nomination still landed in storage"
    );
    assert_eq!(f.contract_client.get_global_state().admin, f.contract_admin);

    let successor = Address::generate(&f.e);
    f.full_contract_client.propose_new_admin(&successor);
    assert!(
        required_auths(&f.e).contains(&f.contract_admin),
        "nominating a successor did not require the sitting admin's authorization"
    );

    f.full_contract_client.accept_proposed_admin();
    assert_eq!(
        f.contract_client.get_global_state().admin,
        successor,
        "the authorized nomination did not lead to a hand-over"
    );
}

/// **Only the nominee can take the market.**
#[test]
fn prop_only_the_nominee_can_take_the_market() {
    let f = TestMarketFixture::new();
    let successor = Address::generate(&f.e);
    f.full_contract_client.propose_new_admin(&successor);

    authorize_nobody(&f.e);
    assert_eq!(
        f.full_contract_client.try_accept_proposed_admin(),
        Err(Err(InvokeError::Abort)),
        "an unauthorized caller was not refused by the auth gate"
    );
    assert_eq!(
        f.contract_client.get_global_state().admin,
        f.contract_admin,
        "the refused call still handed over the market"
    );

    authorize_everyone(&f.e);
    f.full_contract_client.accept_proposed_admin();
    let authorized = required_auths(&f.e);
    assert_eq!(f.contract_client.get_global_state().admin, successor);
    assert!(
        authorized.contains(&successor),
        "the hand-over did not require the nominee's authorization"
    );
    assert!(
        !authorized.contains(&f.contract_admin),
        "the hand-over required the outgoing admin too, so the nomination is not the whole consent"
    );
}

/// **Only the admin can point the market at a farms contract.**
#[test]
fn prop_only_the_admin_can_point_the_market_at_a_farm() {
    let f = TestMarketFixture::new();
    let attacker_farm = Address::generate(&f.e);

    authorize_nobody(&f.e);
    assert_eq!(
        f.contract_client.try_set_farms_contract(&attacker_farm),
        Err(Err(InvokeError::Abort)),
        "an unauthorized caller was not refused by the auth gate"
    );
    assert_eq!(
        f.contract_client.get_farms_contract(),
        None,
        "the refused call still pointed the market at a callee"
    );

    authorize_everyone(&f.e);
    let farm = Address::generate(&f.e);
    f.contract_client.set_farms_contract(&farm);
    assert!(
        required_auths(&f.e).contains(&f.contract_admin),
        "pointing the market at a farm did not require the stored admin's authorization"
    );
    assert_eq!(f.contract_client.get_farms_contract(), Some(farm));
}

/// **Only the admin can redirect a pool's take-rate fees.**
#[test]
fn prop_only_the_admin_can_redirect_the_take_rate_fees() {
    let f = TestMarketFixture::new();
    let pool = &f.usdc_pool_address;
    let attacker = Address::generate(&f.e);

    authorize_nobody(&f.e);
    assert_eq!(
        f.contract_client
            .try_set_take_rate_fees_beneficiaries(pool, &map![&f.e, (attacker.clone(), 10_000u32)]),
        Err(Err(InvokeError::Abort)),
        "an unauthorized caller was not refused by the auth gate"
    );
    assert_eq!(
        f.contract_client.get_pool(pool).config.fee_config.take_rate_beneficiaries,
        None,
        "the refused call still redirected the pool's take-rate fees"
    );

    authorize_everyone(&f.e);
    let (first, second) = (Address::generate(&f.e), Address::generate(&f.e));
    let beneficiaries: Map<Address, u32> =
        map![&f.e, (first.clone(), 3_000u32), (second.clone(), 7_000u32)];
    f.contract_client.set_take_rate_fees_beneficiaries(pool, &beneficiaries);
    assert!(
        required_auths(&f.e).contains(&f.contract_admin),
        "redirecting the take-rate fees did not require the stored admin's authorization"
    );
    assert_eq!(
        f.contract_client.get_pool(pool).config.fee_config.take_rate_beneficiaries,
        Some(beneficiaries),
        "the authorized call did not redirect the pool's take-rate fees"
    );
}

/// **A deposit is made into an obligation only with its owner's authorization.**
#[test]
fn prop_only_the_depositor_can_deposit_into_an_obligation() {
    let f = TestMarketFixture::new();
    let owner = ObligationKey::new(f.users[0].clone());
    let pool = &f.gold_pool_address;

    f.contract_client.deposit(&owner, pool, &DEFAULT_DEPOSIT_AMOUNT, &None);
    assert!(
        required_auths(&f.e).contains(&f.users[0]),
        "the deposit did not require the named obligation owner's authorization"
    );
    let supplied = f.contract_client.get_pool(pool).total_available;

    authorize_nobody(&f.e);
    assert_eq!(
        f.contract_client.try_deposit(&owner, pool, &DEFAULT_DEPOSIT_AMOUNT, &None),
        Err(Err(InvokeError::Abort)),
        "an unauthorized caller was not refused by the auth gate"
    );
    assert_eq!(
        f.contract_client.get_pool(pool).total_available,
        supplied,
        "the refused call still moved liquidity into the pool"
    );
    // The body refuses a zero amount before any transfer, so only the market's own gate can abort.
    authorize_nobody(&f.e);
    assert_eq!(
        f.contract_client.try_deposit(&owner, pool, &0, &None),
        Err(Err(InvokeError::Abort)),
        "the auth gate did not run before the body"
    );
}

/// **Collateral is added to an obligation only with its owner's authorization.**
#[test]
fn prop_only_the_owner_can_add_collateral_to_an_obligation() {
    let f = TestMarketFixture::new();
    let owner = ObligationKey::new(f.users[0].clone());
    let pool = &f.gold_pool_address;

    f.contract_client.add_collateral(&owner, pool, &DEFAULT_DEPOSIT_AMOUNT, &None);
    assert!(
        required_auths(&f.e).contains(&f.users[0]),
        "adding collateral did not require the named obligation owner's authorization"
    );
    let held = f.contract_client.get_pool(pool).total_collateral;
    assert!(held > 0, "no collateral was credited, so the bound proves nothing");

    authorize_nobody(&f.e);
    assert_eq!(
        f.contract_client.try_add_collateral(&owner, pool, &DEFAULT_DEPOSIT_AMOUNT, &None),
        Err(Err(InvokeError::Abort)),
        "an unauthorized caller was not refused by the auth gate"
    );
    assert_eq!(
        f.contract_client.get_pool(pool).total_collateral,
        held,
        "the refused call still credited collateral"
    );
    // The body refuses a zero amount before any transfer, so only the market's own gate can abort.
    authorize_nobody(&f.e);
    assert_eq!(
        f.contract_client.try_add_collateral(&owner, pool, &0, &None),
        Err(Err(InvokeError::Abort)),
        "the auth gate did not run before the body"
    );
}

/// **A debt is repaid only with its obligation owner's authorization.**
#[test]
fn prop_only_the_obligation_owner_can_repay_its_debt() {
    let f = TestMarketFixture::new();
    let borrower = ObligationKey::new(f.users[0].clone());
    let lender = ObligationKey::new(f.users[1].clone());
    f.contract_client.add_collateral(
        &borrower,
        &f.gold_pool_address,
        &(4 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    f.contract_client.deposit(&lender, &f.usdc_pool_address, &(4 * DEFAULT_DEPOSIT_AMOUNT), &None);
    f.contract_client.borrow(&borrower, &f.usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    let owed = f.contract_client.get_pool(&f.usdc_pool_address).total_borrowed;
    assert!(owed > 0, "no debt was drawn, so a repayment proves nothing");

    authorize_nobody(&f.e);
    assert_eq!(
        f.contract_client.try_repay(
            &borrower,
            &f.usdc_pool_address,
            &DEFAULT_DEPOSIT_AMOUNT,
            &None
        ),
        Err(Err(InvokeError::Abort)),
        "an unauthorized caller was not refused by the auth gate"
    );
    assert_eq!(
        f.contract_client.get_pool(&f.usdc_pool_address).total_borrowed,
        owed,
        "the refused call still repaid the debt"
    );

    authorize_everyone(&f.e);
    f.contract_client.repay(&borrower, &f.usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    assert!(
        required_auths(&f.e).contains(&f.users[0]),
        "the repayment did not require the named obligation owner's authorization"
    );
    assert!(
        f.contract_client.get_pool(&f.usdc_pool_address).total_borrowed < owed,
        "the authorized repayment did not reduce the debt"
    );
    // The body refuses a zero amount before any transfer, so only the market's own gate can abort.
    authorize_nobody(&f.e);
    assert_eq!(
        f.contract_client.try_repay(&borrower, &f.usdc_pool_address, &0, &None),
        Err(Err(InvokeError::Abort)),
        "the auth gate did not run before the body"
    );
}

/// **Only the obligation's owner can withdraw from it.**
#[test]
fn prop_only_the_owner_can_withdraw_from_an_obligation() {
    let f = TestMarketFixture::new();
    let owner = ObligationKey::new(f.users[0].clone());
    let pool = &f.gold_pool_address;
    f.contract_client.deposit(&owner, pool, &DEFAULT_DEPOSIT_AMOUNT, &None);

    authorize_nobody(&f.e);
    let balance_before = f.gold_token_client.balance(&f.users[0]);
    assert_eq!(
        f.contract_client.try_withdraw(&owner, pool, &(DEFAULT_DEPOSIT_AMOUNT / 2), &None),
        Err(Err(InvokeError::Abort)),
        "an unauthorized caller was not refused by the auth gate"
    );
    assert_eq!(
        f.gold_token_client.balance(&f.users[0]),
        balance_before,
        "the refused withdrawal still paid out"
    );

    authorize_everyone(&f.e);
    f.contract_client.withdraw(&owner, pool, &(DEFAULT_DEPOSIT_AMOUNT / 2), &None);
    assert!(
        required_auths(&f.e).contains(&f.users[0]),
        "the withdrawal did not require the named obligation owner's authorization"
    );
    assert!(
        f.gold_token_client.balance(&f.users[0]) > balance_before,
        "the authorized withdrawal paid nothing out, so the refusal above proves nothing"
    );
}

/// **Only the obligation's owner can draw a new debt against it.**
#[test]
fn prop_only_the_borrower_can_draw_a_new_debt() {
    let f = TestMarketFixture::new();
    let borrower = ObligationKey::new(f.users[0].clone());
    let lender = ObligationKey::new(f.users[1].clone());
    f.contract_client.deposit(
        &borrower,
        &f.gold_pool_address,
        &(2 * DEFAULT_DEPOSIT_AMOUNT),
        &None,
    );
    f.contract_client.deposit(&lender, &f.usdc_pool_address, &(2 * DEFAULT_DEPOSIT_AMOUNT), &None);

    authorize_nobody(&f.e);
    let borrowed_before = f.contract_client.get_pool(&f.usdc_pool_address).total_borrowed;
    assert_eq!(
        f.contract_client.try_borrow(
            &borrower,
            &f.usdc_pool_address,
            &DEFAULT_DEPOSIT_AMOUNT,
            &None
        ),
        Err(Err(InvokeError::Abort)),
        "an unauthorized caller was not refused by the auth gate"
    );
    assert_eq!(
        f.contract_client.get_pool(&f.usdc_pool_address).total_borrowed,
        borrowed_before,
        "the refused call still drew a debt"
    );

    authorize_everyone(&f.e);
    f.contract_client.borrow(&borrower, &f.usdc_pool_address, &DEFAULT_DEPOSIT_AMOUNT, &None);
    assert!(
        required_auths(&f.e).contains(&f.users[0]),
        "the borrow did not require the named obligation owner's authorization"
    );
    assert!(
        f.contract_client.get_pool(&f.usdc_pool_address).total_borrowed > borrowed_before,
        "the authorized borrow drew nothing, so the refusal above proves nothing"
    );
}

/// **Only the obligation's owner can pull its collateral out.**
#[test]
fn prop_only_the_owner_can_remove_their_collateral() {
    let f = TestMarketFixture::new();
    let owner = ObligationKey::new(f.users[0].clone());
    let pool = &f.gold_pool_address;
    f.contract_client.add_collateral(&owner, pool, &DEFAULT_COLLATERAL_AMOUNT, &None);

    authorize_nobody(&f.e);
    let collateral_before = f.contract_client.get_pool(pool).total_collateral;
    assert_eq!(
        f.contract_client.try_remove_collateral(
            &owner,
            pool,
            &(DEFAULT_COLLATERAL_AMOUNT / 2),
            &None
        ),
        Err(Err(InvokeError::Abort)),
        "an unauthorized caller was not refused by the auth gate"
    );
    assert_eq!(
        f.contract_client.get_pool(pool).total_collateral,
        collateral_before,
        "the refused call still pulled collateral out"
    );

    authorize_everyone(&f.e);
    f.contract_client.remove_collateral(&owner, pool, &(DEFAULT_COLLATERAL_AMOUNT / 2), &None);
    assert!(
        required_auths(&f.e).contains(&f.users[0]),
        "removing collateral did not require the named obligation owner's authorization"
    );
    assert!(
        f.contract_client.get_pool(pool).total_collateral < collateral_before,
        "the authorized removal moved nothing, so the refusal above proves nothing"
    );
}

/// **A liquidation is funded by the liquidator that signed for it.** The liquidator's signature alone
/// reaches the body, which refuses with `ObligationDoesNotExist`; the borrower's alone aborts.
#[test]
fn prop_only_the_liquidator_can_fund_a_liquidation() {
    let f = TestMarketFixture::new();
    let liquidator = Address::generate(&f.e);
    let borrower = ObligationKey::new(f.users[0].clone());

    authorize_nobody(&f.e);
    assert_eq!(
        f.contract_client.try_liquidate(
            &liquidator,
            &borrower,
            &f.usdc_pool_address,
            &f.gold_pool_address,
            &1,
            &0,
        ),
        Err(Err(InvokeError::Abort)),
        "an unauthorized liquidator was not refused by the auth gate"
    );

    authorize_everyone(&f.e);
    assert_eq!(
        f.contract_client.try_liquidate(
            &liquidator,
            &borrower,
            &f.usdc_pool_address,
            &f.gold_pool_address,
            &1,
            &0,
        ),
        Err(Ok(MCError::ObligationDoesNotExist)),
        "the authorized liquidation did not reach the body, so the refusal above proves nothing"
    );

    let args: SorobanVec<Val> = (
        liquidator.clone(),
        borrower.clone(),
        f.usdc_pool_address.clone(),
        f.gold_pool_address.clone(),
        1i128,
        0i128,
    )
        .into_val(&f.e);
    let market = f.contract_client.address.clone();
    for (signer, expected) in [
        (f.users[0].clone(), Err(Err(InvokeError::Abort))),
        (liquidator.clone(), Err(Ok(MCError::ObligationDoesNotExist))),
    ] {
        authorize_only(&f.e, &signer, &market, "liquidate", args.clone());
        assert_eq!(
            f.contract_client.try_liquidate(
                &liquidator,
                &borrower,
                &f.usdc_pool_address,
                &f.gold_pool_address,
                &1,
                &0,
            ),
            expected,
            "signed by {signer:?} alone"
        );
    }
}

/// **A flash loan is taken in the name of the caller that signed for it.** The caller's signature alone
/// reaches the body, which refuses with `NotEnoughPoolFunds`; the receiver's alone aborts.
#[test]
fn prop_only_the_named_caller_can_take_a_flash_loan() {
    let f = TestMarketFixture::new();
    let caller = Address::generate(&f.e);
    let receiver = Address::generate(&f.e);

    authorize_nobody(&f.e);
    assert_eq!(
        f.contract_client.try_flash_loan(&receiver, &caller, &f.usdc_pool_address, &1),
        Err(Err(InvokeError::Abort)),
        "an unauthorized caller was not refused by the auth gate"
    );

    authorize_everyone(&f.e);
    assert_eq!(
        f.contract_client.try_flash_loan(&receiver, &caller, &f.usdc_pool_address, &1),
        Err(Ok(MCError::NotEnoughPoolFunds)),
        "the authorized flash loan did not reach the body, so the refusal above proves nothing"
    );

    let args: SorobanVec<Val> =
        (receiver.clone(), caller.clone(), f.usdc_pool_address.clone(), 1i128).into_val(&f.e);
    let market = f.contract_client.address.clone();
    for (signer, expected) in [
        (receiver.clone(), Err(Err(InvokeError::Abort))),
        (caller.clone(), Err(Ok(MCError::NotEnoughPoolFunds))),
    ] {
        authorize_only(&f.e, &signer, &market, "flash_loan", args.clone());
        assert_eq!(
            f.contract_client.try_flash_loan(&receiver, &caller, &f.usdc_pool_address, &1),
            expected,
            "signed by {signer:?} alone"
        );
    }
}

/// **A batch runs only under its obligation owner's authorization.** Checked on batches of zero to three
/// withdrawals, the sizes the rule draws, so a gate that runs only for some sizes fails.
#[test]
fn prop_only_the_obligation_owner_can_submit_a_batch() {
    let f = TestMarketFixture::new();
    let owner = ObligationKey::new(f.users[0].clone());
    let pool = &f.gold_pool_address;
    f.contract_client.deposit(&owner, pool, &DEFAULT_DEPOSIT_AMOUNT, &None);

    for size in 0..4 {
        let mut batch = SorobanVec::new(&f.e);
        for _ in 0..size {
            batch.push_back(Request::Withdraw(StandardRequest {
                amount: DEFAULT_DEPOSIT_AMOUNT / 8,
                pool_address: pool.clone(),
            }));
        }

        authorize_nobody(&f.e);
        let balance_before = f.gold_token_client.balance(&f.users[0]);
        assert_eq!(
            f.contract_client.try_submit_requests_batch(&owner, &batch, &None),
            Err(Err(InvokeError::Abort)),
            "an unauthorized caller was not refused for a batch of {size}"
        );

        authorize_everyone(&f.e);
        f.contract_client.submit_requests_batch(&owner, &batch, &None);
        assert!(
            required_auths(&f.e).contains(&f.users[0]),
            "a batch of {size} did not require the named obligation owner's authorization"
        );
        assert_eq!(
            f.gold_token_client.balance(&f.users[0]) > balance_before,
            size > 0,
            "a batch of {size} paid out wrongly, so the refusal above proves nothing"
        );
    }
}
