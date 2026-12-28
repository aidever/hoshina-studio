//! Optimistic write boundary for existing UI and scheduled source updates.
//! A slow or failed HTTP request must never block profile edits, resurrect a
//! deleted source, or write a response fetched with stale network settings.
use crate::{
    App, db,
    error::{Error, Result},
    fetcher::{self, Source},
    models::{Settings, Subscription},
};
use axum::http::StatusCode;
use sqlx::SqliteConnection;

pub struct Fence {
    pub settings: Settings,
    url: String,
    generation: i64,
    last_fetch: Option<f64>,
}
impl Fence {
    pub async fn read(app: &App, url: &str) -> Result<Self> {
        let settings = db::get(&app.db, "settings", "global").await?;
        let (generation,last_fetch)=sqlx::query_as("SELECT generation,(SELECT fetched_at FROM source_cache WHERE url=?) FROM source_cache_state WHERE id=1")
            .bind(url).fetch_one(&app.db).await?;
        Ok(Self {
            settings,
            url: url.to_owned(),
            generation,
            last_fetch,
        })
    }
    pub async fn check(
        &self,
        tx: &mut SqliteConnection,
        previous: Option<&Subscription>,
    ) -> Result<()> {
        let (generation,last_fetch,raw):(i64,Option<f64>,String)=sqlx::query_as("SELECT generation,(SELECT fetched_at FROM source_cache WHERE url=?),(SELECT data FROM records WHERE kind='settings' AND id='global') FROM source_cache_state WHERE id=1")
            .bind(&self.url).fetch_one(&mut *tx).await?;
        let settings: Settings = serde_json::from_str(&raw)?;
        let conflict = || {
            Error::new(
                StatusCode::CONFLICT,
                "SOURCE_CHANGED",
                "来源或网络设置已改变，请刷新后重试".into(),
            )
        };
        if generation != self.generation
            || last_fetch != self.last_fetch
            || fetcher::network_key(&settings)? != fetcher::network_key(&self.settings)?
        {
            return Err(conflict());
        }
        if let Some(old) = previous {
            let raw: String =
                sqlx::query_scalar("SELECT data FROM records WHERE kind='subscription' AND id=?")
                    .bind(&old.id)
                    .fetch_optional(tx)
                    .await?
                    .ok_or_else(conflict)?;
            let current: Subscription = serde_json::from_str(&raw)?;
            if current.url != old.url
                || current.keep_proxy_groups != old.keep_proxy_groups
                || current.updated_at != old.updated_at
                || current.created_at != old.created_at
                || current.last_update_attempt != old.last_update_attempt
            {
                return Err(conflict());
            }
        }
        Ok(())
    }
}

/// On failure record the failed attempt, never replace the last good data.
pub async fn finish(
    tx: &mut SqliteConnection,
    sub: &mut Subscription,
    settings: &Settings,
    attempt: String,
    outcome: &Result<Source>,
) -> Result<()> {
    sub.last_update_attempt = Some(attempt.clone());
    if let Ok(source) = outcome {
        fetcher::store_current(tx, &sub.url, settings, source).await?;
        crate::operations::versions::check_refresh(tx, &sub.url).await?;
        sub.name = sub
            .display_name_override
            .clone()
            .unwrap_or_else(|| source.name.clone());
        sub.nodes_count = source.nodes.len();
        sub.traffic = source.traffic.clone();
        sub.status = "healthy".into();
        sub.last_error = None;
        sub.updated_at = attempt;
    } else if let Err(err) = outcome {
        sub.status = "failed".into();
        sub.last_error = Some(crate::models::SourceError::from_error(err));
    }
    db::put_in(tx, "subscription", &sub.id, sub, false).await
}
