//! The RedStone adapter: what `lastprice` answers for a feed's price or failure, each feed rescaled from its
//! own decimals; that the history reads never return; what a one-feed deploy requires; and what each admin
//! setter requires and writes.

use cvlr::{asserts::*, nondet::*};
use cvlr_macros::rule;
use sep_40_oracle::{Asset, PriceFeedTrait};
use soroban_sdk::{Address, Env, Map, TryFromVal, Val, Vec, symbol_short};

use crate::{
    certora_spec::external::{plan_decimals, plan_price, plan_price_failure},
    constants::{MAX_FEED_DECIMALS, MAX_RESOLUTION, MIN_RESOLUTION, REDSTONE_TS_PER_SEC},
    contract::RedStoneSep40AdapterContract,
    storage::{self, DataKey, Feed},
};

unsafe extern "C" {
    fn CERTORA_SOROBAN_is_auth(address: u64) -> u64;
}

/// Whether the prover's authorization oracle holds `address` to have authorized this invocation.
fn is_auth(address: &Address) -> bool {
    unsafe { CERTORA_SOROBAN_is_auth(address.to_val().get_payload()) != 0 }
}

fn any_address(e: &Env) -> Address {
    let handle: u64 = nondet();
    Address::try_from_val(e, &Val::from_payload((handle << 8) | 77)).unwrap()
}

/// An adapter with any admin, nominee or none, decimals and resolution, a Stellar base, and one neighboring
/// token listed through a feed of its own.
struct Seeded {
    admin: Address,
    pending: Option<Address>,
    neighbor: Address,
    neighbor_feed: Address,
}

fn seeded(e: &Env) -> Seeded {
    let s = Seeded {
        admin: any_address(e),
        pending: if nondet::<bool>() { Some(any_address(e)) } else { None },
        neighbor: any_address(e),
        neighbor_feed: any_address(e),
    };
    storage::set_admin(e, &s.admin);
    match &s.pending {
        Some(pending) => storage::set_pending_admin(e, pending),
        None => storage::remove_pending_admin(e),
    }
    storage::set_base_asset(e, &Asset::Stellar(any_address(e)));
    storage::set_decimals(e, nondet());
    storage::set_resolution(e, nondet());
    let feed = Feed { address: s.neighbor_feed.clone(), decimals: nondet() };
    storage::set_feed(e, &s.neighbor, &feed);
    let mut assets = Vec::new(e);
    assets.push_back(Asset::Stellar(s.neighbor.clone()));
    storage::set_assets(e, &assets);
    s
}

/// The eight entries `seeded` writes, each as its handle; "writes nothing else" and "writes only" mean the
/// rest of these are unchanged. Handles need no decoding: the prover leaves `symbol_index_in_strs`
/// unimplemented, so a decoded `Asset` names any variant.
#[derive(PartialEq)]
struct Snapshot {
    admin: Option<u64>,
    pending: Option<u64>,
    base: Option<u64>,
    decimals: Option<u64>,
    resolution: Option<u64>,
    assets: Option<u64>,
    feed: Option<u64>,
    feed_token: Option<u64>,
}

fn handle(e: &Env, key: &DataKey, persistent: bool) -> Option<u64> {
    let value: Option<Val> = if persistent {
        e.storage().persistent().get(key)
    } else {
        e.storage().instance().get(key)
    };
    value.map(|v| v.get_payload())
}

fn snapshot(e: &Env, s: &Seeded) -> Snapshot {
    Snapshot {
        admin: handle(e, &DataKey::Admin, false),
        pending: handle(e, &DataKey::PendingAdmin, false),
        base: handle(e, &DataKey::BaseAsset, false),
        decimals: handle(e, &DataKey::Decimals, false),
        resolution: handle(e, &DataKey::Resolution, false),
        assets: handle(e, &DataKey::Assets, false),
        feed: handle(e, &DataKey::Feed(s.neighbor.clone()), true),
        feed_token: handle(e, &DataKey::FeedToken(s.neighbor_feed.clone()), true),
    }
}

/// An adapter whose admin is known and whose asset list is empty; the admin is returned.
fn administered(e: &Env) -> Address {
    let admin = any_address(e);
    storage::set_admin(e, &admin);
    storage::set_assets(e, &Vec::new(e));
    admin
}

/// `token` listed through a feed of `feed_decimals`, at output `decimals` and any resolution; every other
/// listing is arbitrary. Returns the feed.
fn listed(e: &Env, token: &Address, feed_decimals: u32, decimals: u32) -> Address {
    let feed = any_address(e);
    storage::set_decimals(e, decimals);
    storage::set_resolution(e, nondet());
    storage::set_feed(e, token, &Feed { address: feed.clone(), decimals: feed_decimals });
    feed
}

/// A price of `feed` that fits an `i128` and is fresh: stamped no later than now and no older than the
/// resolution. Returns the price and its second.
fn plan_fresh_price(e: &Env, feed: &Address) -> (i128, u64) {
    let (lo_hi, lo_lo, package_timestamp): (u64, u64, u64) = (nondet(), nondet(), nondet());
    cvlr_assume!(lo_hi < 1 << 63);
    let second = package_timestamp / REDSTONE_TS_PER_SEC;
    let now = e.ledger().timestamp();
    cvlr_assume!(second <= now && now - second <= storage::get_resolution(e) as u64);
    plan_price(e, feed, (0, 0, lo_hi, lo_lo), package_timestamp);
    (((lo_hi as i128) << 64) | lo_lo as i128, second)
}

/// **Scaled down from the feed's own decimals (at most 18), a fresh `i128` price rounds toward zero by less
/// than one output unit, and is withheld only when it rounds to zero.**
#[rule]
pub fn a_redstone_price_is_scaled_down_from_its_own_feeds_decimals_toward_zero() {
    let e = Env::default();
    let token = any_address(&e);
    let (feed_decimals, decimals): (u32, u32) = (nondet(), nondet());
    cvlr_assume!(decimals <= feed_decimals && feed_decimals <= MAX_FEED_DECIMALS as u32);
    let feed = listed(&e, &token, feed_decimals, decimals);
    let (raw, second) = plan_fresh_price(&e, &feed);

    let answer = RedStoneSep40AdapterContract::lastprice(e.clone(), Asset::Stellar(token));

    let scale = 10_i128.pow(feed_decimals - decimals);
    match answer {
        Some(p) => cvlr_assert!(
            p.price > 0
                && p.timestamp == second
                && p.price
                    .checked_mul(scale)
                    .is_some_and(|floor| floor <= raw && raw - floor < scale)
        ),
        None => cvlr_assert!(raw < scale),
    }
}

/// **Scaled up from the feed's own decimals (at most 18), a fresh `i128` price is the exact product, or none
/// when that product is zero or leaves `i128`.** Each rule below covers the gaps `lo..=hi`; together they
/// cover `1..=u32::MAX`.
fn scaled_up_across(lo: u32, hi: u32) {
    let e = Env::default();
    let token = any_address(&e);
    let (feed_decimals, decimals): (u32, u32) = (nondet(), nondet());
    cvlr_assume!(feed_decimals < decimals && feed_decimals <= MAX_FEED_DECIMALS as u32);
    let gap = decimals - feed_decimals;
    cvlr_assume!(lo <= gap && gap <= hi);
    let feed = listed(&e, &token, feed_decimals, decimals);
    let (raw, second) = plan_fresh_price(&e, &feed);

    let answer = RedStoneSep40AdapterContract::lastprice(e.clone(), Asset::Stellar(token));

    // 10^39 exceeds i128::MAX, so a wider gap leaves no representable scale.
    if gap > 38 {
        cvlr_assert!(answer.is_none());
        return;
    }
    let exact = raw.checked_mul(10_i128.pow(gap));
    match answer {
        Some(p) => cvlr_assert!(p.price > 0 && p.timestamp == second && exact == Some(p.price)),
        None => cvlr_assert!(raw == 0 || exact.is_none()),
    }
}

// One rule per gap up to 38; `a_redstone_price_scaled_up_by_a_gap_over_38_is_refused` takes the rest.
#[rule]
pub fn a_redstone_price_scaled_up_by_gap_01_is_exact_or_refused() {
    scaled_up_across(1, 1);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_02_is_exact_or_refused() {
    scaled_up_across(2, 2);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_03_is_exact_or_refused() {
    scaled_up_across(3, 3);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_04_is_exact_or_refused() {
    scaled_up_across(4, 4);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_05_is_exact_or_refused() {
    scaled_up_across(5, 5);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_06_is_exact_or_refused() {
    scaled_up_across(6, 6);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_07_is_exact_or_refused() {
    scaled_up_across(7, 7);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_08_is_exact_or_refused() {
    scaled_up_across(8, 8);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_09_is_exact_or_refused() {
    scaled_up_across(9, 9);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_10_is_exact_or_refused() {
    scaled_up_across(10, 10);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_11_is_exact_or_refused() {
    scaled_up_across(11, 11);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_12_is_exact_or_refused() {
    scaled_up_across(12, 12);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_13_is_exact_or_refused() {
    scaled_up_across(13, 13);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_14_is_exact_or_refused() {
    scaled_up_across(14, 14);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_15_is_exact_or_refused() {
    scaled_up_across(15, 15);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_16_is_exact_or_refused() {
    scaled_up_across(16, 16);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_17_is_exact_or_refused() {
    scaled_up_across(17, 17);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_18_is_exact_or_refused() {
    scaled_up_across(18, 18);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_19_is_exact_or_refused() {
    scaled_up_across(19, 19);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_20_is_exact_or_refused() {
    scaled_up_across(20, 20);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_21_is_exact_or_refused() {
    scaled_up_across(21, 21);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_22_is_exact_or_refused() {
    scaled_up_across(22, 22);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_23_is_exact_or_refused() {
    scaled_up_across(23, 23);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_24_is_exact_or_refused() {
    scaled_up_across(24, 24);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_25_is_exact_or_refused() {
    scaled_up_across(25, 25);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_26_is_exact_or_refused() {
    scaled_up_across(26, 26);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_27_is_exact_or_refused() {
    scaled_up_across(27, 27);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_28_is_exact_or_refused() {
    scaled_up_across(28, 28);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_29_is_exact_or_refused() {
    scaled_up_across(29, 29);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_30_is_exact_or_refused() {
    scaled_up_across(30, 30);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_31_is_exact_or_refused() {
    scaled_up_across(31, 31);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_32_is_exact_or_refused() {
    scaled_up_across(32, 32);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_33_is_exact_or_refused() {
    scaled_up_across(33, 33);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_34_is_exact_or_refused() {
    scaled_up_across(34, 34);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_35_is_exact_or_refused() {
    scaled_up_across(35, 35);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_36_is_exact_or_refused() {
    scaled_up_across(36, 36);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_37_is_exact_or_refused() {
    scaled_up_across(37, 37);
}

#[rule]
pub fn a_redstone_price_scaled_up_by_gap_38_is_exact_or_refused() {
    scaled_up_across(38, 38);
}

/// **A fresh `i128` price scaled up by more than 38 decimals is refused: no `i128` holds the scale.** Seeded by
/// `scaled_up_across`, from a feed of at most 18 decimals.
#[rule]
pub fn a_redstone_price_scaled_up_by_a_gap_over_38_is_refused() {
    scaled_up_across(39, u32::MAX);
}

/// **A price stamped in the future, or older than the resolution, answers no price.**
#[rule]
pub fn a_stale_or_future_redstone_price_is_none() {
    let e = Env::default();
    let token = any_address(&e);
    let feed = listed(&e, &token, nondet(), nondet());
    let package_timestamp: u64 = nondet();
    let second = package_timestamp / REDSTONE_TS_PER_SEC;
    let now = e.ledger().timestamp();
    cvlr_assume!(second > now || now - second > storage::get_resolution(&e) as u64);
    plan_price(&e, &feed, (nondet(), nondet(), nondet(), nondet()), package_timestamp);

    cvlr_assert!(
        RedStoneSep40AdapterContract::lastprice(e.clone(), Asset::Stellar(token)).is_none()
    );
}

/// **A fresh price beyond `i128` answers no price: it is refused, not wrapped.**
#[rule]
pub fn a_redstone_price_beyond_i128_is_none() {
    let e = Env::default();
    let token = any_address(&e);
    let feed = listed(&e, &token, nondet(), nondet());
    let (hi_hi, hi_lo, lo_hi, lo_lo): (u64, u64, u64, u64) =
        (nondet(), nondet(), nondet(), nondet());
    cvlr_assume!(hi_hi != 0 || hi_lo != 0 || lo_hi >= 1 << 63);
    let package_timestamp: u64 = nondet();
    let (second, now) = (package_timestamp / REDSTONE_TS_PER_SEC, e.ledger().timestamp());
    cvlr_assume!(second <= now && now - second <= storage::get_resolution(&e) as u64);
    plan_price(&e, &feed, (hi_hi, hi_lo, lo_hi, lo_lo), package_timestamp);

    cvlr_assert!(
        RedStoneSep40AdapterContract::lastprice(e.clone(), Asset::Stellar(token)).is_none()
    );
}

/// **A read that fails as `plan_price_failure` draws it answers no price**: a conversion error, a contract
/// error, an abort, or an invoke error of contract code 3 or more (`any_failure`).
#[rule]
pub fn a_failed_redstone_read_is_none() {
    let e = Env::default();
    let token = any_address(&e);
    let feed = listed(&e, &token, nondet(), nondet());
    plan_price_failure(&e, &feed);

    cvlr_assert!(
        RedStoneSep40AdapterContract::lastprice(e.clone(), Asset::Stellar(token)).is_none()
    );
}

/// **A token without a feed, or the `Other` asset `USD`, answers no price, whatever any feed would say.**
#[rule]
pub fn a_redstone_unlisted_asset_is_none() {
    let e = Env::default();
    let token = any_address(&e);
    e.storage().persistent().remove(&DataKey::Feed(token.clone()));
    let asset =
        if nondet::<bool>() { Asset::Stellar(token) } else { Asset::Other(symbol_short!("USD")) };

    cvlr_assert!(RedStoneSep40AdapterContract::lastprice(e.clone(), asset).is_none());
}

/// **Neither history read returns, for any Stellar asset**: the assertion fails on any path where the
/// selected read returns.
#[rule]
pub fn redstone_history_reads_are_refused() {
    let e = Env::default();
    let asset = Asset::Stellar(any_address(&e));
    let read_history: bool = nondet();
    if read_history {
        if nondet::<bool>() {
            let _ = RedStoneSep40AdapterContract::price(e.clone(), asset, nondet());
        } else {
            let _ = RedStoneSep40AdapterContract::prices(e.clone(), asset, nondet());
        }
    }

    cvlr_assert!(!read_history);
}

#[rule]
pub fn only_the_redstone_admin_can_add_a_feed() {
    let e = Env::default();
    let admin = administered(&e);

    RedStoneSep40AdapterContract::add_feed(e.clone(), any_address(&e), any_address(&e));

    cvlr_assert!(is_auth(&admin));
}

#[rule]
pub fn only_the_redstone_admin_can_set_the_resolution() {
    let e = Env::default();
    let admin = any_address(&e);
    storage::set_admin(&e, &admin);

    RedStoneSep40AdapterContract::set_resolution(e.clone(), nondet());

    cvlr_assert!(is_auth(&admin));
}

#[rule]
pub fn only_the_redstone_admin_can_propose_a_successor() {
    let e = Env::default();
    let admin = any_address(&e);
    storage::set_admin(&e, &admin);

    RedStoneSep40AdapterContract::propose_admin(e.clone(), any_address(&e));

    cvlr_assert!(is_auth(&admin));
}

#[rule]
pub fn only_the_redstone_nominee_can_take_the_seat() {
    let e = Env::default();
    let nominee = any_address(&e);
    storage::set_pending_admin(&e, &nominee);

    RedStoneSep40AdapterContract::accept_admin(e.clone());

    cvlr_assert!(is_auth(&nominee));
}

/// **An added feed is listed both ways at the decimals it reports itself, the asset list grows by one, and
/// no other seeded entry changes.**
#[rule]
pub fn adding_a_redstone_feed_lists_it_at_its_own_decimals_and_writes_nothing_else() {
    let e = Env::default();
    let s = seeded(&e);
    let before = snapshot(&e, &s);
    let (token, feed) = (any_address(&e), any_address(&e));
    let reported: u64 = nondet();
    plan_decimals(&e, &feed, Some(reported));

    RedStoneSep40AdapterContract::add_feed(e.clone(), token.clone(), feed.clone());

    let listed = storage::get_feed(&e, &token);
    cvlr_assert!(matches!(listed, Some(Feed { address, decimals })
        if address == feed && decimals as u64 == reported));
    cvlr_assert!(storage::get_feed_token(&e, &feed) == Some(token.clone()));
    // The prover cannot decode the appended `Asset` (see `Snapshot`); the twin checks it.
    cvlr_assert!(storage::get_assets(&e).len() == 2);
    let after = snapshot(&e, &s);
    cvlr_assert!(after == Snapshot { assets: after.assets, ..before });
}

#[rule]
pub fn setting_the_redstone_resolution_writes_only_the_resolution() {
    let e = Env::default();
    let s = seeded(&e);
    let before = snapshot(&e, &s);
    let resolution: u32 = nondet();

    RedStoneSep40AdapterContract::set_resolution(e.clone(), resolution);

    cvlr_assert!(storage::get_resolution(&e) == resolution);
    let after = snapshot(&e, &s);
    cvlr_assert!(after == Snapshot { resolution: after.resolution, ..before });
}

#[rule]
pub fn proposing_a_redstone_admin_writes_only_the_nominee() {
    let e = Env::default();
    let s = seeded(&e);
    let before = snapshot(&e, &s);
    let nominee = any_address(&e);

    RedStoneSep40AdapterContract::propose_admin(e.clone(), nominee.clone());

    cvlr_assert!(storage::get_pending_admin(&e) == Some(nominee));
    let after = snapshot(&e, &s);
    cvlr_assert!(after == Snapshot { pending: after.pending, ..before });
}

/// **Accepting seats the nominee, clears the nomination, and changes no other seeded entry.**
#[rule]
pub fn accepting_seats_the_redstone_nominee_and_writes_nothing_else() {
    let e = Env::default();
    let s = seeded(&e);
    let before = snapshot(&e, &s);

    RedStoneSep40AdapterContract::accept_admin(e.clone());

    cvlr_assert!(matches!(&s.pending, Some(nominee) if storage::get_admin(&e) == *nominee));
    cvlr_assert!(storage::get_pending_admin(&e).is_none());
    let after = snapshot(&e, &s);
    cvlr_assert!(after == Snapshot { admin: after.admin, pending: after.pending, ..before });
}

/// **The setter refuses a resolution outside 60 s ..= 25 h**, on an `administered` adapter.
#[rule]
pub fn a_redstone_resolution_outside_its_bounds_is_refused() {
    let e = Env::default();
    administered(&e);
    let resolution: u32 = nondet();

    RedStoneSep40AdapterContract::set_resolution(e.clone(), resolution);

    cvlr_assert!(MIN_RESOLUTION <= resolution && resolution <= MAX_RESOLUTION);
}

/// **`add_feed` lists a feed only if its `decimals()` answers at most 18**, on an `administered` adapter.
#[rule]
pub fn a_redstone_feed_without_usable_decimals_is_refused() {
    let e = Env::default();
    administered(&e);
    let (token, feed) = (any_address(&e), any_address(&e));
    let answer: Option<u64> = if nondet::<bool>() { Some(nondet()) } else { None };
    plan_decimals(&e, &feed, answer);

    RedStoneSep40AdapterContract::add_feed(e.clone(), token, feed);

    cvlr_assert!(matches!(answer, Some(decimals) if decimals <= MAX_FEED_DECIMALS));
}

/// **A one-feed deploy with USD as its base completes only with a resolution in 60 s ..= 25 h and its feed's
/// `decimals()` answering at most 18.**
#[rule]
pub fn a_redstone_deploy_needs_a_resolution_in_bounds_and_usable_feed_decimals() {
    let e = Env::default();
    let (token, feed) = (any_address(&e), any_address(&e));
    let answer: Option<u64> = if nondet::<bool>() { Some(nondet()) } else { None };
    plan_decimals(&e, &feed, answer);
    let resolution: u32 = nondet();
    let mut feeds = Map::new(&e);
    feeds.set(token, feed);
    let base = Asset::Other(symbol_short!("USD"));
    let (admin, decimals) = (any_address(&e), nondet());

    RedStoneSep40AdapterContract::__constructor(
        e.clone(),
        admin,
        base,
        decimals,
        resolution,
        feeds,
    );

    cvlr_assert!(MIN_RESOLUTION <= resolution && resolution <= MAX_RESOLUTION);
    cvlr_assert!(matches!(answer, Some(decimals) if decimals <= MAX_FEED_DECIMALS));
}

/// **`add_feed` refuses a token that already has a feed, and a feed that already serves a token**, on an
/// `administered` adapter.
#[rule]
pub fn a_redstone_token_or_feed_already_listed_is_refused() {
    let e = Env::default();
    administered(&e);
    let (token, feed) = (any_address(&e), any_address(&e));
    let (token_listed, feed_listed): (bool, bool) = (nondet(), nondet());
    let persistent = e.storage().persistent();
    if token_listed {
        let held = Feed { address: any_address(&e), decimals: nondet() };
        persistent.set(&DataKey::Feed(token.clone()), &held);
    } else {
        persistent.remove(&DataKey::Feed(token.clone()));
    }
    if feed_listed {
        persistent.set(&DataKey::FeedToken(feed.clone()), &any_address(&e));
    } else {
        persistent.remove(&DataKey::FeedToken(feed.clone()));
    }

    RedStoneSep40AdapterContract::add_feed(e.clone(), token, feed);

    cvlr_assert!(!token_listed && !feed_listed);
}
