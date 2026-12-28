// Default-scenario YAML contains proxy credentials. Only archive it when the
// operator supplies a persistent key outside SQLite. Never expose via MCP.
use super::*;
use axum::{
    extract::{Path, State},
    http::header,
    response::{IntoResponse, Response},
};
use ring::aead::{self, Aad, LessSafeKey, Nonce, UnboundKey};

fn error() -> Error {
    Error::bad("ARCHIVE_KEY", "历史内容密钥不可用或快照损坏")
}
fn key() -> Result<Option<LessSafeKey>> {
    let Ok(s) = std::env::var("STUDIO_HISTORY_KEY") else {
        return Ok(None);
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(s.trim())
        .map_err(|_| error())?;
    Ok(Some(LessSafeKey::new(
        UnboundKey::new(&aead::AES_256_GCM, &bytes).map_err(|_| error())?,
    )))
}
pub fn seal(id: &str, r: i64, out: &serde_json::Value) -> Result<Option<Vec<u8>>> {
    let Some(key) = key()? else { return Ok(None) };
    let nonce = rand::random::<[u8; 12]>();
    let mut body = serde_yaml::to_string(out)
        .map_err(|_| error())?
        .into_bytes();
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(format!("{id}:{r}").as_bytes()),
        &mut body,
    )
    .map_err(|_| error())?;
    let mut result = nonce.to_vec();
    result.extend(body);
    Ok(Some(result))
}
pub async fn download(
    State(app): State<crate::App>,
    Path((id, r)): Path<(String, i64)>,
) -> Result<Response> {
    let mut data:Vec<u8>=sqlx::query_scalar("SELECT sealed_yaml FROM version_artifacts JOIN profile_history USING(revision) WHERE profile_id=? AND revision=? AND sealed_yaml IS NOT NULL").bind(&id).bind(r).fetch_optional(&app.db).await?.ok_or_else(denied)?;
    let (nonce, body) = data.split_at_mut_checked(12).ok_or_else(error)?;
    let body = key()?
        .ok_or_else(error)?
        .open_in_place(
            Nonce::try_assume_unique_for_key(nonce).map_err(|_| error())?,
            Aad::from(format!("{id}:{r}").as_bytes()),
            body,
        )
        .map_err(|_| error())?;
    Ok((
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::CONTENT_TYPE, "application/octet-stream"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=subscription.yaml",
            ),
        ],
        body.to_vec(),
    )
        .into_response())
}
