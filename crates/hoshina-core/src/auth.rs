use axum::{
    extract::Request,
    http::{StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};

/// Only installed by the Basic-auth middleware, never inferred from the
/// presence of a header, a subscription token or an external MCP identity.
#[derive(Clone)]
pub struct VerifiedAdmin(String);
impl VerifiedAdmin {
    pub fn username(&self) -> &str {
        &self.0
    }
}
pub fn validate_env() -> Result<(), Box<dyn std::error::Error>> {
    let user = std::env::var("ADMIN_USERNAME").unwrap_or_default();
    let pass = std::env::var("ADMIN_PASSWORD").unwrap_or_default();
    if user.is_empty() != pass.is_empty() || user.contains(':') {
        return Err(
            "Set both ADMIN_USERNAME and ADMIN_PASSWORD; username cannot contain ':'".into(),
        );
    }
    Ok(())
}
pub(crate) fn equal(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        diff |= (a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0)) as usize;
    }
    diff == 0
}
fn redacted_target(uri: &axum::http::Uri) -> String {
    let Some(query) = uri.query() else {
        return uri.path().to_owned();
    };
    let query = query
        .split('&')
        .map(|part| {
            let key = part.split_once('=').map_or(part, |(key, _)| key);
            let sensitive = url::form_urlencoded::parse(key.as_bytes())
                .next()
                .is_some_and(|(key, _)| key.eq_ignore_ascii_case("token"));
            if sensitive {
                format!("{key}=[REDACTED]")
            } else {
                part.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("&");
    format!("{}?{query}", uri.path())
}

pub async fn protect(
    axum::extract::State(app): axum::extract::State<crate::App>,
    mut request: Request,
    next: Next,
) -> Response {
    if request.uri().path().starts_with("/sub/") {
        println!(
            "{}",
            serde_json::json!({
                "event": "subscription_request",
                "method": request.method().as_str(),
                "target": redacted_target(request.uri()),
            })
        );
    }
    if !matches!(
        *request.method(),
        axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS
    ) && let Some(origin) = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
    {
        let expected = request
            .headers()
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let valid = url::Url::parse(origin)
            .ok()
            .is_some_and(|u| u[url::Position::BeforeHost..url::Position::AfterPort] == *expected);
        if !valid {
            return (StatusCode::FORBIDDEN, "Cross-origin writes are not allowed").into_response();
        }
    }
    let user = std::env::var("ADMIN_USERNAME").unwrap_or_default();
    if user.is_empty() {
        return next.run(request).await;
    }
    let password = std::env::var("ADMIN_PASSWORD").unwrap_or_default();
    let basic = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Basic "))
        .and_then(|v| STANDARD.decode(v).ok());
    let authorized = basic.is_some_and(|v| equal(&v, format!("{user}:{password}").as_bytes()));
    if authorized {
        request.extensions_mut().insert(VerifiedAdmin(user));
    }
    let token_ok = request.uri().path().starts_with("/sub/") && {
        let id = request.uri().path().strip_prefix("/sub/").unwrap_or("");
        let id = percent_encoding::percent_decode_str(id).decode_utf8_lossy();
        let profile = crate::db::get::<crate::models::Profile>(&app.db, "profile", &id).await;
        profile
            .ok()
            .and_then(|p| p.subscription_token)
            .filter(|t| !t.is_empty())
            .or_else(|| {
                std::env::var("SUBSCRIPTION_TOKEN")
                    .ok()
                    .filter(|t| !t.is_empty())
            })
    }
    .is_some_and(|token| {
        url::form_urlencoded::parse(request.uri().query().unwrap_or("").as_bytes())
            .any(|(k, v)| k == "token" && equal(v.as_bytes(), token.as_bytes()))
    });
    if authorized || token_ok {
        let mut response = next.run(request).await;
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("private, no-store"),
        );
        return response;
    }
    (
        StatusCode::UNAUTHORIZED,
        [
            (
                header::WWW_AUTHENTICATE,
                "Basic realm=\"Clash Studio\", charset=\"UTF-8\"",
            ),
            (header::CACHE_CONTROL, "no-store"),
        ],
        axum::Json(serde_json::json!({"error":"UNAUTHORIZED","message":"请输入管理用户名和密码"})),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::redacted_target;

    #[test]
    fn masks_all_tokens_and_preserves_other_parameters() {
        let uri =
            "/sub/home?profile=game&token=secret&%74oken=other&TOKEN=third&flag&x=a%26b&token="
                .parse()
                .unwrap();
        assert_eq!(
            redacted_target(&uri),
            "/sub/home?profile=game&token=[REDACTED]&%74oken=[REDACTED]&TOKEN=[REDACTED]&flag&x=a%26b&token=[REDACTED]"
        );
        assert_eq!(redacted_target(&"/sub/home".parse().unwrap()), "/sub/home");
        assert_eq!(
            redacted_target(&"/sub/home?token&x=1&x=2".parse().unwrap()),
            "/sub/home?token=[REDACTED]&x=1&x=2"
        );
    }
}
