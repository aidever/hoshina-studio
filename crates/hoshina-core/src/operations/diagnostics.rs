//! Sanitization, script credential scanning, and Clash output diagnostics for MCP.
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

const BUILTIN_TARGETS: &[&str] = &["DIRECT", "REJECT", "REJECT-DROP", "PASS", "COMPATIBLE"];
const SAMPLE_MEMBERS_LIMIT: usize = 8;
const SENSITIVE_KEYS: &[&str] = &[
    "password",
    "passwd",
    "uuid",
    "secret",
    "token",
    "private-key",
    "private_key",
    "auth",
    "server",
];

pub fn normalize_protocol(raw: &str) -> &'static str {
    match raw {
        "ss" => "ss",
        "ssr" => "ssr",
        "vmess" => "vmess",
        "vless" => "vless",
        "trojan" => "trojan",
        "hysteria" => "hysteria",
        "hysteria2" => "hysteria2",
        "tuic" => "tuic",
        "wireguard" => "wireguard",
        "http" => "http",
        "socks5" => "socks5",
        "snell" => "snell",
        "ssh" => "ssh",
        "anytls" => "anytls",
        _ => "other",
    }
}

/// Strip internal `{source_id}___` prefixes added during profile rendering.
pub fn strip_source_prefix<'a>(name: &'a str, source_ids: &[String]) -> &'a str {
    for id in source_ids {
        if let Some(rest) = name.strip_prefix(id.as_str())
            && let Some(clean) = rest.strip_prefix("___")
        {
            return clean;
        }
    }
    name
}

pub fn clean_node_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect::<String>()
        .trim()
        .to_owned();
    if cleaned.is_empty() {
        "unnamed".into()
    } else {
        cleaned
    }
}

/// Strip URLs and sensitive literals from script/validation error messages.
pub fn redact_error_detail(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(512));
    let mut i = 0;
    let bytes = raw.as_bytes();
    while i < bytes.len() && out.chars().count() < 512 {
        let rest = &raw[i..];
        let rest_bytes = rest.as_bytes();
        let lower_prefix = rest_bytes
            .get(..7)
            .is_some_and(|b| b.eq_ignore_ascii_case(b"http://"))
            || rest_bytes
                .get(..8)
                .is_some_and(|b| b.eq_ignore_ascii_case(b"https://"));
        if lower_prefix {
            out.push_str("[REDACTED_URL]");
            i += rest
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | ']' | '}'))
                .unwrap_or(rest.len());
            continue;
        }
        let ch = rest.chars().next().unwrap();
        if !ch.is_control() || ch == ' ' {
            out.push(ch);
        } else if matches!(ch, '\n' | '\r' | '\t') {
            out.push(' ');
        }
        i += ch.len_utf8();
    }
    out.trim().to_owned()
}

#[derive(Clone, Debug, Serialize)]
pub struct ScriptInspection {
    pub script: String,
    pub redacted: bool,
    pub credential_warnings: Vec<String>,
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')
}

/// Scan a JS script for suspected hardcoded node credentials (password/uuid/server/token/etc.)
/// and optionally redact only the literal values while preserving JS syntax and line structure.
pub fn inspect_script(script: &str, redact_secrets: bool) -> ScriptInspection {
    let mut warnings = Vec::new();
    let mut out_lines = Vec::new();
    let mut redacted_any = false;

    for (line_idx, line) in script.lines().enumerate() {
        let line_no = line_idx + 1;
        let mut new_line = String::with_capacity(line.len());
        let mut cursor = 0usize;
        let bytes = line.as_bytes();

        while cursor < bytes.len() {
            // Check for http:// or https:// URLs with credentials or token query params.
            let rest = &line[cursor..];
            let rest_bytes = rest.as_bytes();
            if rest_bytes
                .get(..7)
                .is_some_and(|b| b.eq_ignore_ascii_case(b"http://"))
                || rest_bytes
                    .get(..8)
                    .is_some_and(|b| b.eq_ignore_ascii_case(b"https://"))
            {
                let end = rest
                    .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | ')' | ','))
                    .unwrap_or(rest.len());
                let url_slice = &rest[..end];
                let lower = url_slice.to_ascii_lowercase();
                if url_slice.contains('@')
                    || lower.contains("token=")
                    || lower.contains("secret=")
                    || lower.contains("password=")
                    || lower.contains("key=")
                {
                    warnings.push(format!(
                        "第 {line_no} 行检测到疑似含凭据或令牌的 URL（已提示，建议改用外部来源管理）"
                    ));
                    if redact_secrets {
                        new_line.push_str("[REDACTED_URL]");
                        redacted_any = true;
                        cursor += end;
                        continue;
                    }
                    cursor += end;
                    continue;
                }
            }

            // Check for sensitive key-value assignments: key: "value" or key = "value" or "key": "value".
            if let Some((key, val_start, val_end, next_pos)) =
                match_sensitive_assignment(line, cursor)
            {
                let literal = &line[val_start..val_end];
                if !literal.trim().is_empty() && literal != "[REDACTED]" {
                    warnings.push(format!("第 {line_no} 行检测到疑似硬编码凭据字段 `{key}`"));
                    if redact_secrets {
                        new_line.push_str(&line[cursor..val_start]);
                        new_line.push_str("[REDACTED]");
                        new_line.push_str(&line[val_end..next_pos]);
                        redacted_any = true;
                        cursor = next_pos;
                        continue;
                    }
                    cursor = next_pos;
                    continue;
                }
            }

            let ch = rest.chars().next().unwrap();
            if redact_secrets {
                new_line.push(ch);
            }
            cursor += ch.len_utf8();
        }
        if redact_secrets {
            out_lines.push(new_line);
        }
    }

    let result_script = if redact_secrets && redacted_any {
        let mut joined = out_lines.join("\n");
        if script.ends_with('\n') {
            joined.push('\n');
        }
        joined
    } else {
        script.to_owned()
    };

    ScriptInspection {
        script: result_script,
        redacted: redact_secrets && redacted_any,
        credential_warnings: warnings,
    }
}

/// Match `["']?<sensitive_key>["']?\s*[:=]\s*(["'`])<value>\1` starting at `start`.
/// Returns `(matched_key, val_start, val_end, end_after_closing_quote)`.
fn match_sensitive_assignment(
    line: &str,
    start: usize,
) -> Option<(&'static str, usize, usize, usize)> {
    let bytes = line.as_bytes();
    // Ensure we are at a word/quote boundary so `my_password` still matches only at boundary.
    if start > 0 && is_ident_char(bytes[start - 1]) {
        return None;
    }
    let mut pos = start;
    let key_quote = if matches!(bytes[pos], b'"' | b'\'') {
        let q = bytes[pos];
        pos += 1;
        Some(q)
    } else {
        None
    };

    let matched_key = SENSITIVE_KEYS.iter().copied().find(|k| {
        let end = pos + k.len();
        bytes
            .get(pos..end)
            .is_some_and(|slice| slice.eq_ignore_ascii_case(k.as_bytes()))
            && (end == bytes.len() || !is_ident_char(bytes[end]))
    })?;
    pos += matched_key.len();

    if let Some(q) = key_quote {
        if pos >= bytes.len() || bytes[pos] != q {
            return None;
        }
        pos += 1;
    }

    while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
        pos += 1;
    }
    if pos >= bytes.len() || !matches!(bytes[pos], b':' | b'=') {
        return None;
    }
    // Avoid `==` or `===` comparisons.
    if bytes[pos] == b'=' && pos + 1 < bytes.len() && bytes[pos + 1] == b'=' {
        return None;
    }
    pos += 1;

    while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
        pos += 1;
    }
    if pos >= bytes.len() || !matches!(bytes[pos], b'"' | b'\'' | b'`') {
        return None;
    }
    let val_quote = bytes[pos];
    pos += 1;
    let val_start = pos;
    let mut escaped = false;
    while pos < bytes.len() {
        let b = bytes[pos];
        if escaped {
            escaped = false;
            pos += 1;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            pos += 1;
            continue;
        }
        if b == val_quote {
            return Some((matched_key, val_start, pos, pos + 1));
        }
        pos += 1;
    }
    None
}

#[derive(Clone, Debug, Serialize)]
pub struct GroupSummary {
    pub name: String,
    #[serde(rename = "type")]
    pub group_type: String,
    pub member_count: usize,
    pub sample_members: Vec<String>,
    pub dialer_proxy_refs: Vec<String>,
    pub is_empty: bool,
    pub has_dialer_loop: bool,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct DanglingDialerProxy {
    pub owner: String,
    pub owner_type: String,
    pub target: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct OutputAnalysis {
    pub groups: Vec<GroupSummary>,
    pub empty_groups: Vec<String>,
    pub unreferenced_nodes: Vec<String>,
    pub dangling_dialer_proxies: Vec<DanglingDialerProxy>,
    pub dialer_proxy_loops: Vec<Vec<String>>,
    pub warnings: Vec<String>,
}

impl OutputAnalysis {
    pub fn diagnostics_json(&self) -> Value {
        json!({
            "empty_groups": self.empty_groups,
            "unreferenced_nodes": self.unreferenced_nodes,
            "dangling_dialer_proxies": self.dangling_dialer_proxies,
            "dialer_proxy_loops": self.dialer_proxy_loops,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EdgeKind {
    Member,
    Dialer,
}

pub fn analyze_output(output: &Value, source_ids: &[String]) -> OutputAnalysis {
    let display = |raw: &str| clean_node_name(strip_source_prefix(raw, source_ids));

    let proxies = output
        .get("proxies")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let proxy_groups = output
        .get("proxy-groups")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let rules = output
        .get("rules")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let mut proxy_names = BTreeSet::new();
    let mut proxy_dialers: HashMap<String, String> = HashMap::new();
    let mut graph: BTreeMap<String, Vec<(String, EdgeKind)>> = BTreeMap::new();

    for proxy in proxies {
        let Some(name) = proxy.get("name").and_then(Value::as_str) else {
            continue;
        };
        proxy_names.insert(name.to_owned());
        if let Some(dp) = proxy
            .get("dialer-proxy")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            proxy_dialers.insert(name.to_owned(), dp.to_owned());
            graph
                .entry(name.to_owned())
                .or_default()
                .push((dp.to_owned(), EdgeKind::Dialer));
        }
    }

    let mut group_names = BTreeSet::new();
    let mut referenced_nodes = HashSet::new();
    let mut group_dialers: HashMap<String, String> = HashMap::new();

    for group in proxy_groups {
        let Some(name) = group.get("name").and_then(Value::as_str) else {
            continue;
        };
        group_names.insert(name.to_owned());
        if let Some(members) = group.get("proxies").and_then(Value::as_array) {
            for member in members.iter().filter_map(Value::as_str) {
                referenced_nodes.insert(member.to_owned());
                graph
                    .entry(name.to_owned())
                    .or_default()
                    .push((member.to_owned(), EdgeKind::Member));
            }
        }
        if let Some(dp) = group
            .get("dialer-proxy")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            group_dialers.insert(name.to_owned(), dp.to_owned());
            referenced_nodes.insert(dp.to_owned());
            graph
                .entry(name.to_owned())
                .or_default()
                .push((dp.to_owned(), EdgeKind::Dialer));
        }
    }

    // Dialer targets referenced by proxies also count as referenced nodes.
    for target in proxy_dialers.values() {
        referenced_nodes.insert(target.clone());
    }
    // Rule targets also count as referenced nodes.
    for rule in rules.iter().filter_map(Value::as_str) {
        if let Some((_, target)) = parse_rule(rule) {
            referenced_nodes.insert(target.to_owned());
        }
    }

    // Known valid targets for dialer-proxy.
    let valid_target = |t: &str| {
        proxy_names.contains(t) || group_names.contains(t) || BUILTIN_TARGETS.contains(&t)
    };

    let mut dangling_dialer_proxies = Vec::new();
    for (owner, target) in &proxy_dialers {
        if !valid_target(target) {
            dangling_dialer_proxies.push(DanglingDialerProxy {
                owner: display(owner),
                owner_type: "proxy".into(),
                target: display(target),
            });
        }
    }
    for (owner, target) in &group_dialers {
        if !valid_target(target) {
            dangling_dialer_proxies.push(DanglingDialerProxy {
                owner: display(owner),
                owner_type: "group".into(),
                target: display(target),
            });
        }
    }
    dangling_dialer_proxies.sort_by(|a, b| {
        (&a.owner_type, &a.owner, &a.target).cmp(&(&b.owner_type, &b.owner, &b.target))
    });

    // Detect cycles containing at least one Dialer edge.
    let raw_loops = find_dialer_loops(&graph);
    let mut loop_nodes = HashSet::new();
    let mut dialer_proxy_loops = Vec::new();
    for cycle in raw_loops {
        for node in &cycle {
            loop_nodes.insert(node.clone());
        }
        let mut pretty: Vec<String> = cycle.iter().map(|n| display(n)).collect();
        if let Some(first) = pretty.first().cloned() {
            pretty.push(first);
        }
        dialer_proxy_loops.push(pretty);
    }

    let mut groups = Vec::with_capacity(proxy_groups.len());
    let mut empty_groups = Vec::new();
    for group in proxy_groups {
        let Some(raw_name) = group.get("name").and_then(Value::as_str) else {
            continue;
        };
        let group_type = group
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        let members: Vec<&str> = group
            .get("proxies")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let use_count = group
            .get("use")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let is_empty = members.is_empty() && use_count == 0;
        let name = display(raw_name);
        if is_empty {
            empty_groups.push(name.clone());
        }

        let sample_members: Vec<String> = members
            .iter()
            .take(SAMPLE_MEMBERS_LIMIT)
            .map(|m| display(m))
            .collect();

        let mut dialer_refs = BTreeSet::new();
        if let Some(dp) = group_dialers.get(raw_name) {
            dialer_refs.insert(display(dp));
        }
        for m in &members {
            if let Some(dp) = proxy_dialers.get(*m) {
                dialer_refs.insert(display(dp));
            }
        }

        let has_dialer_loop =
            loop_nodes.contains(raw_name) || members.iter().any(|m| loop_nodes.contains(*m));

        let mut group_warnings = Vec::new();
        if is_empty {
            group_warnings.push(format!("空策略组：{name}"));
        }
        if let Some(dp) = group_dialers.get(raw_name)
            && !valid_target(dp)
        {
            group_warnings.push(format!(
                "策略组 `{name}` 的 dialer-proxy 指向不存在的目标 `{}`",
                display(dp)
            ));
        }
        if has_dialer_loop {
            group_warnings.push(format!("策略组 `{name}` 涉及 dialer-proxy 循环依赖"));
        }

        groups.push(GroupSummary {
            name,
            group_type,
            member_count: members.len(),
            sample_members,
            dialer_proxy_refs: dialer_refs.into_iter().collect(),
            is_empty,
            has_dialer_loop,
            warnings: group_warnings,
        });
    }

    let unreferenced_nodes: Vec<String> = proxy_names
        .iter()
        .filter(|name| !referenced_nodes.contains(*name))
        .map(|name| display(name))
        .collect();

    let mut warnings = Vec::new();
    if !empty_groups.is_empty() {
        warnings.push(format!(
            "检测到 {} 个空策略组：{}",
            empty_groups.len(),
            empty_groups.join("、")
        ));
    }
    if !unreferenced_nodes.is_empty() {
        let preview: Vec<&str> = unreferenced_nodes
            .iter()
            .take(5)
            .map(String::as_str)
            .collect();
        let suffix = if unreferenced_nodes.len() > 5 {
            format!(" 等 {} 个", unreferenced_nodes.len())
        } else {
            String::new()
        };
        warnings.push(format!(
            "检测到 {} 个未被任何策略组或规则引用的节点：{}{}",
            unreferenced_nodes.len(),
            preview.join("、"),
            suffix
        ));
    }
    for d in &dangling_dialer_proxies {
        warnings.push(format!(
            "dialer-proxy 指向不存在的目标：{} `{}` -> `{}`",
            if d.owner_type == "group" {
                "策略组"
            } else {
                "节点"
            },
            d.owner,
            d.target
        ));
    }
    for cycle in &dialer_proxy_loops {
        warnings.push(format!(
            "检测到 dialer-proxy 循环依赖：{}",
            cycle.join(" -> ")
        ));
    }

    OutputAnalysis {
        groups,
        empty_groups,
        unreferenced_nodes,
        dangling_dialer_proxies,
        dialer_proxy_loops,
        warnings,
    }
}

fn find_dialer_loops(graph: &BTreeMap<String, Vec<(String, EdgeKind)>>) -> Vec<Vec<String>> {
    let mut seen_canonical: BTreeSet<Vec<String>> = BTreeSet::new();
    let mut result = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut edge_stack: Vec<EdgeKind> = Vec::new();
    let mut on_stack: HashMap<String, usize> = HashMap::new();
    let mut visited_global: HashSet<String> = HashSet::new();

    fn dfs(
        node: &str,
        graph: &BTreeMap<String, Vec<(String, EdgeKind)>>,
        stack: &mut Vec<String>,
        edge_stack: &mut Vec<EdgeKind>,
        on_stack: &mut HashMap<String, usize>,
        visited_global: &mut HashSet<String>,
        seen_canonical: &mut BTreeSet<Vec<String>>,
        result: &mut Vec<Vec<String>>,
    ) {
        let idx = stack.len();
        stack.push(node.to_owned());
        on_stack.insert(node.to_owned(), idx);

        if let Some(edges) = graph.get(node) {
            for (next, kind) in edges {
                if let Some(&start_idx) = on_stack.get(next) {
                    let has_dialer = *kind == EdgeKind::Dialer
                        || edge_stack[start_idx..].contains(&EdgeKind::Dialer);
                    if has_dialer {
                        let cycle = stack[start_idx..].to_vec();
                        let canonical = canonicalize_cycle(&cycle);
                        if seen_canonical.insert(canonical.clone()) {
                            result.push(canonical);
                        }
                    }
                } else if !visited_global.contains(next) && stack.len() < 64 {
                    edge_stack.push(*kind);
                    dfs(
                        next,
                        graph,
                        stack,
                        edge_stack,
                        on_stack,
                        visited_global,
                        seen_canonical,
                        result,
                    );
                    edge_stack.pop();
                }
            }
        }

        on_stack.remove(node);
        stack.pop();
        visited_global.insert(node.to_owned());
    }

    for node in graph.keys() {
        if !visited_global.contains(node) {
            dfs(
                node,
                graph,
                &mut stack,
                &mut edge_stack,
                &mut on_stack,
                &mut visited_global,
                &mut seen_canonical,
                &mut result,
            );
        }
    }
    result
}

fn canonicalize_cycle(cycle: &[String]) -> Vec<String> {
    if cycle.is_empty() {
        return Vec::new();
    }
    let min_pos = cycle
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| a.cmp(b))
        .map_or(0, |(i, _)| i);
    let mut rotated = Vec::with_capacity(cycle.len());
    rotated.extend_from_slice(&cycle[min_pos..]);
    rotated.extend_from_slice(&cycle[..min_pos]);
    rotated
}

pub fn diff_analyses(before: &OutputAnalysis, after: &OutputAnalysis) -> Value {
    let before_map: BTreeMap<&str, &GroupSummary> =
        before.groups.iter().map(|g| (g.name.as_str(), g)).collect();
    let after_map: BTreeMap<&str, &GroupSummary> =
        after.groups.iter().map(|g| (g.name.as_str(), g)).collect();

    let added: Vec<&str> = after_map
        .keys()
        .copied()
        .filter(|k| !before_map.contains_key(k))
        .collect();
    let removed: Vec<&str> = before_map
        .keys()
        .copied()
        .filter(|k| !after_map.contains_key(k))
        .collect();
    let mut changed = Vec::new();
    for (name, after_g) in &after_map {
        if let Some(before_g) = before_map.get(name)
            && (before_g.member_count != after_g.member_count
                || before_g.group_type != after_g.group_type)
        {
            changed.push(json!({
                "name": name,
                "before_count": before_g.member_count,
                "after_count": after_g.member_count,
                "delta": after_g.member_count as i64 - before_g.member_count as i64,
                "before_type": before_g.group_type,
                "after_type": after_g.group_type,
            }));
        }
    }

    json!({
        "groups_added": added,
        "groups_removed": removed,
        "groups_changed": changed,
    })
}

fn parse_rule(rule: &str) -> Option<(&str, &str)> {
    let parts: Vec<&str> = rule.split(',').map(str::trim).collect();
    let rule_type = *parts.first()?;
    if rule_type.is_empty() {
        return None;
    }
    let target = if rule_type.eq_ignore_ascii_case("MATCH") {
        *parts.get(1)?
    } else if parts.len() >= 3 {
        parts[2]
    } else {
        return None;
    };
    Some((rule_type, target))
}

pub fn extract_rules(output: &Value, source_ids: &[String]) -> (Vec<Value>, Value) {
    let display = |raw: &str| clean_node_name(strip_source_prefix(raw, source_ids));
    let rules = output
        .get("rules")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let mut total = 0usize;
    let mut by_pair: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut by_target: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_type: BTreeMap<String, usize> = BTreeMap::new();

    for raw in rules {
        let Some(rule_str) = raw.as_str() else {
            continue;
        };
        total += 1;
        let (rule_type, target) = parse_rule(rule_str).unwrap_or(("UNKNOWN", ""));
        let clean_target = if target.is_empty() {
            String::new()
        } else {
            display(target)
        };
        *by_type.entry(rule_type.to_owned()).or_insert(0) += 1;
        if !clean_target.is_empty() {
            *by_target.entry(clean_target.clone()).or_insert(0) += 1;
        }
        *by_pair
            .entry((clean_target, rule_type.to_owned()))
            .or_insert(0) += 1;
    }

    let items: Vec<Value> = by_pair
        .into_iter()
        .map(|((target, rule_type), count)| {
            json!({
                "rule_type": rule_type,
                "target": target,
                "count": count,
            })
        })
        .collect();

    let summary = json!({
        "total": total,
        "by_target": by_target.into_iter().map(|(target, count)| json!({"target": target, "count": count})).collect::<Vec<_>>(),
        "by_type": by_type.into_iter().map(|(rule_type, count)| json!({"rule_type": rule_type, "count": count})).collect::<Vec<_>>(),
    });
    (items, summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_inspection_detects_and_redacts_hardcoded_secrets_without_breaking_structure() {
        let script = r#"function main(config) {
  const custom = { name: "hk", type: "ss", server: "1.2.3.4", password: "my-secret-password", uuid: "11111111-2222-3333-4444-555555555555" };
  if (custom.password == "check") return config;
  return config;
}
"#;
        let plain = inspect_script(script, false);
        assert!(!plain.redacted);
        assert_eq!(plain.script, script);
        assert_eq!(plain.credential_warnings.len(), 3);
        // Warnings must never echo the secret value itself.
        let joined = plain.credential_warnings.join("\n");
        assert!(!joined.contains("my-secret-password"));
        assert!(!joined.contains("1.2.3.4"));

        let masked = inspect_script(script, true);
        assert!(masked.redacted);
        assert!(!masked.script.contains("my-secret-password"));
        assert!(!masked.script.contains("1.2.3.4"));
        assert!(!masked.script.contains("11111111-2222"));
        assert!(masked.script.contains("server: \"[REDACTED]\""));
        assert!(masked.script.contains("password: \"[REDACTED]\""));
        assert!(masked.script.contains("uuid: \"[REDACTED]\""));
        // Line count and comparison operator preserved.
        assert_eq!(masked.script.lines().count(), script.lines().count());
        assert!(masked.script.contains("custom.password == \"check\""));
    }

    #[test]
    fn detects_empty_groups_unreferenced_nodes_dangling_and_dialer_loops() {
        let output = json!({
            "proxies": [
                {"name": "src1___HK-1", "type": "trojan", "dialer-proxy": "Relay"},
                {"name": "src1___JP-1", "type": "trojan", "dialer-proxy": "MissingGroup"},
                {"name": "src1___Orphan", "type": "ss"},
                {"name": "ChainA", "type": "ss", "dialer-proxy": "ChainB"},
                {"name": "ChainB", "type": "ss", "dialer-proxy": "ChainA"}
            ],
            "proxy-groups": [
                {"name": "Relay", "type": "select", "proxies": ["src1___HK-1"]},
                {"name": "EmptyGroup", "type": "select", "proxies": []},
                {"name": "Main", "type": "select", "proxies": ["src1___JP-1", "DIRECT"]}
            ],
            "rules": [
                "DOMAIN-SUFFIX,example.com,Main",
                "MATCH,DIRECT"
            ]
        });

        let analysis = analyze_output(&output, &["src1".to_owned()]);
        assert_eq!(analysis.empty_groups, vec!["EmptyGroup"]);
        assert_eq!(analysis.unreferenced_nodes, vec!["Orphan"]);
        assert_eq!(
            analysis.dangling_dialer_proxies,
            vec![DanglingDialerProxy {
                owner: "JP-1".into(),
                owner_type: "proxy".into(),
                target: "MissingGroup".into(),
            }]
        );
        // Must detect both Relay -> HK-1 -> Relay and ChainA -> ChainB -> ChainA.
        assert_eq!(analysis.dialer_proxy_loops.len(), 2);
        assert!(
            analysis
                .dialer_proxy_loops
                .iter()
                .any(|c| c == &vec!["ChainA", "ChainB", "ChainA"])
        );
        assert!(
            analysis
                .dialer_proxy_loops
                .iter()
                .any(|c| c == &vec!["Relay", "HK-1", "Relay"])
        );
        let relay = analysis.groups.iter().find(|g| g.name == "Relay").unwrap();
        assert!(relay.has_dialer_loop);
        assert_eq!(relay.sample_members, vec!["HK-1"]);
        assert_eq!(relay.dialer_proxy_refs, vec!["Relay"]);
        // Internal prefix must be stripped everywhere.
        assert!(!json!(analysis).to_string().contains("src1___"));
    }

    #[test]
    fn redact_error_detail_strips_urls() {
        let msg = "Failed fetching https://user:pass@sub.example.com/path?token=abc123 due to 503";
        let safe = redact_error_detail(msg);
        assert!(!safe.contains("sub.example.com"));
        assert!(!safe.contains("abc123"));
        assert!(safe.contains("[REDACTED_URL]"));

        // Must handle multibyte UTF-8 characters without panicking on byte boundaries.
        let utf8_msg =
            "脚本执行失败：香港节点🚀处理异常，详见 https://secret.example/x?token=1 结束";
        let safe_utf8 = redact_error_detail(utf8_msg);
        assert!(safe_utf8.contains("香港节点🚀"));
        assert!(safe_utf8.contains("[REDACTED_URL]"));
        assert!(!safe_utf8.contains("secret.example"));
    }

    #[test]
    fn script_inspection_handles_multibyte_utf8_comments_and_emojis() {
        let script = r#"// 主订阅生成脚本：按地区（🇭🇰香港、🇯🇵日本、🇺🇸美国）分组
function main(config) {
  const 规则说明 = "自动选择最优线路，跳过过期或流量耗尽节点";
  const groups = [
    { name: "🇭🇰 香港节点", type: "url-test", url: "https://www.gstatic.com/generate_204" },
    { name: "🇯🇵 日本节点", type: "select", proxies: ["DIRECT"] },
  ];
  const bad = { "server": "secret.example.com", password: "中文密码!" };
  return config;
}
"#;
        let plain = inspect_script(script, false);
        assert!(!plain.redacted);
        assert_eq!(plain.script, script);
        assert_eq!(plain.credential_warnings.len(), 2);

        let masked = inspect_script(script, true);
        assert!(masked.redacted);
        assert!(masked.script.contains("🇭🇰 香港节点"));
        assert!(masked.script.contains("\"server\": \"[REDACTED]\""));
        assert!(masked.script.contains("password: \"[REDACTED]\""));
        assert!(!masked.script.contains("中文密码!"));
    }
}
