//! The two ceiling conversions of `oracle.rs` as summaries a rule arms (`CEILINGS`): the price read as the code reads
//! it (`modular_prices::price`), then an overflow or any answer, remembered per question; with `CEILING_SIGNS`, signed
//! as `keep_sign` states. Unarmed, the code. That an original past its price read refuses only by overflow is proved
//! past a validated price and assumed past any other (`a_ceiling_conversion_past_its_price_read_answers_or_overflows`).

use cvlr::{asserts::*, nondet::*};
use soroban_sdk::{Address, Env};

use crate::{
    certora_spec::modular_liquidation::{CEILING_SIGNS, ceilings_armed, is_armed},
    error::MCError,
    oracle::{self, Prices},
};

const EMPTY: u32 = 0x0e11;
const FULL: u32 = 0x0f11;

macro_rules! get {
    ($s:ident) => {
        unsafe { core::ptr::read_volatile(core::ptr::addr_of!($s)) }
    };
}

macro_rules! put {
    ($s:ident = $v:expr) => {
        unsafe { core::ptr::write_volatile(core::ptr::addr_of_mut!($s), $v) }
    };
}

// Three answers for the valuation and two for the amount, field by field, each read only once its tag marks it
// filled. A rule that arms the summaries clears the tags itself, so no armed read sees a zero-initialized tag.
static mut CTAG_0: u32 = EMPTY;
static mut CTAG_1: u32 = EMPTY;
static mut CTAG_2: u32 = EMPTY;
static mut CPRICE_0: i128 = 0;
static mut CPRICE_1: i128 = 0;
static mut CPRICE_2: i128 = 0;
static mut CAMOUNT_0: i128 = 0;
static mut CAMOUNT_1: i128 = 0;
static mut CAMOUNT_2: i128 = 0;
static mut CDECIMALS_0: u32 = 0;
static mut CDECIMALS_1: u32 = 0;
static mut CDECIMALS_2: u32 = 0;
static mut COVERFLOW_0: u32 = 0;
static mut COVERFLOW_1: u32 = 0;
static mut COVERFLOW_2: u32 = 0;
static mut CVALUE_0: i128 = 0;
static mut CVALUE_1: i128 = 0;
static mut CVALUE_2: i128 = 0;

static mut MTAG_0: u32 = EMPTY;
static mut MTAG_1: u32 = EMPTY;
static mut MPRICE_0: i128 = 0;
static mut MPRICE_1: i128 = 0;
static mut MVALUE_0: i128 = 0;
static mut MVALUE_1: i128 = 0;
static mut MDECIMALS_0: u32 = 0;
static mut MDECIMALS_1: u32 = 0;
static mut MOVERFLOW_0: u32 = 0;
static mut MOVERFLOW_1: u32 = 0;
static mut MAMOUNT_0: i128 = 0;
static mut MAMOUNT_1: i128 = 0;

/// Forgets every ceiling answer. A rule arming `CEILINGS` calls this before its first armed conversion.
pub fn reset_ceilings() {
    put!(CTAG_0 = EMPTY);
    put!(CTAG_1 = EMPTY);
    put!(CTAG_2 = EMPTY);
    put!(MTAG_0 = EMPTY);
    put!(MTAG_1 = EMPTY);
}

/// Whether no ceiling answer is remembered, as `reset_ceilings` leaves them.
pub fn ceilings_forgotten() -> bool {
    get!(CTAG_0) == EMPTY
        && get!(CTAG_1) == EMPTY
        && get!(CTAG_2) == EMPTY
        && get!(MTAG_0) == EMPTY
        && get!(MTAG_1) == EMPTY
}

/// `oracle::get_asset_value_ceil`, armed: the price read as the code reads it, then an overflow or any value (with
/// `CEILING_SIGNS`, signed as `keep_sign` states), the same for an equal price, amount and decimals while the run's
/// questions fit three slots. The original is a pure function of the three
/// (`a_ceiling_valuation_answers_alike_for_one_price_amount_and_scale`). Unarmed, the code.
pub fn asset_value_ceil(
    e: &Env,
    prices: &mut Prices,
    amount: i128,
    token_address: &Address,
    token_decimals: u32,
) -> Result<i128, MCError> {
    if !ceilings_armed() {
        return oracle::get_asset_value_ceil_unsummarized(
            e,
            prices,
            amount,
            token_address,
            token_decimals,
        );
    }
    let price = crate::certora_spec::modular_prices::price(e, prices, token_address)?;
    if get!(CTAG_0) == FULL
        && get!(CPRICE_0) == price
        && get!(CAMOUNT_0) == amount
        && get!(CDECIMALS_0) == token_decimals
    {
        return answer(get!(COVERFLOW_0), get!(CVALUE_0));
    }
    if get!(CTAG_1) == FULL
        && get!(CPRICE_1) == price
        && get!(CAMOUNT_1) == amount
        && get!(CDECIMALS_1) == token_decimals
    {
        return answer(get!(COVERFLOW_1), get!(CVALUE_1));
    }
    if get!(CTAG_2) == FULL
        && get!(CPRICE_2) == price
        && get!(CAMOUNT_2) == amount
        && get!(CDECIMALS_2) == token_decimals
    {
        return answer(get!(COVERFLOW_2), get!(CVALUE_2));
    }
    let (overflow, value): (u32, i128) = (nondet(), nondet());
    keep_sign(price, amount, token_decimals, overflow, value);
    if get!(CTAG_0) != FULL {
        put!(CPRICE_0 = price);
        put!(CAMOUNT_0 = amount);
        put!(CDECIMALS_0 = token_decimals);
        put!(COVERFLOW_0 = overflow);
        put!(CVALUE_0 = value);
        put!(CTAG_0 = FULL);
    } else if get!(CTAG_1) != FULL {
        put!(CPRICE_1 = price);
        put!(CAMOUNT_1 = amount);
        put!(CDECIMALS_1 = token_decimals);
        put!(COVERFLOW_1 = overflow);
        put!(CVALUE_1 = value);
        put!(CTAG_1 = FULL);
    } else if get!(CTAG_2) != FULL {
        put!(CPRICE_2 = price);
        put!(CAMOUNT_2 = amount);
        put!(CDECIMALS_2 = token_decimals);
        put!(COVERFLOW_2 = overflow);
        put!(CVALUE_2 = value);
        put!(CTAG_2 = FULL);
    }
    answer(overflow, value)
}

/// `oracle::get_asset_amount_ceil`, armed: the same for the other direction of the conversion, in two slots
/// (`an_asset_amount_ceiling_answers_alike_for_one_price_value_and_scale`). Unarmed, the code.
pub fn asset_amount_ceil(
    e: &Env,
    prices: &mut Prices,
    value: i128,
    token_address: &Address,
    token_decimals: u32,
) -> Result<i128, MCError> {
    if !ceilings_armed() {
        return oracle::get_asset_amount_ceil_unsummarized(
            e,
            prices,
            value,
            token_address,
            token_decimals,
        );
    }
    let price = crate::certora_spec::modular_prices::price(e, prices, token_address)?;
    if get!(MTAG_0) == FULL
        && get!(MPRICE_0) == price
        && get!(MVALUE_0) == value
        && get!(MDECIMALS_0) == token_decimals
    {
        return answer(get!(MOVERFLOW_0), get!(MAMOUNT_0));
    }
    if get!(MTAG_1) == FULL
        && get!(MPRICE_1) == price
        && get!(MVALUE_1) == value
        && get!(MDECIMALS_1) == token_decimals
    {
        return answer(get!(MOVERFLOW_1), get!(MAMOUNT_1));
    }
    let (overflow, amount): (u32, i128) = (nondet(), nondet());
    keep_sign(price, value, token_decimals, overflow, amount);
    if get!(MTAG_0) != FULL {
        put!(MPRICE_0 = price);
        put!(MVALUE_0 = value);
        put!(MDECIMALS_0 = token_decimals);
        put!(MOVERFLOW_0 = overflow);
        put!(MAMOUNT_0 = amount);
        put!(MTAG_0 = FULL);
    } else if get!(MTAG_1) != FULL {
        put!(MPRICE_1 = price);
        put!(MVALUE_1 = value);
        put!(MDECIMALS_1 = token_decimals);
        put!(MOVERFLOW_1 = overflow);
        put!(MAMOUNT_1 = amount);
        put!(MTAG_1 = FULL);
    }
    answer(overflow, amount)
}

/// Armed with `CEILING_SIGNS`: an answer to a question of nothing negative at a positive price and seven decimals
/// is at least zero (`a_ceiling_valuation_of_nothing_negative_is_nothing_negative`,
/// `an_asset_amount_ceiling_of_nothing_negative_is_nothing_negative`). A cached price is served unchecked, so
/// its sign is a premise.
fn keep_sign(price: i128, asked: i128, decimals: u32, overflow: u32, answered: i128) {
    if is_armed(CEILING_SIGNS) && 0 < price && 0 <= asked && decimals == 7 {
        cvlr_assume!(overflow != 0 || 0 <= answered);
    }
}

fn answer(overflow: u32, value: i128) -> Result<i128, MCError> {
    if overflow != 0 { Err(MCError::OverOrUnderflow) } else { Ok(value) }
}
