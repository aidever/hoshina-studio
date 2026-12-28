use crate::{
    error::{Error, Result},
    models::ProxyNode,
};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD},
};
use serde_json::{Value, json};
fn err(message: impl ToString) -> Error {
    Error::bad("PARSE_ERROR", message)
}
pub fn decode(s: &str) -> Result<String> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    [STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD]
        .iter()
        .find_map(|e| e.decode(&s).ok())
        .and_then(|v| String::from_utf8(v).ok())
        .ok_or_else(|| err("Invalid base64 subscription"))
}
fn percent(s: &str) -> String {
    percent_encoding::percent_decode_str(s)
        .decode_utf8_lossy()
        .into_owned()
}
fn node(v: Value) -> Result<ProxyNode> {
    let n: ProxyNode = serde_json::from_value(v).map_err(|e| err(format!("Invalid node: {e}")))?;
    if n.name.is_empty() || n.server.is_empty() || n.port == 0 {
        return Err(err("Node name, server and nonzero port are required"));
    }
    Ok(n)
}
pub fn is_group_type(kind: &str) -> bool {
    matches!(
        kind.to_ascii_lowercase().as_str(),
        "group" | "select" | "url-test" | "fallback" | "load-balance" | "relay"
    )
}

pub fn parse(body: &str) -> Result<Vec<ProxyNode>> {
    if let Ok(v) = serde_yaml::from_str::<Value>(body)
        && let Some(nodes) = v.get("proxies").and_then(Value::as_array)
    {
        let nodes: Vec<_> = nodes
            .iter()
            .filter(|n| !is_group_type(n["type"].as_str().unwrap_or_default()))
            .cloned()
            .map(node)
            .collect::<Result<_>>()?;
        if nodes.is_empty() {
            return Err(err("Subscription contains no nodes"));
        }
        return Ok(nodes);
    }
    let decoded;
    let text = if body.contains("://") {
        body
    } else {
        decoded = decode(body)?;
        &decoded
    };
    let nodes: Result<Vec<_>> = text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
        .enumerate()
        .map(|(i, s)| parse_uri(s).map_err(|e| err(format!("Line {}: {}", i + 1, e.2))))
        .collect();
    let nodes = nodes?;
    if nodes.is_empty() {
        return Err(err("Subscription contains no nodes"));
    }
    Ok(nodes)
}
fn parse_uri(s: &str) -> Result<ProxyNode> {
    if let Some(encoded) = s.strip_prefix("vmess://") {
        let v: Value =
            serde_json::from_str(&decode(encoded)?).map_err(|_| err("Invalid VMess JSON"))?;
        let port = v["port"]
            .as_u64()
            .or_else(|| v["port"].as_str()?.parse().ok())
            .ok_or_else(|| err("Invalid VMess port"))?;
        let mut n = json!({"name":v["ps"].as_str().unwrap_or("VMess"), "type":"vmess", "server":v["add"], "port":port,"uuid":v["id"],"alterId":v["aid"].as_u64().or_else(||v["aid"].as_str()?.parse().ok()).unwrap_or(0),"cipher":v["scy"].as_str().unwrap_or("auto"),"tls":v["tls"].as_str()==Some("tls")});
        if let Some(sni) = v["sni"].as_str().filter(|s| !s.is_empty()) {
            n["servername"] = json!(sni);
        }
        match v["net"].as_str().unwrap_or("tcp") {
            "tcp" | "" => (),
            "ws" => {
                n["network"] = json!("ws");
                n["ws-opts"] = json!({"path":v["path"].as_str().unwrap_or("/"), "headers":{"Host":v["host"].as_str().unwrap_or("")}});
            }
            "grpc" => {
                n["network"] = json!("grpc");
                n["grpc-opts"] = json!({"grpc-service-name":v["path"].as_str().unwrap_or("")});
            }
            x => return Err(err(format!("Unsupported VMess transport: {x}"))),
        }
        return node(n);
    }
    // SIP002 and legacy base64(cipher:password@host:port).
    let expanded;
    let s = if let Some(rest) = s.strip_prefix("ss://") {
        if !rest.split('#').next().unwrap_or("").contains('@') {
            let (b, frag) = rest.split_once('#').unwrap_or((rest, "Shadowsocks"));
            expanded = format!("ss://{}#{}", decode(b)?, frag);
            &expanded
        } else {
            s
        }
    } else {
        s
    };
    let u = url::Url::parse(s).map_err(|_| err("Invalid proxy URI"))?;
    let kind = match u.scheme() {
        "vless" => "vless",
        "trojan" => "trojan",
        "ss" => "ss",
        "hy2" | "hysteria2" => "hysteria2",
        other => return Err(err(format!("Unsupported protocol: {other}"))),
    };
    let server = u
        .host_str()
        .ok_or_else(|| err("Missing server"))?
        .trim_matches(['[', ']']);
    let mut n = json!({"name":u.fragment().map(percent).filter(|s|!s.is_empty()).unwrap_or_else(||server.to_string()),"type":kind,"server":server,"port":u.port().unwrap_or(443)});
    let q: std::collections::HashMap<String, String> = u.query_pairs().into_owned().collect();
    match kind {
        "vless" => {
            if u.username().is_empty() {
                return Err(err("Missing VLESS UUID"));
            }
            n["uuid"] = json!(percent(u.username()));
            n["tls"] = json!(matches!(
                q.get("security").map(String::as_str),
                Some("tls" | "reality")
            ));
            if let Some(flow) = q.get("flow") {
                n["flow"] = json!(flow);
            }
        }
        "ss" => {
            let credentials = if let Some(p) = u.password() {
                format!("{}:{}", percent(u.username()), percent(p))
            } else {
                decode(&percent(u.username()))?
            };
            let (cipher, password) = credentials
                .split_once(':')
                .ok_or_else(|| err("Missing Shadowsocks credentials"))?;
            n["cipher"] = json!(cipher);
            n["password"] = json!(password);
            if q.contains_key("plugin") {
                return Err(err(
                    "SS plugins are not supported in URI imports; use Clash YAML",
                ));
            }
        }
        _ => {
            let password = if let Some(p) = u.password() {
                format!("{}:{}", percent(u.username()), percent(p))
            } else {
                percent(u.username())
            };
            if password.is_empty() {
                return Err(err("Missing password"));
            }
            n["password"] = json!(password);
            n["tls"] = json!(true);
        }
    }
    if let Some(sni) = q.get("sni").or(q.get("peer")) {
        n[if kind == "vless" { "servername" } else { "sni" }] = json!(sni);
    }
    if let Some(fp) = q.get("fp") {
        n["client-fingerprint"] = json!(fp);
    }
    if let Some(alpn) = q.get("alpn") {
        n["alpn"] = json!(alpn.split(',').collect::<Vec<_>>());
    }
    if q.get("allowInsecure")
        .or(q.get("insecure"))
        .is_some_and(|s| s == "1" || s == "true")
    {
        n["skip-cert-verify"] = json!(true);
    }
    if q.get("security").is_some_and(|s| s == "reality") {
        let key = q.get("pbk").ok_or_else(|| err("Reality requires pbk"))?;
        n["reality-opts"] =
            json!({"public-key":key,"short-id":q.get("sid").map(String::as_str).unwrap_or("")});
    }
    match q.get("type").map(String::as_str).unwrap_or("tcp") {
        "tcp" | "" => (),
        "ws" => {
            n["network"] = json!("ws");
            n["ws-opts"] = json!({"path":q.get("path").map(String::as_str).unwrap_or("/"),"headers":{"Host":q.get("host").map(String::as_str).unwrap_or(server)}});
        }
        "grpc" => {
            n["network"] = json!("grpc");
            n["grpc-opts"] =
                json!({"grpc-service-name":q.get("serviceName").map(String::as_str).unwrap_or("")});
        }
        t => return Err(err(format!("Unsupported transport: {t}; use Clash YAML"))),
    }
    if kind == "hysteria2" {
        for k in ["obfs", "obfs-password"] {
            if let Some(v) = q.get(k) {
                n[k] = json!(v);
            }
        }
    }
    node(n)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn formats() {
        for uri in [
            "vless://uuid@host:443?security=tls&type=ws&path=%2Fws#HK",
            "trojan://pass@host:443#JP",
            "ss://YWVzLTEyOC1nY206cGFzcw@host:8388#US",
            "hysteria2://pass@host:443#HY",
            "vmess://eyJwcyI6IlZNIiwiYWRkIjoiaG9zdCIsInBvcnQiOiI0NDMiLCJpZCI6InV1aWQifQ==",
        ] {
            assert_eq!(parse(uri).unwrap().len(), 1);
            assert_eq!(parse(&STANDARD.encode(uri)).unwrap().len(), 1);
        }
        let n=parse("proxies:\n- {name: HK, type: vless, server: host, port: 443, uuid: a, reality-opts: {public-key: abc}}").unwrap();
        assert_eq!(n[0].properties["reality-opts"]["public-key"], "abc");
        assert!(parse("unsupported://host").is_err());
        assert!(parse("proxies: []").is_err());
    }
}
