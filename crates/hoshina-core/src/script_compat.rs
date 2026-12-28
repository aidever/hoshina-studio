//! Original settings library: saved names are keys in a per-worker utils object.
//! Standalone snippets may be retained for copy/insert but are never evaluated
//! as initializers. Only one function expression is allowed as a method body.
use crate::{
    error::{Error, Result},
    models::{ScriptTool, ScriptTools},
};
use boa_ast::{Expression, StatementListItem, scope::Scope, statement::Statement};
use boa_engine::{Context, JsString, JsValue, Source, js_string, property::Attribute};
use boa_interner::Interner;
use boa_parser::Parser;
use serde_json::{Value, json};

fn issue(why: &str) -> Error {
    Error::bad("SCRIPT_LIBRARY_ERROR", why)
}

fn unparen(mut expr: &Expression) -> &Expression {
    while let Expression::Parenthesized(p) = expr {
        expr = p.expression();
    }
    expr
}

fn wrapped(code: &str) -> String {
    let code = code.trim().trim_end_matches(';').trim_end();
    format!("(\n{code}\n)")
}

pub fn method_code(code: &str) -> bool {
    let expression = wrapped(code);
    let mut interner = Interner::default();
    let Ok(ast) = Parser::new(boa_parser::Source::from_bytes(&expression))
        .parse_script(&Scope::new_global(), &mut interner)
    else {
        return false;
    };
    let [StatementListItem::Statement(stmt)] = &ast.statements()[..] else {
        return false;
    };
    matches!(stmt.as_ref(), Statement::Expression(expr) if matches!(
        unparen(expr),
        Expression::FunctionExpression(_)
            | Expression::AsyncFunctionExpression(_)
            | Expression::ArrowFunction(_)
            | Expression::AsyncArrowFunction(_)
            | Expression::GeneratorExpression(_)
            | Expression::AsyncGeneratorExpression(_)
    ))
}

pub fn defaults() -> Vec<ScriptTool> {
    serde_json::from_str(include_str!("../assets/studio-default-script-tools.json"))
        .expect("valid bundled script tools")
}

pub fn decode_settings(raw: Value) -> Result<ScriptTools> {
    let use_defaults = raw.get("script_tools").is_none();
    let mut document: ScriptTools = serde_json::from_value(raw)?;
    if use_defaults {
        document.script_tools = defaults();
    }
    Ok(document)
}

pub fn install(ctx: &mut Context, tools: &[ScriptTool], rules: &Value) -> Result<()> {
    let utils = ctx
        .eval(Source::from_bytes("({__proto__:null})"))
        .map_err(|_| issue("无法初始化公共代码"))?;
    ctx.register_global_property(js_string!("utils"), utils.clone(), Attribute::CONFIGURABLE)
        .map_err(|_| issue("无法注册公共代码"))?;
    let get_rules = ctx
        .eval(Source::from_bytes(include_str!(
            "../assets/legacy-get-rules.txt"
        )))
        .map_err(|_| issue("无法初始化公共规则"))?
        .as_callable()
        .ok_or_else(|| issue("无法初始化公共规则"))?;
    let lists = JsValue::from_json(rules, ctx).map_err(|_| issue("无法读取公共规则"))?;
    let get_rules = get_rules
        .call(&JsValue::undefined(), &[lists], ctx)
        .map_err(|_| issue("无法初始化公共规则"))?;
    ctx.register_global_property(js_string!("getRules"), get_rules, Attribute::CONFIGURABLE)
        .map_err(|_| issue("无法注册公共规则"))?;
    let registry = utils.as_object().ok_or_else(|| issue("无法注册公共代码"))?;
    for tool in tools {
        if !method_code(&tool.code) {
            continue;
        }
        let method = ctx
            .eval(Source::from_bytes(&wrapped(&tool.code)))
            .map_err(|_| issue("无法加载公共函数"))?;
        if !method.is_callable() {
            return Err(issue("公共代码必须是函数"));
        }
        registry
            .set(JsString::from(tool.name.as_str()), method, true, ctx)
            .map_err(|_| issue("无法注册公共函数"))?;
    }
    Ok(())
}

pub fn empty_rules() -> Value {
    json!([])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_function_expressions_are_library_methods() {
        for valid in [
            "function(x) { return x; }",
            "function named(x) {}",
            "async (x) => x",
            "function *gen() {}",
            "async function *gen() {}",
        ] {
            assert!(method_code(valid), "{valid}");
        }
        for invalid in [
            "function () {",
            "someFactory()",
            "(()=>{})()",
            "5",
            "function legit() {}; globalThis.a = 3",
            "(()=>{}, globalThis.a = 3)",
        ] {
            assert!(!method_code(invalid), "{invalid}");
        }
    }

    #[test]
    fn explicit_empty_library_does_not_restore_deleted_defaults() {
        assert_eq!(decode_settings(json!({})).unwrap().script_tools.len(), 6);
        assert!(
            decode_settings(json!({"script_tools":[]}))
                .unwrap()
                .script_tools
                .is_empty()
        );
    }
}
