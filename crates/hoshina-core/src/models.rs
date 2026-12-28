use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub base_url: String,
    pub template: Value,
    pub subscription_proxy_enabled: bool,
    pub subscription_http_proxy: Option<String>,
}
// Stored alongside Settings, but deliberately absent from the generic Settings
// type used by the public settings response and MCP projections.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct ScriptTools {
    #[serde(default)]
    pub script_tools: Vec<ScriptTool>,
    #[serde(default)]
    pub rule_lists: Vec<RuleList>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct ScriptTool {
    pub name: String,
    pub description: String,
    pub code: String,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct RuleList {
    pub name: String,
    pub rules: Vec<String>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Traffic {
    pub upload: u64,
    pub download: u64,
    pub total: u64,
    pub remaining: u64,
}
impl Traffic {
    pub fn merge(items: impl Iterator<Item = Self>) -> Self {
        let mut t = Self::default();
        for x in items {
            t.upload = t.upload.saturating_add(x.upload);
            t.download = t.download.saturating_add(x.download);
            t.total = t.total.saturating_add(x.total);
        }
        t.remaining = t.total.saturating_sub(t.upload.saturating_add(t.download));
        t
    }
}
// Flatten protocol properties so input.nodes can be assigned directly to Clash proxies.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProxyNode {
    pub name: String,
    #[serde(rename = "type")]
    pub proxy_type: String,
    pub server: String,
    pub port: u16,
    #[serde(flatten)]
    pub properties: Map<String, Value>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SourceError {
    pub category: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    pub summary: String,
}
impl SourceError {
    pub fn from_error(err: &crate::error::Error) -> Self {
        let http_status = err
            .3
            .get("http_status")
            .and_then(Value::as_u64)
            .and_then(|v| u16::try_from(v).ok());
        let summary = match (err.1, http_status) {
            ("FETCH_ERROR", Some(status)) => format!("上游返回 HTTP {status}"),
            ("FETCH_ERROR", None) => "上游请求失败（超时、连接被拒或网络不可达）".into(),
            ("PARSE_ERROR", _) => "订阅内容解析失败（非有效 UTF-8、YAML 或节点格式）".into(),
            ("SOURCE_TOO_LARGE", _) => "订阅响应体积超过 4 MiB 上限".into(),
            ("INVALID_PROXY", _) => "订阅代理配置无效".into(),
            ("INVALID_URL", _) => "订阅地址格式无效".into(),
            ("SOURCE_CACHE_MISSING", _) => "缺少可用订阅缓存".into(),
            _ => "来源同步失败".into(),
        };
        Self {
            category: err.1.to_owned(),
            http_status,
            summary,
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Subscription {
    #[serde(default)]
    pub keep_proxy_groups: bool,
    #[serde(default)]
    pub auto_update_hours: u32,
    #[serde(default)]
    pub last_update_attempt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<SourceError>,
    pub id: String,
    pub url: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name_override: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub status: String,
    pub traffic: Option<Traffic>,
    pub nodes_count: usize,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Profile {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overrides: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<Value>,
    #[serde(default)]
    pub subscription_token: Option<String>,
    pub id: String,
    pub name: String,
    pub subscription_ids: Vec<String>,
    pub yaml_config: Value,
    #[serde(default)]
    pub template_mode: TemplateMode,
    pub script: String,
    #[serde(default)]
    pub node_filter: Option<NodeFilter>,
    #[serde(default)]
    pub node_filters: Option<Vec<NodeFilter>>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeFilter {
    pub enabled: bool,
    pub mode: String,
    pub pattern: String,
    pub ignore_case: bool,
}
impl Profile {
    pub fn filters(&self) -> Vec<NodeFilter> {
        self.node_filters
            .clone()
            .unwrap_or_else(|| self.node_filter.iter().cloned().collect())
    }
}
#[derive(Serialize)]
pub struct Execution {
    #[serde(skip)]
    pub profile_name: String,
    pub logs: Value,
    pub nodes_count: usize,
    pub traffic: Traffic,
    pub warnings: Vec<String>,
    pub output: Value,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            base_url: String::new(),
            subscription_proxy_enabled: false,
            subscription_http_proxy: None,
            template: serde_yaml::from_str(include_str!("../assets/template.yaml"))
                .expect("bundled template is valid"),
        }
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TemplateMode {
    #[default]
    Independent,
    Reuse,
    Merge,
}
pub fn merge_template(base: &mut Value, overlay: &Value) {
    if let (Some(base), Some(overlay)) = (base.as_object_mut(), overlay.as_object()) {
        for (key, value) in overlay {
            if let Some(old) = base.get_mut(key) {
                merge_template(old, value);
            } else {
                base.insert(key.clone(), value.clone());
            }
        }
    } else {
        *base = overlay.clone();
    }
}
