//! MCP administration shares the website's entrance, not its client bearer.
//! Basic and any explicitly configured proxy proof are website controls.
//! With neither configured, MCP management uses the same open website access.
use crate::{
    App,
    auth::{VerifiedAdmin, equal},
    error::{Error, Result},
    operations::{access, changes, denied},
};
use axum::{
    Extension, Json, Router,
    extract::{Path, Request, State},
    http::{HeaderMap, Method, header},
    middleware::{self, Next},
    response::Response,
    routing::{get, post},
};
use serde_json::Value;
type Reply = Result<Json<Value>>;
struct WebEntrance {
    origin: url::Url,
    proof: String,
}

/// Authenticate the existing web entrance without treating an MCP bearer as login.
#[derive(Clone)]
pub(crate) struct McpOperator(&'static str);

fn configured_origin() -> Option<url::Url> {
    let u = url::Url::parse(&std::env::var("MCP_MANAGEMENT_ORIGIN").ok()?).ok()?;
    let loopback = match u.host()? {
        url::Host::Domain(name) => name == "localhost",
        url::Host::Ipv4(addr) => addr.is_loopback(),
        url::Host::Ipv6(addr) => addr.is_loopback(),
    };
    ((u.scheme() == "https" || loopback && u.scheme() == "http")
        && u.path() == "/"
        && u.username().is_empty()
        && u.password().is_none()
        && u.query().is_none()
        && u.fragment().is_none())
    .then_some(u)
}

pub(crate) fn management_origin() -> Option<String> {
    let origin = if option_set("MCP_MANAGEMENT_ORIGIN") {
        configured_origin()
    } else {
        access::endpoint()
    }?;
    Some(origin.origin().ascii_serialization())
}

fn option_set(name: &str) -> bool {
    std::env::var(name).is_ok_and(|value| !value.trim().is_empty())
}

fn trusted_entrance() -> Option<WebEntrance> {
    let origin = configured_origin()?;
    let proof = std::env::var("MCP_TRUSTED_WEB_SECRET").ok()?;
    ((32..=256).contains(&proof.len()) && proof.bytes().all(|b| b.is_ascii_graphic()))
        .then_some(WebEntrance { origin, proof })
}

pub(super) fn only_header(headers: &HeaderMap, name: &str) -> bool {
    headers.get_all(name).iter().count() <= 1
}

fn from_entrance(headers: &HeaderMap, entrance: &WebEntrance) -> Option<McpOperator> {
    let authority = &entrance.origin[url::Position::BeforeHost..url::Position::AfterPort];
    let expected_origin = entrance.origin.origin().ascii_serialization();
    // Reject duplicate or ambiguous values before checking the deployment secret.
    let valid = only_header(headers, "x-studio-web-proof")
        && only_header(headers, "host")
        && only_header(headers, "origin")
        && headers
            .get(header::HOST)
            .is_some_and(|v| v.as_bytes() == authority.as_bytes())
        && headers
            .get(header::ORIGIN)
            .is_none_or(|v| v.as_bytes() == expected_origin.as_bytes())
        && headers
            .get("X-Studio-Web-Proof")
            .is_some_and(|v| equal(v.as_bytes(), entrance.proof.as_bytes()));
    valid.then(|| McpOperator("proxy"))
}

/// Validate browser origins ourselves before forwarding MCP requests. These
/// checks prevent cross-origin browser operations; they are not authentication.
pub(super) fn same_site_request(headers: &HeaderMap) -> bool {
    if !only_header(headers, "host") || !only_header(headers, "origin") {
        return false;
    }
    let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let Ok(authority) = host.parse::<axum::http::uri::Authority>() else {
        return false;
    };
    if authority.host().is_empty() || host.contains('@') {
        return false;
    }
    headers.get(header::ORIGIN).is_none_or(|origin| {
        let Some(origin) = origin.to_str().ok() else {
            return false;
        };
        url::Url::parse(origin).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.origin().ascii_serialization() == origin
                && url[url::Position::BeforeHost..url::Position::AfterPort]
                    .eq_ignore_ascii_case(host)
        })
    })
}

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/mcp", get(index))
        .route("/api/mcp/toggle", post(toggle))
        .route("/api/mcp/connections", post(create))
        .route("/api/mcp/connections/{id}/rotate", post(rotate))
        .route("/api/mcp/connections/{id}/revoke", post(revoke))
        .route("/api/mcp/changes/{id}", get(detail))
        .route("/api/mcp/changes/{id}/rollback", post(rollback))
        .route("/api/mcp/trash", get(list_trash))
        .route("/api/mcp/trash/{kind}/{id}/restore", post(restore_trash))
        .route_layer(middleware::from_fn(guard))
}
async fn guard(mut r: Request, next: Next) -> Result<Response> {
    let headers = r.headers();
    // Bearer is never a website credential, including when the site is open.
    let has_external_auth = !only_header(headers, "authorization")
        || headers.get(header::AUTHORIZATION).is_some_and(|v| {
            v.to_str().ok().is_none_or(|value| {
                value
                    .split_ascii_whitespace()
                    .next()
                    .is_some_and(|scheme| scheme.eq_ignore_ascii_case("bearer"))
            })
        });
    if has_external_auth || !same_site_request(headers) {
        return Err(denied());
    }
    // Give an explicitly separate MCP protocol host only the protocol surface.
    if let (Some(engine), Some(website)) = (access::endpoint(), configured_origin()) {
        let authority =
            |url: &url::Url| url[url::Position::BeforeHost..url::Position::AfterPort].to_owned();
        if authority(&engine) != authority(&website)
            && headers.get(header::HOST).is_some_and(|v| {
                v.to_str()
                    .is_ok_and(|host| host.eq_ignore_ascii_case(&authority(&engine)))
            })
        {
            return Err(denied());
        }
    }
    let operator = if r.extensions().get::<VerifiedAdmin>().is_some() {
        Some(McpOperator("basic"))
    } else if access::admin_configured() {
        None
    } else if option_set("MCP_TRUSTED_WEB_SECRET") {
        trusted_entrance().and_then(|entrance| from_entrance(headers, &entrance))
    } else {
        Some(McpOperator("open"))
    };
    let anonymous_setup_status = r.method() == Method::GET && r.uri().path() == "/api/mcp";
    if operator.is_none() && !anonymous_setup_status {
        return Err(denied());
    }
    if r.method() == Method::POST
        && (!only_header(r.headers(), "x-studio-mcp")
            || r.headers().get("X-Studio-MCP").is_none_or(|v| v != "1")
            || r.headers()
                .get("sec-fetch-site")
                .is_some_and(|v| v != "same-origin" && v != "none"))
    {
        return Err(Error::bad("INVALID_REVIEW", "请在管理端重新打开此操作"));
    }
    r.headers_mut().remove("X-Studio-Web-Proof");
    if let Some(operator) = operator {
        r.extensions_mut().insert(operator);
    }
    let mut response = next.run(r).await;
    response.headers_mut().insert(
        "cache-control",
        axum::http::HeaderValue::from_static("private, no-store"),
    );
    Ok(response)
}
async fn index(State(app): State<App>, operator: Option<Extension<McpOperator>>) -> Reply {
    let mut data = access::settings(&app, operator.is_some()).await?;
    if let Some(Extension(operator)) = operator {
        data["website_authentication"] = serde_json::json!(operator.0);
    }
    if data["admin_configured"] == true && super::idp::validate_config().is_err() {
        data["idp_warning"] = serde_json::json!(
            "外部身份提供方配置无效，请检查发行者、公钥及主体绑定；独立连接凭据不受影响。"
        );
    }
    Ok(Json(data))
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Toggle {
    enabled: bool,
}
async fn toggle(State(app): State<App>, Json(v): Json<Toggle>) -> Reply {
    Ok(Json(access::toggle(&app, v.enabled).await?))
}
async fn create(State(app): State<App>, Json(v): Json<access::NewGrant>) -> Reply {
    Ok(Json(access::create(&app, v).await?))
}
async fn rotate(State(app): State<App>, Path(id): Path<String>) -> Reply {
    Ok(Json(access::retire(&app, id, true).await?))
}
async fn revoke(State(app): State<App>, Path(id): Path<String>) -> Reply {
    Ok(Json(access::retire(&app, id, false).await?))
}
async fn detail(
    State(app): State<App>,
    Extension(_): Extension<McpOperator>,
    Path(id): Path<String>,
) -> Reply {
    Ok(Json(changes::detail(&app, &id).await?))
}
async fn rollback(
    State(app): State<App>,
    Extension(_): Extension<McpOperator>,
    Path(id): Path<String>,
) -> Reply {
    Ok(Json(changes::rollback(&app, &id).await?))
}

async fn list_trash(State(app): State<App>, Extension(_): Extension<McpOperator>) -> Reply {
    Ok(Json(crate::operations::trash::list(&app).await?))
}
async fn restore_trash(
    State(app): State<App>,
    Extension(_): Extension<McpOperator>,
    Path((kind, id)): Path<(String, String)>,
) -> Reply {
    Ok(Json(
        crate::operations::trash::restore(&app, &kind, &id).await?,
    ))
}
