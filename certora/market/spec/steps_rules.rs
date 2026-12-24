//! The prover build's rules, rerun after `steps::reset` on the steps builds (`certora-steps`, `certora-shares`);
//! three fee distribution rules also take their shares by case, and six health limit rules their terms.

use cvlr_macros::rule;

use crate::certora_spec::steps::reset;

macro_rules! over_steps {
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

over_steps! {
    a_refresh_issues_no_shares_over_steps => crate::certora_spec::keeper_rules::a_refresh_issues_no_shares,
    a_deposit_landing_on_or_under_the_supply_cap_is_not_refused_by_it_over_steps => crate::certora_spec::limit_rules::a_deposit_landing_on_or_under_the_supply_cap_is_not_refused_by_it,
    a_deposit_past_the_supply_cap_is_refused_by_it_over_steps => crate::certora_spec::limit_rules::a_deposit_past_the_supply_cap_is_refused_by_it,
    a_pool_without_a_supply_cap_never_refuses_a_deposit_for_it_over_steps => crate::certora_spec::limit_rules::a_pool_without_a_supply_cap_never_refuses_a_deposit_for_it,
    a_refresh_never_reduces_a_debt_over_steps => crate::certora_spec::keeper_rules::a_refresh_never_reduces_a_debt,
    a_second_refresh_in_one_ledger_changes_nothing_over_steps => crate::certora_spec::keeper_rules::a_second_refresh_in_one_ledger_changes_nothing,
    a_refresh_never_lowers_the_share_rate_over_steps => crate::certora_spec::keeper_rules::a_refresh_never_lowers_the_share_rate,
    a_repayment_moves_exactly_the_debt_it_settles_over_steps => crate::certora_spec::entry_rules::a_repayment_moves_exactly_the_debt_it_settles,
    a_simulation_moves_only_the_accrual_over_steps => crate::certora_spec::entry_rules::a_simulation_moves_only_the_accrual,
    the_supply_cap_counts_the_deposit_before_it_is_credited_over_steps => crate::certora_spec::limit_rules::the_supply_cap_counts_the_deposit_before_it_is_credited,
    a_pool_that_already_lends_to_an_obligation_refuses_its_deposits_over_steps => crate::certora_spec::limit_rules::a_pool_that_already_lends_to_an_obligation_refuses_its_deposits,
    borrowing_against_no_obligation_is_refused_over_steps => crate::certora_spec::borrow_rules::borrowing_against_no_obligation_is_refused,
    a_borrow_never_dips_into_the_flash_reservation_over_steps => crate::certora_spec::borrow_rules::a_borrow_never_dips_into_the_flash_reservation,
    adding_collateral_leaves_the_share_rate_untouched_over_steps => crate::certora_spec::entry_rules::adding_collateral_leaves_the_share_rate_untouched,
    adding_collateral_credits_only_the_named_obligation_over_steps => crate::certora_spec::entry_rules::adding_collateral_credits_only_the_named_obligation,
    adding_collateral_is_refused_when_the_pool_forbids_it_over_steps => crate::certora_spec::entry_rules::adding_collateral_is_refused_when_the_pool_forbids_it,
    repaying_never_lowers_the_share_rate_over_steps => crate::certora_spec::entry_rules::repaying_never_lowers_the_share_rate,
    repaying_without_a_debt_is_refused_over_steps => crate::certora_spec::entry_rules::repaying_without_a_debt_is_refused,
    removing_collateral_leaves_the_share_rate_untouched_over_steps => crate::certora_spec::exit_rules::removing_collateral_leaves_the_share_rate_untouched,
    removing_collateral_debits_only_the_named_obligation_over_steps => crate::certora_spec::exit_rules::removing_collateral_debits_only_the_named_obligation,
    removing_more_collateral_than_is_held_is_capped_not_refused_over_steps => crate::certora_spec::exit_rules::removing_more_collateral_than_is_held_is_capped_not_refused,
    removing_collateral_without_a_position_is_refused_over_steps => crate::certora_spec::exit_rules::removing_collateral_without_a_position_is_refused,
    a_refused_collateral_removal_leaves_the_pool_untouched_over_steps => crate::certora_spec::exit_rules::a_refused_collateral_removal_leaves_the_pool_untouched,
    a_withdrawal_never_lowers_the_share_rate_over_steps => crate::certora_spec::exit_rules::a_withdrawal_never_lowers_the_share_rate,
    a_withdrawal_debits_only_the_withdrawer_over_steps => crate::certora_spec::exit_rules::a_withdrawal_debits_only_the_withdrawer,
    a_withdrawal_that_does_not_tip_the_pool_is_never_braked_over_steps => crate::certora_spec::limit_rules::a_withdrawal_that_does_not_tip_the_pool_is_never_braked,
    a_tipping_withdrawal_past_the_allowance_is_braked_over_steps => crate::certora_spec::limit_rules::a_tipping_withdrawal_past_the_allowance_is_braked,
    a_tipping_withdrawal_within_the_allowance_is_not_braked_over_steps => crate::certora_spec::limit_rules::a_tipping_withdrawal_within_the_allowance_is_not_braked,
    a_second_dip_inside_the_cooldown_window_is_refused_over_steps => crate::certora_spec::limit_rules::a_second_dip_inside_the_cooldown_window_is_refused,
    a_withdrawal_that_is_no_second_dip_is_not_held_by_the_cooldown_over_steps => crate::certora_spec::limit_rules::a_withdrawal_that_is_no_second_dip_is_not_held_by_the_cooldown,
    the_utilization_cap_refuses_a_borrow_exactly_beyond_its_headroom_over_steps => crate::certora_spec::limit_rules::the_utilization_cap_refuses_a_borrow_exactly_beyond_its_headroom,
    the_utilization_cap_shuts_above_its_limit_over_steps => crate::certora_spec::limit_rules::the_utilization_cap_shuts_above_its_limit,
    the_utilization_headroom_never_exceeds_the_idle_liquidity_over_steps => crate::certora_spec::limit_rules::the_utilization_headroom_never_exceeds_the_idle_liquidity,
    withdrawing_without_a_deposit_is_refused_over_steps => crate::certora_spec::exit_rules::withdrawing_without_a_deposit_is_refused,
    withdrawing_more_than_the_pool_can_pay_is_refused_over_steps => crate::certora_spec::exit_rules::withdrawing_more_than_the_pool_can_pay_is_refused,
    a_withdrawal_that_would_burn_no_shares_is_refused_over_steps => crate::certora_spec::exit_rules::a_withdrawal_that_would_burn_no_shares_is_refused,
    a_refused_withdrawal_leaves_the_pool_untouched_over_steps => crate::certora_spec::exit_rules::a_refused_withdrawal_leaves_the_pool_untouched,
    a_refused_simulation_names_the_gate_the_withdrawal_would_name_over_steps => crate::certora_spec::entry_rules::a_refused_simulation_names_the_gate_the_withdrawal_would_name,
    refreshing_an_obligation_the_market_does_not_hold_is_refused_over_steps => crate::certora_spec::keeper_rules::refreshing_an_obligation_the_market_does_not_hold_is_refused,
    liquidating_with_one_pool_twice_or_oneself_is_refused_over_steps => crate::certora_spec::input_gate_rules::liquidating_with_one_pool_twice_or_oneself_is_refused,
    the_supply_cap_binds_deposits_and_collateral_over_steps => crate::certora_spec::limit_rules::the_supply_cap_binds_deposits_and_collateral,
    the_withdrawal_scarcity_brake_never_binds_at_its_default_setting_over_steps => crate::certora_spec::limit_rules::the_withdrawal_scarcity_brake_never_binds_at_its_default_setting,
    a_withdrawal_inside_the_safe_headroom_leaves_the_cooldown_clock_alone_over_steps => crate::certora_spec::limit_rules::a_withdrawal_inside_the_safe_headroom_leaves_the_cooldown_clock_alone,
    a_liquidation_moves_supply_shares_without_minting_or_burning_them_over_steps => crate::certora_spec::liquidation_rules::a_liquidation_moves_supply_shares_without_minting_or_burning_them,
    a_liquidation_repays_debt_without_retiring_the_pools_value_over_steps => crate::certora_spec::liquidation_rules::a_liquidation_repays_debt_without_retiring_the_pools_value,
    a_liquidation_debits_the_collateral_pools_total_over_steps => crate::certora_spec::liquidation_rules::a_liquidation_debits_the_collateral_pools_total,
    simulating_a_withdrawal_moves_no_position_over_steps => crate::certora_spec::view_rules::simulating_a_withdrawal_moves_no_position,
    refreshing_an_obligation_moves_no_position_over_steps => crate::certora_spec::view_rules::refreshing_an_obligation_moves_no_position,
    refreshing_an_obligation_never_lowers_the_share_rate_over_steps => crate::certora_spec::view_rules::refreshing_an_obligation_never_lowers_the_share_rate,
    a_deposit_never_lowers_the_share_rate_over_steps => crate::certora_spec::entry_rules::a_deposit_never_lowers_the_share_rate,
    a_deposit_credits_only_the_depositor_over_steps => crate::certora_spec::entry_rules::a_deposit_credits_only_the_depositor,
    a_dust_deposit_is_refused_rather_than_kept_over_steps => crate::certora_spec::entry_rules::a_dust_deposit_is_refused_rather_than_kept,
    an_overpaid_repayment_is_handed_back_not_kept_over_steps => crate::certora_spec::entry_rules::an_overpaid_repayment_is_handed_back_not_kept,
    borrowing_is_refused_on_a_market_that_is_not_active_over_steps => crate::certora_spec::borrow_rules::borrowing_is_refused_on_a_market_that_is_not_active,
    borrowing_in_a_pool_the_obligation_supplied_is_refused_over_steps => crate::certora_spec::borrow_rules::borrowing_in_a_pool_the_obligation_supplied_is_refused,
    borrowing_is_refused_when_the_pool_forbids_borrowing_over_steps => crate::certora_spec::borrow_rules::borrowing_is_refused_when_the_pool_forbids_borrowing,
    a_liquidation_is_refused_when_the_collateral_pool_cannot_be_seized_over_steps => crate::certora_spec::error_branch_rules::a_liquidation_is_refused_when_the_collateral_pool_cannot_be_seized,
    a_liquidation_naming_an_unknown_pool_is_refused_for_that_pool_over_steps => crate::certora_spec::error_branch_rules::a_liquidation_naming_an_unknown_pool_is_refused_for_that_pool,
    a_simulated_withdrawal_reports_exactly_what_a_withdrawal_moves_over_steps => crate::certora_spec::entry_rules::a_simulated_withdrawal_reports_exactly_what_a_withdrawal_moves,
    liquidating_for_a_non_positive_amount_is_refused_over_steps => crate::certora_spec::input_gate_rules::liquidating_for_a_non_positive_amount_is_refused,
    the_withdrawal_scarcity_brake_refuses_exactly_beyond_its_allowance_over_steps => crate::certora_spec::limit_rules::the_withdrawal_scarcity_brake_refuses_exactly_beyond_its_allowance,
    the_scarcity_cooldown_refuses_exactly_a_second_dip_inside_the_window_over_steps => crate::certora_spec::limit_rules::the_scarcity_cooldown_refuses_exactly_a_second_dip_inside_the_window,
    a_pool_that_charges_no_scarcity_fee_never_arms_its_cooldown_over_steps => crate::certora_spec::limit_rules::a_pool_that_charges_no_scarcity_fee_never_arms_its_cooldown,
    a_batch_holds_at_most_one_flash_borrow_over_steps => crate::certora_spec::batch_rules::a_batch_holds_at_most_one_flash_borrow,
    a_batch_leaves_no_flash_reservation_over_steps => crate::certora_spec::batch_rules::a_batch_leaves_no_flash_reservation,
    a_batch_never_lowers_the_share_rate_over_steps => crate::certora_spec::batch_rules::a_batch_never_lowers_the_share_rate,
    a_batch_of_any_supply_side_kinds_never_lowers_the_share_rate_over_steps => crate::certora_spec::batch_rules::a_batch_of_any_supply_side_kinds_never_lowers_the_share_rate,
    a_batch_that_borrows_alongside_another_kind_never_lowers_the_share_rate_over_steps => crate::certora_spec::batch_rules::a_batch_that_borrows_alongside_another_kind_never_lowers_the_share_rate,
    a_batch_that_flashes_alongside_any_kind_leaves_no_reservation_over_steps => crate::certora_spec::batch_rules::a_batch_that_flashes_alongside_any_kind_leaves_no_reservation,
    a_batch_that_repays_while_it_funds_a_pool_never_lowers_either_share_rate_over_steps => crate::certora_spec::batch_rules::a_batch_that_repays_while_it_funds_a_pool_never_lowers_either_share_rate,
    a_batch_whose_netted_transfers_overflow_is_refused_over_steps => crate::certora_spec::batch_rules::a_batch_whose_netted_transfers_overflow_is_refused,
    a_borrow_records_a_debt_no_smaller_than_the_amount_borrowed_over_steps => crate::certora_spec::conversion_rules::a_borrow_records_a_debt_no_smaller_than_the_amount_borrowed,
    a_borrow_the_utilization_cap_admits_lands_at_or_under_the_limit_over_steps => crate::certora_spec::limit_rules::a_borrow_the_utilization_cap_admits_lands_at_or_under_the_limit,
    a_cover_is_refused_on_an_obligation_with_no_borrow_over_steps => crate::certora_spec::bad_debt_rules::a_cover_is_refused_on_an_obligation_with_no_borrow,
    a_cover_refused_for_a_missing_borrow_never_names_the_open_request_over_steps => crate::certora_spec::bad_debt_rules::a_cover_refused_for_a_missing_borrow_never_names_the_open_request,
    a_deposit_and_its_immediate_withdrawal_never_drain_the_pool_over_steps => crate::certora_spec::batch_rules::a_deposit_and_its_immediate_withdrawal_never_drain_the_pool,
    a_deposit_is_credited_no_more_than_the_amount_supplied_over_steps => crate::certora_spec::conversion_rules::a_deposit_is_credited_no_more_than_the_amount_supplied,
    a_deposit_is_refused_on_a_frozen_market_over_steps => crate::certora_spec::entry_rules::a_deposit_is_refused_on_a_frozen_market,
    a_fee_map_written_while_a_set_is_queued_is_carried_into_it_over_steps => crate::certora_spec::admin_gate_rules::a_fee_map_written_while_a_set_is_queued_is_carried_into_it,
    a_flash_borrow_beyond_what_is_payable_is_refused_over_steps => crate::certora_spec::flash_borrow_rules::a_flash_borrow_beyond_what_is_payable_is_refused,
    a_flash_borrow_is_refused_when_the_pool_forbids_it_over_steps => crate::certora_spec::flash_borrow_rules::a_flash_borrow_is_refused_when_the_pool_forbids_it,
    a_flash_borrow_is_refused_while_the_pool_is_bad_debt_locked_over_steps => crate::certora_spec::flash_borrow_rules::a_flash_borrow_is_refused_while_the_pool_is_bad_debt_locked,
    a_flash_borrow_removes_exactly_its_amount_from_what_is_payable_over_steps => crate::certora_spec::flash_borrow_rules::a_flash_borrow_removes_exactly_its_amount_from_what_is_payable,
    a_flash_borrow_reserves_without_repricing_shares_over_steps => crate::certora_spec::flash_borrow_rules::a_flash_borrow_reserves_without_repricing_shares,
    a_flash_loan_beyond_what_is_payable_is_refused_over_steps => crate::certora_spec::flash_loan_rules::a_flash_loan_beyond_what_is_payable_is_refused,
    a_flash_loan_is_refused_when_the_pool_forbids_it_over_steps => crate::certora_spec::flash_loan_rules::a_flash_loan_is_refused_when_the_pool_forbids_it,
    a_flash_loan_is_refused_while_the_pool_is_bad_debt_locked_over_steps => crate::certora_spec::flash_loan_rules::a_flash_loan_is_refused_while_the_pool_is_bad_debt_locked,
    a_flash_loan_of_a_non_positive_amount_is_refused_over_steps => crate::certora_spec::flash_loan_rules::a_flash_loan_of_a_non_positive_amount_is_refused,
    a_flash_loan_on_a_pool_that_does_not_exist_is_refused_over_steps => crate::certora_spec::flash_loan_rules::a_flash_loan_on_a_pool_that_does_not_exist_is_refused,
    a_liquidation_delivers_at_least_the_collateral_the_liquidator_demanded_over_steps => crate::certora_spec::liquidation_rules::a_liquidation_delivers_at_least_the_collateral_the_liquidator_demanded,
    a_liquidation_in_a_batch_credits_the_batchs_own_obligation_over_steps => crate::certora_spec::batch_rules::a_liquidation_in_a_batch_credits_the_batchs_own_obligation,
    a_liquidation_never_repays_more_than_it_was_offered_over_steps => crate::certora_spec::liquidation_rules::a_liquidation_never_repays_more_than_it_was_offered,
    a_liquidation_never_seizes_more_than_the_position_holds_over_steps => crate::certora_spec::liquidation_rules::a_liquidation_never_seizes_more_than_the_position_holds,
    a_market_wide_freeze_does_not_stop_a_flash_borrow_over_steps => crate::certora_spec::flash_borrow_rules::a_market_wide_freeze_does_not_stop_a_flash_borrow,
    a_market_wide_freeze_does_not_stop_a_flash_loan_over_steps => crate::certora_spec::flash_loan_rules::a_market_wide_freeze_does_not_stop_a_flash_loan,
    a_permissionless_refresh_moves_no_pool_total_over_steps => crate::certora_spec::farm_rules::a_permissionless_refresh_moves_no_pool_total,
    a_permissionless_refresh_moves_no_share_balance_over_steps => crate::certora_spec::farm_rules::a_permissionless_refresh_moves_no_share_balance,
    a_pool_farm_can_be_wired_before_the_market_has_a_farms_contract_over_steps => crate::certora_spec::farm_rules::a_pool_farm_can_be_wired_before_the_market_has_a_farms_contract,
    a_pool_status_word_is_stored_verbatim_and_its_unknown_bits_decide_nothing_over_steps => crate::certora_spec::admin_gate_rules::a_pool_status_word_is_stored_verbatim_and_its_unknown_bits_decide_nothing,
    a_pools_oracle_price_follows_the_feed_from_one_call_to_the_next_over_steps => crate::certora_spec::view_rules::a_pools_oracle_price_follows_the_feed_from_one_call_to_the_next,
    a_position_can_free_no_more_of_an_asset_than_it_holds_beyond_what_it_owes_over_steps => crate::certora_spec::differential_rules::a_position_can_free_no_more_of_an_asset_than_it_holds_beyond_what_it_owes,
    a_deposit_into_a_fresh_pool_at_the_cap_is_refused_over_steps => crate::certora_spec::limit_rules::a_deposit_into_a_fresh_pool_at_the_cap_is_refused,
    a_deposit_topping_up_a_held_pool_is_never_refused_for_the_cap_over_steps => crate::certora_spec::limit_rules::a_deposit_topping_up_a_held_pool_is_never_refused_for_the_cap,
    a_position_the_obligation_already_holds_costs_no_slot_over_steps => crate::certora_spec::limit_rules::a_position_the_obligation_already_holds_costs_no_slot,
    a_queued_pool_set_cannot_be_applied_in_the_ledger_it_was_queued_over_steps => crate::certora_spec::admin_gate_rules::a_queued_pool_set_cannot_be_applied_in_the_ledger_it_was_queued,
    a_queued_pool_set_lands_exactly_when_its_delay_has_elapsed_over_steps => crate::certora_spec::admin_gate_rules::a_queued_pool_set_lands_exactly_when_its_delay_has_elapsed,
    a_recorded_cover_writes_off_nothing_and_only_shuts_the_pool_over_steps => crate::certora_spec::bad_debt_rules::a_recorded_cover_writes_off_nothing_and_only_shuts_the_pool,
    a_refresh_is_refused_when_the_ledger_clock_is_behind_the_pool_over_steps => crate::certora_spec::keeper_rules::a_refresh_is_refused_when_the_ledger_clock_is_behind_the_pool,
    a_refresh_of_an_unlisted_pool_is_refused_over_steps => crate::certora_spec::keeper_rules::a_refresh_of_an_unlisted_pool_is_refused,
    a_second_flash_borrow_on_the_same_pool_is_refused_over_steps => crate::certora_spec::flash_borrow_rules::a_second_flash_borrow_on_the_same_pool_is_refused,
    a_settled_cover_never_credits_more_than_the_debt_over_steps => crate::certora_spec::bad_debt_rules::a_settled_cover_never_credits_more_than_the_debt,
    a_settlement_never_raises_the_pool_debt_over_steps => crate::certora_spec::bad_debt_rules::a_settlement_never_raises_the_pool_debt,
    a_sole_borrower_owes_exactly_the_pools_own_debt_value_over_steps => crate::certora_spec::differential_rules::a_sole_borrower_owes_exactly_the_pools_own_debt_value,
    a_sole_depositor_holds_exactly_the_pools_own_collateral_value_over_steps => crate::certora_spec::differential_rules::a_sole_depositor_holds_exactly_the_pools_own_collateral_value,
    a_status_written_after_the_queue_survives_the_apply_over_steps => crate::certora_spec::admin_gate_rules::a_status_written_after_the_queue_survives_the_apply,
    a_stranger_cannot_cover_a_position_that_still_holds_collateral_over_steps => crate::certora_spec::bad_debt_rules::a_stranger_cannot_cover_a_position_that_still_holds_collateral,
    a_withdrawal_burns_no_fewer_shares_than_its_decrease_costs_over_steps => crate::certora_spec::share_price_rules::a_withdrawal_burns_no_fewer_shares_than_its_decrease_costs,
    a_zero_open_ltv_deposits_removal_limit_is_unbounded_or_zero_over_steps => crate::certora_spec::health_rules::a_zero_open_ltv_deposits_removal_limit_is_unbounded_or_zero,
    an_accrual_stamps_the_pool_with_the_ledger_time_over_steps => crate::certora_spec::pool_accrual_rules::an_accrual_stamps_the_pool_with_the_ledger_time,
    an_apply_replays_the_admins_queued_config_exactly_once_over_steps => crate::certora_spec::admin_gate_rules::an_apply_replays_the_admins_queued_config_exactly_once,
    an_empty_batch_changes_nothing_over_steps => crate::certora_spec::batch_rules::an_empty_batch_changes_nothing,
    an_empty_obligation_can_remove_nothing_over_steps => crate::certora_spec::health_rules::an_empty_obligation_can_remove_nothing,
    an_empty_obligation_can_take_on_no_debt_over_steps => crate::certora_spec::health_rules::an_empty_obligation_can_take_on_no_debt,
    an_empty_obligation_reads_the_same_zero_limit_whatever_the_pool_scales_by_over_steps => crate::certora_spec::health_rules::an_empty_obligation_reads_the_same_zero_limit_whatever_the_pool_scales_by,
    an_issued_cover_shuts_the_pool_without_repricing_a_share_over_steps => crate::certora_spec::bad_debt_rules::an_issued_cover_shuts_the_pool_without_repricing_a_share,
    an_obligations_collateral_value_is_its_only_deposit_valued_at_the_oracle_floor_over_steps => crate::certora_spec::differential_rules::an_obligations_collateral_value_is_its_only_deposit_valued_at_the_oracle_floor,
    an_obligations_debt_value_is_its_only_borrow_valued_at_the_oracle_ceiling_over_steps => crate::certora_spec::differential_rules::an_obligations_debt_value_is_its_only_borrow_valued_at_the_oracle_ceiling,
    applying_a_pool_set_writes_the_queued_config_verbatim_over_steps => crate::certora_spec::admin_gate_rules::applying_a_pool_set_writes_the_queued_config_verbatim,
    apr_meets_the_configured_rate_at_each_kink_over_steps => crate::certora_spec::interest_rate_rules::apr_meets_the_configured_rate_at_each_kink,
    assembling_the_market_data_moves_no_pool_total_over_steps => crate::certora_spec::view_rules::assembling_the_market_data_moves_no_pool_total,
    clearing_a_pools_farms_clears_both_and_touches_nothing_else_over_steps => crate::certora_spec::farm_rules::clearing_a_pools_farms_clears_both_and_touches_nothing_else,
    distributing_fees_without_beneficiaries_reports_success_and_moves_nothing_over_steps => crate::certora_spec::fee_rules::distributing_fees_without_beneficiaries_reports_success_and_moves_nothing,
    each_farm_setter_writes_only_its_own_field_over_steps => crate::certora_spec::farm_rules::each_farm_setter_writes_only_its_own_field,
    liquidating_a_pool_without_a_borrow_is_refused_over_steps => crate::certora_spec::liquidation_rules::liquidating_a_pool_without_a_borrow_is_refused,
    liquidating_a_pool_without_a_deposit_is_refused_over_steps => crate::certora_spec::liquidation_rules::liquidating_a_pool_without_a_deposit_is_refused,
    a_ceiling_valuation_is_at_least_the_exact_value_over_steps => crate::certora_spec::valuation_rules::a_ceiling_valuation_is_at_least_the_exact_value,
    more_of_an_asset_is_worth_no_less_over_steps => crate::certora_spec::valuation_rules::more_of_an_asset_is_worth_no_less,
    more_shares_are_worth_no_less_over_steps => crate::certora_spec::conversion_rules::more_shares_are_worth_no_less,
    no_admin_configuration_call_moves_the_pool_accounting_over_steps => crate::certora_spec::admin_gate_rules::no_admin_configuration_call_moves_the_pool_accounting,
    no_holding_is_worth_more_than_the_pool_over_steps => crate::certora_spec::conversion_rules::no_holding_is_worth_more_than_the_pool,
    no_request_after_a_flash_borrow_draws_on_the_reserved_principal_over_steps => crate::certora_spec::batch_rules::no_request_after_a_flash_borrow_draws_on_the_reserved_principal,
    operation_fee_shares_must_add_up_to_the_whole_over_steps => crate::certora_spec::view_rules::operation_fee_shares_must_add_up_to_the_whole,
    reading_a_pools_oracle_price_moves_no_pool_total_over_steps => crate::certora_spec::view_rules::reading_a_pools_oracle_price_moves_no_pool_total,
    redirecting_a_pools_fees_never_moves_the_lenders_claim_over_steps => crate::certora_spec::admin_gate_rules::redirecting_a_pools_fees_never_moves_the_lenders_claim,
    redirecting_the_operation_fees_empties_the_bucket_first_over_steps => crate::certora_spec::view_rules::redirecting_the_operation_fees_empties_the_bucket_first,
    redirecting_the_take_rate_settles_the_accrual_before_it_pays_over_steps => crate::certora_spec::admin_gate_rules::redirecting_the_take_rate_settles_the_accrual_before_it_pays,
    take_rate_shares_must_add_up_to_the_whole_over_steps => crate::certora_spec::view_rules::take_rate_shares_must_add_up_to_the_whole,
    the_accrual_pass_answers_before_any_cover_criterion_over_steps => crate::certora_spec::bad_debt_rules::the_accrual_pass_answers_before_any_cover_criterion,
    the_advertised_share_rates_are_the_pools_own_price_of_a_bps_factor_share_over_steps => crate::certora_spec::differential_rules::the_advertised_share_rates_are_the_pools_own_price_of_a_bps_factor_share,
    the_bad_debt_lock_clears_exactly_when_the_last_request_is_settled_over_steps => crate::certora_spec::bad_debt_rules::the_bad_debt_lock_clears_exactly_when_the_last_request_is_settled,
    the_borrowing_headroom_never_takes_utilization_past_its_limit_over_steps => crate::certora_spec::conversion_rules::the_borrowing_headroom_never_takes_utilization_past_its_limit,
    the_empty_headroom_ignores_the_pool_status_over_steps => crate::certora_spec::health_rules::the_empty_headroom_ignores_the_pool_status,
    the_market_data_reports_each_pool_at_the_address_it_is_listed_under_over_steps => crate::certora_spec::view_rules::the_market_data_reports_each_pool_at_the_address_it_is_listed_under,
    the_market_data_reports_every_pool_the_market_lists_over_steps => crate::certora_spec::view_rules::the_market_data_reports_every_pool_the_market_lists,
    the_open_request_gate_answers_only_for_the_request_map_over_steps => crate::certora_spec::bad_debt_rules::the_open_request_gate_answers_only_for_the_request_map,
    the_plain_readers_move_no_pool_total_over_steps => crate::certora_spec::view_rules::the_plain_readers_move_no_pool_total,
    the_pool_data_getter_agrees_with_the_pool_and_the_price_it_reports_over_steps => crate::certora_spec::view_rules::the_pool_data_getter_agrees_with_the_pool_and_the_price_it_reports,
    the_rate_modifier_rises_above_target_and_falls_below_it_over_steps => crate::certora_spec::pool_accrual_rules::the_rate_modifier_rises_above_target_and_falls_below_it,
    the_rate_modifier_never_leaves_its_band_over_steps => crate::certora_spec::pool_accrual_rules::the_rate_modifier_never_leaves_its_band,
    the_segments_meet_at_each_kink_over_steps => crate::certora_spec::interest_rate_rules::the_segments_meet_at_each_kink,
    the_shares_burned_for_a_repayment_are_worth_at_most_the_repayment_over_steps => crate::certora_spec::conversion_rules::the_shares_burned_for_a_repayment_are_worth_at_most_the_repayment,
    the_shares_burned_for_a_withdrawal_are_worth_at_least_the_withdrawal_over_steps => crate::certora_spec::conversion_rules::the_shares_burned_for_a_withdrawal_are_worth_at_least_the_withdrawal,
    the_supply_rate_never_exceeds_the_borrow_rate_over_steps => crate::certora_spec::pool_accrual_rules::the_supply_rate_never_exceeds_the_borrow_rate,
    the_take_rate_bucket_grows_by_no_more_than_the_interest_over_steps => crate::certora_spec::pool_accrual_rules::the_take_rate_bucket_grows_by_no_more_than_the_interest,
    the_two_flash_paths_agree_on_the_liquidity_gate_over_steps => crate::certora_spec::flash_loan_rules::the_two_flash_paths_agree_on_the_liquidity_gate,
    the_utilization_cap_is_the_headroom_to_the_limit_and_shuts_above_it_over_steps => crate::certora_spec::limit_rules::the_utilization_cap_is_the_headroom_to_the_limit_and_shuts_above_it,
}

// Three fee distribution rules, whose payout passes take the shares they pay by case.
macro_rules! over_steps_with_fee_shares_by_case {
    ($($name:ident => $original:path),* $(,)?) => {
        $(
            #[rule]
            pub fn $name() {
                reset();
                crate::certora_spec::steps::fee_shares_by_case(true);
                $original();
            }
        )*
    };
}

over_steps_with_fee_shares_by_case! {
    a_distribution_retires_exactly_the_floored_shares_it_pays_over_steps => crate::certora_spec::fee_rules::a_distribution_retires_exactly_the_floored_shares_it_pays,
    distributing_fees_leaves_the_lenders_claim_alone_over_steps => crate::certora_spec::fee_rules::distributing_fees_leaves_the_lenders_claim_alone,
    distributing_fees_never_grows_a_bucket_over_steps => crate::certora_spec::fee_rules::distributing_fees_never_grows_a_bucket,
}

// Six health limit rules, whose sums take their terms (`health_terms.rs`).
macro_rules! over_steps_with_health_terms {
    ($($name:ident => $original:path),* $(,)?) => {
        $(
            #[rule]
            pub fn $name() {
                reset();
                crate::certora_spec::health_terms::arm(true);
                $original();
            }
        )*
    };
}

over_steps_with_health_terms! {
    borrowing_against_a_supply_only_position_is_refused_over_steps => crate::certora_spec::borrow_rules::borrowing_against_a_supply_only_position_is_refused,
    withdrawing_against_an_underwater_position_is_refused_over_steps => crate::certora_spec::exit_rules::withdrawing_against_an_underwater_position_is_refused,
    removing_collateral_against_an_underwater_position_removes_nothing_over_steps => crate::certora_spec::exit_rules::removing_collateral_against_an_underwater_position_removes_nothing,
    removing_more_collateral_than_is_held_is_capped_even_with_a_borrow_over_steps => crate::certora_spec::exit_rules::removing_more_collateral_than_is_held_is_capped_even_with_a_borrow,
    a_scaled_out_collateral_position_reads_zero_at_any_collateral_floor_over_steps => crate::certora_spec::health_rules::a_scaled_out_collateral_position_reads_zero_at_any_collateral_floor,
    a_zero_scaled_asset_is_unbounded_at_any_collateral_floor_over_steps => crate::certora_spec::health_rules::a_zero_scaled_asset_is_unbounded_at_any_collateral_floor,
}
