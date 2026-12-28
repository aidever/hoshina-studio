//! Optional OAuth protected resource (RFC 9728). The operator owns the
//! authorization server and pins its verification keys; Studio never issues
//! tokens and never performs discovery or follows URLs in a token.
//!
//! Deploy with MCP_IDP_ISSUER (exact issuer URI), MCP_IDP_JWKS_JSON (a public
//! JWKS containing only active RS256 keys), and MCP_IDP_BINDINGS_JSON
//! (subject -> {connection_id, epoch}; first epoch is 1). Obtain the grant
//! through the existing admin interface. Provision the IdP to issue JWT access
//! tokens with the exact HTTPS MCP_PUBLIC_URL as resource/audience and
//! `mcp:access` as a scope. IdP client registration/PKCE remain with the IdP.
//! Changing keys/bindings requires a process restart. A revoked or rotated
//! connection cannot be used with its existing subject binding.
use crate::{
    App,
    error::{Error, Result},
    operations::access::{self, Grant},
};
use axum::{
    Json,
    http::{HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::Deserialize;
use serde_json::json;
use std::{collections::HashMap, env, sync::LazyLock};
use url::Url;

const SCOPE: &str = "mcp:access";
pub const METADATA_PATH: &str = "/.well-known/oauth-protected-resource/mcp";
const MAX_TOKEN: usize = 8192;
const CONFIG_ERROR: &str = "Configure an HTTPS MCP_PUBLIC_URL, MCP_IDP_ISSUER, MCP_IDP_JWKS_JSON, and MCP_IDP_BINDINGS_JSON with valid verification keys and connection bindings.";

struct Idp {
    issuer: String,
    resource: Url,
    validation: Validation,
    keys: HashMap<String, DecodingKey>,
    bindings: HashMap<String, Binding>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    connection_id: String,
    epoch: i64,
}

#[derive(Deserialize)]
struct Claims {
    sub: String,
    #[serde(default)]
    scope: String,
}

#[derive(Deserialize)]
struct Jwks {
    keys: Vec<Jwk>,
}

#[derive(Deserialize)]
struct Jwk {
    kty: String,
    kid: String,
    #[serde(default)]
    alg: Option<String>,
    #[serde(rename = "use", default)]
    key_use: Option<String>,
    #[serde(default)]
    key_ops: Option<Vec<String>>,
    n: String,
    e: String,
    // Reject accidentally supplied private key material.
    #[serde(default)]
    d: Option<String>,
}

impl Idp {
    fn configure(
        issuer: String,
        resource: Url,
        jwks: &str,
        bindings: &str,
    ) -> std::result::Result<Self, &'static str> {
        let issuer_url = Url::parse(&issuer).map_err(|_| CONFIG_ERROR)?;
        if !secure_url(&issuer_url)
            || !secure_url(&resource)
            || issuer.trim() != issuer
            || jwks.len() > 128 * 1024
            || bindings.len() > 128 * 1024
        {
            return Err(CONFIG_ERROR);
        }
        let jwks: Jwks = serde_json::from_str(jwks).map_err(|_| CONFIG_ERROR)?;
        if jwks.keys.is_empty() || jwks.keys.len() > 32 {
            return Err(CONFIG_ERROR);
        }
        let mut keys = HashMap::new();
        for key in jwks.keys {
            if key.kty != "RSA"
                || key.d.is_some()
                || !URL_SAFE_NO_PAD.decode(&key.n).is_ok_and(|bytes| {
                    let bits = bytes.len().saturating_mul(8).saturating_sub(
                        bytes
                            .first()
                            .map_or(8, |byte| byte.leading_zeros() as usize),
                    );
                    matches!(bits, 2048..=4096)
                })
                || key.kid.is_empty()
                || key.kid.len() > 128
                || key.alg.as_deref().is_some_and(|alg| alg != "RS256")
                || key.key_use.as_deref().is_some_and(|usage| usage != "sig")
                || key
                    .key_ops
                    .as_ref()
                    .is_some_and(|ops| ops.len() != 1 || !ops.iter().any(|op| op == "verify"))
            {
                return Err(CONFIG_ERROR);
            }
            let decoded =
                DecodingKey::from_rsa_components(&key.n, &key.e).map_err(|_| CONFIG_ERROR)?;
            if keys.insert(key.kid, decoded).is_some() {
                return Err(CONFIG_ERROR);
            }
        }
        let bindings: HashMap<String, Binding> =
            serde_json::from_str(bindings).map_err(|_| CONFIG_ERROR)?;
        if bindings.is_empty()
            || bindings.len() > 512
            || bindings.iter().any(|(subject, binding)| {
                subject.is_empty()
                    || subject.len() > 256
                    || subject.chars().any(char::is_control)
                    || binding.epoch < 1
                    || binding.connection_id.len() != 43
                    || !binding
                        .connection_id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            })
        {
            return Err(CONFIG_ERROR);
        }
        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_issuer(&[&issuer]);
        validation.set_audience(&[resource.as_str()]);
        validation.set_required_spec_claims(&["iss", "sub", "aud", "exp"]);
        validation.validate_nbf = true;
        validation.leeway = 0;
        validation.reject_tokens_expiring_in_less_than = 1;
        Ok(Self {
            issuer,
            resource,
            validation,
            keys,
            bindings,
        })
    }

    fn binding(&self, token: &str) -> Result<&Binding> {
        if token.is_empty() || token.len() > MAX_TOKEN {
            return Err(invalid_token());
        }
        let header = decode_header(token).map_err(|_| invalid_token())?;
        if header.alg != Algorithm::RS256
            || header.crit.is_some()
            || header.jku.is_some()
            || header.jwk.is_some()
            || header.x5u.is_some()
            || !header.typ.as_deref().is_some_and(|typ| {
                typ.eq_ignore_ascii_case("at+jwt") || typ.eq_ignore_ascii_case("application/at+jwt")
            })
        {
            return Err(invalid_token());
        }
        let key = header
            .kid
            .as_ref()
            .and_then(|kid| self.keys.get(kid))
            .ok_or_else(invalid_token)?;
        let verified =
            decode::<Claims>(token, key, &self.validation).map_err(|_| invalid_token())?;
        // Only matched verification and a configured subject can reach the DB.
        let binding = self
            .bindings
            .get(&verified.claims.sub)
            .ok_or_else(invalid_token)?;
        if !verified
            .claims
            .scope
            .split_ascii_whitespace()
            .any(|scope| scope == SCOPE)
        {
            return Err(Error::new(
                StatusCode::FORBIDDEN,
                "INSUFFICIENT_SCOPE",
                "缺少 MCP 访问权限".into(),
            ));
        }
        Ok(binding)
    }
}

fn secure_url(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
}

static IDP: LazyLock<std::result::Result<Option<Idp>, &'static str>> = LazyLock::new(|| {
    const VARS: [&str; 3] = [
        "MCP_IDP_ISSUER",
        "MCP_IDP_JWKS_JSON",
        "MCP_IDP_BINDINGS_JSON",
    ];
    let [issuer, jwks, bindings] = VARS.map(env::var);
    if [&issuer, &jwks, &bindings]
        .iter()
        .all(|v| matches!(v, Err(env::VarError::NotPresent)))
    {
        return Ok(None);
    }
    Idp::configure(
        issuer.map_err(|_| CONFIG_ERROR)?,
        access::endpoint().ok_or(CONFIG_ERROR)?,
        &jwks.map_err(|_| CONFIG_ERROR)?,
        &bindings.map_err(|_| CONFIG_ERROR)?,
    )
    .map(Some)
});

pub fn validate_config() -> std::result::Result<(), &'static str> {
    IDP.as_ref().map(|_| ()).map_err(|msg| *msg)
}

fn idp() -> Option<&'static Idp> {
    IDP.as_ref().ok()?.as_ref()
}

pub async fn metadata() -> Response {
    let Some(config) = idp() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    Json(json!({
        "resource": config.resource.as_str(),
        "authorization_servers": [&config.issuer],
        "scopes_supported": [SCOPE],
        "bearer_methods_supported": ["header"],
    }))
    .into_response()
}

pub fn challenge(error: Option<&str>) -> HeaderValue {
    let mut value = String::from("Bearer");
    if let Some(config) = idp() {
        let mut metadata = config.resource.clone();
        metadata.set_path(METADATA_PATH);
        value.push_str(&format!(
            " resource_metadata=\"{metadata}\", scope=\"{SCOPE}\""
        ));
    }
    if let Some(error @ ("invalid_token" | "insufficient_scope")) = error {
        value.push_str(if idp().is_some() { ", " } else { " " });
        value.push_str(&format!("error=\"{error}\""));
    }
    // A fully parsed URL has no invalid HTTP-header characters.
    HeaderValue::from_str(&value).unwrap_or_else(|_| HeaderValue::from_static("Bearer"))
}

fn invalid_token() -> Error {
    Error::new(
        StatusCode::UNAUTHORIZED,
        "INVALID_TOKEN",
        "连接凭据无效".into(),
    )
}

pub async fn authenticate(app: &App, token: &str) -> Result<Grant> {
    let binding = idp().ok_or_else(invalid_token)?.binding(token)?;
    let mut tx = app.db.begin().await?;
    let grant = access::active(&mut tx, &binding.connection_id)
        .await
        .map_err(|err| {
            if err.0 == StatusCode::FORBIDDEN {
                invalid_token()
            } else {
                err
            }
        })?;
    if grant.epoch != binding.epoch {
        return Err(invalid_token());
    }
    Ok(grant)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    const CONNECTION: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    #[test]
    fn pinned_signature_and_claims_are_required() {
        // Synthetic .test claims; only signed vectors and the public key
        // are committed. No actual access token or private key is stored here.
        let vectors: Value = serde_json::from_str(include_str!("idp/test_vectors.json")).unwrap();
        let idp = Idp::configure(
            "https://auth.example.test/".into(),
            Url::parse("https://studio.example.test/mcp").unwrap(),
            &vectors["jwks"].to_string(),
            &json!({"test-user":{"connection_id":CONNECTION,"epoch":3}}).to_string(),
        )
        .unwrap();
        let get = |name: &str| vectors[name].as_str().unwrap();
        let binding = idp.binding(get("valid")).unwrap();
        assert_eq!(binding.connection_id, CONNECTION);
        assert_eq!(binding.epoch, 3);
        for name in [
            "wrong_type",
            "unknown_key",
            "wrong_issuer",
            "wrong_audience",
            "expired",
            "not_yet_valid",
            "unmapped_subject",
        ] {
            assert!(
                matches!(idp.binding(get(name)),Err(e) if e.0 == StatusCode::UNAUTHORIZED),
                "{name}"
            );
        }
        assert!(matches!(idp.binding(get("missing_scope")),Err(e) if e.0 == StatusCode::FORBIDDEN));
        let mut corrupt = get("valid").to_string();
        let signature_start = corrupt.rfind('.').unwrap() + 1;
        let replacement = if corrupt.as_bytes()[signature_start] == b'A' {
            "B"
        } else {
            "A"
        };
        corrupt.replace_range(signature_start..signature_start + 1, replacement);
        assert!(matches!(idp.binding(&corrupt),Err(e) if e.0 == StatusCode::UNAUTHORIZED));
    }

    #[test]
    fn resources_and_issuers_require_uncredentialed_tls() {
        for input in [
            "http://localhost/mcp",
            "https://a:b@example.test/",
            "https://example.test/?x=1",
            "https://example.test/#fragment",
        ] {
            assert!(!secure_url(&Url::parse(input).unwrap()), "{input}");
        }
        assert!(secure_url(&Url::parse("https://example.test/mcp").unwrap()));
    }
}
