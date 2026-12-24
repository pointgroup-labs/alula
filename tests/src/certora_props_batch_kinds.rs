//! Native twins of the kind-composition rules (`batch_rules.rs`), their per-first-kind forms
//! (`modular_batch_rules.rs`) and their step-at-a-time parts (`batch_parts_rules.rs`). The composition twins
//! run each pair of kinds through the real entry point and fail if too few pairs apply; the step parts call
//! the batch's opening and request steps directly.
#![cfg(test)]

use market::{
    error::MCError,
    obligation::ObligationKey,
    pool::{Pool, PoolConfig, PoolHealthConfig},
    processors::{process_batch_opening, process_batch_request},
    request::{LiquidateRequest, Request, RequestTransfers, StandardRequest},
    storage,
};
use soroban_fixed_point_math::FixedPoint;
use soroban_sdk::{Address, BytesN, I256, Map, Vec as SorobanVec, testutils::Ledger, vec as svec};

use crate::{
    DEFAULT_DEPOSIT_AMOUNT, TestMarketFixture, get_pool_total_available, get_pool_total_j_tokens,
};

/// The five kinds an obligation holding no borrow can apply to its own pool, in the order the rule's
/// `supply_side_request` tags them.
const SUPPLY_SIDE_KINDS: [&str; 5] =
    ["Deposit", "Withdraw", "AddCollateral", "RemoveCollateral", "FlashBorrow"];

fn supply_side_request(kind: &str, amount: i128, pool_address: &Address) -> Request {
    let standard = StandardRequest { amount, pool_address: pool_address.clone() };
    match kind {
        "Deposit" => Request::Deposit(standard),
        "Withdraw" => Request::Withdraw(standard),
        "AddCollateral" => Request::AddCollateral(standard),
        "RemoveCollateral" => Request::RemoveCollateral(standard),
        _ => Request::FlashBorrow(standard),
    }
}

/// A market whose USDC pool has moved off a share rate of one, with the batch owner holding both
/// shares and plain collateral there and owing nothing anywhere.
fn supply_side_fixture() -> (TestMarketFixture<'static>, ObligationKey) {
    let f = TestMarketFixture::new();
    let (e, cc) = (&f.e, &f.contract_client);

    let lp = ObligationKey::new(f.users[1].clone());
    cc.deposit(&lp, &f.usdc_pool_address, &(100 * DEFAULT_DEPOSIT_AMOUNT), &None);

    // Accrue first: at a rate of exactly one the flooring never bites and the properties hold trivially.
    let borrower = ObligationKey::new(f.users[2].clone());
    cc.add_collateral(&borrower, &f.gold_pool_address, &(100 * DEFAULT_DEPOSIT_AMOUNT), &None);
    cc.borrow(&borrower, &f.usdc_pool_address, &(30 * DEFAULT_DEPOSIT_AMOUNT), &None);
    e.ledger().with_mut(|li| li.timestamp += 2 * 365 * 24 * 60 * 60);
    cc.refresh_pool(&f.usdc_pool_address);

    let me = ObligationKey::new(f.users[0].clone());
    cc.deposit(&me, &f.usdc_pool_address, &(20 * DEFAULT_DEPOSIT_AMOUNT), &None);
    cc.add_collateral(&me, &f.usdc_pool_address, &(20 * DEFAULT_DEPOSIT_AMOUNT), &None);

    (f, me)
}

fn share_rate_did_not_fall(before: &market::pool::Pool, after: &market::pool::Pool) -> bool {
    after.total_supply().unwrap() * before.total_j_tokens
        >= before.total_supply().unwrap() * after.total_j_tokens
}

#[test]
fn prop_a_batch_of_any_supply_side_kinds_never_lowers_the_share_rate() {
    let (fired, mixed) = supply_side_batches_keep_the_share_rate(&SUPPLY_SIDE_KINDS);
    // At least 20 of the 25 pairs must apply, 16 of them mixing two kinds.
    assert!(fired >= 20 && mixed >= 16, "only {fired} pairs applied ({mixed} mixed)");
}

/// One rule per first request kind: that kind followed by every kind.
fn supply_side_batches_opening_with(first: &str) {
    let (fired, mixed) = supply_side_batches_keep_the_share_rate(&[first]);
    assert!(
        fired >= 4 && mixed >= 3,
        "only {fired} pairs opening with {first} applied ({mixed} mixed)"
    );
}

#[test]
fn prop_a_batch_of_any_supply_side_kinds_opening_with_a_deposit_never_lowers_the_share_rate_over_modular()
 {
    supply_side_batches_opening_with("Deposit");
}

#[test]
fn prop_a_batch_of_any_supply_side_kinds_opening_with_a_withdrawal_never_lowers_the_share_rate_over_modular()
 {
    supply_side_batches_opening_with("Withdraw");
}

#[test]
fn prop_a_batch_of_any_supply_side_kinds_opening_with_added_collateral_never_lowers_the_share_rate_over_modular()
 {
    supply_side_batches_opening_with("AddCollateral");
}

#[test]
fn prop_a_batch_of_any_supply_side_kinds_opening_with_removed_collateral_never_lowers_the_share_rate_over_modular()
 {
    supply_side_batches_opening_with("RemoveCollateral");
}

#[test]
fn prop_a_batch_of_any_supply_side_kinds_opening_with_a_flash_borrow_never_lowers_the_share_rate_over_modular()
 {
    supply_side_batches_opening_with("FlashBorrow");
}

/// Runs each first kind given followed by every kind, asserting the share rate never falls; answers how many
/// pairs applied and how many of those mixed two kinds.
fn supply_side_batches_keep_the_share_rate(firsts: &[&str]) -> (i32, i32) {
    let (mut fired, mut mixed) = (0, 0);
    let (f, me) = supply_side_fixture();
    let (e, cc) = (&f.e, &f.contract_client);
    let pool = f.usdc_pool_address.clone();

    for &first in firsts {
        for second in SUPPLY_SIDE_KINDS {
            // One fixture, topped up between pairs, because building one per pair is slow.
            cc.deposit(&me, &pool, &(20 * DEFAULT_DEPOSIT_AMOUNT), &None);
            cc.add_collateral(&me, &pool, &(20 * DEFAULT_DEPOSIT_AMOUNT), &None);

            let before = cc.get_pool(&pool);
            let batch = svec![
                e,
                supply_side_request(first, 3 * DEFAULT_DEPOSIT_AMOUNT + 7, &pool),
                supply_side_request(second, 2 * DEFAULT_DEPOSIT_AMOUNT + 3, &pool),
            ];
            if cc.try_submit_requests_batch(&me, &batch, &None).is_err() {
                continue;
            }
            fired += 1;
            mixed += i32::from(first != second);

            assert!(
                share_rate_did_not_fall(&before, &cc.get_pool(&pool)),
                "[{first}, {second}] lowered the share rate"
            );
        }
    }
    (fired, mixed)
}

/// A market whose batch owner supplies USDC and owes GOLD, both pools accrued for two years, so a repayment is
/// composable.
fn two_pool_fixture() -> (TestMarketFixture<'static>, ObligationKey) {
    let f = TestMarketFixture::new();
    let (e, cc) = (&f.e, &f.contract_client);

    let lp = ObligationKey::new(f.users[1].clone());
    for pool in [&f.usdc_pool_address, &f.gold_pool_address] {
        cc.deposit(&lp, pool, &(100 * DEFAULT_DEPOSIT_AMOUNT), &None);
    }
    let me = ObligationKey::new(f.users[0].clone());
    cc.deposit(&me, &f.usdc_pool_address, &(40 * DEFAULT_DEPOSIT_AMOUNT), &None);
    cc.borrow(&me, &f.gold_pool_address, &(10 * DEFAULT_DEPOSIT_AMOUNT), &None);

    e.ledger().with_mut(|li| li.timestamp += 2 * 365 * 24 * 60 * 60);
    for pool in [&f.usdc_pool_address, &f.gold_pool_address] {
        cc.refresh_pool(pool);
    }
    (f, me)
}

#[test]
fn prop_a_batch_that_repays_while_it_funds_a_pool_never_lowers_either_share_rate() {
    let kinds = ["Deposit", "AddCollateral", "Repay", "FlashBorrowSupply", "FlashBorrowDebt"];
    let (mut fired, mut repaid) = (0, 0);
    let (f, me) = two_pool_fixture();
    let (e, cc) = (&f.e, &f.contract_client);
    let (supply, debt) = (f.usdc_pool_address.clone(), f.gold_pool_address.clone());

    for first in kinds {
        for second in kinds {
            cc.deposit(&me, &supply, &(20 * DEFAULT_DEPOSIT_AMOUNT), &None);
            cc.add_collateral(&me, &supply, &(20 * DEFAULT_DEPOSIT_AMOUNT), &None);
            // Keep a debt alive so `Repay` stays applicable after a pair that cleared it.
            let _ = cc.try_borrow(&me, &debt, &(2 * DEFAULT_DEPOSIT_AMOUNT), &None);

            let build = |kind: &str, amount: i128| match kind {
                "Deposit" => {
                    Request::Deposit(StandardRequest { amount, pool_address: supply.clone() })
                }
                "AddCollateral" => {
                    Request::AddCollateral(StandardRequest { amount, pool_address: supply.clone() })
                }
                "Repay" => Request::Repay(StandardRequest { amount, pool_address: debt.clone() }),
                "FlashBorrowSupply" => {
                    Request::FlashBorrow(StandardRequest { amount, pool_address: supply.clone() })
                }
                _ => Request::FlashBorrow(StandardRequest { amount, pool_address: debt.clone() }),
            };

            let (supply_before, debt_before) = (cc.get_pool(&supply), cc.get_pool(&debt));
            let batch = svec![
                e,
                build(first, 3 * DEFAULT_DEPOSIT_AMOUNT + 7),
                build(second, 2 * DEFAULT_DEPOSIT_AMOUNT + 3),
            ];
            if cc.try_submit_requests_batch(&me, &batch, &None).is_err() {
                continue;
            }
            fired += 1;
            repaid += i32::from(first == "Repay" || second == "Repay");

            assert!(
                share_rate_did_not_fall(&supply_before, &cc.get_pool(&supply)),
                "[{first}, {second}] lowered the supply pool's share rate"
            );
            assert!(
                share_rate_did_not_fall(&debt_before, &cc.get_pool(&debt)),
                "[{first}, {second}] lowered the debt pool's share rate"
            );
        }
    }
    // At least 18 of the 25 pairs must apply, 6 of them carrying the repayment.
    assert!(fired >= 18 && repaid >= 6, "only {fired} pairs applied ({repaid} repaying)");
}

/// The four kinds the rule composes after a flash borrow; a second flash is refused by design.
const AFTER_FLASH_KINDS: [&str; 4] = ["Deposit", "Withdraw", "AddCollateral", "RemoveCollateral"];

#[test]
fn prop_no_request_after_a_flash_borrow_draws_on_the_reserved_principal() {
    let mut drew = vec![];
    for kind in AFTER_FLASH_KINDS {
        let (f, me) = supply_side_fixture();
        let (e, cc) = (&f.e, &f.contract_client);
        let pool = f.usdc_pool_address.clone();

        // Flash most of the pool, then ask for everything: only the reservation can refuse the payout.
        let flashed = (get_pool_total_available(cc, &pool) * 9) / 10;
        let batch = svec![
            e,
            Request::FlashBorrow(StandardRequest { amount: flashed, pool_address: pool.clone() }),
            supply_side_request(kind, i128::MAX, &pool),
        ];
        if cc.try_submit_requests_batch(&me, &batch, &None).is_err() {
            continue;
        }
        drew.push(kind);
        assert!(
            get_pool_total_available(cc, &pool) >= flashed,
            "a {kind} after a flash borrow was paid out of the reserved principal"
        );
    }
    // Withdraw is the one kind here paid out of `total_available`, so the rule is vacuous without it.
    assert!(drew.contains(&"Withdraw"), "no withdrawal followed a flash borrow; applied: {drew:?}");
}

#[test]
fn prop_a_batch_that_flashes_alongside_any_kind_leaves_no_reservation() {
    let mut fired = 0;
    for kind in AFTER_FLASH_KINDS {
        let (f, me) = supply_side_fixture();
        let (e, cc) = (&f.e, &f.contract_client);
        let pool = f.usdc_pool_address.clone();

        let batch = svec![
            e,
            Request::FlashBorrow(StandardRequest {
                amount: 5 * DEFAULT_DEPOSIT_AMOUNT,
                pool_address: pool.clone(),
            }),
            supply_side_request(kind, 2 * DEFAULT_DEPOSIT_AMOUNT + 3, &pool),
        ];
        if cc.try_submit_requests_batch(&me, &batch, &None).is_err() {
            continue;
        }
        fired += 1;
        let reserved =
            e.as_contract(&f.contract_id, || market::storage::get_flash_reserved(e, &pool));
        assert_eq!(reserved, 0, "a reservation outlived a batch whose second request was a {kind}");
    }
    assert!(fired > 0, "no batch flashed alongside another kind, so the rule proves nothing");
}

#[test]
fn prop_a_deposit_and_its_immediate_withdrawal_never_drain_the_pool() {
    let (mut fired, mut partial) = (0, 0);
    // The full exit by `i128::MAX` and by asking for more than the deposit, and a partial one.
    let asks = |deposited: i128| [i128::MAX, 2 * deposited, deposited / 2];
    for (deposited, withdrawn) in
        [1i128, DEFAULT_DEPOSIT_AMOUNT + 13, 7 * DEFAULT_DEPOSIT_AMOUNT + 13]
            .into_iter()
            .flat_map(|d| asks(d).into_iter().map(move |w| (d, w)))
    {
        let (f, _) = supply_side_fixture();
        let (e, cc) = (&f.e, &f.contract_client);
        let pool = f.usdc_pool_address.clone();

        // users[3] has never touched this market, so the batch opens the position and a full exit empties it.
        let fresh = ObligationKey::new(f.users[3].clone());
        assert!(
            cc.try_get_user_obligation(&fresh).is_err(),
            "the round trip started from a position"
        );

        let (avail_before, shares_before) =
            (get_pool_total_available(cc, &pool), get_pool_total_j_tokens(cc, &pool));
        let batch = svec![
            e,
            Request::Deposit(StandardRequest { amount: deposited, pool_address: pool.clone() }),
            Request::Withdraw(StandardRequest { amount: withdrawn, pool_address: pool.clone() }),
        ];
        if cc.try_submit_requests_batch(&fresh, &batch, &None).is_err() {
            continue;
        }
        fired += 1;
        partial += i32::from(cc.try_get_user_obligation(&fresh).is_ok());
        assert!(
            get_pool_total_available(cc, &pool) >= avail_before,
            "a {deposited} round trip took cash out of the pool"
        );
        assert!(
            get_pool_total_j_tokens(cc, &pool) >= shares_before,
            "a {deposited} round trip retired shares the pool still owed"
        );
    }
    assert!(fired > 0 && partial > 0, "{fired} round trips applied, {partial} of them partial");
}

#[test]
fn prop_a_batch_that_borrows_alongside_another_kind_never_lowers_the_share_rate() {
    let kinds = ["Borrow", "Repay", "Deposit", "AddCollateral", "FlashBorrow", "FlashBacking"];
    let (mut fired, mut borrowed, mut backed) = (0, 0, 0);

    let f = TestMarketFixture::new();
    let (e, cc) = (&f.e, &f.contract_client);
    let (borrow_pool, collateral_pool) = (f.usdc_pool_address.clone(), f.gold_pool_address.clone());

    let lp = ObligationKey::new(f.users[1].clone());
    cc.deposit(&lp, &borrow_pool, &(100 * DEFAULT_DEPOSIT_AMOUNT), &None);
    cc.deposit(&lp, &collateral_pool, &(100 * DEFAULT_DEPOSIT_AMOUNT), &None);

    let me = ObligationKey::new(f.users[0].clone());
    cc.deposit(&me, &collateral_pool, &(100 * DEFAULT_DEPOSIT_AMOUNT), &None);
    cc.borrow(&me, &borrow_pool, &(10 * DEFAULT_DEPOSIT_AMOUNT), &None);
    e.ledger().with_mut(|li| li.timestamp += 2 * 365 * 24 * 60 * 60);
    for pool in [&borrow_pool, &collateral_pool] {
        cc.refresh_pool(pool);
    }

    for first in kinds {
        for second in kinds {
            cc.deposit(&me, &collateral_pool, &(50 * DEFAULT_DEPOSIT_AMOUNT), &None);
            let _ = cc.try_borrow(&me, &borrow_pool, &(2 * DEFAULT_DEPOSIT_AMOUNT), &None);

            let build = |kind: &str, amount: i128| match kind {
                "Borrow" => {
                    Request::Borrow(StandardRequest { amount, pool_address: borrow_pool.clone() })
                }
                "Repay" => {
                    Request::Repay(StandardRequest { amount, pool_address: borrow_pool.clone() })
                }
                "Deposit" => Request::Deposit(StandardRequest {
                    amount,
                    pool_address: collateral_pool.clone(),
                }),
                "AddCollateral" => Request::AddCollateral(StandardRequest {
                    amount,
                    pool_address: collateral_pool.clone(),
                }),
                "FlashBorrow" => Request::FlashBorrow(StandardRequest {
                    amount,
                    pool_address: borrow_pool.clone(),
                }),
                _ => Request::FlashBorrow(StandardRequest {
                    amount,
                    pool_address: collateral_pool.clone(),
                }),
            };

            let (before, backing_before) =
                (cc.get_pool(&borrow_pool), cc.get_pool(&collateral_pool));
            let batch = svec![
                e,
                build(first, 3 * DEFAULT_DEPOSIT_AMOUNT + 7),
                build(second, 2 * DEFAULT_DEPOSIT_AMOUNT + 3),
            ];
            if cc.try_submit_requests_batch(&me, &batch, &None).is_err() {
                continue;
            }
            fired += 1;
            borrowed += i32::from(first == "Borrow" || second == "Borrow");
            backed += i32::from(first == "FlashBacking" && second == "Deposit");

            assert!(
                share_rate_did_not_fall(&before, &cc.get_pool(&borrow_pool)),
                "[{first}, {second}] lowered the borrow pool's share rate"
            );
            assert!(
                share_rate_did_not_fall(&backing_before, &cc.get_pool(&collateral_pool)),
                "[{first}, {second}] lowered the collateral pool's share rate"
            );
        }
    }
    // At least 28 of the 36 pairs must apply, 8 of them drawing new debt and one the flash-backed deposit.
    assert!(
        fired >= 28 && borrowed >= 8 && backed == 1,
        "only {fired} pairs applied ({borrowed} borrowing, {backed} depositing under a flash)"
    );
}

/// A borrower three years past a 65 % draw, liquidatable on accrued interest alone, with the
/// borrower's collateral held as supply shares so a seizure moves j-tokens.
fn liquidatable_fixture() -> (TestMarketFixture<'static>, ObligationKey, Address) {
    let f = TestMarketFixture::new();
    let (e, cc) = (&f.e, &f.contract_client);
    let (borrow_pool, collateral_pool) = (f.usdc_pool_address.clone(), f.gold_pool_address.clone());

    let borrower = ObligationKey::new(f.users[0].clone());
    let lp = ObligationKey::new(f.users[1].clone());
    cc.deposit(&lp, &borrow_pool, &(2 * DEFAULT_DEPOSIT_AMOUNT), &None);
    cc.deposit(&lp, &collateral_pool, &(2 * DEFAULT_DEPOSIT_AMOUNT), &None);
    cc.deposit(&borrower, &collateral_pool, &DEFAULT_DEPOSIT_AMOUNT, &None);
    cc.borrow(&borrower, &borrow_pool, &((DEFAULT_DEPOSIT_AMOUNT * 65) / 100), &None);

    e.ledger().with_mut(|li| li.timestamp += 3 * 365 * 24 * 60 * 60);
    for pool in [&borrow_pool, &collateral_pool] {
        cc.refresh_pool(pool);
    }
    let liquidator = f.users[2].clone();
    (f, borrower, liquidator)
}

#[test]
fn prop_a_liquidation_in_a_batch_credits_the_batchs_own_obligation() {
    // Alone, and behind a flash borrow of the debt asset that the liquidation's flush must not drop.
    for flashed in [0, DEFAULT_DEPOSIT_AMOUNT / 10] {
        let (f, borrower, liquidator) = liquidatable_fixture();
        let (e, cc) = (&f.e, &f.contract_client);
        let (borrow_pool, collateral_pool) =
            (f.usdc_pool_address.clone(), f.gold_pool_address.clone());

        let batch_key =
            ObligationKey::new_with_seed(liquidator.clone(), BytesN::from_array(e, &[7u8; 32]));
        let plain_key = ObligationKey::new(liquidator.clone());
        assert!(
            cc.try_get_user_obligation(&plain_key).is_err(),
            "the liquidator already held a position"
        );
        let shares_of = |key: &ObligationKey| {
            cc.try_get_user_obligation(key)
                .ok()
                .and_then(|r| r.ok())
                .and_then(|o| o.deposits.get(collateral_pool.clone()))
                .map_or(0, |d| d.j_tokens)
        };
        let borrower_before = shares_of(&borrower);

        let liquidate = Request::Liquidate(LiquidateRequest {
            borrower_obligation_key: borrower.clone(),
            borrow_pool_address: borrow_pool.clone(),
            collateral_pool_address: collateral_pool.clone(),
            repay_amount: DEFAULT_DEPOSIT_AMOUNT / 10,
            min_demanded_collateral_amount: 0,
        });
        let batch: SorobanVec<Request> = if flashed > 0 {
            let flash = StandardRequest { amount: flashed, pool_address: borrow_pool.clone() };
            svec![e, Request::FlashBorrow(flash), liquidate]
        } else {
            svec![e, liquidate]
        };
        let pool_cash = f.usdc_token_client.balance(&f.contract_id);
        cc.submit_requests_batch(&batch_key, &batch, &None);

        assert!(
            cc.try_get_user_obligation(&plain_key).is_err(),
            "the seized shares landed in the plain obligation"
        );
        let seized = shares_of(&batch_key);
        assert!(
            seized > 0,
            "nothing was seized, so the rule is about a liquidation that did not happen"
        );
        assert_eq!(seized, borrower_before - shares_of(&borrower), "not the borrower's shares");
        let reserved =
            e.as_contract(&f.contract_id, || market::storage::get_flash_reserved(e, &borrow_pool));
        assert_eq!(reserved, 0, "a flash ahead of the liquidation was never settled");
        assert!(
            f.usdc_token_client.balance(&f.contract_id) >= pool_cash,
            "the flashed principal left the market for good"
        );
    }
}

#[test]
fn prop_a_batch_whose_two_orders_disagree_on_admission_is_reachable() {
    // The rule's scene: a pool on its supply limit takes the deposit only after the withdrawal that makes room.
    const LIMIT: i128 = 20 * DEFAULT_DEPOSIT_AMOUNT;
    let mut capped = vec![];
    for swapped in [false, true] {
        let config = PoolConfig {
            health_config: PoolHealthConfig { supply_limit: LIMIT, ..Default::default() },
            ..Default::default()
        };
        let f = TestMarketFixture::new_with_pool_config(config);
        let (e, cc) = (&f.e, &f.contract_client);
        let pool = f.usdc_pool_address.clone();

        let me = ObligationKey::new(f.users[0].clone());
        cc.deposit(&me, &pool, &LIMIT, &None);

        let half = LIMIT / 2;
        let deposit =
            || Request::Deposit(StandardRequest { amount: half, pool_address: pool.clone() });
        let withdraw =
            || Request::Withdraw(StandardRequest { amount: half, pool_address: pool.clone() });
        let batch =
            if swapped { svec![e, withdraw(), deposit()] } else { svec![e, deposit(), withdraw()] };
        capped.push(cc.try_submit_requests_batch(&me, &batch, &None).is_ok());
    }
    assert_eq!(capped, vec![false, true], "the supply cap no longer separates the two orders");

    // The same disagreement on the health gate, which reads the state between the two requests.
    let n = 2 * DEFAULT_DEPOSIT_AMOUNT;
    let mut results = vec![];
    for swapped in [false, true] {
        let f = TestMarketFixture::new();
        let (e, cc) = (&f.e, &f.contract_client);

        let lp = ObligationKey::new(f.users[1].clone());
        cc.deposit(&lp, &f.usdc_pool_address, &(100 * DEFAULT_DEPOSIT_AMOUNT), &None);

        let me = ObligationKey::new(f.users[0].clone());
        cc.add_collateral(&me, &f.gold_pool_address, &(10 * DEFAULT_DEPOSIT_AMOUNT), &None);
        cc.borrow(&me, &f.usdc_pool_address, &((10 * DEFAULT_DEPOSIT_AMOUNT * 65) / 100), &None);

        let borrow = || {
            Request::Borrow(StandardRequest {
                amount: n,
                pool_address: f.usdc_pool_address.clone(),
            })
        };
        let repay = || {
            Request::Repay(StandardRequest { amount: n, pool_address: f.usdc_pool_address.clone() })
        };
        let batch = if swapped { svec![e, repay(), borrow()] } else { svec![e, borrow(), repay()] };
        results.push(cc.try_submit_requests_batch(&me, &batch, &None).is_ok());
    }
    assert_eq!(
        results,
        vec![false, true],
        "borrow-then-repay and repay-then-borrow agreed; the witness has stopped witnessing"
    );
}

#[test]
fn prop_a_batch_mixing_two_kinds_on_one_pool_is_reachable() {
    let mut mixed = 0;
    let (f, me) = supply_side_fixture();
    let (e, cc) = (&f.e, &f.contract_client);
    let pool = f.usdc_pool_address.clone();

    for first in SUPPLY_SIDE_KINDS {
        for second in SUPPLY_SIDE_KINDS {
            if first == second {
                continue;
            }
            cc.deposit(&me, &pool, &(20 * DEFAULT_DEPOSIT_AMOUNT), &None);
            cc.add_collateral(&me, &pool, &(20 * DEFAULT_DEPOSIT_AMOUNT), &None);
            let batch = svec![
                e,
                supply_side_request(first, 3 * DEFAULT_DEPOSIT_AMOUNT + 7, &pool),
                supply_side_request(second, 2 * DEFAULT_DEPOSIT_AMOUNT + 3, &pool),
            ];
            mixed += i32::from(cc.try_submit_requests_batch(&me, &batch, &None).is_ok());
        }
    }
    assert!(mixed > 0, "no batch of two different kinds is admitted at all");
}

/// **A sole lender's `[Withdraw, Deposit]` resets the share rate to one, with no other holder to lose**:
/// why `a_batch_of_any_supply_side_kinds_never_lowers_the_share_rate` holds only while shares remain.
#[test]
fn a_sole_lenders_exit_and_redeposit_resets_the_share_rate() {
    let f = TestMarketFixture::new();
    let (e, cc) = (&f.e, &f.contract_client);
    let pool = f.usdc_pool_address.clone();

    let me = ObligationKey::new(f.users[0].clone());
    cc.deposit(&me, &pool, &(100 * DEFAULT_DEPOSIT_AMOUNT), &None);
    let borrower = ObligationKey::new(f.users[2].clone());
    cc.add_collateral(&borrower, &f.gold_pool_address, &(100 * DEFAULT_DEPOSIT_AMOUNT), &None);
    cc.borrow(&borrower, &pool, &(30 * DEFAULT_DEPOSIT_AMOUNT), &None);
    e.ledger().with_mut(|li| li.timestamp += 2 * 365 * 24 * 60 * 60);
    cc.refresh_pool(&pool);
    cc.repay(&borrower, &pool, &(60 * DEFAULT_DEPOSIT_AMOUNT), &None);

    let before = cc.get_pool(&pool);
    assert_eq!(before.total_borrowed, 0);
    assert!(before.total_supply().unwrap() > before.total_j_tokens);

    let batch = svec![
        e,
        supply_side_request("Withdraw", 1_000 * DEFAULT_DEPOSIT_AMOUNT, &pool),
        supply_side_request("Deposit", 2 * DEFAULT_DEPOSIT_AMOUNT + 3, &pool),
    ];
    cc.submit_requests_batch(&me, &batch, &None);

    let after = cc.get_pool(&pool);
    assert_eq!(after.total_supply().unwrap(), after.total_j_tokens);
    assert!(!share_rate_did_not_fall(&before, &after));
}

/// **A deposit into a pool with no shares left mints one share per token**: a sole lender's full exit can burn the
/// last share by its ceiling while a borrower still owes less than one share's worth.
#[test]
fn prop_a_deposit_into_a_pool_with_no_shares_left_mints_one_share_per_token() {
    let f = TestMarketFixture::new();
    let (e, cc) = (&f.e, &f.contract_client);
    let pool = f.usdc_pool_address.clone();

    let lender = ObligationKey::new(f.users[0].clone());
    cc.deposit(&lender, &pool, &(100 * DEFAULT_DEPOSIT_AMOUNT), &None);
    let borrower = ObligationKey::new(f.users[2].clone());
    cc.add_collateral(&borrower, &f.gold_pool_address, &(10_000 * DEFAULT_DEPOSIT_AMOUNT), &None);
    cc.borrow(&borrower, &pool, &(89 * DEFAULT_DEPOSIT_AMOUNT), &None);
    for _ in 0..365 {
        e.ledger().with_mut(|li| li.timestamp += 24 * 60 * 60);
        cc.refresh_pool(&pool);
    }
    let grown = cc.get_pool(&pool);
    let per_share = grown.total_supply().unwrap() / grown.total_j_tokens;
    let debt = crate::get_obligation_d_tokens_as_tokens(e, cc, &borrower.user, &pool).unwrap();
    cc.repay(&borrower, &pool, &(debt - (per_share - 1)), &None);
    cc.withdraw(&lender, &pool, &i128::MAX, &None);

    let emptied = cc.get_pool(&pool);
    let left = emptied.total_supply().unwrap();
    assert_eq!(emptied.total_j_tokens, 0);
    assert!(0 < emptied.total_borrowed && 0 < left && left < per_share, "{left} of {per_share}");

    let next = ObligationKey::new(f.users[3].clone());
    let deposited = 2 * DEFAULT_DEPOSIT_AMOUNT;
    cc.deposit(&next, &pool, &deposited, &None);
    let after = cc.get_pool(&pool);
    assert_eq!(after.total_j_tokens, deposited);
    assert_eq!(crate::get_obligation_j_tokens(cc, &next.user, &pool).unwrap(), deposited);
    assert_eq!(after.total_supply().unwrap(), left + deposited);
    assert_eq!(
        crate::get_obligation_j_tokens_as_tokens(e, cc, &next.user, &pool).unwrap(),
        left + deposited
    );
}

// Twins of the step-at-a-time parts in `batch_parts_rules.rs`: the step parts driven through the batch's own
// opening and request steps, the share-rate arithmetic parts on integers alone.
fn flash(amount: i128, pool_address: &Address) -> Request {
    Request::FlashBorrow(StandardRequest { amount, pool_address: pool_address.clone() })
}

fn holds_only_its_flash_borrow(
    transfers: &RequestTransfers,
    key: &ObligationKey,
    amount: i128,
    pool_address: &Address,
) -> bool {
    let registered =
        transfers.flash_borrow_request.as_ref().map(|r| (r.amount, r.pool_address.clone()));
    transfers.user == key.user
        && transfers.referrer.is_none()
        && transfers.market_transfers.is_empty()
        && transfers.user_transfers.is_empty()
        && transfers.referrer_fee_transfers.is_empty()
        && registered == Some((amount, pool_address.clone()))
}

#[test]
fn prop_a_batch_opening_with_a_flash_borrow_holds_it_reserved_and_registered() {
    let (f, me) = supply_side_fixture();
    let (e, pool) = (&f.e, f.usdc_pool_address.clone());
    let flashed = 5 * DEFAULT_DEPOSIT_AMOUNT;
    e.as_contract(&f.contract_id, || {
        let before = Pool::try_get(e, &pool).unwrap();
        let mut transfers = process_batch_opening(e, &me, &None);
        let mut prices = Map::new(e);
        process_batch_request(e, flash(flashed, &pool), &me, &None, &mut transfers, &mut prices)
            .unwrap();
        assert!(holds_only_its_flash_borrow(&transfers, &me, flashed, &pool));
        assert!(prices.is_empty());
        assert_eq!(storage::get_flash_reserved(e, &pool), flashed);
        let after = Pool::try_get(e, &pool).unwrap();
        assert_eq!(after, before);
        assert!(after.total_available >= flashed);
    });
}

/// After a flash borrow of the pool, the given request on it keeps the borrow reserved, covered and
/// registered, with at most one token in each transfer map.
fn after_a_flash_borrow_the_request_keeps_it(kind: &str, amount: i128) {
    after_a_flash_borrow_the_request_keeps(kind, amount, RESERVED | COVERED | REGISTERED);
}

/// The claims of `after_a_flash_borrow_the_request_keeps`, as `batch_parts_rules.rs` names them.
const RESERVED: u32 = 1;
const COVERED: u32 = 2;
const REGISTERED: u32 = 4;

/// `after_a_flash_borrow_the_request_keeps_it`, checking the claims in `claims`.
fn after_a_flash_borrow_the_request_keeps(kind: &str, amount: i128, claims: u32) {
    let registered = claims & REGISTERED != 0;
    let (f, me) = supply_side_fixture();
    let (e, pool) = (&f.e, f.usdc_pool_address.clone());
    let flashed = 5 * DEFAULT_DEPOSIT_AMOUNT;
    e.as_contract(&f.contract_id, || {
        assert!(Pool::try_get(e, &pool).unwrap().total_available >= flashed);
        storage::set_flash_reserved(e, &pool, flashed);
        let mut transfers = process_batch_opening(e, &me, &None);
        transfers.flash_borrow_request =
            Some(StandardRequest { amount: flashed, pool_address: pool.clone() });
        let mut prices = Map::new(e);
        let request = supply_side_request(kind, amount, &pool);
        process_batch_request(e, request, &me, &None, &mut transfers, &mut prices).unwrap();
        if registered {
            let held =
                transfers.flash_borrow_request.as_ref().map(|r| (r.amount, r.pool_address.clone()));
            assert_eq!(held, Some((flashed, pool.clone())), "a {kind} moved the flash borrow");
        }
        if claims & RESERVED != 0 {
            assert_eq!(storage::get_flash_reserved(e, &pool), flashed);
        }
        if claims & COVERED != 0 {
            assert!(Pool::try_get(e, &pool).unwrap().total_available >= flashed);
        }
        if registered {
            assert!(transfers.market_transfers.len() <= 1 && transfers.user_transfers.len() <= 1);
            assert!(transfers.referrer_fee_transfers.len() <= 1);
        }
    });
}

#[test]
fn prop_a_deposit_after_a_flash_borrow_keeps_it_reserved_and_registered() {
    after_a_flash_borrow_the_request_keeps_it("Deposit", 2 * DEFAULT_DEPOSIT_AMOUNT + 3);
}

#[test]
fn prop_a_deposit_after_a_flash_borrow_never_lowers_the_share_rate() {
    let (f, me) = supply_side_fixture();
    let (e, pool) = (&f.e, f.usdc_pool_address.clone());
    let flashed = 5 * DEFAULT_DEPOSIT_AMOUNT;
    e.as_contract(&f.contract_id, || {
        let before = Pool::try_get(e, &pool).unwrap();
        storage::set_flash_reserved(e, &pool, flashed);
        let mut transfers = process_batch_opening(e, &me, &None);
        transfers.flash_borrow_request =
            Some(StandardRequest { amount: flashed, pool_address: pool.clone() });
        let mut prices = Map::new(e);
        let deposit = supply_side_request("Deposit", 2 * DEFAULT_DEPOSIT_AMOUNT + 3, &pool);
        process_batch_request(e, deposit, &me, &None, &mut transfers, &mut prices).unwrap();
        let after = Pool::try_get(e, &pool).unwrap();
        assert!(after.total_j_tokens > before.total_j_tokens);
        assert!(share_rate_did_not_fall(&before, &after));
    });
}

/// `rate_not_lowered` of `batch_rules.rs`: the two cross products in `u128`, an overflowing left side
/// exceeding any right side, an overflowing right side or a negative total failing.
fn rate_not_lowered(before: (i128, i128), after: (i128, i128)) -> bool {
    let (Ok(s0), Ok(j0), Ok(s1), Ok(j1)) = (
        u128::try_from(before.0),
        u128::try_from(before.1),
        u128::try_from(after.0),
        u128::try_from(after.1),
    ) else {
        return false;
    };
    match s0.checked_mul(j1) {
        None => false,
        Some(right) => s1.checked_mul(j0).is_none_or(|left| left >= right),
    }
}

#[test]
fn prop_an_unsigned_product_for_a_factor_within_i128_is_its_host_product_fitting_or_not() {
    let e = soroban_sdk::Env::default();
    let host = |x: u128| I256::from_parts(&e, 0, 0, (x >> 64) as u64, x as u64);
    let operands =
        [0u128, 1, 3, 7, i64::MAX as u128, 1 << 64, 1 << 100, i128::MAX as u128, u128::MAX];
    let (mut fits, mut overflows) = (0, 0);
    for a in operands.into_iter().filter(|&a| a <= i128::MAX as u128) {
        for b in operands {
            let product = host(a).mul(&host(b));
            match a.checked_mul(b) {
                Some(x) => {
                    fits += 1;
                    assert_eq!(host(x), product, "{a}·{b}");
                }
                None => {
                    overflows += 1;
                    assert!(product > host(u128::MAX), "{a}·{b}");
                }
            }
        }
    }
    assert!(fits > 0 && overflows > 0);
}

#[test]
fn prop_a_deposits_cross_products_differ_by_those_of_its_increments() {
    let e = soroban_sdk::Env::default();
    let host = |x: i128| I256::from_i128(&e, x);
    let values = [i128::MIN, -7, 0, 1, 3, i64::MAX as i128, 1 << 100, i128::MAX];
    let mut seen = 0;
    for supply in values {
        for shares in values {
            for amount in values {
                for issued in values {
                    let (Some(s1), Some(j1)) =
                        (supply.checked_add(amount), shares.checked_add(issued))
                    else {
                        continue;
                    };
                    seen += 1;
                    let crossed = host(s1).mul(&host(shares)).sub(&host(supply).mul(&host(j1)));
                    let parts =
                        host(amount).mul(&host(shares)).sub(&host(supply).mul(&host(issued)));
                    assert_eq!(crossed, parts, "{supply} {shares} {amount} {issued}");
                }
            }
        }
    }
    assert!(seen > 0);
}

#[test]
fn prop_a_deposits_cross_products_keep_their_order_within_a_word() {
    let e = soroban_sdk::Env::default();
    let host = |x: u128| I256::from_parts(&e, 0, 0, (x >> 64) as u64, x as u64);
    let bound = i64::MAX as i128;
    let values = [1i128, 2, 3, 7, 1_000_003, 1 << 40, bound / 3, bound - 1, bound];
    let mut seen = 0;
    for supply in values.iter().copied().chain([2 * bound - 1, 2 * bound]) {
        for shares in values {
            for amount in values {
                let issued = shares.fixed_div_floor(supply, amount).unwrap();
                let (s1, j1) = ((supply + amount) as u128, (shares + issued) as u128);
                let right = host(supply as u128).mul(&host(j1));
                let left = host(s1).mul(&host(shares as u128));
                assert!(right <= left && left <= host(u128::MAX), "{supply} {shares} {amount}");
                seen += 1;
            }
        }
    }
    assert!(seen > 0);
}

#[test]
fn prop_a_deposit_at_its_floor_price_never_lowers_the_share_rate() {
    let bound = i64::MAX as i128;
    let values = [1i128, 2, 3, 7, 1_000_003, 1 << 40, bound / 3, bound - 1, bound];
    let mut seen = 0;
    for supply in values.iter().copied().chain([0, 2 * bound - 1, 2 * bound]) {
        for shares in values {
            for amount in values {
                let Some(issued) = shares.fixed_div_floor(supply, amount) else {
                    assert_eq!(supply, 0);
                    continue;
                };
                seen += 1;
                let after = (supply + amount, shares + issued);
                assert!(rate_not_lowered((supply, shares), after), "{supply} {shares} {amount}");
            }
        }
    }
    assert!(seen > 500);
}

#[test]
fn prop_a_withdrawal_after_a_flash_borrow_keeps_it_reserved_and_registered() {
    after_a_flash_borrow_the_request_keeps_it("Withdraw", 2 * DEFAULT_DEPOSIT_AMOUNT + 3);
}

#[test]
fn prop_added_collateral_after_a_flash_borrow_keeps_it_reserved_and_registered() {
    after_a_flash_borrow_the_request_keeps_it("AddCollateral", 2 * DEFAULT_DEPOSIT_AMOUNT + 3);
}

#[test]
fn prop_removed_collateral_after_a_flash_borrow_keeps_it_reserved_and_registered() {
    after_a_flash_borrow_the_request_keeps_it("RemoveCollateral", 2 * DEFAULT_DEPOSIT_AMOUNT + 3);
}

#[test]
fn prop_removed_collateral_after_a_flash_borrow_keeps_it_reserved_and_the_cash_covering_it() {
    let amount = 2 * DEFAULT_DEPOSIT_AMOUNT + 3;
    after_a_flash_borrow_the_request_keeps("RemoveCollateral", amount, RESERVED | COVERED);
}

#[test]
fn prop_removed_collateral_after_a_flash_borrow_keeps_it_registered_and_at_most_one_token_a_map() {
    let amount = 2 * DEFAULT_DEPOSIT_AMOUNT + 3;
    after_a_flash_borrow_the_request_keeps("RemoveCollateral", amount, REGISTERED);
}

#[test]
fn prop_removed_collateral_after_a_flash_borrow_keeps_it_reserved_at_its_amount() {
    let amount = 2 * DEFAULT_DEPOSIT_AMOUNT + 3;
    after_a_flash_borrow_the_request_keeps("RemoveCollateral", amount, RESERVED);
}

#[test]
fn prop_removed_collateral_after_a_flash_borrow_keeps_the_cash_covering_it() {
    let amount = 2 * DEFAULT_DEPOSIT_AMOUNT + 3;
    after_a_flash_borrow_the_request_keeps("RemoveCollateral", amount, COVERED);
}

#[test]
fn prop_a_batchs_first_flash_borrow_on_a_pool_that_can_pay_it_goes_through() {
    let (f, me) = two_pool_fixture();
    let (e, first, second) = (&f.e, f.usdc_pool_address.clone(), f.gold_pool_address.clone());
    let amount = 5 * DEFAULT_DEPOSIT_AMOUNT;
    e.as_contract(&f.contract_id, || {
        let mut transfers = process_batch_opening(e, &me, &None);
        let mut prices = Map::new(e);
        let outcome = process_batch_request(
            e,
            flash(amount, &first),
            &me,
            &None,
            &mut transfers,
            &mut prices,
        );
        assert_eq!(outcome, Ok(()));
        assert!(holds_only_its_flash_borrow(&transfers, &me, amount, &first));
        assert_eq!(storage::get_flash_reserved(e, &first), amount);
        assert_eq!(storage::get_flash_reserved(e, &second), 0);
        assert!(Pool::try_get(e, &first).unwrap().total_available >= amount);
    });
}

#[test]
fn prop_a_batchs_first_flash_borrow_on_a_pool_that_can_pay_it_is_never_refused() {
    let (f, me) = two_pool_fixture();
    let (e, first) = (&f.e, f.usdc_pool_address.clone());
    let amount = 5 * DEFAULT_DEPOSIT_AMOUNT;
    e.as_contract(&f.contract_id, || {
        let mut transfers = process_batch_opening(e, &me, &None);
        let mut prices = Map::new(e);
        let outcome = process_batch_request(
            e,
            flash(amount, &first),
            &me,
            &None,
            &mut transfers,
            &mut prices,
        );
        assert_eq!(outcome, Ok(()));
    });
}

#[test]
fn prop_a_batchs_first_flash_borrow_on_a_pool_that_can_pay_it_holds_it_reserved_and_registered() {
    let (f, me) = two_pool_fixture();
    let (e, first, second) = (&f.e, f.usdc_pool_address.clone(), f.gold_pool_address.clone());
    let amount = 5 * DEFAULT_DEPOSIT_AMOUNT;
    e.as_contract(&f.contract_id, || {
        let mut transfers = process_batch_opening(e, &me, &None);
        let mut prices = Map::new(e);
        let outcome = process_batch_request(
            e,
            flash(amount, &first),
            &me,
            &None,
            &mut transfers,
            &mut prices,
        );
        assert_eq!(outcome, Ok(()), "the run must reach the part's claim");
        assert!(holds_only_its_flash_borrow(&transfers, &me, amount, &first));
        assert!(prices.is_empty());
        assert_eq!(storage::get_flash_reserved(e, &first), amount);
        assert_eq!(storage::get_flash_reserved(e, &second), 0);
        assert!(Pool::try_get(e, &first).unwrap().total_available >= amount);
    });
}

#[test]
fn prop_a_batchs_second_flash_borrow_is_refused_as_already_registered() {
    let (f, me) = two_pool_fixture();
    let (e, first, second) = (&f.e, f.usdc_pool_address.clone(), f.gold_pool_address.clone());
    let amount = 5 * DEFAULT_DEPOSIT_AMOUNT;
    e.as_contract(&f.contract_id, || {
        storage::set_flash_reserved(e, &first, amount);
        let mut transfers = process_batch_opening(e, &me, &None);
        transfers.flash_borrow_request =
            Some(StandardRequest { amount, pool_address: first.clone() });
        let mut prices = Map::new(e);
        let outcome = process_batch_request(
            e,
            flash(amount, &second),
            &me,
            &None,
            &mut transfers,
            &mut prices,
        );
        assert_eq!(outcome, Err(MCError::FlashBorrowAlreadyRegistered));
    });
}
