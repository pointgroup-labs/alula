//! The batch, position, flash-loan and liquidation processors as `InternalError`, and `storage::get_pool` as no
//! pool, reading and writing nothing; built only under `certora-entry`. Sound only for rules whose assertion reads
//! the authorization record alone: the record only grows, so what an entry point required before its first pool
//! read or processor still holds after it.

use soroban_sdk::{Address, Env, Vec};

use crate::{
    error::MCError,
    obligation::ObligationKey,
    oracle::Prices,
    pool::Pool,
    request::{Request, RequestTransfers},
};

pub fn batch(
    _: &Env,
    _: &Vec<Request>,
    _: &ObligationKey,
    _: &Option<Address>,
) -> Result<(), MCError> {
    Err(MCError::InternalError)
}

macro_rules! position_step {
    (priced $($name:ident),*) => {$(
        pub fn $name<'a>(
            _: &'a Env,
            _: &mut Prices,
            _: &ObligationKey,
            _: &Address,
            _: i128,
            _: &Option<Address>,
        ) -> Result<RequestTransfers<'a>, MCError> {
            Err(MCError::InternalError)
        }
    )*};
    ($($name:ident),*) => {$(
        pub fn $name<'a>(
            _: &'a Env,
            _: &ObligationKey,
            _: &Address,
            _: i128,
            _: &Option<Address>,
        ) -> Result<RequestTransfers<'a>, MCError> {
            Err(MCError::InternalError)
        }
    )*};
}

position_step!(repay);
position_step!(priced deposit, add_collateral, borrow, remove_collateral, withdraw);

pub fn flash_loan(_: &Env, _: &Address, _: &Address, _: &Address, _: i128) -> Result<(), MCError> {
    Err(MCError::InternalError)
}

#[allow(clippy::too_many_arguments)]
pub fn liquidate<'a>(
    _: &'a Env,
    _: &mut Prices,
    _: &ObligationKey,
    _: &ObligationKey,
    _: &Address,
    _: &Address,
    _: i128,
    _: i128,
) -> Result<RequestTransfers<'a>, MCError> {
    Err(MCError::InternalError)
}

pub fn pool(_: &Env, _: &Address) -> Option<Pool> {
    None
}
