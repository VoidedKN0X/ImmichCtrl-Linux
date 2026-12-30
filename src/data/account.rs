// SPDX-License-Identifier: GPL-3.0-only
//! The signed-in account, kept in the keyring (Secret Service), the Linux counterpart
//! of the Android app's Keystore-encrypted login.

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::api::{AuthType, Client};
use crate::data::guard::Secret;

/// The keyring items: every account, and the single one of the first versions.
const LIST: &str = "accounts";
const ONE: &str = "account";
/// A list that couldn't be read (completely), kept as it was. While it is there, nothing on the phone is
/// thrown away as "of somebody who isn't signed in".
const ASIDE: &str = "accounts-unreadable";
/// Something of the saved sign-ins couldn't be read: the window says so.
static NOTICE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn take_notice() -> bool {
    NOTICE.swap(false, std::sync::atomic::Ordering::SeqCst)
}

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
    /// The server's address on the home network (e.g. http://192.168.0.10:2283) and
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
        let mut c = Client::with_connection(base, Some((self.auth, self.secret.clone())), &self.connection)?;
        c.owner = self.mark().into();
        Ok(c)
    }
}

impl Account {
    /// One account's identity across servers.
    pub fn key(&self) -> String {
        format!("{}|{}", self.server, self.user_id)
    }

    /// Its folder says whose it is, for when the sign-in is lost one day ([left]).
    pub fn note(&self) {
        crate::data::kept::name(&self.mark(), &self.name, self.server.trim_end_matches("/api"));
    }

    /// The name of this account's folders on the phone.
    pub fn mark(&self) -> String {
        crate::data::kept::mark(&self.key())
    }
}

/// The stored list was read, and isn't one: nobody in it can be signed in again, except by signing in.
#[derive(Debug)]
pub struct Unreadable;
impl std::fmt::Display for Unreadable {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(crate::i18n::t("The saved sign-in can't be read any more. Sign in again."))
    }
}
impl std::error::Error for Unreadable {}

#[cfg(not(test))]
async fn keyring(kind: &str, what: Secret) -> Result<Option<Vec<u8>>, ()> {
    crate::data::guard::keyring(crate::app_id(), kind, what).await
}

/// One request to the keyring. No answer is an error, never "there is none".
async fn ask(kind: &str, what: Secret) -> Result<Option<Vec<u8>>> {
    keyring(kind, what).await.map_err(|_| crate::api::Said::t("This phone's keyring isn't answering, and it keeps your sign-in. Try again in a moment.").into())
}

/// Every signed-in account (several servers and accounts, as on Android).
pub async fn all() -> Result<Vec<Account>> {
    if let Some(b) = ask(LIST, Secret::Get).await? {
        // (Unreadable isn't "nobody": what is kept of the accounts would be thrown away.)
        if let Ok(list) = serde_json::from_slice(&b) {
            return Ok(list);
        }
        // One account that can't be read costs only itself.
        let rows: Vec<serde_json::Value> = serde_json::from_slice(&b).unwrap_or_default();
        let list: Vec<Account> = rows.into_iter().filter_map(|r| serde_json::from_value(r).ok()).collect();
        if list.is_empty() {
            return Err(Unreadable.into());
        }
        set_aside(b).await?;
        store(&list).await?;
        return Ok(list);
    }
    // The single account of earlier versions.
    if let Some(b) = ask(ONE, Secret::Get).await? {
        let list = vec![serde_json::from_slice::<Account>(&b).map_err(|_| Unreadable)?];
        store(&list).await?;
        let _ = ask(ONE, Secret::Delete).await;
        return Ok(list);
    }
    Ok(vec![])
}

/// Keeps what couldn't be read (the first one, when it happens again) before anything replaces it.
async fn set_aside(content: Vec<u8>) -> Result<()> {
    if ask(ASIDE, Secret::Get).await?.is_none() {
        ask(ASIDE, Secret::Put { label: "ImmichCtrl accounts (unreadable)".into(), value: content }).await?;
    }
    NOTICE.store(true, std::sync::atomic::Ordering::SeqCst);
    Ok(())
}

async fn store(list: &[Account]) -> Result<()> {
    ask(LIST, Secret::Put { label: crate::i18n::t("ImmichCtrl accounts").into(), value: serde_json::to_vec(list)? }).await.map(|_| ())
}

fn active_path() -> std::path::PathBuf {
    gtk::glib::user_config_dir().join("immichctrl").join("active-account")
}

/// The keyring answers that it holds no account, though one is in use here and wasn't signed out (that removes
/// [active_path]): the address of its server. Its item was deleted, or the keyring was made anew.
pub fn gone() -> Option<String> {
    let key = std::fs::read_to_string(active_path()).ok()?;
    let (server, _) = key.trim().split_once('|')?;
    Some(server.trim_end_matches("/api").to_string())
}

/// The account in use (the last one chosen, else the first).
pub async fn load() -> Result<Option<Account>> {
    let list = all().await?;
    let want = std::fs::read_to_string(active_path()).unwrap_or_default();
    Ok(list.iter().find(|a| a.key() == want.trim()).cloned().or_else(|| list.first().cloned()))
}

/// [load] at the start of the app: what is left on the phone of accounts you signed out goes (never of one that is
/// only missing), and what earlier versions kept without saying whose it was finds its account.
pub async fn start() -> Result<Option<Account>> {
    let list = all().await?;
    if ask(ASIDE, Secret::Get).await?.is_none() {
        let owners: Vec<String> = list.iter().map(Account::mark).collect();
        tokio::task::spawn_blocking(move || crate::data::kept::sweep(&owners)).await?;
    }
    tokio::spawn(adopt_offline(list));
    load().await
}

async fn adopt_offline(list: Vec<Account>) {
    let clients: Vec<Client> = list.iter().filter_map(|a| a.client().ok()).collect();
    // (All of them, or it isn't known that nobody has an album.)
    if clients.len() == list.len() {
        for c in &clients {
            crate::data::kept::open(&c.owner);
        }
        for a in &list {
            a.note();
        }
        crate::data::offline::adopt_old(&clients).await;
    }
}

pub fn set_active(a: &Account) {
    crate::saved::tell(crate::intact::write(&active_path(), a.key().as_bytes()));
}

/// Adds or updates an account and makes it the active one.
pub async fn save(a: &Account) -> Result<()> {
    let mut list = match all().await {
        Err(e) if e.is::<Unreadable>() => {
            for kind in [LIST, ONE] {
                if let Some(b) = ask(kind, Secret::Get).await? {
                    set_aside(b).await?;
                    break;
                }
            }
            vec![]
        }
        r => r?,
    };
    list.retain(|x| x.key() != a.key());
    list.insert(0, a.clone());
    store(&list).await?;
    // (Of the first versions: in the list now, or kept aside.)
    let _ = ask(ONE, Secret::Delete).await;
    set_active(a);
    Ok(())
}

/// "Forgot PIN?": tells the servers that this phone's sign-ins end, for as long as that takes them (not
/// the API keys: those stay yours).
pub async fn sign_out_everywhere() {
    let work = async {
        for a in all().await.unwrap_or_default().iter().filter(|a| a.auth == AuthType::Bearer) {
            if let Ok(c) = a.client() {
                let _ = tokio::time::timeout(std::time::Duration::from_secs(5), c.logout()).await;
            }
        }
    };
    let _ = tokio::time::timeout(std::time::Duration::from_secs(15), work).await;
}

/// Signs out: the account and all that is kept of it leave this phone, then its server is told that the
/// sign-in ends (for as long as that takes it; without a connection the phone is clean all the same).
pub async fn sign_out(a: &Account) -> Result<()> {
    let owner = a.mark();
    // (What was kept without saying whose it was may be of an account whose sign-in is lost.)
    let last = all().await?.iter().all(|x| x.key() == a.key()) && left().await?.is_empty();
    crate::data::kept::leaving(&owner, last)?;
    if let Err(e) = remove(a).await {
        crate::data::kept::staying(&owner);
        return Err(e);
    }
    if !tokio::task::spawn_blocking(move || crate::data::kept::forget(&owner)).await? {
        tracing::warn!("not everything of the account could be removed; tried again at the next start");
    }
    if let Ok(c) = a.client() {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(10), c.logout()).await;
    }
    Ok(())
}

/// The accounts of which something is kept here though they aren't signed in: their sign-in was lost.
pub async fn left() -> Result<Vec<crate::data::kept::Left>> {
    let owners: Vec<String> = signed_in().await?.iter().map(Account::mark).collect();
    let mut l = tokio::task::spawn_blocking(move || crate::data::kept::left(&owners)).await?;
    // (Its folder doesn't say it yet: lost before the first start of a version that notes it.)
    if let Some(server) = gone() {
        let mark = crate::data::kept::mark(std::fs::read_to_string(active_path()).unwrap_or_default().trim());
        l.iter_mut().filter(|x| x.owner == mark && x.server.is_empty()).for_each(|x| x.server = server.clone());
    }
    Ok(l)
}

/// Who is signed in; nobody when the list can't be read any more.
async fn signed_in() -> Result<Vec<Account>> {
    match all().await {
        Err(e) if e.is::<Unreadable>() => Ok(vec![]),
        r => r,
    }
}

/// Removes what is kept of an account that isn't signed in any more ([left]).
pub async fn remove_left(owner: String) -> Result<()> {
    let list = signed_in().await?;
    anyhow::ensure!(!list.iter().any(|a| a.mark() == owner), "signed in");
    let last = list.is_empty() && left().await?.iter().all(|l| l.owner == owner);
    if crate::data::kept::mark(std::fs::read_to_string(active_path()).unwrap_or_default().trim()) == owner {
        std::fs::remove_file(active_path())?;
    }
    tokio::task::spawn_blocking(move || {
        crate::data::kept::leaving(&owner, last)?;
        anyhow::ensure!(crate::data::kept::forget(&owner), "not everything could be removed");
        Ok(())
    })
    .await?
}

/// Removes one account (sign out); the others stay.
pub async fn remove(a: &Account) -> Result<()> {
    let mut list = all().await?;
    list.retain(|x| x.key() != a.key());
    if list.is_empty() {
        ask(LIST, Secret::Delete).await?;
        ask(ASIDE, Secret::Delete).await?;
        // (It holds the server and the user.)
        let _ = std::fs::remove_file(active_path());
    } else {
        store(&list).await?;
        set_active(&list[0]);
    }
    Ok(())
}

#[cfg(test)]
use tests::keyring;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// The keyring of the tests: Err while silent.
    static RING: std::sync::Mutex<(BTreeMap<String, Vec<u8>>, bool)> = std::sync::Mutex::new((BTreeMap::new(), false));
    pub async fn keyring(kind: &str, what: Secret) -> Result<Option<Vec<u8>>, ()> {
        let mut r = RING.lock().unwrap();
        if r.1 {
            return Err(());
        }
        match what {
            Secret::Get | Secret::GetKey => return Ok(r.0.get(kind).cloned()),
            Secret::Put { value, .. } => drop(r.0.insert(kind.into(), value)),
            Secret::PutNew { value, .. } => drop(r.0.entry(kind.into()).or_insert(value)),
            Secret::Delete => drop(r.0.remove(kind)),
        }
        Ok(None)
    }
    fn who(n: &str) -> Account {
        Account { server: format!("https://{n}.example.org/api"), auth: AuthType::ApiKey, secret: "k".into(), user_id: n.into(), name: n.into(), email: String::new(), connection: Default::default(), local_server: None, use_local: false }
    }

    #[tokio::test]
    async fn a_silent_keyring_is_not_signed_out() {
        let _turn = crate::data::kept::TURN.lock().await;
        let names = || async { all().await.map(|l| l.into_iter().map(|a| a.name).collect::<Vec<_>>()) };
        // The single account of the first versions moves into the list.
        RING.lock().unwrap().0.insert(ONE.into(), serde_json::to_vec(&who("alice")).unwrap());
        assert_eq!(names().await.unwrap(), ["alice"]);
        save(&who("bob")).await.unwrap();
        assert_eq!(load().await.unwrap().unwrap().name, "bob");
        let before = RING.lock().unwrap().0.clone();
        let dir = crate::data::kept::data(&who("alice").mark());
        std::fs::create_dir_all(dir.join("offline")).unwrap();
        RING.lock().unwrap().1 = true;
        // No answer: an error everywhere, and nothing is written, taken out or thrown away.
        assert!(start().await.is_err() && all().await.is_err() && save(&who("carol")).await.is_err() && sign_out(&who("alice")).await.is_err());
        RING.lock().unwrap().1 = false;
        assert!(RING.lock().unwrap().0 == before && dir.exists());
        assert_eq!(names().await.unwrap(), ["bob", "alice"]);
        // Something that isn't a list: said, nothing thrown away, and signing in again works.
        RING.lock().unwrap().0.insert(LIST.into(), b"rubbish".to_vec());
        assert!(start().await.is_err_and(|e| e.is::<Unreadable>()) && dir.exists());
        save(&who("alice")).await.unwrap();
        assert_eq!(names().await.unwrap(), ["alice"]);
        // What it was is kept, and while it is, nobody's data goes.
        assert!(take_notice() && !take_notice() && RING.lock().unwrap().0[ASIDE] == b"rubbish");
        let other = crate::data::kept::data(&who("dave").mark());
        std::fs::create_dir_all(&other).unwrap();
        start().await.unwrap();
        assert!(other.exists());
        // One bad account costs only itself.
        let mut two = serde_json::to_value([who("alice"), who("bob")]).unwrap();
        two[1]["auth"] = 7.into();
        RING.lock().unwrap().0.insert(LIST.into(), serde_json::to_vec(&two).unwrap());
        assert_eq!(names().await.unwrap(), ["alice"]);
        assert!(take_notice());
        // The single one of the first versions, unreadable: not "nobody".
        let list = RING.lock().unwrap().0.remove(LIST).unwrap();
        RING.lock().unwrap().0.insert(ONE.into(), b"rubbish".to_vec());
        assert!(start().await.is_err_and(|e| e.is::<Unreadable>()) && other.exists());
        RING.lock().unwrap().0.remove(ONE);
        RING.lock().unwrap().0.insert(LIST.into(), list);
        // Taken out of the keyring, without signing out: known, and nothing of it is thrown away.
        let list = RING.lock().unwrap().0.remove(LIST).unwrap();
        let aside = RING.lock().unwrap().0.remove(ASIDE).unwrap();
        assert!(start().await.unwrap().is_none() && gone().is_some_and(|s| s == "https://alice.example.org") && dir.exists() && other.exists());
        RING.lock().unwrap().0.insert(LIST.into(), list);
        RING.lock().unwrap().0.insert(ASIDE.into(), aside);
        remove(&who("alice")).await.unwrap();
        assert!(gone().is_none());
        assert!(load().await.unwrap().is_none() && !RING.lock().unwrap().0.contains_key(LIST) && !RING.lock().unwrap().0.contains_key(ASIDE) && !active_path().exists());
        // Nobody signed "dave" out. (sign_out does the rest: kept.rs.)
        start().await.unwrap();
        assert!(other.exists());
        assert!(left().await.unwrap().iter().any(|l| l.owner == who("dave").mark()));
        remove_left(who("dave").mark()).await.unwrap();
        assert!(!other.exists() && !left().await.unwrap().iter().any(|l| l.owner == who("dave").mark()));
        start().await.unwrap();
        let _ = std::fs::remove_dir_all(dir);
        // Alice's sign-in is lost and Bob signs out: what was kept without saying whose it was may be Alice's, and stays
        // until she is removed too.
        let (old, note) = (crate::data::kept::data_root().join("offline"), crate::data::kept::data_root().join("backup.json"));
        std::fs::create_dir_all(old.join("al1")).unwrap();
        std::fs::write(&note, b"{}").unwrap();
        for l in left().await.unwrap() {
            remove_left(l.owner).await.unwrap();
        }
        std::fs::create_dir_all(old.join("al1")).unwrap();
        std::fs::write(&note, b"{}").unwrap();
        std::fs::create_dir_all(crate::data::kept::data(&who("alice").mark())).unwrap();
        // (Port 1 answers nobody: telling the server ends at once.)
        let bob = Account { server: "http://127.0.0.1:1/api".into(), ..who("bob") };
        save(&bob).await.unwrap();
        sign_out(&bob).await.unwrap();
        assert!(load().await.unwrap().is_none() && old.join("al1").exists() && note.exists());
        start().await.unwrap();
        assert!(old.join("al1").exists() && note.exists());
        remove_left(who("alice").mark()).await.unwrap();
        assert!(!old.exists() && !note.exists());
    }
}
