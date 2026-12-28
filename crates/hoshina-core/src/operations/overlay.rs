use super::*;
use serde_json::{Value, json};

pub fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str().filter(|s| !s.is_empty()).ok_or_else(invalid)
}
fn insert(a: &mut Vec<Value>, v: Value, o: &Value, rule: bool) -> Result<()> {
    let pos = if let Some(i) = o.get("index") {
        i.as_u64().ok_or_else(invalid)? as usize
    } else if let Some(after) = o.get("after") {
        a.iter().position(|x| x == after).ok_or_else(invalid)? + 1
    } else if let Some(before) = o.get("before") {
        a.iter().position(|x| x == before).ok_or_else(invalid)?
    } else if rule {
        a.iter()
            .position(|r| r.as_str().is_some_and(|s| s.starts_with("MATCH,")))
            .unwrap_or(a.len())
    } else {
        a.len()
    };
    if pos > a.len() {
        return Err(invalid());
    }
    a.insert(pos, v);
    Ok(())
}
pub(super) fn predicate(rule: &str) -> &str {
    rule.strip_suffix(",no-resolve")
        .unwrap_or(rule)
        .rsplit_once(',')
        .map_or(rule, |(key, _)| key)
}
pub fn apply(out: &mut Value, ops: &[Value]) -> Result<()> {
    for o in ops {
        let op = field(o, "op")?;
        let rule = op.starts_with("rule_");
        let key = if rule { "rules" } else { "proxy-groups" };
        if !out.is_object() {
            return Err(invalid());
        }
        if out.get(key).is_none() {
            out[key] = json!([])
        }
        let a = out[key].as_array_mut().ok_or_else(invalid)?;
        if rule {
            let r = field(o, "rule")?;
            let old = o["old"].as_str().unwrap_or(r);
            let index = a.iter().position(|x| x == old);
            match op {
                "rule_remove" => a.retain(|x| x != r),
                "rule_update" | "rule_upsert" => {
                    let idx = index.or_else(|| {
                        if op == "rule_upsert" {
                            a.iter().position(|x| {
                                x.as_str().is_some_and(|s| predicate(s) == predicate(r))
                            })
                        } else {
                            None
                        }
                    });
                    if let Some(i) = idx {
                        a[i] = json!(r)
                    } else if op == "rule_upsert" {
                        insert(a, json!(r), o, true)?
                    } else if !a.contains(&json!(r)) {
                        return Err(invalid());
                    }
                }
                "rule_add" if a.contains(&json!(r)) => {}
                "rule_move" if index.is_none() => return Err(invalid()),
                "rule_add" | "rule_move" => {
                    a.retain(|x| x != r);
                    insert(a, json!(r), o, true)?
                }
                _ => return Err(invalid()),
            }
            continue;
        }
        let group = field(o, "group")?;
        let idx = a.iter().position(|g| g["name"] == group);
        match op {
            "group_delete" => a.retain(|g| g["name"] != group),
            "group_create" | "group_update" => {
                let mut v = o["value"].clone();
                if !v.is_object() {
                    return Err(invalid());
                }
                v["name"] = json!(group);
                if op == "group_create" {
                    if let Some(i) = idx {
                        if a[i] != v {
                            return Err(invalid());
                        }
                    } else {
                        a.push(v)
                    }
                } else {
                    crate::models::merge_template(&mut a[idx.ok_or_else(invalid)?], &v)
                }
            }
            _ => {
                let g = &mut a[idx.ok_or_else(invalid)?];
                if g.get("proxies").is_none() {
                    g["proxies"] = json!([])
                }
                let members = g["proxies"].as_array_mut().ok_or_else(invalid)?;
                let m = json!(field(o, "member")?);
                match op {
                    "group_member_remove" => members.retain(|x| x != &m),
                    "group_member_add" if members.contains(&m) => {}
                    "group_member_move" if !members.contains(&m) => return Err(invalid()),
                    "group_member_add" | "group_member_move" => {
                        members.retain(|x| x != &m);
                        insert(members, m, o, false)?
                    }
                    _ => return Err(invalid()),
                }
            }
        }
    }
    Ok(())
}

pub fn validate(out: &Value) -> Result<Vec<String>> {
    use std::collections::{HashMap, HashSet};
    let err = || Error::bad("CONFIG_VALIDATION_ERROR", "代理组、链式代理或规则无效");
    crate::validation::validate(out)?;
    let yaml = serde_yaml::to_string(out).map_err(|_| err())?;
    serde_yaml::from_str::<Value>(&yaml).map_err(|_| err())?;
    let items = |k: &str| out[k].as_array().map(Vec::as_slice).unwrap_or_default();
    let mut graph = HashMap::new();
    let mut warnings = vec![];
    for k in ["proxies", "proxy-groups"] {
        for entry in items(k) {
            let mut edges = vec![];
            if k == "proxy-groups" {
                edges.extend(
                    entry["proxies"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str),
                );
                if edges.is_empty()
                    && entry["use"].as_array().is_none_or(Vec::is_empty)
                    && ![
                        "include-all",
                        "include-all-proxies",
                        "include-all-providers",
                    ]
                    .iter()
                    .any(|f| entry[*f] == true)
                {
                    return Err(err());
                }
            }
            if let Some(v) = entry.get("dialer-proxy") {
                edges.push(v.as_str().ok_or_else(err)?)
            }
            graph.insert(field(entry, "name")?, edges);
        }
    }
    let mut degrees = HashMap::new();
    for (name, edges) in &graph {
        degrees.entry(*name).or_insert(0);
        for &edge in edges {
            if graph.contains_key(edge) {
                *degrees.entry(edge).or_insert(0) += 1
            } else if !matches!(
                edge,
                "DIRECT" | "REJECT" | "REJECT-DROP" | "PASS" | "COMPATIBLE"
            ) {
                return Err(err());
            }
        }
    }
    let mut queue = degrees
        .iter()
        .filter_map(|(&k, &v)| (v == 0).then_some(k))
        .collect::<Vec<_>>();
    let mut count = 0;
    while let Some(k) = queue.pop() {
        count += 1;
        for edge in &graph[k] {
            if let Some(n) = degrees.get_mut(edge) {
                *n -= 1;
                if *n == 0 {
                    queue.push(*edge)
                }
            }
        }
    }
    if count != graph.len() {
        return Err(err());
    }
    let mut seen = HashSet::new();
    let mut terminal = false;
    let mut suffixes = HashSet::new();
    for (i, v) in items("rules").iter().enumerate() {
        let s = v.as_str().ok_or_else(err)?;
        let (kind, rest) = s.split_once(',').ok_or_else(err)?;
        if !matches!(
            kind,
            "MATCH"
                | "DOMAIN"
                | "DOMAIN-SUFFIX"
                | "DOMAIN-KEYWORD"
                | "DOMAIN-REGEX"
                | "DOMAIN-WILDCARD"
                | "GEOSITE"
                | "GEOIP"
                | "SRC-GEOIP"
                | "IP-ASN"
                | "SRC-IP-ASN"
                | "IP-CIDR"
                | "IP-CIDR6"
                | "SRC-IP-CIDR"
                | "IP-SUFFIX"
                | "SRC-IP-SUFFIX"
                | "SRC-PORT"
                | "DST-PORT"
                | "IN-PORT"
                | "IN-TYPE"
                | "IN-USER"
                | "IN-NAME"
                | "PROCESS-PATH"
                | "PROCESS-PATH-REGEX"
                | "PROCESS-NAME"
                | "PROCESS-NAME-REGEX"
                | "NETWORK"
                | "UID"
                | "RULE-SET"
                | "AND"
                | "OR"
                | "NOT"
                | "SUB-RULE"
                | "DSCP"
        ) {
            return Err(err());
        }
        let payload = rest.split(',').next().ok_or_else(err)?;
        if payload.is_empty() {
            return Err(err());
        }
        if matches!(kind, "IP-CIDR" | "IP-CIDR6" | "SRC-IP-CIDR") {
            let (ip, bits) = payload.split_once('/').ok_or_else(err)?;
            let ip: std::net::IpAddr = ip.parse().map_err(|_| err())?;
            if bits.parse::<u32>().map_err(|_| err())? > if ip.is_ipv4() { 32 } else { 128 } {
                return Err(err());
            }
        }
        if kind == "NETWORK" && !matches!(payload.to_ascii_lowercase().as_str(), "tcp" | "udp") {
            return Err(err());
        }
        let mut shadow = false;
        if matches!(kind, "DOMAIN" | "DOMAIN-SUFFIX") {
            let mut d = payload;
            loop {
                if suffixes.contains(d) {
                    shadow = true;
                    break;
                }
                if let Some((_, next)) = d.split_once('.') {
                    d = next
                } else {
                    break;
                }
            }
            if kind == "DOMAIN-SUFFIX" {
                suffixes.insert(payload);
            }
        }
        let key = if kind == "MATCH" {
            kind
        } else {
            if !rest.contains(',') {
                return Err(err());
            }
            s.strip_suffix(",no-resolve")
                .unwrap_or(s)
                .rsplit_once(',')
                .ok_or_else(err)?
                .0
        };
        if (terminal || shadow || !seen.insert(key)) && warnings.len() < 20 {
            warnings.push(format!("规则 {} 重复或被前置规则遮挡", i + 1))
        }
        terminal |= kind == "MATCH";
    }
    Ok(warnings)
}
