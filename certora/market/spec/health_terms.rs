//! The steps build's health sums, armed by the rules that need their terms: each term of a named pool recorded
//! present is then its own code (`Obligation::collateral_term`, `debt_term`), and inside a box the valuation step
//! never refuses and a floor valuation past a unit is at least one (`health_terms_fact_rules.rs`). `steps::reset`
//! disarms them, so every other rule keeps the sums' slack.

use cvlr::nondet::*;
use soroban_sdk::{Address, Env};

use crate::{
    constants::BPS_FACTOR, error::MCError, obligation::Obligation, oracle::Prices, pool::Pool,
};

static mut ARMED: bool = false;

/// Whether the health sums take their terms for the rule that runs next.
pub fn arm(on: bool) {
    unsafe { core::ptr::write_volatile(core::ptr::addr_of_mut!(ARMED), on) };
}

pub fn armed() -> bool {
    unsafe { core::ptr::read_volatile(core::ptr::addr_of!(ARMED)) }
}

/// The amounts the box values: a position's worth, the floor worth of its shares in a supply of two `i64::MAX`
/// totals plus collateral within one, with room to spare. Its product with a price can exceed `i128`, so the box
/// covers the original's 256-bit path.
pub const WORTH_BOUND: i128 = 4 * i64::MAX as i128;

/// A valuation the step answers without refusing: 7 decimals, a positive price within `i64::MAX`, an amount in
/// `0..=WORTH_BOUND`, a scale in `0..=2 * BPS_FACTOR`.
pub fn valuation_box(amount: i128, price: i128, decimals: u32, scalar_bps: i128) -> bool {
    if decimals != 7 {
        return false;
    }
    if !(0 < price && price <= i64::MAX as i128) {
        return false;
    }
    if !(0 <= amount && amount <= WORTH_BOUND) {
        return false;
    }
    0 <= scalar_bps && scalar_bps <= 2 * BPS_FACTOR
}

/// Inside the box, a value `amount · price / 10^7` of at least two at a scale of at least half, so a floor valuation
/// of at least one: `amount · price ≥ 2·10^7`, or an amount of at least `2·10^4` at a price of at least `10^3`.
pub fn past_a_unit(amount: i128, price: i128, scalar_bps: i128) -> bool {
    if 2 * scalar_bps < BPS_FACTOR {
        return false;
    }
    if amount >= 20_000 && price >= 1_000 {
        return true;
    }
    amount * price >= 20_000_000
}

/// The named terms of one health sum, as their own code answered them.
#[derive(Default)]
pub struct Terms {
    sum: i128,
    overflow: bool,
    negative: bool,
    failure: Option<MCError>,
}

impl Terms {
    pub fn add(&mut self, outcome: Result<i128, MCError>) {
        match outcome {
            // The loop stops at the first refusal in its key order, which this order does not know.
            Err(error) => {
                if self.failure.is_none() || nondet::<bool>() {
                    self.failure = Some(error);
                }
            }
            Ok(value) if value < 0 => self.negative = true,
            Ok(value) => match self.sum.checked_add(value) {
                Some(sum) => self.sum = sum,
                None => self.overflow = true,
            },
        }
    }

    /// The loop's answer: a refusal one of the terms gave, an overflow when the non-negative terms exceed an
    /// `i128` (every order then overflows unless a refusal comes first), or their exact sum. `None` for a negative
    /// term, whose overflow depends on the order.
    pub fn outcome(self) -> Option<Result<i128, MCError>> {
        if self.negative {
            return None;
        }
        if self.overflow && (self.failure.is_none() || nondet::<bool>()) {
            return Some(Err(MCError::OverOrUnderflow));
        }
        Some(match self.failure {
            Some(error) => Err(error),
            None => Ok(self.sum),
        })
    }
}

/// The collateral term of the deposit the obligation holds in `pool`, as `compute_pool_collateral_value_scaled`.
pub fn collateral(
    e: &Env,
    prices: &mut Prices,
    obligation: &Obligation,
    pool_address: &Address,
    pool: &Pool,
    scalar_bps: i128,
) -> Result<i128, MCError> {
    let position = obligation.deposits.get(pool_address.clone()).unwrap();
    Obligation::collateral_term(e, prices, pool, &position, scalar_bps)
}

/// The debt term of the borrow the obligation holds in `pool`, as `compute_pool_debt_value_scaled`.
pub fn debt(
    e: &Env,
    prices: &mut Prices,
    obligation: &Obligation,
    pool_address: &Address,
    pool: &Pool,
    scalar_bps: i128,
) -> Result<i128, MCError> {
    let position = obligation.borrows.get(pool_address.clone()).unwrap();
    Obligation::debt_term(e, prices, pool, &position, scalar_bps)
}
