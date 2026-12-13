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
}

impl Account {
    pub fn client(&self) -> Result<Client> {
        Client::new(&self.server, Some((self.auth, self.secret.clone())))
    }
}

fn attributes() -> HashMap<&'static str, &'static str> {
    HashMap::from([("application", "com.vknxworks.ImmichCtrl"), ("kind", "account")])
}

async fn keyring() -> Result<oo7::Keyring> {
    oo7::Keyring::new().await.context("the keyring (Secret Service) is not available")
}

pub async fn load() -> Result<Option<Account>> {
    let kr = keyring().await?;
    kr.unlock().await.ok();
    let items = kr.search_items(&attributes()).await?;
    let Some(item) = items.first() else { return Ok(None) };
    Ok(serde_json::from_slice(&item.secret().await?).ok())
}

pub async fn save(a: &Account) -> Result<()> {
    let kr = keyring().await?;
    kr.unlock().await.ok();
    kr.create_item(&format!("ImmichCtrl ({})", a.email), &attributes(), serde_json::to_vec(a)?, true).await?;
    Ok(())
}

pub async fn clear() -> Result<()> {
    keyring().await?.delete(&attributes()).await?;
    Ok(())
}
