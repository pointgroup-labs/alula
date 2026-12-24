//! `share_price_rules::a_deposit_issues_no_more_shares_than_its_net_amount_buys` restated on any pool
//! (`summaries::any_pool`) instead of `nondet_pool`, whose config is the default, so every fee, limit and flag it
//! reads is arbitrary. It runs on the summarized build but reaches no summary.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{certora_spec::summaries::any_pool, obligation::Obligation};

const LADDER_BOUND: i128 = 1 << 60;

/// **A deposit issues no more shares than its net amount buys at the pool's price**, whatever its fee, for
/// supply, shares and amount each in `1..=2^60`.
#[rule]
pub fn a_deposit_issues_no_more_shares_than_its_net_amount_buys_at_any_fee() {
    let e = Env::default();
    let pool = any_pool(&e);
    let supply = pool.total_supply();
    cvlr_assume!(supply.is_ok());
    let (supply, shares) = (supply.unwrap(), pool.total_j_tokens);
    cvlr_assume!(0 < supply && supply <= LADDER_BOUND && 0 < shares && shares <= LADDER_BOUND);
    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= LADDER_BOUND);

    let result = Obligation::new(&e).deposit(&e, &pool, amount, &None);
    cvlr_assume!(result.is_ok());
    let result = result.unwrap();

    cvlr_assert!(result.j_tokens_to_issue * supply <= result.deposited * shares);
}
