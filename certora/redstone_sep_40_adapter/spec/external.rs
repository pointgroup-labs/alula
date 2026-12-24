//! RedStone feeds as typed nondeterministic answers: a planned read answers its plan, and any other read any
//! price data or decimals, or a failure from `any_failure`. A plan is keyed by the feed's address, so a rule
//! that sees it back proves the adapter read that feed.

use cvlr::nondet::nondet;
use soroban_sdk::{Address, ConversionError, Env, Error, InvokeError, Symbol, U256, symbol_short};

use crate::redstone::{RSPriceData, RedStonePriceFeedClient};

const PRICE: Symbol = symbol_short!("CRTprice");
const PRICE_HI_HI: Symbol = symbol_short!("CRThihi");
const PRICE_HI_LO: Symbol = symbol_short!("CRThilo");
const PRICE_LO_HI: Symbol = symbol_short!("CRTlohi");
const PRICE_LO_LO: Symbol = symbol_short!("CRTlolo");
const PRICE_STAMP: Symbol = symbol_short!("CRTstamp");
const DECIMALS: Symbol = symbol_short!("CRTdecs");
const DECIMALS_VALUE: Symbol = symbol_short!("CRTdecv");
const FAILS: u32 = 1;
const ANSWERS: u32 = 2;

// Each kind is stored from a local: the prover reads a promoted `&ANSWERS` as arbitrary.

pub type Answer<T> = Result<Result<T, ConversionError>, Result<Error, InvokeError>>;

/// `feed` answers a price of `pieces` (big-endian `U256` pieces) with `package_timestamp` (ms) for the
/// rest of the run.
pub fn plan_price(e: &Env, feed: &Address, pieces: (u64, u64, u64, u64), package_timestamp: u64) {
    let storage = e.storage().temporary();
    storage.set(&(PRICE_HI_HI, feed.clone()), &pieces.0);
    storage.set(&(PRICE_HI_LO, feed.clone()), &pieces.1);
    storage.set(&(PRICE_LO_HI, feed.clone()), &pieces.2);
    storage.set(&(PRICE_LO_LO, feed.clone()), &pieces.3);
    storage.set(&(PRICE_STAMP, feed.clone()), &package_timestamp);
    let kind = ANSWERS;
    storage.set(&(PRICE, feed.clone()), &kind);
}

/// Every price read of `feed` fails, each with a failure from `any_failure`.
pub fn plan_price_failure(e: &Env, feed: &Address) {
    let kind = FAILS;
    e.storage().temporary().set(&(PRICE, feed.clone()), &kind);
}

/// `feed`'s `decimals()` answers `answer`, or for `None` fails with a failure from `any_failure`. The rule
/// draws `answer` because the prover does not read back a value drawn here.
pub fn plan_decimals(e: &Env, feed: &Address, answer: Option<u64>) {
    let storage = e.storage().temporary();
    let kind = match answer {
        None => FAILS,
        Some(decimals) => {
            storage.set(&(DECIMALS_VALUE, feed.clone()), &decimals);
            ANSWERS
        }
    };
    storage.set(&(DECIMALS, feed.clone()), &kind);
}

/// `RedStonePriceFeedClient::try_read_price_data`: `feed`'s plan with any `write_timestamp`, else any price
/// data or a failure from `any_failure`.
pub fn try_read_price_data(client: &RedStonePriceFeedClient) -> Answer<RSPriceData> {
    let (e, feed) = (&client.env, &client.address);
    let storage = e.storage().temporary();
    match storage.get::<_, u32>(&(PRICE, feed.clone())) {
        Some(ANSWERS) => {
            let price = U256::from_parts(
                e,
                storage.get(&(PRICE_HI_HI, feed.clone())).unwrap_or(0),
                storage.get(&(PRICE_HI_LO, feed.clone())).unwrap_or(0),
                storage.get(&(PRICE_LO_HI, feed.clone())).unwrap_or(0),
                storage.get(&(PRICE_LO_LO, feed.clone())).unwrap_or(0),
            );
            let package_timestamp = storage.get(&(PRICE_STAMP, feed.clone())).unwrap_or(0);
            Ok(Ok(RSPriceData { package_timestamp, price, write_timestamp: nondet() }))
        }
        Some(FAILS) => any_failure(),
        _ if nondet::<bool>() => {
            let price = U256::from_parts(e, nondet(), nondet(), nondet(), nondet());
            Ok(Ok(RSPriceData { package_timestamp: nondet(), price, write_timestamp: nondet() }))
        }
        _ => any_failure(),
    }
}

/// `RedStonePriceFeedClient::try_decimals`: `feed`'s plan, else any `u64` or a failure from `any_failure`.
pub fn try_decimals(client: &RedStonePriceFeedClient) -> Answer<u64> {
    let (e, feed) = (&client.env, &client.address);
    let storage = e.storage().temporary();
    match storage.get::<_, u32>(&(DECIMALS, feed.clone())) {
        Some(ANSWERS) => Ok(Ok(storage.get(&(DECIMALS_VALUE, feed.clone())).unwrap_or(0))),
        Some(FAILS) => any_failure(),
        _ if nondet::<bool>() => Ok(Ok(nondet())),
        _ => any_failure(),
    }
}

/// A conversion error, a contract error of any code, an abort, or an invoke error with a contract code of 3
/// or more. Other failures are assumed away: the adapter treats every failure alike.
fn any_failure<T>() -> Answer<T> {
    match nondet::<u32>() {
        0 => Ok(Err(ConversionError)),
        1 => Err(Ok(Error::from_contract_error(nondet()))),
        2 => Err(Err(InvokeError::Abort)),
        code => Err(Err(InvokeError::Contract(code))),
    }
}
