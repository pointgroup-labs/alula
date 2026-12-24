//! Four supply-cap rules of `limit_rules.rs` over the modular build, the same body after `reset`: the cap reads no
//! summarized function, and the summaries past it raise none of its codes. Then its scarcity-brake rules but its
//! witness and the two `modular_money_rules.rs` restates, and its deposit-pairing rule, with what they need armed.

use cvlr_macros::rule;

use crate::certora_spec::{
    modular_liquidation::{self, CACHED_PRICES},
    modular_money::reset,
    processor_steps::{
        ACCRUE_FRESH, ACCRUE_ONE, BASIS, BRAKE_EXACT, BRAKE_PINNED, J_CEIL, J_WORTH_CEIL,
        J_WORTH_FLOOR, arm,
    },
};

macro_rules! over_modular {
    ($($name:ident => $original:path),* $(,)?) => {
        $(
            #[rule]
            pub fn $name() {
                reset();
                $original();
            }
        )*
    };
}

over_modular! {
    the_supply_cap_counts_the_deposit_before_it_is_credited_over_modular => crate::certora_spec::limit_rules::the_supply_cap_counts_the_deposit_before_it_is_credited,
    a_pool_without_a_supply_cap_never_refuses_a_deposit_for_it_over_modular => crate::certora_spec::limit_rules::a_pool_without_a_supply_cap_never_refuses_a_deposit_for_it,
    a_deposit_past_the_supply_cap_is_refused_by_it_over_modular => crate::certora_spec::limit_rules::a_deposit_past_the_supply_cap_is_refused_by_it,
    a_deposit_landing_on_or_under_the_supply_cap_is_not_refused_by_it_over_modular => crate::certora_spec::limit_rules::a_deposit_landing_on_or_under_the_supply_cap_is_not_refused_by_it,
}

/// A lender's withdrawal steps (`modular_steps_rules.rs`'s `WITHDRAW`) and the pinned brake (`modular_brake.rs`): the
/// scarcity fee charges nothing where its facts say so, the case the first two rules ask about.
const PINNED_WITHDRAW: u32 =
    J_WORTH_FLOOR | J_CEIL | J_WORTH_CEIL | BASIS | ACCRUE_ONE | ACCRUE_FRESH | BRAKE_PINNED;
/// The same with the brake's two refusals pinned on a withdrawal that tips the pool over, for the remaining rules,
/// which hold given the four tipping facts.
const EXACT_WITHDRAW: u32 = PINNED_WITHDRAW | BRAKE_EXACT;

macro_rules! over_modular_with_steps {
    ($($name:ident => $original:path, $steps:expr);* $(;)?) => {
        $(
            #[rule]
            pub fn $name() {
                reset();
                arm($steps);
                $original();
            }
        )*
    };
}

over_modular_with_steps! {
    a_withdrawal_inside_the_safe_headroom_leaves_the_cooldown_clock_alone_over_modular => crate::certora_spec::limit_rules::a_withdrawal_inside_the_safe_headroom_leaves_the_cooldown_clock_alone, PINNED_WITHDRAW;
    a_withdrawal_that_does_not_tip_the_pool_is_never_braked_over_modular => crate::certora_spec::limit_rules::a_withdrawal_that_does_not_tip_the_pool_is_never_braked, PINNED_WITHDRAW;
    the_withdrawal_scarcity_brake_refuses_exactly_beyond_its_allowance_over_modular => crate::certora_spec::limit_rules::the_withdrawal_scarcity_brake_refuses_exactly_beyond_its_allowance, EXACT_WITHDRAW;
    a_tipping_withdrawal_past_the_allowance_is_braked_over_modular => crate::certora_spec::limit_rules::a_tipping_withdrawal_past_the_allowance_is_braked, EXACT_WITHDRAW;
    a_tipping_withdrawal_within_the_allowance_is_not_braked_over_modular => crate::certora_spec::limit_rules::a_tipping_withdrawal_within_the_allowance_is_not_braked, EXACT_WITHDRAW;
    the_scarcity_cooldown_refuses_exactly_a_second_dip_inside_the_window_over_modular => crate::certora_spec::limit_rules::the_scarcity_cooldown_refuses_exactly_a_second_dip_inside_the_window, EXACT_WITHDRAW;
    a_second_dip_inside_the_cooldown_window_is_refused_over_modular => crate::certora_spec::limit_rules::a_second_dip_inside_the_cooldown_window_is_refused, EXACT_WITHDRAW;
    a_withdrawal_that_is_no_second_dip_is_not_held_by_the_cooldown_over_modular => crate::certora_spec::limit_rules::a_withdrawal_that_is_no_second_dip_is_not_held_by_the_cooldown, EXACT_WITHDRAW;
}

// Every price read cache-first (`CACHED_PRICES`): the deposit's one read, its pricing gate's, comes after the
// pairing refusal and decides nothing the rule asserts.
macro_rules! over_modular_cached {
    ($($name:ident => $original:path),* $(,)?) => {
        $(
            #[rule]
            pub fn $name() {
                reset();
                modular_liquidation::arm(CACHED_PRICES);
                $original();
            }
        )*
    };
}

over_modular_cached! {
    a_pool_that_already_lends_to_an_obligation_refuses_its_deposits_over_modular => crate::certora_spec::limit_rules::a_pool_that_already_lends_to_an_obligation_refuses_its_deposits,
}
