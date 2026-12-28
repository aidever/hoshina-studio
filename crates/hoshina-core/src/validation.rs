//! Structural checks for generated Clash-compatible configurations.
//! Unknown extensions are preserved; this is not full core compatibility validation.
use crate::error::{Error, Result};
use serde_json::Value;
use std::collections::HashSet;

fn bad(path: &str, message: impl std::fmt::Display) -> Error {
    Error::bad("CONFIG_VALIDATION_ERROR", format!("{path}: {message}"))
}

pub fn validate(config: &Value) -> Result<()> {
    let c = config
        .as_object()
        .ok_or_else(|| bad("config", "expected an object"))?;
    for key in ["proxies", "proxy-groups", "rules"] {
        if c.get(key).is_some_and(|v| !v.is_array()) {
            return Err(bad(key, "expected an array"));
        }
    }
    for key in ["proxy-providers", "rule-providers", "dns", "tun"] {
        if c.get(key).is_some_and(|v| !v.is_object()) {
            return Err(bad(key, "expected an object"));
        }
    }
    for key in [
        "port",
        "socks-port",
        "mixed-port",
        "redir-port",
        "tproxy-port",
    ] {
        if c.get(key)
            .is_some_and(|v| v.as_u64().is_none_or(|n| n > 65535))
        {
            return Err(bad(key, "expected an integer from 0 to 65535"));
        }
    }
    let items = |key: &str| {
        c.get(key)
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    };
    let mut names: HashSet<&str> = ["DIRECT", "REJECT", "REJECT-DROP", "PASS", "COMPATIBLE"]
        .into_iter()
        .collect();
    for key in ["proxies", "proxy-groups"] {
        for (i, item) in items(key).iter().enumerate() {
            let path = format!("{key}[{i}]");
            if !item.is_object() {
                return Err(bad(&path, "expected an object"));
            }
            for field in ["name", "type"] {
                if item
                    .get(field)
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty())
                {
                    return Err(bad(
                        &format!("{path}.{field}"),
                        "expected a non-empty string",
                    ));
                }
            }
            if key == "proxies"
                && [
                    "ss",
                    "ssr",
                    "vmess",
                    "vless",
                    "trojan",
                    "hysteria",
                    "hysteria2",
                    "tuic",
                    "http",
                    "socks5",
                    "anytls",
                    "ssh",
                ]
                .contains(&item["type"].as_str().unwrap())
            {
                if item
                    .get("server")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty())
                {
                    return Err(bad(
                        &format!("{path}.server"),
                        "expected a non-empty string",
                    ));
                }
                if item
                    .get("port")
                    .and_then(Value::as_u64)
                    .is_none_or(|n| n == 0 || n > 65535)
                {
                    return Err(bad(
                        &format!("{path}.port"),
                        "expected an integer from 1 to 65535",
                    ));
                }
            }
            let name = item["name"].as_str().unwrap();
            if !names.insert(name) {
                return Err(bad(
                    &format!("{path}.name"),
                    format!("duplicate or reserved name {name}"),
                ));
            }
        }
    }
    let provider_exists = |key: &str, name: &str| {
        c.get(key)
            .and_then(Value::as_object)
            .is_some_and(|m| m.contains_key(name))
    };
    for (i, group) in items("proxy-groups").iter().enumerate() {
        for field in ["proxies", "use"] {
            let Some(refs) = group.get(field) else {
                continue;
            };
            let path = format!("proxy-groups[{i}].{field}");
            let refs = refs
                .as_array()
                .ok_or_else(|| bad(&path, "expected an array"))?;
            for (j, value) in refs.iter().enumerate() {
                let exists = value.as_str().is_some_and(|name| {
                    if field == "proxies" {
                        names.contains(name)
                    } else {
                        provider_exists("proxy-providers", name)
                    }
                });
                if !exists {
                    return Err(bad(&format!("{path}[{j}]"), "reference does not exist"));
                }
            }
        }
    }
    let flat = [
        "DOMAIN",
        "DOMAIN-SUFFIX",
        "DOMAIN-KEYWORD",
        "IP-CIDR",
        "IP-CIDR6",
        "SRC-IP-CIDR",
        "GEOIP",
        "GEOSITE",
        "DST-PORT",
        "SRC-PORT",
        "PROCESS-NAME",
        "PROCESS-PATH",
        "NETWORK",
        "RULE-SET",
    ];
    for (i, rule) in items("rules").iter().enumerate() {
        let path = format!("rules[{i}]");
        let rule = rule
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| bad(&path, "expected a non-empty string"))?;
        let parts: Vec<_> = rule.split(',').map(str::trim).collect();
        let target = if parts[0] == "MATCH" {
            1
        } else if flat.contains(&parts[0]) {
            2
        } else {
            continue;
        };
        if parts.get(target).is_none_or(|s| s.is_empty()) || (target == 2 && parts[1].is_empty()) {
            return Err(bad(&path, "missing rule payload or target"));
        }
        if !names.contains(parts[target]) {
            return Err(bad(
                &path,
                format!("target {} does not exist", parts[target]),
            ));
        }
        if parts[0] == "RULE-SET" && !provider_exists("rule-providers", parts[1]) {
            return Err(bad(
                &path,
                format!("rule provider {} does not exist", parts[1]),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn shared_cases() {
        let cases: serde_json::Value =
            serde_json::from_str(include_str!("../assets/config-validation-cases.json")).unwrap();
        for case in cases.as_array().unwrap() {
            let result = super::validate(&case["config"]);
            assert_eq!(
                result.is_ok(),
                case["valid"].as_bool().unwrap(),
                "{}: {:?}",
                case["name"],
                result
            );
        }
    }
}
