//! Batch rules of `batch_rules.rs` over the modular build: the same body after `reset`, every price read cache-first
//! through the batch's one map (renewed after each flush; no claim here compares two reads), and, but for
//! `a_batch_holds_at_most_one_flash_borrow_over_modular`, the accrual pass over the rule's stamped pools only, kept in
//! the steps builds' record.

use cvlr_macros::rule;

use crate::certora_spec::{
    batch_rules::{
        ADD_COLLATERAL, DEPOSIT, FLASH_BORROW, REMOVE_COLLATERAL, WITHDRAW,
        a_batch_of_any_supply_side_kinds_never_lowers_the_share_rate_opening_with as opening_with,
    },
    modular_liquidation::{CACHED_PRICES, DECIMALS_MODEL, arm},
    processor_steps::{self, ACCRUE_FRESH, ACCRUE_ONE, ACCRUE_TWO},
    steps::reset,
};

// `$accrual`: the accrual pass over the record slots of the rule's pools only, each asserted stamped with this ledger
// as every batch seeding stamps them (`processor_steps::ACCRUE_FRESH`); 0 runs the steps builds' pass over all four
// slots.
macro_rules! over_modular {
    ($($name:ident => $original:path, $armed:expr, $accrual:expr);* $(;)?) => {
        $(
            #[rule]
            pub fn $name() {
                reset();
                arm($armed);
                processor_steps::arm($accrual);
                $original();
            }
        )*
    };
}

pub(crate) const ONE_FRESH_POOL: u32 = ACCRUE_ONE | ACCRUE_FRESH;
const TWO_FRESH_POOLS: u32 = ACCRUE_TWO | ACCRUE_FRESH;

/// The arming of the batch steps after a flash borrow on one seeded pool (`batch_parts_rules.rs`).
pub(crate) fn arm_cached_prices_and_one_fresh_pool() {
    arm(CACHED_PRICES);
    processor_steps::arm(ONE_FRESH_POOL);
}

over_modular! {
    a_batch_leaves_no_flash_reservation_over_modular => crate::certora_spec::batch_rules::a_batch_leaves_no_flash_reservation, CACHED_PRICES, ONE_FRESH_POOL;
    a_batch_never_lowers_the_share_rate_over_modular => crate::certora_spec::batch_rules::a_batch_never_lowers_the_share_rate, CACHED_PRICES, ONE_FRESH_POOL;
    a_batch_holds_at_most_one_flash_borrow_over_modular => crate::certora_spec::batch_rules::a_batch_holds_at_most_one_flash_borrow, CACHED_PRICES, 0;
    a_batch_that_flashes_alongside_any_kind_leaves_no_reservation_over_modular => crate::certora_spec::batch_rules::a_batch_that_flashes_alongside_any_kind_leaves_no_reservation, CACHED_PRICES, ONE_FRESH_POOL;
    no_request_after_a_flash_borrow_draws_on_the_reserved_principal_over_modular => crate::certora_spec::batch_rules::no_request_after_a_flash_borrow_draws_on_the_reserved_principal, CACHED_PRICES, ONE_FRESH_POOL;
    a_batch_that_repays_while_it_funds_a_pool_never_lowers_either_share_rate_over_modular => crate::certora_spec::batch_rules::a_batch_that_repays_while_it_funds_a_pool_never_lowers_either_share_rate, CACHED_PRICES, TWO_FRESH_POOLS;
    a_deposit_and_its_immediate_withdrawal_never_drain_the_pool_over_modular => crate::certora_spec::batch_rules::a_deposit_and_its_immediate_withdrawal_never_drain_the_pool, CACHED_PRICES, ONE_FRESH_POOL;
    a_batch_whose_netted_transfers_overflow_is_refused_over_modular => crate::certora_spec::batch_rules::a_batch_whose_netted_transfers_overflow_is_refused, CACHED_PRICES, ONE_FRESH_POOL;
    a_batch_of_any_supply_side_kinds_never_lowers_the_share_rate_over_modular => crate::certora_spec::batch_rules::a_batch_of_any_supply_side_kinds_never_lowers_the_share_rate, CACHED_PRICES, ONE_FRESH_POOL;
    a_deposit_into_a_pool_with_no_shares_left_mints_one_share_per_token_over_modular => crate::certora_spec::batch_rules::a_deposit_into_a_pool_with_no_shares_left_mints_one_share_per_token, CACHED_PRICES, ONE_FRESH_POOL;
}

// The two that cross the minimum-collateral threshold read the feed's decimals as the modeled build does.
over_modular! {
    a_batch_that_borrows_alongside_another_kind_never_lowers_the_share_rate_over_modular => crate::certora_spec::batch_rules::a_batch_that_borrows_alongside_another_kind_never_lowers_the_share_rate, CACHED_PRICES | DECIMALS_MODEL, TWO_FRESH_POOLS;
    a_liquidation_in_a_batch_credits_the_batchs_own_obligation_over_modular => crate::certora_spec::batch_rules::a_liquidation_in_a_batch_credits_the_batchs_own_obligation, CACHED_PRICES | DECIMALS_MODEL, TWO_FRESH_POOLS;
}

// Splits `a_batch_of_any_supply_side_kinds_never_lowers_the_share_rate_over_modular` by its first request's kind.
fn opening_with_over_modular(kind: u32) {
    reset();
    arm(CACHED_PRICES);
    processor_steps::arm(ONE_FRESH_POOL);
    opening_with(Some(kind));
}

/// Part 1 of 5 of `a_batch_of_any_supply_side_kinds_never_lowers_the_share_rate_over_modular`: a batch opening with
/// a deposit.
#[rule]
pub fn a_batch_of_any_supply_side_kinds_opening_with_a_deposit_never_lowers_the_share_rate_over_modular()
 {
    opening_with_over_modular(DEPOSIT);
}

/// Part 2 of 5: a batch opening with a withdrawal.
#[rule]
pub fn a_batch_of_any_supply_side_kinds_opening_with_a_withdrawal_never_lowers_the_share_rate_over_modular()
 {
    opening_with_over_modular(WITHDRAW);
}

/// Part 3 of 5: a batch opening with added collateral.
#[rule]
pub fn a_batch_of_any_supply_side_kinds_opening_with_added_collateral_never_lowers_the_share_rate_over_modular()
 {
    opening_with_over_modular(ADD_COLLATERAL);
}

/// Part 4 of 5: a batch opening with removed collateral.
#[rule]
pub fn a_batch_of_any_supply_side_kinds_opening_with_removed_collateral_never_lowers_the_share_rate_over_modular()
 {
    opening_with_over_modular(REMOVE_COLLATERAL);
}

/// Part 5 of 5: a batch opening with a flash borrow.
#[rule]
pub fn a_batch_of_any_supply_side_kinds_opening_with_a_flash_borrow_never_lowers_the_share_rate_over_modular()
 {
    opening_with_over_modular(FLASH_BORROW);
}
