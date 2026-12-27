// SPDX-License-Identifier: GPL-3.0-only
//! What the server has turned on (ServerSettings.kt). Immich 4 says it in one answer (`/config`, or `/public/config`
//! before you are signed in); the two it had before (`/server/features` and `/server/config`) are to go.

use anyhow::Result;
use serde_json::Value;

use super::models::{ServerConfig, ServerFeatures};
use super::Client;

#[derive(Clone, Debug, Default)]
pub struct Settings {
    pub features: ServerFeatures,
    pub config: ServerConfig,
    /// Apps can sign in with a passkey.
    pub passkeys: bool,
}

fn at<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    v.pointer(&format!("/{path}"))
}

fn flag(v: &Value, path: &str) -> Option<bool> {
    at(v, path)?.as_bool()
}

/// On only when all of them are; None when that can't be told.
fn all(v: &Value, paths: &[&str]) -> Option<bool> {
    let l: Vec<Option<bool>> = paths.iter().map(|p| flag(v, p)).collect();
    if l.contains(&Some(false)) { Some(false) } else { l.into_iter().collect::<Option<Vec<_>>>().map(|_| true) }
}

const ML: &str = "machineLearning/enabled";
const CLIP: &str = "machineLearning/clip/enabled";

/// Puts together what the server says. Each thing is looked up in the new answer first and then in the old ones. What
/// neither has gets the value under which nothing is deleted or hidden for good: above all, a trash that isn't mentioned
/// is not a trash that is off.
fn from(now: &Value, features: &Value, config: &Value) -> Settings {
    let is = |new: Option<bool>, old: &str, usual: bool| new.or_else(|| flag(features, old)).unwrap_or(usual);
    let domain = at(now, "server/externalDomain").or_else(|| at(config, "externalDomain")).and_then(Value::as_str);
    Settings {
        features: ServerFeatures {
            oauth: is(flag(now, "oauth/enabled"), "oauth", false),
            oauth_auto_launch: is(flag(now, "oauth/autoLaunch"), "oauthAutoLaunch", false),
            password_login: is(flag(now, "passwordLogin/enabled"), "passwordLogin", true),
            smart_search: is(all(now, &[ML, CLIP]), "smartSearch", false),
            facial_recognition: is(all(now, &[ML, "machineLearning/facialRecognition/enabled"]), "facialRecognition", false),
            map: is(flag(now, "map/enabled"), "map", false),
            trash: is(flag(now, "trash/enabled"), "trash", true),
            search: is(None, "search", true),
            duplicate_detection: is(all(now, &[ML, CLIP, "machineLearning/duplicateDetection/enabled"]), "duplicateDetection", false),
            ocr: is(all(now, &[ML, "machineLearning/ocr/enabled"]), "ocr", false),
            realtime_transcoding: is(flag(now, "ffmpeg/realtime/enabled"), "realtimeTranscoding", false),
        },
        config: ServerConfig {
            trash_days: at(now, "trash/days").or_else(|| at(config, "trashDays")).and_then(Value::as_i64).unwrap_or(30),
            external_domain: domain.unwrap_or_default().to_string(),
        },
        passkeys: flag(now, "passkey/enabled").unwrap_or(false),
    }
}

impl Client {
    /// None: this server has no such address.
    async fn said(&self, path: &str) -> Result<Option<Value>> {
        match self.get::<Value>(path, &[]).await {
            Err(e) if super::calls::is_404(&e) => Ok(None),
            r => r.map(Some),
        }
    }

    async fn new_settings(&self, signed_in: bool) -> Result<Option<Value>> {
        if signed_in {
            match self.said("/config").await {
                // An API key that may not read it: then what everybody may see, and the rest the old way.
                Err(e) if e.downcast_ref::<super::ApiError>().is_some_and(|e| e.status.as_u16() == 403) => {}
                r => return r,
            }
        }
        self.said("/public/config").await
    }

    /// From Immich 4 on the new way, and the old one only for what that doesn't have. Before Immich 4, and while the
    /// version isn't known, the other way round. One answer that doesn't come doesn't take away the others.
    pub async fn settings(&self, signed_in: bool) -> Result<Settings> {
        self.ask_major().await;
        let four = self.at_least(4, 0);
        let mut now = if four { self.new_settings(signed_in).await? } else { None };
        let full = now.as_ref().is_some_and(|n| ["oauth/enabled", "passwordLogin/enabled"].iter().all(|p| flag(n, p).is_some()) && (!signed_in || (at(n, "trash/days").is_some_and(Value::is_i64) && flag(n, "trash/enabled").is_some() && flag(n, ML).is_some())));
        if let (true, Some(n)) = (full, &now) {
            return Ok(from(n, &Value::Null, &Value::Null));
        }
        let (features, config) = tokio::join!(self.said("/server/features"), self.said("/server/config"));
        if !four && matches!((&features, &config), (Ok(None), _) | (_, Ok(None))) {
            now = self.new_settings(signed_in).await?;
        }
        match (now, features, config) {
            (None, Err(e), _) => Err(e),
            (now, f, c) => Ok(from(&now.unwrap_or_default(), &f.ok().flatten().unwrap_or_default(), &c.ok().flatten().unwrap_or_default())),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::fake::{serve, Answer};
    use super::*;

    fn new(signed_in: bool) -> Value {
        let mut v = json!({"oauth": {"enabled": true}, "passwordLogin": {"enabled": false}, "passkey": {"enabled": true}});
        if signed_in {
            v["trash"] = json!({"enabled": true, "days": 12});
            v["machineLearning"] = json!({"enabled": true, "clip": {"enabled": true}, "ocr": {"enabled": false}});
            v["server"] = json!({"externalDomain": "https://p.example.org"});
        }
        v
    }

    #[test]
    fn what_isnt_said_is_never_the_dangerous_one() {
        let s = from(&Value::Null, &Value::Null, &Value::Null);
        assert!(s.features.trash && s.features.password_login && !s.features.smart_search && !s.passkeys && s.config.trash_days == 30);
        let s = from(&json!({"machineLearning": {"enabled": false}}), &json!({"smartSearch": true, "trash": false}), &json!({"trashDays": 7}));
        assert!(!s.features.smart_search && !s.features.trash && s.config.trash_days == 7);
    }

    /// Every version, on the wire: only addresses it has, or a "404" that leads on.
    #[tokio::test]
    async fn each_version_is_asked_what_it_knows() {
        for (major, old_there) in [(2, true), (3, true), (4, true), (5, false)] {
            for signed_in in [true, false] {
                let f = serve(move |_, p, _| match p {
                    "/api/server/version" => Answer::Json(200, json!({"major": major, "minor": 0, "patch": 0}).to_string()),
                    "/api/config" if major >= 4 && signed_in => Answer::Json(200, new(true).to_string()),
                    "/api/public/config" if major >= 4 => Answer::Json(200, new(false).to_string()),
                    "/api/server/features" if old_there => Answer::Json(200, r#"{"oauth":true,"passwordLogin":false,"trash":true,"smartSearch":true}"#.into()),
                    "/api/server/config" if old_there => Answer::Json(200, r#"{"trashDays":12,"externalDomain":"https://p.example.org"}"#.into()),
                    _ => Answer::Json(404, json!({"message": format!("Cannot GET {p}")}).to_string()),
                });
                let s = f.client.settings(signed_in).await.unwrap();
                assert!(s.features.oauth && !s.features.password_login && s.features.trash && s.passkeys == (major >= 4), "{major}");
                if signed_in {
                    assert_eq!((s.config.trash_days, s.config.external_domain.as_str(), s.features.smart_search), (12, "https://p.example.org", true), "{major}");
                }
                let asked = f.asked.lock().unwrap().join("|");
                assert!(!(major < 4 && asked.contains("/config") && !asked.contains("/server/config")), "{asked}");
                assert!(major < 4 || !asked.contains("/server/features"), "{asked}");
            }
        }
        // A page of something in between is an error, not a server without anything.
        let f = serve(|_, _, _| Answer::Json(502, "{}".into()));
        assert!(f.client.settings(true).await.is_err());
    }
}
