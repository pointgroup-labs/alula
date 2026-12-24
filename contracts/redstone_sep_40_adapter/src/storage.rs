use sep_40_oracle::Asset;
use soroban_sdk::{Address, Env, Vec, contracttype, panic_with_error};

use crate::{constants::*, error::RS40ACError};

/// A token's RedStone feed, with the decimals it reported when it was added.
#[contracttype]
#[derive(Clone)]
pub struct Feed {
    pub address: Address,
    pub decimals: u32,
}

#[cfg_attr(not(feature = "certora"), contracttype)]
pub enum DataKey {
    Admin,
    PendingAdmin,
    BaseAsset,
    Decimals,
    Resolution,
    /// Vec<Asset>: all registered assets
    Assets,
    /// Forward: token address → its `Feed`
    Feed(Address),
    /// Reverse: price feed contract address → token address (duplicate-feed guard)
    FeedToken(Address),
}

// The derived encoder spells each symbol out of `.rodata`, which the prover reads as arbitrary, so
// one key can encode two ways; the prover's build keys by tag and payload, equally injective.
#[cfg(feature = "certora")]
impl soroban_sdk::TryFromVal<Env, DataKey> for soroban_sdk::Val {
    type Error = soroban_sdk::ConversionError;

    fn try_from_val(e: &Env, key: &DataKey) -> Result<Self, Self::Error> {
        use soroban_sdk::{IntoVal, Val};
        // By value: `0u32.into_val(e)` borrows a promoted constant, and two such tags read back as one.
        let tag = |n: u32| -> Val { Val::from_u32(n).into() };
        Ok(match key {
            DataKey::Admin => tag(0),
            DataKey::PendingAdmin => tag(1),
            DataKey::BaseAsset => tag(2),
            DataKey::Decimals => tag(3),
            DataKey::Resolution => tag(4),
            DataKey::Assets => tag(5),
            DataKey::Feed(token) => (6u32, token.clone()).into_val(e),
            DataKey::FeedToken(feed) => (7u32, feed.clone()).into_val(e),
        })
    }
}

// A destructor keeps each key off `.rodata`, where two promoted keys would read back as one.
#[cfg(feature = "certora")]
impl Drop for DataKey {
    fn drop(&mut self) {}
}

pub fn set_base_asset(e: &Env, base_asset: &Asset) {
    e.storage().instance().set(&DataKey::BaseAsset, base_asset);
}
pub fn get_base_asset(e: &Env) -> Asset {
    e.storage()
        .instance()
        .get(&DataKey::BaseAsset)
        .unwrap_or_else(|| panic_with_error!(e, RS40ACError::InternalError))
}

pub fn set_decimals(e: &Env, decimals: u32) {
    e.storage().instance().set(&DataKey::Decimals, &decimals);
}
pub fn get_decimals(e: &Env) -> u32 {
    e.storage()
        .instance()
        .get(&DataKey::Decimals)
        .unwrap_or_else(|| panic_with_error!(e, RS40ACError::InternalError))
}

pub fn set_assets(e: &Env, assets: &Vec<Asset>) {
    e.storage().instance().set(&DataKey::Assets, assets);
}
pub fn get_assets(e: &Env) -> Vec<Asset> {
    e.storage()
        .instance()
        .get(&DataKey::Assets)
        .unwrap_or_else(|| panic_with_error!(e, RS40ACError::InternalError))
}

pub fn set_feed(e: &Env, token_address: &Address, feed: &Feed) {
    let fwd = DataKey::Feed(token_address.clone());
    e.storage().persistent().set(&fwd, feed);
    extend_persistent(e, &fwd);

    let rev = DataKey::FeedToken(feed.address.clone());
    e.storage().persistent().set(&rev, token_address);
    extend_persistent(e, &rev);
}

pub fn get_feed(e: &Env, token_address: &Address) -> Option<Feed> {
    let key = DataKey::Feed(token_address.clone());

    let feed: Option<Feed> = e.storage().persistent().get(&key);
    if feed.is_some() {
        extend_persistent(e, &key);
    }

    feed
}

pub fn get_feed_token(e: &Env, price_feed: &Address) -> Option<Address> {
    let key = DataKey::FeedToken(price_feed.clone());

    let token: Option<Address> = e.storage().persistent().get(&key);
    if token.is_some() {
        extend_persistent(e, &key);
    }

    token
}

pub fn set_admin(e: &Env, admin: &Address) {
    e.storage().instance().set(&DataKey::Admin, admin);
}

pub fn get_admin(e: &Env) -> Address {
    e.storage()
        .instance()
        .get(&DataKey::Admin)
        .unwrap_or_else(|| panic_with_error!(e, RS40ACError::InternalError))
}

pub fn set_pending_admin(e: &Env, pending_admin: &Address) {
    e.storage().instance().set(&DataKey::PendingAdmin, pending_admin);
}

pub fn get_pending_admin(e: &Env) -> Option<Address> {
    e.storage().instance().get(&DataKey::PendingAdmin)
}

pub fn remove_pending_admin(e: &Env) {
    e.storage().instance().remove(&DataKey::PendingAdmin);
}

pub fn set_resolution(e: &Env, resolution: u32) {
    e.storage().instance().set(&DataKey::Resolution, &resolution);
}

pub fn get_resolution(e: &Env) -> u32 {
    e.storage()
        .instance()
        .get(&DataKey::Resolution)
        .unwrap_or_else(|| panic_with_error!(e, RS40ACError::InternalError))
}

pub fn extend_instance(e: &Env) {
    e.storage().instance().extend_ttl(INSTANCE_THRESHOLD, INSTANCE_BUMP);
}
fn extend_persistent(e: &Env, key: &DataKey) {
    e.storage().persistent().extend_ttl(key, PERSISTENT_THRESHOLD, PERSISTENT_BUMP);
}
