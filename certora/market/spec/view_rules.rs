//! Read-shaped entry points, the fee-beneficiary setters, and the pool-list facts `get_market_data` relies on.
//! `simulate_withdraw` (`tests/src/withdraw.rs`) and `refresh_obligation` accrue and persist interest, but move no
//! position.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use soroban_sdk::Env;

use crate::{
    certora_spec::external::plan_fee_payouts,
    constants::{MAX_IR_MODIFIER, MIN_IR_MODIFIER},
    obligation::{DepositPosition, Obligation, ObligationKey},
    pool::Pool,
    processors::{process_refresh_obligation, process_simulate_withdraw},
    spec_helpers::{nondet_address, nondet_pool},
    storage,
};

/// An obligation holding one deposit of 1 to all the pool's shares and up to `i64::MAX` collateral, in a
/// `nondet_pool`, its token at its own address, with no withdraw fee, positive shares within `i64::MAX`, take-rate
/// fees within its cash, and a rate modifier in the controller's band, so a refresh can accrue: at `nondet_pool`'s
/// modifier of 0, below the band, a refresh accrues nothing.
fn seeded_position(e: &Env) -> (ObligationKey, soroban_sdk::Address) {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.config.fee_config.withdraw_fee_bps = 0;
    pool.interest_rate_modifier_bps = nondet();
    cvlr_assume!(
        MIN_IR_MODIFIER <= pool.interest_rate_modifier_bps
            && pool.interest_rate_modifier_bps <= MAX_IR_MODIFIER
    );
    cvlr_assume!(pool.total_j_tokens > 0 && pool.total_j_tokens <= i64::MAX as i128);
    cvlr_assume!(pool.take_rate_fees_sum <= pool.total_available);
    cvlr_assume!(pool.last_accrual_timestamp <= e.ledger().timestamp());
    storage::set_pool(e, &pool.pool_address, &pool);

    let key = ObligationKey::new(nondet_address(e));
    let mut obligation = Obligation::new(e);
    let (j_tokens, collateral): (i128, i128) = (nondet(), nondet());
    cvlr_assume!(0 < j_tokens && j_tokens <= pool.total_j_tokens);
    // Collateral is free, not 0, so a write that clears it is visible to the position rules.
    cvlr_assume!(0 <= collateral && collateral <= i64::MAX as i128);
    obligation.deposits.set(
        pool.pool_address.clone(),
        DepositPosition {
            j_tokens,
            collateral,
            originally_deposited: 0,
            last_scarcity_withdraw_ts: 0,
        },
    );
    obligation.positions_count = 1;
    obligation.set(e, &key);

    (key, pool.pool_address)
}

/// **Simulating a withdrawal of up to `i64::MAX` from `seeded_position` leaves the deposit's shares and
/// collateral where they were**, though the simulation accrues interest, a write.
#[rule]
pub fn simulating_a_withdrawal_moves_no_position() {
    let e = Env::default();
    let (key, pool_address) = seeded_position(&e);

    let before = Obligation::try_get(&e, &key).unwrap().deposits.get(pool_address.clone()).unwrap();

    let amount: i128 = nondet();
    cvlr_assume!(0 < amount && amount <= i64::MAX as i128);
    let _ = process_simulate_withdraw(&e, &key, &pool_address, amount, &None);

    let after = Obligation::try_get(&e, &key).unwrap().deposits.get(pool_address).unwrap();

    cvlr_assert!(after.j_tokens == before.j_tokens);
    cvlr_assert!(after.collateral == before.collateral);
}

/// **A successful refresh of `seeded_position` leaves the deposit's shares and collateral where they were**: it
/// is permissionless, so it must only accrue.
#[rule]
pub fn refreshing_an_obligation_moves_no_position() {
    let e = Env::default();
    let (key, pool_address) = seeded_position(&e);

    let before = Obligation::try_get(&e, &key).unwrap().deposits.get(pool_address.clone()).unwrap();

    cvlr_assume!(process_refresh_obligation(&e, key.clone()).is_ok());

    let after = Obligation::try_get(&e, &key).unwrap().deposits.get(pool_address).unwrap();

    cvlr_assert!(after.j_tokens == before.j_tokens);
    cvlr_assert!(after.collateral == before.collateral);
}

/// **A successful refresh of `seeded_position` never lowers its pool's share rate**: the share count stays and
/// the supply does not fall, stated without the cross product, which interest can push past `i128`.
#[rule]
pub fn refreshing_an_obligation_never_lowers_the_share_rate() {
    let e = Env::default();
    let (key, pool_address) = seeded_position(&e);

    let before = Pool::try_get(&e, &pool_address).unwrap();
    let (supply_before, shares_before) = (before.total_supply().unwrap(), before.total_j_tokens);

    cvlr_assume!(process_refresh_obligation(&e, key).is_ok());

    let after = Pool::try_get(&e, &pool_address).unwrap();
    cvlr_assert!(after.total_j_tokens == shares_before);
    cvlr_assert!(after.total_supply().unwrap() >= supply_before);
}

use soroban_sdk::{Address, Map, String as SorobanString};

use crate::{
    certora_spec::auth_model::is_auth,
    contract::{Market as _, MarketContract},
    error::MCError,
    storage::MarketStatus,
};

/// A stored `nondet_pool`, accrued this ledger, whose asset carries a pinned price in `1..=i64::MAX`, the feed's
/// answer until a rule pins another (`external::pin_price`). The key is set to the token because
/// `process_initialize_pool` derives it that way, so no reachable pool has them differ.
fn priced_pool(e: &Env) -> (Address, i128) {
    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.token_decimals = 7;
    pool.last_accrual_timestamp = e.ledger().timestamp();

    let price: i128 = nondet();
    cvlr_assume!(0 < price && price <= i64::MAX as i128);
    crate::certora_spec::external::pin_price(e, &pool.token_address, price);
    storage::set_pool(e, &pool.pool_address, &pool);

    (pool.pool_address, price)
}

/// A stored `nondet_pool`, its token at its own address and accrued this ledger, with operation fees in
/// `0..=i64::MAX`, one standing beneficiary at 10 000 bps, and an admin to rewrite it. The insurance fund is seeded
/// because `process_distribute_pool_fees` reads it unconditionally.
pub(crate) fn pool_with_operation_fees(e: &Env) -> (Address, Address) {
    let admin = nondet_address(e);
    storage::set_admin(e, &admin);
    storage::set_insurance_fund(e, &nondet_address(e));

    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.last_accrual_timestamp = e.ledger().timestamp();
    cvlr_assume!(pool.operation_fees_sum >= 0 && pool.operation_fees_sum <= i64::MAX as i128);

    let mut incumbent: Map<Address, u32> = Map::new(e);
    incumbent.set(nondet_address(e), 10_000);
    pool.config.fee_config.operation_fee_beneficiaries = Some(incumbent);
    storage::set_pool(e, &pool.pool_address, &pool);

    (admin, pool.pool_address)
}

/// Whether the stored pool holds exactly this cash, these shares and these two fee buckets, and no debt or
/// collateral, for pinning a witness to its native run's values (`tests/src/certora_witnesses.rs`).
fn stored_pool_holds(
    e: &Env,
    pool_address: &Address,
    cash: i128,
    shares: i128,
    fees: (i128, i128),
) -> bool {
    let pool = Pool::try_get(e, pool_address).unwrap();
    pool.total_available == cash
        && pool.total_j_tokens == shares
        && pool.total_borrowed == 0
        && pool.total_d_tokens == 0
        && pool.total_collateral == 0
        && (pool.operation_fees_sum, pool.take_rate_fees_sum) == fees
}

/// Every global `process_get_global_state` reads, for an active owned market of four positions at a zero
/// collateral floor, a 9 500-bps insolvency LTV, no queue delay and no bad-debt lock. Each one panics when unset,
/// so `get_market_data` is unreachable without all twelve.
fn seeded_market_globals(e: &Env) {
    storage::set_name(e, &SorobanString::from_bytes(e, b"M"));
    storage::set_admin(e, &nondet_address(e));
    storage::set_oracle(e, &nondet_address(e));
    storage::set_deployer(e, &nondet_address(e));
    storage::set_insurance_fund(e, &nondet_address(e));
    storage::set_market_status(e, &MarketStatus::Active);
    storage::set_is_owned(e, true);
    storage::set_max_positions(e, 4);
    storage::set_min_collateral_value_cents(e, 0);
    storage::set_insolvency_ltv_bps(e, 9_500);
    storage::set_update_in_queue_period(e, 0);
    storage::set_bad_debt_lock_d(e, 0);
}

/// **Reading a pool's oracle price moves none of its totals or fee sums.** Not storage-free: the pool read extends
/// its entry's TTL.
#[rule]
pub fn reading_a_pools_oracle_price_moves_no_pool_total() {
    let e = Env::default();
    let (pool_address, _) = priced_pool(&e);

    let before = Pool::try_get(&e, &pool_address).unwrap();
    let _ = MarketContract::get_pool_asset_oracle_price(e.clone(), pool_address.clone());
    let after = Pool::try_get(&e, &pool_address).unwrap();

    cvlr_assert!(after.total_available == before.total_available);
    cvlr_assert!(after.total_borrowed == before.total_borrowed);
    cvlr_assert!(after.total_j_tokens == before.total_j_tokens);
    cvlr_assert!(after.total_d_tokens == before.total_d_tokens);
    cvlr_assert!(after.total_collateral == before.total_collateral);
    cvlr_assert!(after.take_rate_fees_sum == before.take_rate_fees_sum);
    cvlr_assert!(after.operation_fees_sum == before.operation_fees_sum);
}

/// **A pool's oracle price follows the feed from one call to the next**, in the same ledger: no price outlives
/// the invocation that read it (`oracle::Prices`), so after a positive first answer a moved price is answered at
/// once, and a non-positive one is refused with `NonPositiveOraclePrice`; each pin is stamped now.
#[rule]
pub fn a_pools_oracle_price_follows_the_feed_from_one_call_to_the_next() {
    let e = Env::default();
    let (pool_address, price) = priced_pool(&e);
    let first = MarketContract::get_pool_asset_oracle_price(e.clone(), pool_address.clone());

    let moved: i128 = nondet();
    crate::certora_spec::external::pin_price(&e, &pool_address, moved);
    let second = MarketContract::get_pool_asset_oracle_price(e.clone(), pool_address);

    cvlr_assert!(first == Ok(price));
    cvlr_assert!(
        second == if moved > 0 { Ok(moved) } else { Err(MCError::NonPositiveOraclePrice) }
    );
}

/// **An address with no stored pool has no price**: the getter refuses with `PoolDoesNotExist` rather than
/// quoting the feed for an address the market does not account for.
#[rule]
pub fn an_unlisted_pool_has_no_oracle_price() {
    let e = Env::default();
    let stranger = nondet_address(&e);
    // The prover's initial storage is arbitrary, so "no stored pool" has to be said.
    cvlr_assume!(!storage::pool_exists(&e, &stranger));

    cvlr_assert!(
        MarketContract::get_pool_asset_oracle_price(e.clone(), stranger)
            == Err(MCError::PoolDoesNotExist)
    );
}

/// **The modeled oracle scale's power of ten fits `i128`.** A control on the model, not the contract:
/// `certora-oracle-model` stores one scale per run, assumed at most 38, and the contract's collateral-floor
/// calculation refuses a larger one with `OracleDecimalsUnsupported`.
#[rule]
pub fn a_modeled_oracle_scale_never_overflows_the_price_factor() {
    let e = Env::default();
    let decimals = MarketContract::get_oracle_price_decimals(e.clone());

    cvlr_assert!(i128::checked_pow(10, decimals).is_some());
}

/// The codes the market data refuses with when every listed pool is stored: an overflow, a negative APR
/// (`InvalidInputAmount`, which a stored pool's rate modifier or curve can make), or one of the oracle's
/// three refusals for a pool's feed, the view's answer for a stale or unknown feed.
pub(crate) fn is_a_market_data_refusal(error: MCError) -> bool {
    matches!(
        error,
        MCError::OverOrUnderflow
            | MCError::InvalidInputAmount
            | MCError::OracleDoesNotKnowAssetPrice
            | MCError::NonPositiveOraclePrice
            | MCError::OracleStalePrice
    )
}

/// **The market data returns as many entries as the market lists pools, or refuses with an `is_a_market_data_refusal`
/// code**, after two priced pools join the list. Needs `certora-oracle-model`: the assembly reads the feed's
/// decimals. Its loop has no bound, so it is closed by induction over `modular_admin_rules`' market-data passes, not
/// by its own run.
#[rule]
pub fn the_market_data_reports_every_pool_the_market_lists() {
    let e = Env::default();
    seeded_market_globals(&e);
    let (first, _) = priced_pool(&e);
    let (second, _) = priced_pool(&e);
    cvlr_assume!(first != second);
    storage::register_pool(&e, &first);
    storage::register_pool(&e, &second);

    match MarketContract::get_market_data(e.clone()) {
        Ok(data) => cvlr_assert!(data.pools_data.len() == storage::get_all_pools(&e).len()),
        // A refusal is acceptable; reporting a short list as complete is not.
        Err(error) => cvlr_assert!(is_a_market_data_refusal(error)),
    }
}

/// Reachability: the market data completes after two priced pools join the list, so
/// `the_market_data_reports_every_pool_the_market_lists` and the two-pool case of
/// `the_market_data_reports_each_pool_at_the_address_it_is_listed_under` are not vacuous. Needs the model.
#[rule]
pub fn a_completed_market_data_read_is_reachable() {
    let e = Env::default();
    seeded_market_globals(&e);
    let (first, _) = priced_pool(&e);
    let (second, _) = priced_pool(&e);
    cvlr_assume!(first != second);
    storage::register_pool(&e, &first);
    storage::register_pool(&e, &second);

    cvlr_satisfy!(MarketContract::get_market_data(e.clone()).is_ok());
}

/// **Construction removes no pool entry.** With
/// `lifecycle_rules::constructing_a_market_neither_adds_a_pool_nor_queues_a_change` (the list's raw entry unchanged
/// at `sound_params`), construction keeps every listed pool stored, which `get_market_data` relies on: a listed pool
/// without an entry fails it with `InternalError`.
#[rule]
pub fn constructing_a_market_removes_no_pool_entry() {
    let e = Env::default();
    let pool_address = nondet_address(&e);
    cvlr_assume!(storage::pool_exists(&e, &pool_address));
    let params = crate::storage::MarketInitParams {
        max_positions: nondet(),
        min_collateral_value_cents: nondet(),
        insolvency_ltv_bps: nondet(),
        update_in_queue_period: nondet(),
        is_owned: nondet(),
        bad_debt_lock_d: nondet(),
    };

    let _ = MarketContract::__constructor(
        e.clone(),
        SorobanString::from_bytes(&e, b"M"),
        nondet_address(&e),
        nondet_address(&e),
        nondet_address(&e),
        nondet_address(&e),
        params,
    );

    cvlr_assert!(storage::pool_exists(&e, &pool_address));
}

/// **Writing a pool keeps every stored pool stored, and stores the one written.** `storage::set_pool` is a pool entry's
/// one writer and nothing removes one (`a_pool_entry_and_the_pool_list_are_written_only_by_their_accessors`, a test
/// over the sources): with the rules around it, every listed pool keeps a stored entry.
#[rule]
pub fn writing_a_pool_keeps_every_stored_pool_stored() {
    let e = Env::default();
    let other = nondet_address(&e);
    let stored = storage::pool_exists(&e, &other);
    let address = nondet_address(&e);

    storage::set_pool(&e, &address, &nondet_pool(&e));

    cvlr_assert!(!stored || storage::pool_exists(&e, &other));
    cvlr_assert!(storage::pool_exists(&e, &address));
}

/// **A pool write stores the pool under its own address.** `Pool::set` is `storage::set_pool`'s one caller
/// (`a_pool_entry_and_the_pool_list_are_written_only_by_their_accessors`, a test over the sources), so every
/// stored entry reports the address it is stored under, as the modular build's `steps::get_pool` draws it.
#[rule]
pub fn writing_a_pool_stores_it_under_its_own_address() {
    let e = Env::default();
    let pool = nondet_pool(&e);

    pool.set(&e);

    let stored = storage::get_pool(&e, &pool.pool_address);
    cvlr_assert!(stored.is_some_and(|stored| stored.pool_address == pool.pool_address));
}

/// **Creating a pool keeps every listed pool at its index, and its entry.** `register_pool`'s one caller,
/// `Pool::register`, is called only at creation (`a_pool_entry_and_the_pool_list_are_written_only_by_their_accessors`);
/// with `creating_a_pool_writes_the_created_pool_and_lists_it_or_refuses_an_existing_one` (the created pool stored
/// and appended, or nothing listed), creation keeps every listed pool stored.
#[rule]
pub fn creating_a_pool_keeps_every_listed_pool_where_it_was() {
    let e = Env::default();
    let listed = storage::get_all_pools(&e);
    let index: u32 = nondet();
    cvlr_assume!(index < listed.len());
    let pool_address = listed.get(index).unwrap();
    let stored = storage::pool_exists(&e, &pool_address);
    let config = nondet_pool(&e).config;

    let _ = crate::processors::process_initialize_pool(&e, &nondet_address(&e), &config);

    cvlr_assert!(storage::get_all_pools(&e).get(index) == Some(pool_address.clone()));
    cvlr_assert!(!stored || storage::pool_exists(&e, &pool_address));
}

/// **Assembling the market data moves none of a listed pool's totals or fee sums**, for one priced pool appended to
/// the list. `get_market_data` is documented for simulation only and is not storage-free: its pool reads extend their
/// entries' TTLs. Needs `certora-oracle-model`; closed by induction over `modular_admin_rules`' market-data passes,
/// not by its own run.
#[rule]
pub fn assembling_the_market_data_moves_no_pool_total() {
    let e = Env::default();
    seeded_market_globals(&e);
    let (pool_address, _) = priced_pool(&e);
    storage::register_pool(&e, &pool_address);

    let before = Pool::try_get(&e, &pool_address).unwrap();
    let _ = MarketContract::get_market_data(e.clone());
    let after = Pool::try_get(&e, &pool_address).unwrap();

    cvlr_assert!(after.total_available == before.total_available);
    cvlr_assert!(after.total_borrowed == before.total_borrowed);
    cvlr_assert!(after.total_j_tokens == before.total_j_tokens);
    cvlr_assert!(after.total_d_tokens == before.total_d_tokens);
    cvlr_assert!(after.total_collateral == before.total_collateral);
    cvlr_assert!(after.take_rate_fees_sum == before.take_rate_fees_sum);
    cvlr_assert!(after.operation_fees_sum == before.operation_fees_sum);
}

/// **Only the admin can redirect a pool's operation fees**: a call with an empty map demands the admin's
/// authorization on every path. The other half of where a pool's fees go; `auth_rules.rs` gates the take-rate map.
#[rule]
pub fn only_the_admin_can_redirect_the_operation_fees() {
    let e = Env::default();
    let (admin, pool_address) = pool_with_operation_fees(&e);

    let _ = MarketContract::set_operation_fees_beneficiaries(e.clone(), pool_address, Map::new(&e));

    cvlr_assert!(is_auth(&admin));
}

/// **A successful operation-fee redirection stores the incoming map, and empties the bucket when the payout lands
/// or leaves it whole when it is refused**, for one beneficiary at 10 000 bps replacing another over a positive
/// bucket.
#[rule]
pub fn redirecting_the_operation_fees_empties_the_bucket_first() {
    redirecting_the_operation_fees_empties_the_bucket_first_when(nondet());
}

/// The rule above with every payout's answer fixed: its two parts on another build.
pub fn redirecting_the_operation_fees_empties_the_bucket_first_when(received: bool) {
    let e = Env::default();
    plan_fee_payouts(&e, received);
    let (admin, pool_address) = pool_with_operation_fees(&e);
    cvlr_assume!(is_auth(&admin));
    let standing = Pool::try_get(&e, &pool_address).unwrap().operation_fees_sum;
    cvlr_assume!(standing > 0);

    let mut incoming: Map<Address, u32> = Map::new(&e);
    incoming.set(nondet_address(&e), 10_000);
    cvlr_assume!(
        MarketContract::set_operation_fees_beneficiaries(
            e.clone(),
            pool_address.clone(),
            incoming.clone()
        )
        .is_ok()
    );

    let after = Pool::try_get(&e, &pool_address).unwrap();
    cvlr_assert!(after.operation_fees_sum == if received { 0 } else { standing });
    cvlr_assert!(after.config.fee_config.operation_fee_beneficiaries == Some(incoming));
}

/// Up to two beneficiaries' worth of entries, the empty map included.
pub(crate) fn any_entry_count() -> u32 {
    let entries: u32 = nondet();
    cvlr_assume!(entries <= 2);
    entries
}

/// `entries` distinct beneficiaries, at most two, whose shares do not add up to 10 000 bps.
pub(crate) fn shares_short_of_the_whole(e: &Env, entries: u32) -> Map<Address, u32> {
    let (first, second) = (nondet_address(e), nondet_address(e));
    cvlr_assume!(first != second);
    let (first_share, second_share): (u32, u32) = (nondet(), nondet());

    let mut shares: Map<Address, u32> = Map::new(e);
    let mut sum = 0u64;
    if entries >= 1 {
        shares.set(first, first_share);
        sum += first_share as u64;
    }
    if entries == 2 {
        shares.set(second, second_share);
        sum += second_share as u64;
    }
    cvlr_assume!(sum != 10_000);
    shares
}

/// **The admin's operation-fee map of at most two beneficiaries whose shares miss 10 000 bps is refused with
/// `InvalidLoanPoolConfig`, and the standing map survives**, over `pool_with_operation_fees`, the empty map included.
#[rule]
pub fn operation_fee_shares_must_add_up_to_the_whole() {
    operation_fee_shares_short_of_the_whole_are_refused(any_entry_count());
}

/// The rule above over a map of exactly `entries` beneficiaries; `modular_view_rules.rs` splits the rule in three
/// over a copy with the config check summarized.
pub fn operation_fee_shares_short_of_the_whole_are_refused(entries: u32) {
    let e = Env::default();
    let (admin, pool_address) = pool_with_operation_fees(&e);
    cvlr_assume!(is_auth(&admin));

    let shares = shares_short_of_the_whole(&e, entries);

    let standing =
        Pool::try_get(&e, &pool_address).unwrap().config.fee_config.operation_fee_beneficiaries;
    let outcome =
        MarketContract::set_operation_fees_beneficiaries(e.clone(), pool_address.clone(), shares);

    cvlr_assert!(outcome == Err(MCError::InvalidLoanPoolConfig));
    cvlr_assert!(
        Pool::try_get(&e, &pool_address).unwrap().config.fee_config.operation_fee_beneficiaries
            == standing
    );
}

/// Reachability: an authorized admin whose shares add up gets the new map stored. Its pool is the native
/// `witness_a_redirection_of_the_operation_fees_is_reachable`'s.
#[rule]
pub fn a_redirection_of_the_operation_fees_is_reachable() {
    let e = Env::default();
    let (admin, pool_address) = pool_with_operation_fees(&e);
    cvlr_assume!(is_auth(&admin));
    cvlr_assume!(stored_pool_holds(&e, &pool_address, 1_000, 0, (50, 0)));

    let mut incoming: Map<Address, u32> = Map::new(&e);
    incoming.set(nondet_address(&e), 10_000);

    cvlr_satisfy!(
        MarketContract::set_operation_fees_beneficiaries(
            e.clone(),
            pool_address.clone(),
            incoming.clone()
        )
        .is_ok()
            && Pool::try_get(&e, &pool_address)
                .unwrap()
                .config
                .fee_config
                .operation_fee_beneficiaries
                == Some(incoming)
    );
}

/// **A successful `get_pool_data` on a `priced_pool` reports the pool and the price the other two getters report**,
/// and adjusted cash no larger than the raw. This getter does not accrue, so its rates are as stale as the pool it
/// embeds.
#[rule]
pub fn the_pool_data_getter_agrees_with_the_pool_and_the_price_it_reports() {
    let e = Env::default();
    let (pool_address, _) = priced_pool(&e);

    let data = MarketContract::get_pool_data(e.clone(), pool_address.clone());
    let pool = MarketContract::get_pool(e.clone(), pool_address.clone());
    let price = MarketContract::get_pool_asset_oracle_price(e.clone(), pool_address);

    if let Ok(data) = data {
        cvlr_assert!(pool == Ok(data.pool.clone()));
        cvlr_assert!(price == Ok(data.oracle_asset_price));
        // The take-rate bucket is carved out of the raw balance, so the advertised figure is never
        // the larger of the two.
        cvlr_assert!(data.total_available_adjusted <= data.pool.total_available);
    }
}

/// **The market data holds one entry per listed pool, each carrying the address listed at its index, or refuses
/// with an `is_a_market_data_refusal` code**, after two or three priced pools join the standing list. Needs the
/// model; closed by induction over `modular_admin_rules`' market-data passes, not by its own run.
#[rule]
pub fn the_market_data_reports_each_pool_at_the_address_it_is_listed_under() {
    let e = Env::default();
    seeded_market_globals(&e);
    let (first, _) = priced_pool(&e);
    let (second, _) = priced_pool(&e);
    cvlr_assume!(first != second);
    storage::register_pool(&e, &first);
    storage::register_pool(&e, &second);
    if nondet::<bool>() {
        let (third, _) = priced_pool(&e);
        cvlr_assume!(third != first && third != second);
        storage::register_pool(&e, &third);
    }

    let listed = storage::get_all_pools(&e);
    let index: u32 = nondet();
    cvlr_assume!(index < listed.len());
    match MarketContract::get_market_data(e.clone()) {
        Ok(data) => {
            cvlr_assert!(data.pools_data.len() == listed.len());
            cvlr_assert!(
                data.pools_data.get(index).unwrap().pool.pool_address == listed.get(index).unwrap()
            );
        }
        Err(error) => cvlr_assert!(is_a_market_data_refusal(error)),
    }
}

/// Reachability: the pool-data getter completes on a `priced_pool`, so
/// `the_pool_data_getter_agrees_with_the_pool_and_the_price_it_reports` is not vacuous. Its totals are the native
/// `witness_a_completed_pool_data_read_is_reachable`'s; the price, only read, stays free.
#[rule]
pub fn a_completed_pool_data_read_is_reachable() {
    let e = Env::default();
    let (pool_address, _) = priced_pool(&e);
    cvlr_assume!(stored_pool_holds(&e, &pool_address, 1_000, 1_000, (0, 0)));

    cvlr_satisfy!(MarketContract::get_pool_data(e.clone(), pool_address).is_ok());
}

/// **`get_global_state`, `get_market_queued_in_update` and `get_user_obligation` move none of a pool's totals or
/// fee sums.**
#[rule]
pub fn the_plain_readers_move_no_pool_total() {
    let e = Env::default();
    let (pool_address, _) = priced_pool(&e);
    let key = crate::obligation::ObligationKey::new(nondet_address(&e));

    let before = Pool::try_get(&e, &pool_address).unwrap();
    let _ = MarketContract::get_global_state(e.clone());
    let _ = MarketContract::get_market_queued_in_update(e.clone());
    let _ = MarketContract::get_user_obligation(e.clone(), key);
    let after = Pool::try_get(&e, &pool_address).unwrap();

    cvlr_assert!(after.total_available == before.total_available);
    cvlr_assert!(after.total_borrowed == before.total_borrowed);
    cvlr_assert!(after.total_j_tokens == before.total_j_tokens);
    cvlr_assert!(after.total_d_tokens == before.total_d_tokens);
    cvlr_assert!(after.total_collateral == before.total_collateral);
    cvlr_assert!(after.take_rate_fees_sum == before.take_rate_fees_sum);
    cvlr_assert!(after.operation_fees_sum == before.operation_fees_sum);
}

/// A stored `nondet_pool`, its token at its own address and accrued this ledger, with take-rate fees in
/// `0..=i64::MAX`, one standing beneficiary at 10 000 bps, no flash reservation, and an admin to rewrite it. The
/// setter distributes before it validates, so the bucket and the insurance fund are both seeded.
pub(crate) fn pool_with_take_rate_fees(e: &Env) -> (Address, Address) {
    let admin = nondet_address(e);
    storage::set_admin(e, &admin);
    storage::set_insurance_fund(e, &nondet_address(e));

    let mut pool = nondet_pool(e);
    pool.token_address = pool.pool_address.clone();
    pool.last_accrual_timestamp = e.ledger().timestamp();
    cvlr_assume!(pool.take_rate_fees_sum <= i64::MAX as i128);

    let mut incumbent: Map<Address, u32> = Map::new(e);
    incumbent.set(nondet_address(e), 10_000);
    pool.config.fee_config.take_rate_beneficiaries = Some(incumbent);
    storage::set_pool(e, &pool.pool_address, &pool);
    // No reservation outlives a batch (`batch_rules::a_batch_leaves_no_flash_reservation`).
    cvlr_assume!(storage::get_flash_reserved(e, &pool.pool_address) == 0);

    (admin, pool.pool_address)
}

/// **The admin's take-rate map of at most two beneficiaries whose shares miss 10 000 bps is refused with
/// `InvalidLoanPoolConfig`, and the standing map survives**, over `pool_with_take_rate_fees`, the empty map included.
#[rule]
pub fn take_rate_shares_must_add_up_to_the_whole() {
    take_rate_shares_short_of_the_whole_are_refused(any_entry_count());
}

/// The rule above over a map of exactly `entries` beneficiaries; `modular_view_rules.rs` splits the rule in three
/// over a copy with the config check summarized.
pub fn take_rate_shares_short_of_the_whole_are_refused(entries: u32) {
    let e = Env::default();
    let (admin, pool_address) = pool_with_take_rate_fees(&e);
    cvlr_assume!(is_auth(&admin));

    let shares = shares_short_of_the_whole(&e, entries);

    let standing =
        Pool::try_get(&e, &pool_address).unwrap().config.fee_config.take_rate_beneficiaries;
    let outcome =
        MarketContract::set_take_rate_fees_beneficiaries(e.clone(), pool_address.clone(), shares);

    cvlr_assert!(outcome == Err(MCError::InvalidLoanPoolConfig));
    cvlr_assert!(
        Pool::try_get(&e, &pool_address).unwrap().config.fee_config.take_rate_beneficiaries
            == standing
    );
}

/// Reachability: an authorized admin whose shares add up gets the new take-rate map stored. Its pool is the
/// native `witness_a_redirection_of_the_take_rate_fees_is_reachable`'s.
#[rule]
pub fn a_redirection_of_the_take_rate_fees_is_reachable() {
    let e = Env::default();
    let (admin, pool_address) = pool_with_take_rate_fees(&e);
    cvlr_assume!(is_auth(&admin));
    cvlr_assume!(stored_pool_holds(&e, &pool_address, 1_000, 0, (0, 100)));

    let mut incoming: Map<Address, u32> = Map::new(&e);
    incoming.set(nondet_address(&e), 10_000);

    cvlr_satisfy!(
        MarketContract::set_take_rate_fees_beneficiaries(
            e.clone(),
            pool_address.clone(),
            incoming.clone()
        )
        .is_ok()
            && Pool::try_get(&e, &pool_address).unwrap().config.fee_config.take_rate_beneficiaries
                == Some(incoming)
    );
}
