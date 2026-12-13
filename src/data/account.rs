// SPDX-License-Identifier: GPL-3.0-only
//! The signed-in account, kept in the keyring (Secret Service), the Linux counterpart
//! of the Android app's Keystore-encrypted login.

use std::collections::HashMap;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::api::{AuthType, Client};

#[derive(Clone, Serialize, Deserialize)]
pub struct Account {
    /// API root, e.g. https://photos.example.com/api
    pub server: String,
    pub auth: AuthType,
    pub secret: String,
    pub user_id: String,
    pub name: String,
    pub email: String,
    #[serde(default)]
    pub connection: crate::api::Connection,
    /// The server's address on the home network (e.g. http://192.168.1.10:2283) and
    /// whether to use it ("Use home address" / "Use public address"). Never switches by itself.
    #[serde(default)]
    pub local_server: Option<String>,
    #[serde(default)]
    pub use_local: bool,
}

impl Account {
    pub fn client(&self) -> Result<Client> {
        let base = match (&self.local_server, self.use_local) {
            (Some(l), true) => l.as_str(),
            _ => self.server.as_str(),
        };
        Client::with_connection(base, Some((self.auth, self.secret.clone())), &self.connection)
    }
}

impl Account {
    /// One account's identity across servers.
    pub fn key(&self) -> String {
        format!("{}|{}", self.server, self.user_id)
    }
}

fn attributes() -> HashMap<&'static str, &'static str> {
    HashMap::from([("application", "com.vknxworks.ImmichCtrl"), ("kind", "accounts")])
}

fn legacy_attributes() -> HashMap<&'static str, &'static str> {
    HashMap::from([("application", "com.vknxworks.ImmichCtrl"), ("kind", "account")])
}

async fn keyring() -> Result<oo7::Keyring> {
    oo7::Keyring::new().await.context("the keyring (Secret Service) is not available")
}

/// Every signed-in account (several servers and accounts, as on Android).
pub async fn all() -> Result<Vec<Account>> {
    let kr = keyring().await?;
    kr.unlock().await.ok();
    if let Some(item) = kr.search_items(&attributes()).await?.first() {
        return Ok(serde_json::from_slice(&item.secret().await?).unwrap_or_default());
    }
    // The single account of earlier versions.
    if let Some(item) = kr.search_items(&legacy_attributes()).await?.first() {
        if let Ok(a) = serde_json::from_slice::<Account>(&item.secret().await?) {
            let list = vec![a];
            store(&kr, &list).await?;
            let _ = kr.delete(&legacy_attributes()).await;
            return Ok(list);
        }
    }
    Ok(vec![])
}

async fn store(kr: &oo7::Keyring, list: &[Account]) -> Result<()> {
    kr.create_item(crate::i18n::t("ImmichCtrl accounts"), &attributes(), serde_json::to_vec(list)?, true).await?;
    Ok(())
}

fn active_path() -> std::path::PathBuf {
    gtk::glib::user_config_dir().join("immichctrl").join("active-account")
}

/// The account in use (the last one chosen, else the first).
pub async fn load() -> Result<Option<Account>> {
    let list = all().await?;
    let want = std::fs::read_to_string(active_path()).unwrap_or_default();
    Ok(list.iter().find(|a| a.key() == want.trim()).cloned().or_else(|| list.first().cloned()))
}

pub fn set_active(a: &Account) {
    let p = active_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, a.key());
}

/// Adds or updates an account and makes it the active one.
pub async fn save(a: &Account) -> Result<()> {
    let kr = keyring().await?;
    kr.unlock().await.ok();
    let mut list = all().await?;
    list.retain(|x| x.key() != a.key());
    list.insert(0, a.clone());
    store(&kr, &list).await?;
    set_active(a);
    Ok(())
}

/// Removes one account (sign out); the others stay.
pub async fn remove(a: &Account) -> Result<()> {
    let kr = keyring().await?;
    kr.unlock().await.ok();
    let mut list = all().await?;
    list.retain(|x| x.key() != a.key());
    if list.is_empty() {
        kr.delete(&attributes()).await?;
    } else {
        store(&kr, &list).await?;
        set_active(&list[0]);
    }
    Ok(())
}

pub async fn clear() -> Result<()> {
    keyring().await?.delete(&attributes()).await?;
    Ok(())
}
