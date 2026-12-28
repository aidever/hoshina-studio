//! Cross-platform in-process Boa JavaScript transform sandbox.
//!
//! Runs user transformation scripts on a dedicated blocking thread with strict
//! Boa runtime limits (recursion, stack size, loop iterations) and a 2-second
//! wall-clock timeout, so it works identically on Linux, macOS, Windows, and
//! Android without spawning platform-specific subprocesses.

use crate::error::{Error, Result};
use boa_engine::{
    Context, JsValue, Script, Source, builtins::promise::PromiseState, object::builtins::JsPromise,
};
use serde_json::{Value, json};
use std::time::Duration;

const MAX_OUTPUT: usize = 4 * 1024 * 1024;
const LOOP_ITERATION_LIMIT: u64 = 250_000;

pub async fn execute(script: &str, input: Value) -> Result<Value> {
    Ok(execute_logged(script, input).await?["output"].clone())
}

pub async fn execute_logged(script: &str, input: Value) -> Result<Value> {
    execute_with_tools(script, input, &[], None).await
}

pub async fn execute_with_tools(
    script: &str,
    input: Value,
    tools: &[crate::models::ScriptTool],
    rules: Option<&Value>,
) -> Result<Value> {
    let script = script.to_owned();
    let tools = tools.to_vec();
    let rules = rules.cloned();

    let handle = tokio::task::spawn_blocking(move || {
        evaluate_with_tools(&script, input, &tools, rules.as_ref())
    });

    match tokio::time::timeout(Duration::from_secs(2), handle).await {
        Ok(Ok(res)) => res,
        Ok(Err(join_err)) => Err(Error::bad(
            "SCRIPT_RUNTIME_ERROR",
            format!("Script execution thread failed: {join_err}"),
        )),
        Err(_) => Err(Error::new(
            axum::http::StatusCode::REQUEST_TIMEOUT,
            "SCRIPT_TIMEOUT",
            "Script exceeded the 2 second limit".into(),
        )),
    }
}

fn evaluate_with_tools(
    script: &str,
    input: Value,
    tools: &[crate::models::ScriptTool],
    rules: Option<&Value>,
) -> Result<Value> {
    let mut ctx = Context::builder()
        .module_loader(std::rc::Rc::new(boa_engine::module::IdleModuleLoader))
        .build()
        .map_err(|e| Error::bad("SCRIPT_RUNTIME_ERROR", e))?;
    ctx.runtime_limits_mut().set_recursion_limit(256);
    ctx.runtime_limits_mut().set_stack_size_limit(16384);
    ctx.runtime_limits_mut()
        .set_loop_iteration_limit(LOOP_ITERATION_LIMIT);

    let read_logs = ctx
        .eval(Source::from_bytes(include_str!("../assets/console.txt")))
        .map_err(|e| Error::bad("SCRIPT_RUNTIME_ERROR", e))?
        .as_callable()
        .ok_or_else(|| Error::bad("SCRIPT_RUNTIME_ERROR", "console init failed"))?;

    let result = evaluate_in_context(script, input, &mut ctx, tools, rules);
    let logs = read_logs
        .call(&JsValue::undefined(), &[], &mut ctx)
        .ok()
        .and_then(|v| v.as_string().map(|s| s.to_std_string_escaped()))
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .unwrap_or(json!([]));

    match result {
        Ok(output) => Ok(json!({"output": output, "logs": logs})),
        Err(mut error) => {
            error.3 = logs;
            Err(error)
        }
    }
}

fn evaluate_in_context(
    script: &str,
    input: Value,
    ctx: &mut Context,
    tools: &[crate::models::ScriptTool],
    rules: Option<&Value>,
) -> Result<Value> {
    let encode = ctx
        .eval(Source::from_bytes(
            r#"((stringify, isArray, proto, plain) => (value) => {
        if (value === null || typeof value !== 'object' || isArray(value) || (proto(value) !== plain && proto(value) !== null)) throw new TypeError('Script must return a plain object');
        const text = stringify(value);
        if (typeof text !== 'string') throw new TypeError('Output is not JSON serializable');
        return text;
    })(JSON.stringify, Array.isArray, Object.getPrototypeOf, Object.prototype)"#,
        ))
        .map_err(|e| Error::bad("SCRIPT_RUNTIME_ERROR", e))?
        .as_callable()
        .ok_or_else(|| Error::bad("SCRIPT_RUNTIME_ERROR", "encoder init failed"))?;

    let parsed = Script::parse(Source::from_bytes(script), None, ctx)
        .map_err(|e| Error::bad("SCRIPT_SYNTAX_ERROR", e))?;
    let empty_rules = crate::script_compat::empty_rules();
    crate::script_compat::install(ctx, tools, rules.unwrap_or(&empty_rules))?;
    parsed
        .evaluate(ctx)
        .map_err(|e| Error::bad("SCRIPT_RUNTIME_ERROR", e))?;

    let entry = ctx
        .eval(Source::from_bytes(
            "typeof main === 'function' ? main : undefined",
        ))
        .map_err(|e| Error::bad("SCRIPT_RUNTIME_ERROR", e))?;
    let function = entry.as_callable().ok_or_else(|| {
        Error::bad(
            "SCRIPT_RUNTIME_ERROR",
            "Define function main(config, profileName); legacy input functions are no longer supported",
        )
    })?;

    let mut config = input["config"].clone();
    let object = config
        .as_object_mut()
        .ok_or_else(|| Error::bad("SCRIPT_RUNTIME_ERROR", "Config must be an object"))?;
    object.insert(
        "proxies".into(),
        input["nodes"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into(),
    );

    let args = vec![
        JsValue::from_json(&config, ctx),
        JsValue::from_json(&json!(input["profile"].as_str().unwrap_or("default")), ctx),
    ]
    .into_iter()
    .collect::<std::result::Result<Vec<_>, _>>()
    .map_err(|e| Error::bad("SCRIPT_RUNTIME_ERROR", e))?;

    let mut value = function
        .call(&JsValue::undefined(), &args, ctx)
        .map_err(|e| Error::bad("SCRIPT_RUNTIME_ERROR", e))?;

    if let Some(promise) = value
        .as_object()
        .and_then(|o| JsPromise::from_object(o).ok())
    {
        ctx.run_jobs()
            .map_err(|e| Error::bad("SCRIPT_RUNTIME_ERROR", e))?;
        value = match promise.state() {
            PromiseState::Fulfilled(value) => value,
            PromiseState::Rejected(reason) => {
                return Err(Error::bad("SCRIPT_RUNTIME_ERROR", reason.display()));
            }
            PromiseState::Pending => {
                return Err(Error::bad(
                    "SCRIPT_INVALID_OUTPUT",
                    "Script returned a pending Promise with no runnable jobs",
                ));
            }
        };
    }

    let text = encode
        .call(&JsValue::undefined(), &[value], ctx)
        .map_err(|e| Error::bad("SCRIPT_INVALID_OUTPUT", e))?
        .as_string()
        .ok_or_else(|| Error::bad("SCRIPT_INVALID_OUTPUT", "Output is not JSON serializable"))?
        .to_std_string_escaped();

    if text.len() > MAX_OUTPUT {
        return Err(Error::bad("SCRIPT_INVALID_OUTPUT", "Output exceeds 4 MiB"));
    }

    let output: Value = serde_json::from_str(&text)?;
    if !output.is_object() {
        return Err(Error::bad(
            "SCRIPT_INVALID_OUTPUT",
            "Script must return an object",
        ));
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn transforms_config_and_captures_logs() {
        let out = execute_logged(
            r#"function main(config, profile) { console.log("hi", profile); config.mode = "global"; return config; }"#,
            json!({"config": {"mode": "rule"}, "nodes": [{"name": "A"}], "profile": "home"}),
        )
        .await
        .unwrap();
        assert_eq!(out["output"]["mode"], "global");
        assert_eq!(out["output"]["proxies"][0]["name"], "A");
        assert!(out["logs"].is_array());
    }

    #[tokio::test]
    async fn stops_infinite_loop_via_runtime_limit() {
        let err = execute(
            "function main(c) { while (true) {} return c; }",
            json!({"config": {}, "nodes": []}),
        )
        .await
        .unwrap_err();
        assert_eq!(err.1, "SCRIPT_RUNTIME_ERROR");
    }
}
