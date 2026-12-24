//! Native twins of `certora/chainlink_sep_40_adapter/spec`: each rule's property on concrete inputs.

extern crate std;

use std::panic::{AssertUnwindSafe, catch_unwind};

use sep_40_oracle::{Asset, PriceData};
use soroban_sdk::{
    Address, BytesN, Env, I256, Map, Symbol, contract, contractimpl, contracttype, map as smap,
    testutils::Address as _,
};

use crate::{
    chainlink::{ProxyReadError, Round},
    contract::{ChainlinkSep40AdapterContract, ChainlinkSep40AdapterContractClient},
};

#[contracttype]
enum ProxyKey {
    Round(BytesN<32>),
    Decimals,
    Mode,
}

const ANSWERS: u32 = 0;
const ERRS: u32 = 1;
const PANICS: u32 = 2;

/// A proxy that answers each id's round only to a read at the decimals it was set for.
#[contract]
struct Proxy;

#[contractimpl]
impl Proxy {
    pub fn set_round(e: Env, data_id: BytesN<32>, decimals: u32, answer: I256, timestamp: u64) {
        let storage = e.storage().instance();
        storage.set(&ProxyKey::Round(data_id), &Round { answer, round_id: 1, timestamp });
        storage.set(&ProxyKey::Decimals, &decimals);
    }

    pub fn set_mode(e: Env, mode: u32) {
        e.storage().instance().set(&ProxyKey::Mode, &mode);
    }

    pub fn latest_round(
        e: Env,
        data_id: BytesN<32>,
        decimals: u32,
    ) -> Result<Round, ProxyReadError> {
        let storage = e.storage().instance();
        match storage.get(&ProxyKey::Mode).unwrap_or(ANSWERS) {
            ERRS => return Err(ProxyReadError::NoDataPresent),
            PANICS => panic!("feed frozen"),
            _ => {}
        }
        if storage.get::<_, u32>(&ProxyKey::Decimals) != Some(decimals) {
            return Err(ProxyReadError::InvalidDecimals);
        }
        storage.get(&ProxyKey::Round(data_id)).ok_or(ProxyReadError::NoDataPresent)
    }
}

const DECIMALS: u32 = 14;
const STAMP: u64 = 1_799_999_000;

struct Setup<'a> {
    e: Env,
    proxy: ProxyClient<'a>,
    adapter: ChainlinkSep40AdapterContractClient<'a>,
    token: Address,
    id: BytesN<32>,
    other: Address,
    other_id: BytesN<32>,
}

/// An adapter listing two tokens under two ids, the second answering a different round.
fn setup<'a>() -> Setup<'a> {
    let e = Env::default();
    let proxy = ProxyClient::new(&e, &e.register(Proxy, ()));
    let (token, other) = (Address::generate(&e), Address::generate(&e));
    let (id, other_id) = (BytesN::from_array(&e, &[7; 32]), BytesN::from_array(&e, &[8; 32]));
    proxy.set_round(&id, &DECIMALS, &I256::from_i128(&e, 1), &STAMP);
    proxy.set_round(&other_id, &DECIMALS, &I256::from_i128(&e, 2), &STAMP);
    let feeds = smap![&e, (token.clone(), id.clone()), (other.clone(), other_id.clone())];
    let adapter = ChainlinkSep40AdapterContractClient::new(
        &e,
        &e.register(ChainlinkSep40AdapterContract, (proxy.address.clone(), DECIMALS, feeds)),
    );
    Setup { e, proxy, adapter, token, id, other, other_id }
}

fn read(s: &Setup, token: &Address) -> Option<(i128, u64)> {
    s.adapter.lastprice(&Asset::Stellar(token.clone())).map(|p: PriceData| (p.price, p.timestamp))
}

#[test]
fn prop_a_chainlink_price_is_the_proxys_round_at_the_adapters_decimals() {
    let s = setup();
    for (price, timestamp) in
        [(1, 0), (18_265_440_093_400, STAMP), (i64::MAX as i128 + 1, u64::MAX), (i128::MAX, 1)]
    {
        s.proxy.set_round(&s.id, &DECIMALS, &I256::from_i128(&s.e, price), &timestamp);
        assert_eq!(read(&s, &s.token), Some((price, timestamp)));
        s.proxy.set_round(&s.other_id, &DECIMALS, &I256::from_i128(&s.e, 3), &STAMP);
        assert_eq!(read(&s, &s.other), Some((3, STAMP)), "a token read another token's id");
    }
    s.proxy.set_round(&s.id, &(DECIMALS + 1), &I256::from_i128(&s.e, 5), &STAMP);
    assert_eq!(read(&s, &s.token), None, "a round at other decimals was taken");
}

#[test]
fn prop_a_chainlink_round_outside_the_positive_i128_range_is_none() {
    let s = setup();
    let e = &s.e;
    let beyond = I256::from_i128(e, i128::MAX).add(&I256::from_i32(e, 1));
    for answer in [
        I256::from_i128(e, 0),
        I256::from_i128(e, -1),
        I256::from_i128(e, i128::MIN),
        beyond.clone(),
        beyond.mul(&beyond),
        I256::from_i128(e, i128::MIN).sub(&I256::from_i32(e, 1)),
        I256::from_parts(e, 0, 1, 0, 1),
    ] {
        s.proxy.set_round(&s.id, &DECIMALS, &answer, &STAMP);
        assert_eq!(read(&s, &s.token), None);
    }
}

#[test]
fn prop_a_failed_chainlink_read_is_none() {
    let s = setup();
    for mode in [ERRS, PANICS] {
        s.proxy.set_mode(&mode);
        assert_eq!(read(&s, &s.token), None);
    }
}

#[test]
fn prop_a_chainlink_unlisted_asset_is_none() {
    let s = setup();
    assert_eq!(read(&s, &Address::generate(&s.e)), None);
    assert!(s.adapter.lastprice(&Asset::Other(Symbol::new(&s.e, "USD"))).is_none());
    assert_eq!(read(&s, &s.token), Some((1, STAMP)), "the listed token stopped answering");
}

#[test]
fn prop_chainlink_history_reads_are_none() {
    let s = setup();
    let asset = Asset::Stellar(s.token.clone());
    for timestamp in [0, STAMP, u64::MAX] {
        assert!(s.adapter.price(&asset, &timestamp).is_none());
    }
    for records in [0, 1, u32::MAX] {
        assert!(s.adapter.prices(&asset, &records).is_none());
    }
}

#[test]
fn prop_a_chainlink_deploy_needs_usable_decimals_and_answering_feeds() {
    let deploys = |decimals: u32, listed: bool, mode: u32| {
        let e = Env::default();
        let proxy = ProxyClient::new(&e, &e.register(Proxy, ()));
        let id = BytesN::from_array(&e, &[7; 32]);
        proxy.set_round(&id, &decimals, &I256::from_i128(&e, 1), &STAMP);
        proxy.set_mode(&mode);
        let mut feeds = Map::new(&e);
        if listed {
            feeds.set(Address::generate(&e), id);
        }
        let deploy =
            || e.register(ChainlinkSep40AdapterContract, (proxy.address.clone(), decimals, feeds));
        catch_unwind(AssertUnwindSafe(deploy)).is_ok()
    };
    for decimals in [0, 7, 18, 19, u32::MAX] {
        for listed in [false, true] {
            for mode in [ANSWERS, ERRS, PANICS] {
                let usable = decimals <= 18 && listed && mode == ANSWERS;
                assert_eq!(deploys(decimals, listed, mode), usable, "{decimals} {listed} {mode}");
            }
        }
    }
}
