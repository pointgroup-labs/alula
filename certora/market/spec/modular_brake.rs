//! Where the `certora-modular` build's scarcity fee summary charges nothing, for a rule that arms `BRAKE_PINNED`: a
//! pinned withdrawal (`pinned_premise`) that leaves the pool within its utilization limit or stays inside the free
//! headroom, in the terms of `limit_rules.rs`. With `BRAKE_EXACT` also armed, it names which of its two refusals a
//! pinned withdrawal that tips the pool over meets. `modular_brake_rules.rs` states its facts; the four tipping facts
//! are unproved, so a rule arming `BRAKE_EXACT` holds only given them.

use soroban_sdk::Env;

use crate::{
    certora_spec::{
        limit_rules::{max_braked_withdrawal_from, safe_headroom, tips_the_pool_over},
        modular_money::covered,
    },
    constants::BPS_FACTOR,
    error::MCError,
    obligation::DepositPosition,
    pool::Pool,
};

/// A pinned withdrawal: positive, covered by a sane pool's liquidity (`covered`), from a positive supply, at
/// utilization and scarcity limits within the whole. The brake's terms are defined there
/// (`the_brake_terms_are_defined_on_a_pinned_withdrawal`).
pub fn pinned_premise(pool: &Pool, decrease: i128) -> bool {
    let health = &pool.config.health_config;
    0 < decrease
        && covered(pool, decrease)
        && pool.total_supply().is_ok_and(|supply| supply > 0)
        && 0 <= health.utilization_ratio_limit_bps
        && health.utilization_ratio_limit_bps <= BPS_FACTOR
        && 0 <= health.withdraw_scarcity_limit_bps
        && health.withdraw_scarcity_limit_bps <= BPS_FACTOR
}

/// The brake's terms on a pinned withdrawal, each evaluated once: the free headroom, whether the withdrawal tips the
/// pool over, and the liquidity standing at the limit. Built only where `pinned_premise` holds, which defines each
/// (`the_brake_terms_are_defined_on_a_pinned_withdrawal`).
pub struct Terms {
    headroom: i128,
    tips: bool,
    at_threshold: i128,
}

impl Terms {
    /// The terms of a withdrawal of `decrease` from `pool`, for a caller that checked `pinned_premise`.
    pub fn of(pool: &Pool, decrease: i128) -> Self {
        let headroom = safe_headroom(pool);
        Terms {
            headroom,
            tips: tips_the_pool_over(pool, decrease),
            at_threshold: pool.total_supply().unwrap() - headroom - pool.total_borrowed,
        }
    }

    /// A pinned withdrawal that does not tip the pool over
    /// (`a_pinned_withdrawal_that_does_not_tip_the_pool_pays_no_scarcity_fee`), or stays inside the free headroom,
    /// which never tips it (`a_withdrawal_inside_the_free_headroom_never_tips_the_pool`).
    pub fn charges_nothing(&self, decrease: i128) -> bool {
        !self.tips || decrease <= self.headroom
    }

    /// A pinned withdrawal that tips the pool over, its free headroom and the liquidity at the limit not negative:
    /// `pinned_tipping` of `modular_brake_rules.rs`, whose two bounds hold on every pinned pool
    /// (`the_free_headroom_is_never_negative_*`,
    /// `the_liquidity_at_the_threshold_is_never_negative_on_a_pinned_withdrawal`).
    pub fn tips_when_pinned(&self) -> bool {
        self.headroom >= 0 && self.at_threshold >= 0 && self.tips
    }

    /// On such a withdrawal, the refusal the four tipping facts name: over the limit past the allowance
    /// (`a_pinned_withdrawal_tipping_past_the_allowance_is_over_the_limit`), held back for a dip past the free
    /// headroom inside the position's cooldown within it (`a_pinned_dip_inside_the_window_is_held_back`), and otherwise
    /// neither (`a_pinned_withdrawal_tipping_within_the_allowance_is_not_over_the_limit`,
    /// `a_pinned_withdrawal_that_is_no_dip_inside_the_window_is_not_held_back`). The allowance is
    /// `max_braked_withdrawal`'s, from these terms.
    pub fn tipping_refusal(
        &self,
        e: &Env,
        pool: &Pool,
        decrease: i128,
        position: &DepositPosition,
    ) -> Option<MCError> {
        if decrease > max_braked_withdrawal_from(pool, self.headroom) {
            return Some(MCError::WithdrawScarcityOverLimit);
        }
        let inside_the_window = position
            .last_scarcity_withdraw_ts
            .checked_add(pool.config.health_config.withdraw_scarcity_cooldown_s)
            .is_some_and(|end| e.ledger().timestamp() < end);
        if decrease > self.headroom && inside_the_window {
            return Some(MCError::ScarcityCooldownPeriod);
        }
        None
    }
}
