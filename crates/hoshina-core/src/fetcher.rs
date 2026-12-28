use crate::{
    error::{Error, Result},
    models::{ProxyNode, Settings, Traffic},
    parser,
};
use futures_util::StreamExt;
use rand::distr::{Alphanumeric, SampleString};
use reqwest::header::HeaderMap;
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Source {
    // Applied from the subscription record just before rendering. Two aliases
    // sharing the same cached URL can have opposite group selection policies.
    #[serde(skip)]
    pub keep_proxy_groups: bool,
    #[serde(default)]
    pub raw_config: Option<String>,
    pub name: String,
    #[serde(deserialize_with = "cached_nodes")]
    pub nodes: Vec<ProxyNode>,
    pub traffic: Option<Traffic>,
}
// Always filter stale group-shaped pseudo nodes, including caches created
// before this setting existed. Do not rewrite cached source documents.
fn cached_nodes<'de, D: serde::Deserializer<'de>>(
    decoder: D,
) -> std::result::Result<Vec<ProxyNode>, D::Error> {
    use serde::Deserialize;
    let mut nodes = Vec::<ProxyNode>::deserialize(decoder)?;
    nodes.retain(|node| !parser::is_group_type(&node.proxy_type));
    Ok(nodes)
}

pub fn validate_url(s: &str, proxy: bool) -> Result<()> {
    let u = url::Url::parse(s)
        .map_err(|_| Error::bad("INVALID_URL", "Expected an absolute HTTP URL"))?;
    if u.host_str().is_none() || !(u.scheme() == "http" || (!proxy && u.scheme() == "https")) {
        return Err(Error::bad(
            "INVALID_URL",
            if proxy {
                "Proxy must use http://"
            } else {
                "Subscription must use http:// or https://"
            },
        ));
    }
    Ok(())
}
pub fn traffic(headers: &HeaderMap) -> Option<Traffic> {
    let header = headers.get("subscription-userinfo")?.to_str().ok()?;
    let fields: std::collections::HashMap<_, _> = header
        .split(';')
        .filter_map(|s| s.trim().split_once('='))
        .map(|(k, v)| (k.trim(), v.trim()))
        .collect();
    let upload = fields.get("upload")?.parse().ok()?;
    let download = fields.get("download")?.parse().ok()?;
    let total = fields.get("total")?.parse().ok()?;
    Some(Traffic::merge(
        [Traffic {
            upload,
            download,
            total,
            remaining: 0,
        }]
        .into_iter(),
    ))
}
fn clean_name(s: &str) -> Option<String> {
    let s = s.trim().trim_matches('"');
    if s.is_empty() || s.chars().any(char::is_control) {
        None
    } else {
        Some(s.chars().take(100).collect())
    }
}
fn name(headers: &HeaderMap, body: &str) -> String {
    if let Some(h) = headers
        .get("content-disposition")
        .and_then(|v| v.to_str().ok())
    {
        for key in ["filename*", "filename"] {
            for p in h.split(';').skip(1) {
                if let Some((k, v)) = p.trim().split_once('=')
                    && k.eq_ignore_ascii_case(key)
                {
                    let v = v.trim().trim_matches('"');
                    let v = if key == "filename*" {
                        v.split_once("''").map(|(_, s)| s).unwrap_or(v)
                    } else {
                        v
                    };
                    if let Some(s) =
                        clean_name(&percent_encoding::percent_decode_str(v).decode_utf8_lossy())
                    {
                        return s;
                    }
                }
            }
        }
    }
    if let Some(h) = headers.get("profile-title").and_then(|v| v.to_str().ok()) {
        let title = h
            .strip_prefix("base64:")
            .and_then(|s| parser::decode(s).ok())
            .unwrap_or(h.into());
        if let Some(s) = clean_name(&title) {
            return s;
        }
    }
    if let Ok(v) = serde_yaml::from_str::<serde_json::Value>(body)
        && let Some(s) = v.get("name").and_then(|v| v.as_str()).and_then(clean_name)
    {
        return s;
    }
    Alphanumeric
        .sample_string(&mut rand::rng(), 4)
        .to_uppercase()
}
async fn request(url: &str, settings: &Settings) -> Result<(HeaderMap, String)> {
    validate_url(url, false)?;
    // Disable environment proxies. This client is used only for subscription requests.
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(20))
        .connect_timeout(std::time::Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::limited(5))
        // Subscription providers use this identity to select Clash-compatible output.
        .user_agent("clash-verge/v2.0.0");
    if settings.subscription_proxy_enabled {
        let proxy = settings
            .subscription_http_proxy
            .as_deref()
            .ok_or_else(|| Error::bad("INVALID_PROXY", "Enabled proxy requires a URL"))?;
        validate_url(proxy, true)?;
        builder = builder.proxy(
            reqwest::Proxy::all(proxy)
                .map_err(|_| Error::bad("INVALID_PROXY", "Invalid HTTP proxy"))?,
        );
    }
    let failed = |e: reqwest::Error| {
        let mut err = Error::new(
            axum::http::StatusCode::BAD_GATEWAY,
            "FETCH_ERROR",
            "Subscription request failed (check URL, upstream status and proxy)".into(),
        );
        if let Some(status) = e.status() {
            err.3 = serde_json::json!({"http_status": status.as_u16()});
        }
        err
    };
    let response = builder
        .build()
        .map_err(failed)?
        .get(url)
        .send()
        .await
        .map_err(failed)?
        .error_for_status()
        .map_err(failed)?;
    let headers = response.headers().clone();
    let mut stream = response.bytes_stream();
    let mut data = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(failed)?;
        if data.len() + chunk.len() > 4 * 1024 * 1024 {
            return Err(Error::bad("SOURCE_TOO_LARGE", "Subscription exceeds 4 MiB"));
        }
        data.extend_from_slice(&chunk);
    }
    let body = String::from_utf8(data)
        .map_err(|_| Error::bad("PARSE_ERROR", "Subscription is not UTF-8"))?;
    Ok((headers, body))
}
/// VPN starts consume the last successful database snapshot without network I/O.
pub async fn require_cached_source(db: &sqlx::SqlitePool, url: &str) -> Result<Source> {
    cached_source(db, url).await?.ok_or_else(|| {
        Error::bad(
            "SOURCE_CACHE_MISSING",
            "暂无订阅缓存，请先在远星来信中更新订阅",
        )
    })
}
pub async fn cached_config(db: &sqlx::SqlitePool, url: &str) -> Result<String> {
    require_cached_source(db, url)
        .await?
        .raw_config
        .ok_or_else(|| {
            Error::bad(
                "SOURCE_CACHE_MISSING",
                "缓存缺少原始配置，请先在远星来信中更新订阅",
            )
        })
}
pub async fn fetch(url: &str, settings: &Settings) -> Result<Source> {
    let (headers, body) = request(url, settings).await?;
    Ok(Source {
        keep_proxy_groups: false,
        name: name(&headers, &body),
        nodes: parser::parse(&body)?,
        traffic: traffic(&headers),
        raw_config: Some(body),
    })
}
// Only request locks live in memory; successful snapshots live in SQLite.
type Entry = std::sync::Weak<tokio::sync::Mutex<()>>;
static REQUESTS: std::sync::LazyLock<
    tokio::sync::Mutex<std::collections::HashMap<(String, i64), Entry>>,
> = std::sync::LazyLock::new(|| tokio::sync::Mutex::new(std::collections::HashMap::new()));

pub(crate) fn network_key(settings: &Settings) -> Result<String> {
    Ok(serde_json::to_string(&(
        settings.subscription_proxy_enabled,
        &settings.subscription_http_proxy,
    ))?)
}
async fn generation(db: &sqlx::SqlitePool) -> Result<i64> {
    let (generation,) = sqlx::query_as("SELECT generation FROM source_cache_state WHERE id=1")
        .fetch_one(db)
        .await?;
    Ok(generation)
}
pub async fn cached_fetch(db: &sqlx::SqlitePool, url: &str, settings: &Settings) -> Result<Source> {
    let generation = generation(db).await?;
    let lock = {
        let mut requests = REQUESTS.lock().await;
        requests.retain(|_, entry| entry.strong_count() > 0);
        let entry = requests.entry((url.to_owned(), generation)).or_default();
        match entry.upgrade() {
            Some(lock) => lock,
            None => {
                let lock = std::sync::Arc::new(tokio::sync::Mutex::new(()));
                *entry = std::sync::Arc::downgrade(&lock);
                lock
            }
        }
    };
    let _guard = lock.lock().await;
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT data FROM source_cache WHERE url=? AND network_key=? AND generation=?",
    )
    .bind(url)
    .bind(network_key(settings)?)
    .bind(generation)
    .fetch_optional(db)
    .await?;
    if let Some((data,)) = row {
        return Ok(serde_json::from_str(&data)?);
    }
    // A failed request or parse never writes a cache row or removes the previous success.
    let source = fetch(url, settings).await?;
    store_at_generation(db, url, settings, &source, generation).await?;
    Ok(source)
}
// Inspect the last success regardless of invalidation or network settings.
// Opening the node list never makes an upstream request.
pub async fn cached_source(db: &sqlx::SqlitePool, url: &str) -> Result<Option<Source>> {
    let row: Option<(String,)> = sqlx::query_as("SELECT data FROM source_cache WHERE url=?")
        .bind(url)
        .fetch_optional(db)
        .await?;
    row.map(|(data,)| Ok(serde_json::from_str(&data)?))
        .transpose()
}
async fn store_at_generation(
    db: &sqlx::SqlitePool,
    url: &str,
    settings: &Settings,
    source: &Source,
    generation: i64,
) -> Result<()> {
    let mut conn = db.acquire().await?;
    store_checked(&mut conn, url, settings, source, generation).await
}

pub async fn store_current(
    conn: &mut sqlx::SqliteConnection,
    url: &str,
    settings: &Settings,
    source: &Source,
) -> Result<()> {
    let generation = sqlx::query_scalar("SELECT generation FROM source_cache_state WHERE id=1")
        .fetch_one(&mut *conn)
        .await?;
    store_checked(conn, url, settings, source, generation).await
}

async fn store_checked(
    db: &mut sqlx::SqliteConnection,
    url: &str,
    settings: &Settings,
    source: &Source,
    generation: i64,
) -> Result<()> {
    // Invalidation detaches in-flight requests: they cannot repopulate a newer generation.
    sqlx::query("INSERT INTO source_cache(url,network_key,generation,fetched_at,data) SELECT ?,?,?,julianday('now'),? WHERE ?=(SELECT generation FROM source_cache_state WHERE id=1) ON CONFLICT(url) DO UPDATE SET network_key=excluded.network_key,generation=excluded.generation,fetched_at=excluded.fetched_at,data=excluded.data")
        .bind(url).bind(network_key(settings)?).bind(generation)
        .bind(serde_json::to_string(source)?).bind(generation).execute(db).await?;
    Ok(())
}
#[cfg(test)]
pub async fn store_source(
    db: &sqlx::SqlitePool,
    url: &str,
    settings: &Settings,
    source: Source,
) -> Result<()> {
    store_at_generation(db, url, settings, &source, generation(db).await?).await
}
pub async fn clear_cache(db: &sqlx::SqlitePool) -> Result<()> {
    sqlx::query("UPDATE source_cache_state SET generation=generation+1 WHERE id=1")
        .execute(db)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn successful_snapshots_survive_failure_invalidation_and_restart() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let mode = Arc::new(AtomicUsize::new(0));
        let state = mode.clone();
        let app = axum::Router::new().route("/", axum::routing::get(move || {
            let state = state.clone();
            async move {
                match state.load(Ordering::SeqCst) {
                    0 => (axum::http::StatusCode::BAD_GATEWAY, "upstream failed"),
                    1 => (axum::http::StatusCode::OK, "proxies:\n  - {name: old, type: ss, server: example.com, port: 443, cipher: aes-128-gcm, password: secret}"),
                    2 => (axum::http::StatusCode::OK, "invalid subscription"),
                    _ => (axum::http::StatusCode::OK, "proxies:\n  - {name: new, type: ss, server: example.com, port: 443, cipher: aes-128-gcm, password: secret}"),
                }
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let path = std::env::temp_dir().join(format!(
            "clash-cache-{}.db",
            Alphanumeric.sample_string(&mut rand::rng(), 16)
        ));
        let database_url = format!("sqlite://{}", path.display());
        let db = crate::db::init(&database_url).await.unwrap();
        let mut settings = Settings::default();
        assert!(cached_fetch(&db, &url, &settings).await.is_err());
        assert!(cached_source(&db, &url).await.unwrap().is_none());
        assert!(cached_config(&db, &url).await.is_err());
        let (count,): (i64,) = sqlx::query_as("SELECT count(*) FROM source_cache")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(count, 0);
        mode.store(1, Ordering::SeqCst);
        assert_eq!(
            cached_fetch(&db, &url, &settings).await.unwrap().nodes[0].name,
            "old"
        );
        db.close().await;
        let db = crate::db::init(&database_url).await.unwrap();
        mode.store(0, Ordering::SeqCst);
        assert_eq!(
            cached_fetch(&db, &url, &settings).await.unwrap().nodes[0].name,
            "old"
        );
        sqlx::query("UPDATE source_cache SET fetched_at=fetched_at-1")
            .execute(&db)
            .await
            .unwrap();
        assert_eq!(
            cached_fetch(&db, &url, &settings).await.unwrap().nodes[0].name,
            "old"
        );
        clear_cache(&db).await.unwrap();
        assert!(cached_fetch(&db, &url, &settings).await.is_err());
        assert_eq!(
            cached_source(&db, &url).await.unwrap().unwrap().nodes[0].name,
            "old"
        );
        // VPN reads survive restart, upstream failure, and cache invalidation.
        assert!(
            cached_config(&db, &url)
                .await
                .unwrap()
                .contains("name: old")
        );
        let mut legacy =
            serde_json::to_value(cached_source(&db, &url).await.unwrap().unwrap()).unwrap();
        legacy.as_object_mut().unwrap().remove("raw_config");
        let legacy: Source = serde_json::from_value(legacy).unwrap();
        assert!(legacy.raw_config.is_none());
        assert_eq!(legacy.nodes[0].name, "old");
        let old_generation = generation(&db).await.unwrap();
        clear_cache(&db).await.unwrap();
        mode.store(2, Ordering::SeqCst);
        assert!(cached_fetch(&db, &url, &settings).await.is_err());
        assert_eq!(
            cached_source(&db, &url).await.unwrap().unwrap().nodes[0].name,
            "old"
        );
        mode.store(3, Ordering::SeqCst);
        let latest = cached_fetch(&db, &url, &settings).await.unwrap();
        assert_eq!(latest.nodes[0].name, "new");
        let mut obsolete = latest.clone();
        obsolete.nodes[0].name = "obsolete".into();
        store_at_generation(&db, &url, &settings, &obsolete, old_generation)
            .await
            .unwrap();
        assert_eq!(
            cached_source(&db, &url).await.unwrap().unwrap().nodes[0].name,
            "new"
        );
        settings.subscription_proxy_enabled = true;
        settings.subscription_http_proxy = Some("invalid".into());
        assert!(cached_fetch(&db, &url, &settings).await.is_err());
        assert_eq!(
            cached_source(&db, &url).await.unwrap().unwrap().nodes[0].name,
            "new"
        );
        db.close().await;
        std::fs::remove_file(path).unwrap();
        server.abort();
    }
    #[test]
    fn incomplete_is_unknown() {
        let mut h = HeaderMap::new();
        h.insert(
            "subscription-userinfo",
            "upload=1; download=2".parse().unwrap(),
        );
        assert!(traffic(&h).is_none());
        h.insert(
            "subscription-userinfo",
            "upload=3; download=4; total=6".parse().unwrap(),
        );
        assert_eq!(traffic(&h).unwrap().remaining, 0);
        h.insert(
            "content-disposition",
            "attachment; filename*=UTF-8''Hong%20Kong".parse().unwrap(),
        );
        assert_eq!(name(&h, ""), "Hong Kong");
    }
}
