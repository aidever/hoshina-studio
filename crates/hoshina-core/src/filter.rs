use crate::{
    error::{Error, Result},
    models::NodeFilter,
    runtime,
};
use serde_json::{Value, json};
const SCRIPT: &str = include_str!("../assets/node-filter.txt");

pub async fn apply(filters: &[NodeFilter], nodes: Value) -> Result<Value> {
    if filters.len() > 128 {
        return Err(Error::bad("INVALID_FILTER", "最多添加 128 条前置过滤规则"));
    }
    if !filters.iter().any(|f| f.enabled) {
        return Ok(nodes);
    }
    for f in filters.iter().filter(|f| f.enabled) {
        if !matches!(f.mode.as_str(), "include" | "exclude")
            || f.pattern.trim().is_empty()
            || f.pattern.chars().count() > 2048
        {
            return Err(Error::bad(
                "INVALID_FILTER",
                "请选择保留或排除模式，并填写 1–2048 字符的正则表达式",
            ));
        }
    }
    let output = runtime::execute(
        SCRIPT,
        json!({"config": {"filters": filters}, "nodes": nodes}),
    )
    .await
    .map_err(|e| {
        if e.1 == "SCRIPT_RUNTIME_ERROR" && e.2.starts_with("SyntaxError:") {
            Error::bad("INVALID_FILTER", format!("节点过滤正则无效：{}", e.2))
        } else {
            e
        }
    })?;
    Ok(output["nodes"].clone())
}
