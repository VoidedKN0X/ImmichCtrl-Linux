// Network tests against Immich's public demo server (run by hand):
//   cargo test --test signin -- --ignored --nocapture
#[path = "../src/api/mod.rs"]
mod api;
// What api needs from the app around it: the plain words for system errors, in English here.
#[allow(dead_code)]
#[path = "../src/plain.rs"]
mod plain;
mod i18n {
    pub fn t(s: &'static str) -> &'static str {
        s
    }
    pub fn f(s: &'static str, args: &[(&str, &dyn std::fmt::Display)]) -> String {
        args.iter().fold(s.to_string(), |s, (k, v)| s.replace(&format!("{{{k}}}"), &v.to_string()))
    }
}
mod data {
    pub mod kept {
        pub fn unfinished(p: &std::path::Path) -> std::path::PathBuf {
            static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            p.with_extension(format!("{}.part", N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)))
        }
    }
}
mod ui {
    pub mod util {
        pub fn humanize(e: &anyhow::Error) -> String {
            crate::plain::cause(&format!("{e:#}"))
        }
    }
}

async fn demo() -> api::Client {
    let base = api::discover("demo.immich.app", &Default::default()).await.unwrap();
    let c = api::Client::new(&base, None).unwrap();
    let r = c.login("demo@immich.app", "demo").await.unwrap();
    c.with_auth((api::AuthType::Bearer, r.access_token))
}

#[tokio::test]
#[ignore]
async fn demo_server_sign_in() {
    for input in ["demo.immich.app", "https://demo.immich.app", "https://demo.immich.app/api", "demo.immich.app/"] {
        let base = api::discover(input, &Default::default()).await.unwrap_or_else(|e| panic!("discover {input}: {e:#}"));
        println!("{input} -> {base}");
    }
    let c = demo().await;
    let me = c.me().await.unwrap();
    println!("signed in as {} <{}>", me.name, me.email);
}

#[tokio::test]
#[ignore]
async fn demo_timeline_with_photos_filters() {
    let c = demo().await;
    let q = api::calls::TimelineQuery { visibility: Some("timeline".into()), with_stacked: Some(true), ..Default::default() };
    let b = c.buckets(&q).await.unwrap();
    println!("bucket key example: {:?}", b.first().map(|x| &x.time_bucket));
    match c.bucket(&q, &b[0].time_bucket).await {
        Ok(a) => println!("bucket ok: {} assets", a.len()),
        Err(e) => println!("bucket FAILED: {e:#}"),
    }
    let raw: serde_json::Value = c.get("/timeline/bucket", &[("timeBucket", b[0].time_bucket.clone()), ("visibility", "timeline".into()), ("withStacked", "true".into())]).await.unwrap();
    let keys: Vec<_> = raw.as_object().unwrap().keys().cloned().collect();
    println!("columns: {keys:?}");
    println!("duration sample: {:?} ratio sample: {:?}", raw["duration"].get(0), raw["ratio"].get(0));
}
