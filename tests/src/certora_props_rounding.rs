//! Native twins of the rounding rules (`conversion_rules.rs`). The four conversion twins state where the
//! remainder lands (debt up, credit down) without naming ceil or floor, so a conversion rounding the wrong way
//! fails them. `prop_a_deposit_is_credited_no_more_than_the_amount_supplied` holds only once shares exist.
#![cfg(test)]

use market::pool::{Pool, PoolConfig};
use soroban_sdk::{Address, Env, String as SorobanString, testutils::Address as _};

fn pool_with(
    e: &Env,
    address: &Address,
    shares: (i128, i128),
    available: i128,
    borrowed: i128,
) -> Pool {
    let (j_tokens, d_tokens) = shares;
    Pool {
        pool_address: address.clone(),
        token_address: address.clone(),
        token_symbol: SorobanString::from_str(e, "S"),
        token_decimals: 7,
        total_borrowed: borrowed,
        total_d_tokens: d_tokens,
        total_j_tokens: j_tokens,
        total_available: available,
        total_collateral: 0,
        name: SorobanString::from_str(e, "N"),
        config: PoolConfig::default(),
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

/// A grid of share counts and token totals that includes ratios inexact both ways: at a share rate of
/// exactly one the conversions divide out cleanly, so a property below would hold for the wrong reason.
fn rates() -> Vec<(i128, i128)> {
    let shares = [1i128, 2, 3, 7, 1_000_003, 999_999_999];
    let tokens = [0i128, 1, 2, 3, 13, 1_000_000, 1_000_003, 999_999_999];
    let mut out = Vec::new();
    for &share in &shares {
        for &token in &tokens {
            out.push((share, token));
        }
    }
    out
}

fn amounts() -> Vec<i128> {
    vec![0, 1, 2, 3, 7, 13, 997, 1_000_000, 999_999_999]
}

#[test]
fn prop_a_borrow_records_a_debt_no_smaller_than_the_amount_borrowed() {
    let e = Env::default();
    let address = Address::generate(&e);
    let mut rounded_up = 0;
    for (d_tokens, borrowed) in rates() {
        let pool = pool_with(&e, &address, (0, d_tokens), 0, borrowed);
        for amount in amounts() {
            let Ok((_, debt_recorded)) = pool.compute_d_tokens_from_tokens_ceil(&e, amount) else {
                continue;
            };
            assert!(
                debt_recorded >= amount,
                "borrowing {amount} against {d_tokens}/{borrowed} recorded {debt_recorded}"
            );
            if debt_recorded > amount {
                rounded_up += 1;
            }
        }
    }
    assert!(rounded_up > 0, "no borrow ever rounded up, so the bound never bound");
}

#[test]
fn prop_a_deposit_is_credited_no_more_than_the_amount_supplied() {
    let e = Env::default();
    let address = Address::generate(&e);
    let mut rounded_down = 0;
    for (j_tokens, supply) in rates() {
        if j_tokens == 0 {
            continue;
        }
        let pool = pool_with(&e, &address, (j_tokens, 0), supply, 0);
        for amount in amounts() {
            let Ok((_, supply_recorded)) = pool.compute_j_tokens_from_tokens_floor(&e, amount)
            else {
                continue;
            };
            assert!(
                supply_recorded <= amount,
                "depositing {amount} into {j_tokens}/{supply} credited {supply_recorded}"
            );
            if supply_recorded < amount {
                rounded_down += 1;
            }
        }
    }
    assert!(rounded_down > 0, "no deposit ever rounded down, so the bound never bound");
}

#[test]
fn prop_the_shares_burned_for_a_withdrawal_are_worth_at_least_the_withdrawal() {
    let e = Env::default();
    let address = Address::generate(&e);
    let mut rounded_up = 0;
    for (j_tokens, supply) in rates() {
        let pool = pool_with(&e, &address, (j_tokens, 0), supply, 0);
        for amount in amounts() {
            if amount > pool.total_supply().unwrap() {
                continue;
            }
            let Ok(burned) = pool.compute_j_tokens_from_tokens_ceil(amount) else { continue };
            let Ok(worth) = pool.compute_tokens_from_j_tokens_floor(&e, burned) else { continue };
            assert!(
                worth >= amount,
                "withdrawing {amount} from {j_tokens}/{supply} burned {burned} worth {worth}"
            );
            if worth > amount {
                rounded_up += 1;
            }
        }
    }
    assert!(
        rounded_up > 0,
        "no withdrawal ever burned more than it took, so the bound never bound"
    );
}

#[test]
fn prop_the_shares_burned_for_a_repayment_are_worth_at_most_the_repayment() {
    let e = Env::default();
    let address = Address::generate(&e);
    let mut rounded_down = 0;
    for (d_tokens, borrowed) in rates() {
        let pool = pool_with(&e, &address, (0, d_tokens), 0, borrowed);
        for amount in amounts() {
            if amount > borrowed {
                continue;
            }
            let Ok(burned) = pool.compute_d_tokens_from_tokens_floor(amount) else { continue };
            let Ok(cleared) = pool.compute_tokens_from_d_tokens_ceil(&e, burned) else { continue };
            assert!(
                cleared <= amount,
                "repaying {amount} against {d_tokens}/{borrowed} burned {burned} clearing \
                 {cleared}"
            );
            if cleared < amount {
                rounded_down += 1;
            }
        }
    }
    assert!(
        rounded_down > 0,
        "no repayment ever cleared less than it paid, so the bound never bound"
    );
}

#[test]
fn prop_the_borrowing_headroom_never_takes_utilization_past_its_limit() {
    let e = Env::default();
    let address = Address::generate(&e);
    let mut binding = 0;
    for available in [1i128, 3, 97, 9_999, 10_000, 10_001, 123_457, 10_000_000] {
        for borrowed in [0i128, 1, 2, 7, 4_999, available / 3, available] {
            for limit in [0i128, 1, 100, 5_000, 9_000, 9_999, 10_000] {
                let mut pool = pool_with(&e, &address, (0, 0), available, borrowed);
                pool.config.health_config.utilization_ratio_limit_bps = limit;
                if pool.compute_utilization_ratio_bps().unwrap() > limit {
                    continue;
                }
                let headroom = pool.compute_available_utilization_ratio_capped_borrow(&e).unwrap();
                if headroom > pool.total_available().unwrap() {
                    continue;
                }
                let after =
                    pool_with(&e, &address, (0, 0), available - headroom, borrowed + headroom);
                let utilization = after.compute_utilization_ratio_bps().unwrap();
                assert!(
                    utilization <= limit,
                    "borrowing the {headroom} of headroom on {borrowed}/{available} reached \
                     {utilization} against a limit of {limit}"
                );
                if headroom > 0 && utilization == limit {
                    binding += 1;
                }
            }
        }
    }
    assert!(binding > 0, "the headroom never reached the limit, so the bound never bound");
}

/// The state the deposit bound has to exclude: no shares outstanding but supply still in the pool,
/// where the first depositor is credited the stranded supply on top of its own.
#[test]
fn a_deposit_into_a_pool_with_no_shares_is_credited_the_stranded_supply() {
    let e = Env::default();
    let address = Address::generate(&e);
    let pool = pool_with(&e, &address, (0, 0), 13, 0);

    let (_, supply_recorded) = pool.compute_j_tokens_from_tokens_floor(&e, 7).unwrap();

    assert_eq!(supply_recorded, 20, "the stranded 13 were not credited to the depositor");
}
