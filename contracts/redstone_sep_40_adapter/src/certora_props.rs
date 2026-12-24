//! Native twins of `certora/redstone_sep_40_adapter/spec`: each rule's property on concrete inputs.
//! The write-scope twins check the getters and admin entries, not every entry their rules compare.

extern crate std;

use std::{vec, vec::Vec as StdVec};

use sep_40_oracle::Asset;
use soroban_sdk::{
    Address, Env, Map, Symbol, U256, contract, contractimpl, contracttype, map as smap,
    testutils::{Address as _, Ledger},
};

use crate::{
    contract::{RedStoneSep40AdapterContract, RedStoneSep40AdapterContractClient},
    redstone::RSPriceData,
};

#[contracttype]
enum FeedKey {
    Decimals,
    Data,
}

/// One RedStone feed: fixed decimals, and a price that may exceed `u128`.
#[contract]
struct Feed;

#[contractimpl]
impl Feed {
    pub fn __constructor(e: Env, decimals: u64) {
        e.storage().instance().set(&FeedKey::Decimals, &decimals);
    }

    pub fn set_price(e: Env, price: U256, package_timestamp: u64) {
        let data = RSPriceData { package_timestamp, price, write_timestamp: package_timestamp };
        e.storage().instance().set(&FeedKey::Data, &data);
    }

    pub fn read_price_data(e: Env) -> RSPriceData {
        e.storage().instance().get(&FeedKey::Data).unwrap()
    }

    pub fn decimals(e: Env) -> u64 {
        e.storage().instance().get(&FeedKey::Decimals).unwrap()
    }
}

const NOW: u64 = 1_800_000_000;
const RESOLUTION: u32 = 3_600;

fn env() -> Env {
    let e = Env::default();
    e.mock_all_auths();
    e.ledger().set_timestamp(NOW);
    e.cost_estimate().budget().reset_unlimited();
    e
}

fn feed(e: &Env, decimals: u64) -> FeedClient<'_> {
    FeedClient::new(e, &e.register(Feed, (decimals,)))
}

fn adapter<'a>(
    e: &Env,
    admin: &Address,
    decimals: u32,
    feeds: Map<Address, Address>,
) -> RedStoneSep40AdapterContractClient<'a> {
    let usd = Asset::Other(Symbol::new(e, "USD"));
    let id =
        e.register(RedStoneSep40AdapterContract, (admin.clone(), usd, decimals, RESOLUTION, feeds));
    RedStoneSep40AdapterContractClient::new(e, &id)
}

fn read(adapter: &RedStoneSep40AdapterContractClient, token: &Address) -> Option<(i128, u64)> {
    adapter.lastprice(&Asset::Stellar(token.clone())).map(|p| (p.price, p.timestamp))
}

fn u256(e: &Env, value: i128) -> U256 {
    U256::from_u128(e, value as u128)
}

/// An adapter at output scale `decimals` listing one token per feed scale in `feed_scales`, beside
/// a neighbor token on a feed of scale 5. Returns (adapter, [(feed scale, token, feed)]).
#[allow(clippy::type_complexity)]
fn grid<'a>(
    e: &'a Env,
    decimals: u32,
    feed_scales: &[u64],
) -> (RedStoneSep40AdapterContractClient<'a>, StdVec<(u32, Address, FeedClient<'a>)>) {
    let neighbor = feed(e, 5);
    neighbor.set_price(&u256(e, 1_234_567), &(NOW * 1_000));
    let mut feeds = smap![e, (Address::generate(e), neighbor.address.clone())];
    let mut listed = StdVec::new();
    for &scale in feed_scales {
        let (token, f) = (Address::generate(e), feed(e, scale));
        feeds.set(token.clone(), f.address.clone());
        listed.push((scale as u32, token, f));
    }
    (adapter(e, &Address::generate(e), decimals, feeds), listed)
}

fn raws(scale: i128) -> StdVec<i128> {
    let mut out = vec![0, 1, 9, 10, 11, 1_500_000, u64::MAX as i128, i128::MAX - 1, i128::MAX];
    out.extend([scale - 1, scale, scale + 1, i128::MAX / scale]);
    out.extend(scale.checked_mul(3).map(|x| x - 1));
    out.retain(|r| *r >= 0);
    out
}

#[test]
fn prop_a_redstone_price_is_scaled_down_from_its_own_feeds_decimals_toward_zero() {
    let e = env();
    for decimals in 0..=18_u32 {
        let scales: StdVec<u64> = (decimals as u64..=18).collect();
        let (adapter, listed) = grid(&e, decimals, &scales);
        for (feed_decimals, token, f) in &listed {
            let scale = 10_i128.pow(feed_decimals - decimals);
            for raw in raws(scale) {
                f.set_price(&u256(&e, raw), &(NOW * 1_000 + 999));
                match read(&adapter, token) {
                    Some((price, second)) => {
                        assert_eq!(second, NOW);
                        assert!(price > 0 && price * scale <= raw && raw - price * scale < scale);
                    }
                    None => {
                        assert!(raw < scale, "{raw} at {feed_decimals}->{decimals} was withheld")
                    }
                }
            }
        }
    }
}

/// The scale-up property on every gap in `lo..=hi` up to 57, and on the widest gaps there are.
fn scaled_up_across(lo: u32, hi: u32) {
    let e = env();
    let mut feeds_read = 0;
    for decimals in (1..=57_u32).chain([100, u32::MAX]) {
        let scales: StdVec<u64> = [0, 6, 8, 18]
            .into_iter()
            .filter(|s| (*s as u32) < decimals && (lo..=hi).contains(&(decimals - *s as u32)))
            .collect();
        if scales.is_empty() {
            continue;
        }
        let (adapter, listed) = grid(&e, decimals, &scales);
        for (feed_decimals, token, f) in &listed {
            feeds_read += 1;
            let gap = decimals - feed_decimals;
            let Some(scale) = 10_i128.checked_pow(gap) else {
                f.set_price(&u256(&e, 1), &(NOW * 1_000));
                assert_eq!(read(&adapter, token), None, "a gap of {gap} was not refused");
                continue;
            };
            // The least raw past `u128::MAX / scale`: a product that wraps lands small and positive.
            let wraps_positive = (u128::MAX / scale as u128) as i128 + 1;
            for raw in raws(scale).into_iter().chain([wraps_positive]) {
                f.set_price(&u256(&e, raw), &(NOW * 1_000));
                let exact = raw.checked_mul(scale);
                match read(&adapter, token) {
                    Some((price, second)) => {
                        assert_eq!(second, NOW);
                        assert!(price > 0 && exact == Some(price));
                    }
                    None => assert!(raw == 0 || exact.is_none(), "{raw} at gap {gap}"),
                }
            }
        }
    }
    assert!(feeds_read > 0);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_01_is_exact_or_refused() {
    scaled_up_across(1, 1);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_02_is_exact_or_refused() {
    scaled_up_across(2, 2);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_03_is_exact_or_refused() {
    scaled_up_across(3, 3);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_04_is_exact_or_refused() {
    scaled_up_across(4, 4);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_05_is_exact_or_refused() {
    scaled_up_across(5, 5);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_06_is_exact_or_refused() {
    scaled_up_across(6, 6);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_07_is_exact_or_refused() {
    scaled_up_across(7, 7);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_08_is_exact_or_refused() {
    scaled_up_across(8, 8);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_09_is_exact_or_refused() {
    scaled_up_across(9, 9);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_10_is_exact_or_refused() {
    scaled_up_across(10, 10);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_11_is_exact_or_refused() {
    scaled_up_across(11, 11);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_12_is_exact_or_refused() {
    scaled_up_across(12, 12);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_13_is_exact_or_refused() {
    scaled_up_across(13, 13);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_14_is_exact_or_refused() {
    scaled_up_across(14, 14);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_15_is_exact_or_refused() {
    scaled_up_across(15, 15);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_16_is_exact_or_refused() {
    scaled_up_across(16, 16);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_17_is_exact_or_refused() {
    scaled_up_across(17, 17);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_18_is_exact_or_refused() {
    scaled_up_across(18, 18);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_19_is_exact_or_refused() {
    scaled_up_across(19, 19);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_20_is_exact_or_refused() {
    scaled_up_across(20, 20);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_21_is_exact_or_refused() {
    scaled_up_across(21, 21);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_22_is_exact_or_refused() {
    scaled_up_across(22, 22);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_23_is_exact_or_refused() {
    scaled_up_across(23, 23);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_24_is_exact_or_refused() {
    scaled_up_across(24, 24);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_25_is_exact_or_refused() {
    scaled_up_across(25, 25);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_26_is_exact_or_refused() {
    scaled_up_across(26, 26);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_27_is_exact_or_refused() {
    scaled_up_across(27, 27);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_28_is_exact_or_refused() {
    scaled_up_across(28, 28);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_29_is_exact_or_refused() {
    scaled_up_across(29, 29);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_30_is_exact_or_refused() {
    scaled_up_across(30, 30);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_31_is_exact_or_refused() {
    scaled_up_across(31, 31);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_32_is_exact_or_refused() {
    scaled_up_across(32, 32);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_33_is_exact_or_refused() {
    scaled_up_across(33, 33);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_34_is_exact_or_refused() {
    scaled_up_across(34, 34);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_35_is_exact_or_refused() {
    scaled_up_across(35, 35);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_36_is_exact_or_refused() {
    scaled_up_across(36, 36);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_37_is_exact_or_refused() {
    scaled_up_across(37, 37);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_gap_38_is_exact_or_refused() {
    scaled_up_across(38, 38);
}

#[test]
fn prop_a_redstone_price_scaled_up_by_a_gap_over_38_is_refused() {
    scaled_up_across(39, u32::MAX);
}

#[test]
fn prop_a_stale_or_future_redstone_price_is_none() {
    let e = env();
    let (adapter, listed) = grid(&e, 8, &[8]);
    let (_, token, f) = &listed[0];
    let oldest = NOW - RESOLUTION as u64;
    for (ms, fresh) in [
        ((NOW + 1) * 1_000, false),
        (u64::MAX, false),
        ((oldest - 1) * 1_000 + 999, false),
        (0, false),
        (oldest * 1_000, true),
        (NOW * 1_000 + 999, true),
    ] {
        f.set_price(&u256(&e, 100), &ms);
        assert_eq!(read(&adapter, token).is_some(), fresh, "package timestamp {ms}");
    }
}

#[test]
fn prop_a_redstone_price_beyond_i128_is_none() {
    let e = env();
    let (adapter, listed) = grid(&e, 8, &[8]);
    let (_, token, f) = &listed[0];
    for price in [
        U256::from_u128(&e, i128::MAX as u128 + 1),
        U256::from_u128(&e, u128::MAX),
        U256::from_parts(&e, 0, 1, 0, 0),
        U256::from_parts(&e, u64::MAX, u64::MAX, u64::MAX, u64::MAX),
    ] {
        f.set_price(&price, &(NOW * 1_000));
        assert_eq!(read(&adapter, token), None);
    }
}

#[test]
fn prop_a_failed_redstone_read_is_none() {
    let e = env();
    let (adapter, listed) = grid(&e, 8, &[8]);
    let (_, token, _) = &listed[0];
    // The feed holds no price yet, so its read panics.
    assert_eq!(read(&adapter, token), None);
}

#[test]
fn prop_a_redstone_unlisted_asset_is_none() {
    let e = env();
    let (adapter, listed) = grid(&e, 8, &[8]);
    let (_, token, f) = &listed[0];
    f.set_price(&u256(&e, 100), &(NOW * 1_000));
    assert_eq!(read(&adapter, &Address::generate(&e)), None);
    assert!(adapter.lastprice(&Asset::Other(Symbol::new(&e, "USD"))).is_none());
    assert_eq!(read(&adapter, token), Some((100, NOW)), "the listed token stopped answering");
}

#[test]
fn prop_redstone_history_reads_are_refused() {
    let e = env();
    let (adapter, listed) = grid(&e, 8, &[8]);
    let asset = Asset::Stellar(listed[0].1.clone());
    assert!(adapter.try_price(&asset, &NOW).is_err());
    assert!(adapter.try_prices(&asset, &1).is_err());
}

fn auths(e: &Env) -> StdVec<Address> {
    e.auths().into_iter().map(|(address, _)| address).collect()
}

/// Each admin call, made once with every authorization mocked and once with none.
fn admin_gated(call: impl Fn(&Env, &RedStoneSep40AdapterContractClient) -> bool) {
    let e = env();
    let admin = Address::generate(&e);
    let adapter = adapter(&e, &admin, 8, Map::new(&e));
    assert!(call(&e, &adapter));
    assert_eq!(auths(&e), vec![admin], "the call did not require the stored admin alone");
    e.mock_auths(&[]);
    assert!(!call(&e, &adapter), "an unauthorized call went through");
}

#[test]
fn prop_only_the_redstone_admin_can_add_a_feed() {
    admin_gated(|e, adapter| {
        let f = feed(e, 8);
        adapter.try_add_feed(&Address::generate(e), &f.address).is_ok()
    });
}

#[test]
fn prop_only_the_redstone_admin_can_set_the_resolution() {
    admin_gated(|_, adapter| adapter.try_set_resolution(&600).is_ok());
}

#[test]
fn prop_only_the_redstone_admin_can_propose_a_successor() {
    admin_gated(|e, adapter| adapter.try_propose_admin(&Address::generate(e)).is_ok());
}

#[test]
fn prop_only_the_redstone_nominee_can_take_the_seat() {
    let e = env();
    let admin = Address::generate(&e);
    let adapter = adapter(&e, &admin, 8, Map::new(&e));
    let nominee = Address::generate(&e);
    adapter.propose_admin(&nominee);

    e.mock_auths(&[]);
    assert!(adapter.try_accept_admin().is_err(), "an unauthorized accept went through");
    e.mock_all_auths();
    adapter.accept_admin();
    assert_eq!(auths(&e), vec![nominee], "the accept did not require the nominee alone");
}

/// The decimals, resolution, asset count and whether the base is USD, as the getters report them.
fn snapshot(e: &Env, adapter: &RedStoneSep40AdapterContractClient) -> (u32, u32, usize, bool) {
    let base_is_usd = matches!(adapter.base(), Asset::Other(s) if s == Symbol::new(e, "USD"));
    (adapter.decimals(), adapter.resolution(), adapter.assets().len() as usize, base_is_usd)
}

fn stored<T: soroban_sdk::TryFromVal<Env, soroban_sdk::Val>>(
    e: &Env,
    adapter: &RedStoneSep40AdapterContractClient,
    key: crate::storage::DataKey,
) -> Option<T> {
    e.as_contract(&adapter.address, || {
        let instance: Option<T> = e.storage().instance().get(&key);
        instance.or_else(|| e.storage().persistent().get(&key))
    })
}

#[test]
fn prop_adding_a_redstone_feed_lists_it_at_its_own_decimals_and_writes_nothing_else() {
    use crate::storage::{DataKey, Feed as Listed};
    for reported in [0_u64, 6, 8, 18] {
        let e = env();
        let admin = Address::generate(&e);
        let neighbor = feed(&e, 7);
        let neighbor_token = Address::generate(&e);
        let adapter =
            adapter(&e, &admin, 8, smap![&e, (neighbor_token.clone(), neighbor.address.clone())]);
        let before = snapshot(&e, &adapter);
        let (token, f) = (Address::generate(&e), feed(&e, reported));

        adapter.add_feed(&token, &f.address);

        let listed: Listed = stored(&e, &adapter, DataKey::Feed(token.clone())).unwrap();
        assert_eq!((listed.address, listed.decimals as u64), (f.address.clone(), reported));
        let owner: Address = stored(&e, &adapter, DataKey::FeedToken(f.address.clone())).unwrap();
        assert_eq!(owner, token);
        assert!(matches!(adapter.assets().last(), Some(Asset::Stellar(t)) if t == token));
        let (decimals, resolution, len, base) = snapshot(&e, &adapter);
        assert_eq!((decimals, resolution, len, base), (before.0, before.1, before.2 + 1, before.3));
        let kept: Listed = stored(&e, &adapter, DataKey::Feed(neighbor_token.clone())).unwrap();
        assert_eq!((kept.address, kept.decimals), (neighbor.address.clone(), 7));
        assert_eq!(stored::<Address>(&e, &adapter, DataKey::Admin), Some(admin));
        assert_eq!(stored::<Address>(&e, &adapter, DataKey::PendingAdmin), None);
    }
}

#[test]
fn prop_setting_the_redstone_resolution_writes_only_the_resolution() {
    use crate::storage::DataKey;
    let e = env();
    let admin = Address::generate(&e);
    let adapter =
        adapter(&e, &admin, 8, smap![&e, (Address::generate(&e), feed(&e, 7).address.clone())]);
    let nominee = Address::generate(&e);
    adapter.propose_admin(&nominee);
    let before = snapshot(&e, &adapter);
    for resolution in [60, 600, 25 * 60 * 60] {
        adapter.set_resolution(&resolution);
        assert_eq!(snapshot(&e, &adapter), (before.0, resolution, before.2, before.3));
        assert_eq!(stored::<Address>(&e, &adapter, DataKey::Admin), Some(admin.clone()));
        assert_eq!(stored::<Address>(&e, &adapter, DataKey::PendingAdmin), Some(nominee.clone()));
    }
}

#[test]
fn prop_proposing_a_redstone_admin_writes_only_the_nominee() {
    use crate::storage::DataKey;
    let e = env();
    let admin = Address::generate(&e);
    let adapter =
        adapter(&e, &admin, 8, smap![&e, (Address::generate(&e), feed(&e, 7).address.clone())]);
    let before = snapshot(&e, &adapter);
    for _ in 0..2 {
        let nominee = Address::generate(&e);
        adapter.propose_admin(&nominee);
        assert_eq!(stored::<Address>(&e, &adapter, DataKey::PendingAdmin), Some(nominee));
        assert_eq!(stored::<Address>(&e, &adapter, DataKey::Admin), Some(admin.clone()));
        assert_eq!(snapshot(&e, &adapter), before);
    }
}

#[test]
fn prop_accepting_seats_the_redstone_nominee_and_writes_nothing_else() {
    use crate::storage::DataKey;
    let e = env();
    let adapter = adapter(
        &e,
        &Address::generate(&e),
        8,
        smap![&e, (Address::generate(&e), feed(&e, 7).address.clone())],
    );
    assert!(adapter.try_accept_admin().is_err(), "an accept without a nominee went through");
    let nominee = Address::generate(&e);
    adapter.propose_admin(&nominee);
    let before = snapshot(&e, &adapter);

    adapter.accept_admin();

    assert_eq!(stored::<Address>(&e, &adapter, DataKey::Admin), Some(nominee));
    assert_eq!(stored::<Address>(&e, &adapter, DataKey::PendingAdmin), None);
    assert_eq!(snapshot(&e, &adapter), before);
}

#[test]
fn prop_a_redstone_resolution_outside_its_bounds_is_refused() {
    for resolution in [0_u32, 59, 60, 61, 3_600, 25 * 60 * 60, 25 * 60 * 60 + 1, u32::MAX] {
        let e = env();
        let adapter = adapter(&e, &Address::generate(&e), 8, Map::new(&e));
        let in_bounds = (60..=25 * 60 * 60).contains(&resolution);
        assert_eq!(adapter.try_set_resolution(&resolution).is_ok(), in_bounds, "{resolution}");
    }
}

#[test]
fn prop_a_redstone_feed_without_usable_decimals_is_refused() {
    for reported in [None, Some(0_u64), Some(8), Some(18), Some(19), Some(u64::MAX)] {
        let e = env();
        let feed_address = match reported {
            Some(decimals) => feed(&e, decimals).address,
            None => Address::generate(&e),
        };
        let adapter = adapter(&e, &Address::generate(&e), 8, Map::new(&e));
        let added = adapter.try_add_feed(&Address::generate(&e), &feed_address).is_ok();
        assert_eq!(added, reported.is_some_and(|d| d <= 18), "{reported:?}");
    }
}

#[test]
fn prop_a_redstone_deploy_needs_a_resolution_in_bounds_and_usable_feed_decimals() {
    for resolution in [0_u32, 59, 60, 3_600, 25 * 60 * 60, 25 * 60 * 60 + 1, u32::MAX] {
        for reported in [None, Some(0_u64), Some(8), Some(18), Some(19), Some(u64::MAX)] {
            let e = env();
            let feed_address = match reported {
                Some(decimals) => feed(&e, decimals).address,
                None => Address::generate(&e),
            };
            let feeds = smap![&e, (Address::generate(&e), feed_address)];
            let usd = Asset::Other(Symbol::new(&e, "USD"));
            let args = (Address::generate(&e), usd, 8_u32, resolution, feeds);
            let deploy = || e.register(RedStoneSep40AdapterContract, args);
            let deployed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(deploy)).is_ok();
            let usable =
                (60..=25 * 60 * 60).contains(&resolution) && reported.is_some_and(|d| d <= 18);
            assert_eq!(deployed, usable, "{resolution} {reported:?}");
        }
    }
}

#[test]
fn prop_a_redstone_token_or_feed_already_listed_is_refused() {
    let e = env();
    let (token, f) = (Address::generate(&e), feed(&e, 8));
    let adapter =
        adapter(&e, &Address::generate(&e), 8, smap![&e, (token.clone(), f.address.clone())]);
    assert!(
        adapter.try_add_feed(&token, &feed(&e, 8).address).is_err(),
        "a listed token was relisted"
    );
    assert!(
        adapter.try_add_feed(&Address::generate(&e), &f.address).is_err(),
        "a used feed was reused"
    );
    assert!(adapter.try_add_feed(&Address::generate(&e), &feed(&e, 8).address).is_ok());

    for shared in [false, true] {
        let e = env();
        let first = feed(&e, 8).address;
        let second = if shared { first.clone() } else { feed(&e, 8).address };
        let feeds = smap![&e, (Address::generate(&e), first), (Address::generate(&e), second)];
        let usd = Asset::Other(Symbol::new(&e, "USD"));
        let args = (Address::generate(&e), usd, 8_u32, 3_600_u32, feeds);
        let deploy = || e.register(RedStoneSep40AdapterContract, args);
        let deployed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(deploy)).is_ok();
        assert_eq!(deployed, !shared, "a deploy listing one feed for two tokens: {shared}");
    }
}
