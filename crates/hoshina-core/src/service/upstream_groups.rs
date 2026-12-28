//! Source groups are opt-in per subscription, never per cached URL. Resolve all
//! references inside their own source before combining outputs; filter nodes
//! before deciding which groups must fail closed.
use crate::error::{Error, Result};
use crate::fetcher::Source;
use crate::parser::is_group_type;
use serde_json::{Value, json};
use std::collections::HashSet;

const BUILTINS: &[&str] = &["DIRECT", "REJECT", "REJECT-DROP", "PASS", "COMPATIBLE"];

#[derive(Default)]
pub(super) struct Groups(Vec<Value>);

impl Groups {
    pub fn collect(&mut self, id: &str, source: &Source, warnings: &mut Vec<String>) -> Result<()> {
        if !source.keep_proxy_groups {
            return Ok(());
        }
        let Some(body) = &source.raw_config else {
            warnings.push(format!(
                "{id}: 缓存缺少原始配置，暂不能导入代理组，请更新订阅"
            ));
            return Ok(());
        };
        let Ok(mut data) = serde_yaml::from_str::<Value>(body) else {
            // URI lists and encoded subscriptions have no structured groups.
            return Ok(());
        };
        let mut groups = data
            .get_mut("proxy-groups")
            .and_then(Value::as_array_mut)
            .map(std::mem::take)
            .unwrap_or_default();
        if let Some(entries) = data.get_mut("proxies").and_then(Value::as_array_mut) {
            for entry in entries {
                if is_group_type(entry["type"].as_str().unwrap_or_default()) {
                    let mut group = entry.take();
                    // Group-like records mixed into the node array sometimes
                    // also carry endpoint and authentication fields.
                    if let Some(fields) = group.as_object_mut() {
                        for field in [
                            "server",
                            "port",
                            "username",
                            "password",
                            "uuid",
                            "cipher",
                            "token",
                            "private-key",
                            "pre-shared-key",
                        ] {
                            fields.remove(field);
                        }
                    }
                    groups.push(group);
                }
            }
        }
        if groups.is_empty() {
            return Ok(());
        }
        let mut local: HashSet<String> = source.nodes.iter().map(|n| n.name.clone()).collect();
        for group in &groups {
            let name = group["name"]
                .as_str()
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(|| Error::bad("INVALID_CONFIG", "机场代理组缺少名称"))?;
            if !local.insert(name.to_owned()) {
                return Err(Error::bad(
                    "INVALID_CONFIG",
                    "机场代理组与同一来源的节点或代理组名称冲突",
                ));
            }
        }
        for mut group in groups {
            let name = group["name"]
                .as_str()
                .ok_or_else(|| Error::bad("INVALID_CONFIG", "机场代理组缺少名称"))?;
            group["name"] = json!(format!("{id}___{name}"));
            if let Some(kind) = group["type"].as_str().filter(|k| is_group_type(k)) {
                group["type"] = match kind.to_ascii_lowercase().as_str() {
                    "group" => json!("select"),
                    lower => json!(lower),
                };
            }
            let fields = group
                .as_object_mut()
                .ok_or_else(|| Error::bad("INVALID_CONFIG", "机场代理组格式错误"))?;
            // Imported groups may not pull providers or include unrelated
            // outputs by wildcard once multiple source documents are merged.
            if fields.remove("use").is_some() {
                warnings.push(format!(
                    "{id}: 代理组的远程 provider 引用已移除，仅使用已缓存节点"
                ));
            }
            let mut wildcard = false;
            for key in [
                "include-all",
                "include-all-providers",
                "include-all-proxies",
            ] {
                wildcard |= fields.remove(key).is_some_and(|v| v == true);
            }
            if wildcard {
                warnings.push(format!(
                    "{id}: 代理组的全局自动引用已移除，仅使用组内显式节点"
                ));
            }
            let refs = fields.remove("proxies").unwrap_or(Value::Null);
            let members = refs
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter_map(|member| {
                    if local.contains(member) {
                        Some(Value::String(format!("{id}___{member}")))
                    } else if BUILTINS.contains(&member) {
                        Some(Value::String(member.to_owned()))
                    } else {
                        None
                    }
                })
                .collect();
            fields.insert("proxies".to_owned(), Value::Array(members));
            self.0.push(group);
        }
        Ok(())
    }

    pub fn merge(
        self,
        template: &mut Value,
        nodes: &Value,
        warnings: &mut Vec<String>,
    ) -> Result<()> {
        if self.0.is_empty() {
            return Ok(());
        }
        let target = template
            .as_object_mut()
            .and_then(|t| {
                t.entry("proxy-groups")
                    .or_insert_with(|| json!([]))
                    .as_array_mut()
            })
            .ok_or_else(|| Error::bad("INVALID_CONFIG", "proxy-groups must be an array"))?;
        let mut unique: HashSet<String> = target
            .iter()
            .filter_map(|g| g["name"].as_str().map(str::to_owned))
            .collect();
        let mut available: HashSet<String> = nodes
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|n| n["name"].as_str().map(str::to_owned))
            .collect();
        available.extend(BUILTINS.iter().copied().map(str::to_owned));
        for group in &self.0 {
            let name = group["name"].as_str().unwrap_or_default();
            if !unique.insert(name.to_owned()) || !available.insert(name.to_owned()) {
                return Err(Error::bad(
                    "INVALID_CONFIG",
                    "机场代理组与模板组、节点或其他代理组名称冲突",
                ));
            }
        }
        for mut group in self.0 {
            let members = group["proxies"]
                .as_array_mut()
                .ok_or_else(|| Error::bad("INVALID_CONFIG", "机场代理组成员格式错误"))?;
            members.retain(|r| r.as_str().is_some_and(|name| available.contains(name)));
            if members.is_empty() {
                members.push(json!("REJECT"));
                warnings.push(format!(
                    "{}: 代理组无可用节点，已回退到 REJECT；请调整节点过滤或组配置",
                    group["name"].as_str().unwrap_or("未知组")
                ));
            }
            target.push(group);
        }
        Ok(())
    }
}
