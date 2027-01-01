//! Integration tests for the restricted QuickJS scripting runtime (T3 / R8, R11).

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use kitepost_core::model::{Collection, Folder, HttpMethod, Item, Request, ScriptStage, Variable};
use kitepost_core::script::{
    collect_scripts_in_order, run_post_response_scripts, run_pre_request_scripts, run_script,
    run_scripts, ScriptConfig, ScriptContext, ScriptFailureKind, ScriptResponse, ScriptVariables,
};
use kitepost_core::ErrorKind;

fn maps(items: &[(&str, &str)]) -> BTreeMap<String, String> {
    items
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

fn json_response(code: u16, body: &str) -> ScriptResponse {
    ScriptResponse::new(
        code,
        vec![
            ("Content-Type".to_string(), "application/json".to_string()),
            ("X-Trace".to_string(), "trace-123".to_string()),
            ("X-Multi".to_string(), "one".to_string()),
            ("x-multi".to_string(), "two".to_string()),
        ],
        body,
    )
}

fn assertion<'a>(
    result: &'a kitepost_core::script::ScriptRunResult,
    name: &str,
) -> &'a kitepost_core::script::AssertionResult {
    result
        .assertions
        .iter()
        .find(|item| item.name == name)
        .unwrap_or_else(|| {
            panic!(
                "未找到断言 {name}，实际断言: {:?}",
                result
                    .assertions
                    .iter()
                    .map(|item| &item.name)
                    .collect::<Vec<_>>()
            )
        })
}

#[test]
fn sandbox_exposes_only_ecmascript_and_pm_and_blocks_host_access() {
    let config = ScriptConfig::default();
    let mut context = ScriptContext::new();

    let probe = r#"
        pm.test("ecmascript built-ins", () => {
            pm.expect(typeof JSON.parse).to.eql("function");
            pm.expect(typeof Math.max).to.eql("function");
            pm.expect(typeof Promise).to.eql("function");
            pm.expect(typeof Proxy).to.eql("function");
            pm.expect([1, 2, 3].map((x) => x * 2)).to.eql([2, 4, 6]);
        });
        pm.test("host globals absent", () => {
            const names = [
                "require", "process", "module", "exports", "std", "os",
                "fetch", "XMLHttpRequest", "WebSocket", "Deno", "Bun",
                "scriptArgs", "print", "console", "Buffer"
            ];
            for (const name of names) {
                pm.expect(typeof globalThis[name]).to.eql("undefined");
            }
            pm.expect(typeof globalThis.__kp_var_get).to.eql("undefined");
            pm.expect(typeof globalThis.__kp_response_meta).to.eql("undefined");
            pm.expect(typeof globalThis.__kp_record_assertion).to.eql("undefined");
            const leaked = Object.keys(globalThis).filter((key) => key.indexOf("__kp_") === 0);
            pm.expect(leaked).to.eql([]);
        });
        pm.test("controlled pm surface", () => {
            pm.expect(typeof pm.variables.get).to.eql("function");
            pm.expect(typeof pm.environment.set).to.eql("function");
            pm.expect(typeof pm.collectionVariables.unset).to.eql("function");
            pm.expect(typeof pm.test).to.eql("function");
            pm.expect(typeof pm.expect).to.eql("function");
        });
    "#;

    let result = run_pre_request_scripts(&[probe], &mut context, "Collection / Sandbox", &config);
    assert!(result.failure.is_none(), "failure: {:?}", result.failure);
    assert_eq!(result.assertions.len(), 3);
    for item in &result.assertions {
        assert!(item.passed, "断言失败: {:?}", item);
    }

    // Attempting to reach require directly fails and does not leak host paths.
    let cwd = std::env::current_dir()
        .map(|path| path.display().to_string())
        .unwrap_or_default();
    let result = run_script(
        ScriptStage::PreRequest,
        r#"require("fs").readFileSync("secret.txt");"#,
        &mut context,
        "Collection / Sandbox / Require",
        &config,
    );
    let failure = result.failure.expect("require 必须失败");
    assert_eq!(failure.kind, ScriptFailureKind::Exception);
    assert!(failure.message.to_ascii_lowercase().contains("require"));
    assert!(
        !failure.message.contains(&cwd),
        "leaked cwd: {}",
        failure.message
    );
    assert_eq!(failure.path, "Collection / Sandbox / Require");
    assert_eq!(failure.stage, ScriptStage::PreRequest);
    assert!(!context.request_should_send);

    // Attempting to read process.env also fails without exposing host data.
    let mut process_context = ScriptContext::new();
    let result = run_script(
        ScriptStage::PreRequest,
        r#"process.env.USERPROFILE;"#,
        &mut process_context,
        "Collection / Sandbox / Process",
        &config,
    );
    let failure = result.failure.expect("process 访问必须失败");
    assert_eq!(failure.kind, ScriptFailureKind::Exception);
    assert!(failure.message.to_ascii_lowercase().contains("process"));
    assert!(!failure.message.contains(&cwd));
}

#[test]
fn pm_variable_scopes_support_get_set_unset_and_precedence() {
    let config = ScriptConfig::default();
    let mut context = ScriptContext::with_variables(
        maps(&[("name", "local"), ("localOnly", "L")]),
        maps(&[("name", "env"), ("envOnly", "E"), ("token", "old-token")]),
        maps(&[("name", "coll"), ("collOnly", "C")]),
    );

    let script = r#"
        pm.test("precedence", () => {
            pm.expect(pm.variables.get("name")).to.eql("local");
            pm.expect(pm.environment.get("name")).to.eql("env");
            pm.expect(pm.collectionVariables.get("name")).to.eql("coll");
            pm.expect(pm.variables.get("envOnly")).to.eql("E");
            pm.expect(pm.variables.get("collOnly")).to.eql("C");
            pm.expect(pm.variables.get("missing")).to.eql(undefined);
            pm.expect(pm.environment.get("localOnly")).to.eql(undefined);
            pm.expect(pm.collectionVariables.get("envOnly")).to.eql(undefined);
        });
        pm.variables.set("localKey", "lv");
        pm.environment.set("token", "new-token");
        pm.environment.set("count", 42);
        pm.collectionVariables.set("collKey", "cv");
        pm.variables.unset("localOnly");
        pm.environment.unset("envOnly");
        pm.collectionVariables.unset("collOnly");
        pm.environment.unset("neverExisted");
    "#;

    let result = run_pre_request_scripts(&[script], &mut context, "Collection / Vars", &config);
    assert!(result.failure.is_none(), "failure: {:?}", result.failure);
    assert!(result.passed, "assertions: {:?}", result.assertions);

    assert_eq!(
        context.variables.local,
        maps(&[("name", "local"), ("localKey", "lv")])
    );
    assert_eq!(
        context.variables.environment,
        maps(&[("name", "env"), ("token", "new-token"), ("count", "42")])
    );
    assert_eq!(
        context.variables.collection_variables,
        maps(&[("name", "coll"), ("collKey", "cv")])
    );
    assert_eq!(context.get_variable("name"), Some("local"));
    assert_eq!(
        context
            .variables
            .environment
            .get("token")
            .map(String::as_str),
        Some("new-token")
    );

    // Local values are isolated to their execution context and do not leak into
    // a fresh run that only inherits environment/collection values.
    let env_after = context.variables.environment.clone();
    let coll_after = context.variables.collection_variables.clone();
    let mut next_round = ScriptContext::with_variables(BTreeMap::new(), env_after, coll_after);
    let check = r#"
        pm.test("next round isolation", () => {
            pm.expect(pm.variables.get("localKey")).to.eql(undefined);
            pm.expect(pm.environment.get("token")).to.eql("new-token");
            pm.expect(pm.collectionVariables.get("collKey")).to.eql("cv");
        });
        pm.variables.set("round", pm.environment.get("token"));
    "#;
    let result = run_pre_request_scripts(&[check], &mut next_round, "Collection / Vars", &config);
    assert!(result.failure.is_none(), "failure: {:?}", result.failure);
    assert!(result.passed, "assertions: {:?}", result.assertions);
    assert_eq!(
        next_round.variables.local.get("round").map(String::as_str),
        Some("new-token")
    );
    assert_eq!(
        next_round
            .variables
            .environment
            .get("token")
            .map(String::as_str),
        Some("new-token")
    );
}

#[test]
fn local_variables_persist_across_same_round_requests_but_not_next_round() {
    let config = ScriptConfig::default();
    let mut run_context = ScriptContext::new();

    let first = run_pre_request_scripts(
        &[r#"pm.variables.set("client", "acme-client");"#],
        &mut run_context,
        "Collection / Login",
        &config,
    );
    assert!(first.passed, "{:?}", first);

    // Next request in the same run: response/send flag reset, local kept.
    run_context.begin_request();
    let second = run_pre_request_scripts(
        &[r#"
            pm.test("same-round local", () => {
                pm.expect(pm.variables.get("client")).to.eql("acme-client");
            });
        "#],
        &mut run_context,
        "Collection / Me",
        &config,
    );
    assert!(second.failure.is_none(), "failure: {:?}", second.failure);
    assert!(second.passed, "assertions: {:?}", second.assertions);
    assert_eq!(
        run_context
            .variables
            .local
            .get("client")
            .map(String::as_str),
        Some("acme-client")
    );

    // Next round starts from a fresh run context; local values do not leak.
    let mut next_round = ScriptContext::with_variables(
        BTreeMap::new(),
        run_context.variables.environment.clone(),
        run_context.variables.collection_variables.clone(),
    );
    let third = run_pre_request_scripts(
        &[r#"
            pm.test("next round has no local", () => {
                pm.expect(pm.variables.get("client")).to.eql(undefined);
            });
        "#],
        &mut next_round,
        "Collection / Login",
        &config,
    );
    assert!(third.failure.is_none(), "failure: {:?}", third.failure);
    assert!(third.passed, "assertions: {:?}", third.assertions);
}

#[test]
fn model_variable_loading_skips_disabled_and_respects_secret_flag() {
    let environment = vec![
        Variable::new("baseUrl", "http://127.0.0.1:3000"),
        Variable::new("disabled", "nope").disabled(),
        Variable::new("token", "top-secret").secret(),
    ];
    let collection = vec![Variable::new("api", "v1")];
    let mut context = ScriptContext::with_model_variables(&environment, &collection);
    let script = r#"
        pm.test("vars", () => {
            pm.expect(pm.environment.get("baseUrl")).to.eql("http://127.0.0.1:3000");
            pm.expect(pm.environment.get("disabled")).to.eql(undefined);
            pm.expect(pm.environment.get("token")).to.eql("top-secret");
            pm.expect(pm.collectionVariables.get("api")).to.eql("v1");
        });
    "#;
    let result =
        run_pre_request_scripts(&[script], &mut context, "C / R", &ScriptConfig::default());
    assert!(result.failure.is_none(), "failure: {:?}", result.failure);
    assert!(result.passed, "assertions: {:?}", result.assertions);
}

#[test]
fn pm_response_api_reads_status_json_text_and_headers() {
    let config = ScriptConfig::default();
    let mut context = ScriptContext::new().with_response(json_response(
        201,
        r#"{"id":7,"token":"demo-token","user":{"name":"Ada"}}"#,
    ));

    let script = r#"
        pm.test("response", () => {
            pm.expect(pm.response.code).to.eql(201);
            pm.expect(pm.response.json().id).to.eql(7);
            pm.expect(pm.response.json().user.name).to.eql("Ada");
            pm.expect(pm.response.text()).to.eql('{"id":7,"token":"demo-token","user":{"name":"Ada"}}');
            pm.expect(pm.response.headers.get("content-type")).to.eql("application/json");
            pm.expect(pm.response.headers.get("X-TRACE")).to.eql("trace-123");
            pm.expect(pm.response.headers.get("X-Multi")).to.eql("one, two");
            pm.expect(pm.response.headers.get("missing")).to.eql(undefined);
        });
        pm.environment.set("token", pm.response.json().token);
    "#;

    let result = run_post_response_scripts(&[script], &mut context, "Collection / Login", &config);
    assert!(result.failure.is_none(), "failure: {:?}", result.failure);
    assert!(result.passed, "assertions: {:?}", result.assertions);
    assert_eq!(
        context
            .variables
            .environment
            .get("token")
            .map(String::as_str),
        Some("demo-token")
    );
    assert!(context.response.is_some());
}

#[test]
fn assertions_record_pass_fail_with_expected_actual_diff_and_continue() {
    let config = ScriptConfig::default();
    let mut context = ScriptContext::new().with_response(json_response(200, r#"{"id":7}"#));

    let script = r#"
        pm.test("状态码", () => {
            pm.response.to.have.status(200);
        });
        pm.test("ID 正确", () => {
            pm.expect(pm.response.json().id).to.eql(7);
        });
        pm.test("ID 错误", () => {
            pm.expect(pm.response.json().id).to.eql(8);
        });
        pm.test("嵌套差异", () => {
            pm.expect({ user: { id: 7, roles: ["a", "b"] } })
                .to.eql({ user: { id: 8, roles: ["a", "b"] } });
        });
        pm.test("失败后继续", () => {
            pm.expect([1, 2, 3]).to.eql([1, 2, 3]);
        });
    "#;

    let result = run_post_response_scripts(&[script], &mut context, "Collection / Me", &config);
    assert!(result.failure.is_none(), "failure: {:?}", result.failure);
    assert!(!result.passed);
    assert_eq!(result.assertions.len(), 5, "{:?}", result.assertions);

    let names: Vec<&str> = result
        .assertions
        .iter()
        .map(|item| item.name.as_str())
        .collect();
    assert_eq!(
        names,
        vec!["状态码", "ID 正确", "ID 错误", "嵌套差异", "失败后继续"]
    );
    assert!(assertion(&result, "状态码").passed);
    assert!(assertion(&result, "ID 正确").passed);
    assert!(!assertion(&result, "ID 错误").passed);
    assert!(!assertion(&result, "嵌套差异").passed);
    assert!(assertion(&result, "失败后继续").passed);

    let failed = assertion(&result, "ID 错误");
    assert_eq!(failed.expected, Some(serde_json::json!(8)));
    assert_eq!(failed.actual, Some(serde_json::json!(7)));
    let diff = failed
        .diff
        .as_deref()
        .expect("eql failure must include diff");
    assert!(diff.contains("expected 8"), "diff: {diff}");
    assert!(diff.contains("actual 7"), "diff: {diff}");
    let message = failed.message.as_deref().unwrap_or("");
    assert!(
        message.contains("8") && message.contains("7"),
        "message: {message}"
    );

    let nested = assertion(&result, "嵌套差异");
    assert_eq!(
        nested.expected,
        Some(serde_json::json!({ "user": { "id": 8, "roles": ["a", "b"] } }))
    );
    assert_eq!(
        nested.actual,
        Some(serde_json::json!({ "user": { "id": 7, "roles": ["a", "b"] } }))
    );
    let nested_diff = nested.diff.as_deref().expect("nested eql failure diff");
    assert!(nested_diff.contains("$.user.id"), "diff: {nested_diff}");
    assert!(nested_diff.contains("expected 8"), "diff: {nested_diff}");
    assert!(nested_diff.contains("actual 7"), "diff: {nested_diff}");
}

#[test]
fn status_assertion_failure_reports_expected_and_actual() {
    let config = ScriptConfig::default();
    let mut context = ScriptContext::new().with_response(json_response(500, r#"{"error":"boom"}"#));
    let script = r#"
        pm.test("状态码应为 200", () => {
            pm.response.to.have.status(200);
        });
    "#;
    let result = run_post_response_scripts(&[script], &mut context, "C / Error", &config);
    assert!(result.failure.is_none(), "failure: {:?}", result.failure);
    assert!(!result.passed);
    let item = assertion(&result, "状态码应为 200");
    assert!(!item.passed);
    assert_eq!(item.expected, Some(serde_json::json!(200)));
    assert_eq!(item.actual, Some(serde_json::json!(500)));
    let diff = item.diff.as_deref().unwrap_or("");
    assert!(diff.contains("expected 200"), "diff: {diff}");
    assert!(diff.contains("actual 500"), "diff: {diff}");
    let message = item.message.as_deref().unwrap_or("");
    assert!(
        message.contains("200") && message.contains("500"),
        "message: {message}"
    );
}

#[test]
fn unsupported_pm_access_returns_structured_error_with_path_stage_and_call() {
    let config = ScriptConfig::default();
    let mut context = ScriptContext::new();

    let result = run_script(
        ScriptStage::PreRequest,
        "pm.unsupportedExample();",
        &mut context,
        "Collection / Login",
        &config,
    );
    let failure = result.failure.expect("不支持的调用必须报错");
    assert_eq!(failure.kind, ScriptFailureKind::Unsupported);
    assert_eq!(failure.call.as_deref(), Some("pm.unsupportedExample"));
    assert!(failure.message.contains("pm.unsupportedExample"));
    assert_eq!(failure.path, "Collection / Login");
    assert_eq!(failure.stage, ScriptStage::PreRequest);
    assert_eq!(failure.script_index, 0);
    assert!(!result.passed);
    assert!(!result.request_should_send);
    assert!(!context.request_should_send);

    let error = failure.to_kitepost_error();
    assert_eq!(error.kind, ErrorKind::Script);
    assert_eq!(error.path.as_deref(), Some("Collection / Login"));
    assert_eq!(error.stage.as_deref(), Some("pre-request"));
    assert_eq!(error.call.as_deref(), Some("pm.unsupportedExample"));
    assert!(error.message.contains("pm.unsupportedExample"));

    // Nested pm members/chains report their full call name too.
    for (script, expected_call) in [
        (
            "pm.environment.missingMethod();",
            "pm.environment.missingMethod",
        ),
        ("pm.unsupportedMember;", "pm.unsupportedMember"),
        ("pm.expect(1).to.equal(1);", "pm.expect.to.equal"),
        (
            "pm.response.to.have.header('x');",
            "pm.response.to.have.header",
        ),
        ("pm.sendRequest('http://localhost');", "pm.sendRequest"),
    ] {
        let mut ctx = ScriptContext::new().with_response(json_response(200, "{}"));
        let result = run_post_response_scripts(&[script], &mut ctx, "Collection / Nested", &config);
        let failure = result
            .failure
            .unwrap_or_else(|| panic!("脚本 {script} 应返回结构化错误"));
        assert_eq!(failure.kind, ScriptFailureKind::Unsupported, "{script}");
        assert_eq!(failure.call.as_deref(), Some(expected_call), "{script}");
        assert_eq!(failure.stage, ScriptStage::PostResponse);
        assert_eq!(failure.path, "Collection / Nested");
    }
}

#[test]
fn unsupported_call_inside_pm_test_is_a_script_failure_not_assertion() {
    let config = ScriptConfig::default();
    let mut context = ScriptContext::new();
    let script = r#"
        pm.test("包含不支持调用", () => {
            pm.unsupportedExample();
        });
    "#;
    let result = run_pre_request_scripts(&[script], &mut context, "Collection / Login", &config);
    let failure = result
        .failure
        .expect("pm.test 内的不支持调用也必须作为脚本失败");
    assert_eq!(failure.kind, ScriptFailureKind::Unsupported);
    assert_eq!(failure.call.as_deref(), Some("pm.unsupportedExample"));
    assert!(result.assertions.is_empty());
    assert!(!result.request_should_send);
    assert!(!context.request_should_send);
}

#[test]
fn script_exception_reports_stage_and_reason_and_pre_blocks_send() {
    let config = ScriptConfig::default();
    let mut context = ScriptContext::new();

    let result = run_pre_request_scripts(
        &[r#"throw new Error("boom-reason");"#],
        &mut context,
        "Collection / Login",
        &config,
    );
    let failure = result.failure.expect("脚本异常必须报告");
    assert_eq!(failure.kind, ScriptFailureKind::Exception);
    assert!(
        failure.message.contains("boom-reason"),
        "message: {}",
        failure.message
    );
    assert_eq!(failure.stage, ScriptStage::PreRequest);
    assert_eq!(failure.path, "Collection / Login");
    assert_eq!(failure.call, None);
    assert!(!result.passed);
    assert!(!result.request_should_send);
    assert!(!context.request_should_send);

    // Syntax errors are reported as structured failures too.
    let mut syntax_ctx = ScriptContext::new();
    let result = run_pre_request_scripts(
        &["const = ;"],
        &mut syntax_ctx,
        "Collection / Login",
        &config,
    );
    let failure = result.failure.expect("语法错误必须报告");
    assert_eq!(failure.kind, ScriptFailureKind::Syntax, "{failure:?}");
    assert_eq!(failure.stage, ScriptStage::PreRequest);
    assert!(failure.message.to_ascii_lowercase().contains("syntax"));
    assert!(!syntax_ctx.request_should_send);
}

#[test]
fn response_script_failure_keeps_response_and_collected_assertions_but_fails_request() {
    let config = ScriptConfig::default();
    let response = json_response(200, r#"{"id":7}"#);
    let mut context = ScriptContext::new().with_response(response.clone());

    let script = r#"
        pm.test("先通过的断言", () => {
            pm.response.to.have.status(200);
        });
        pm.environment.set("beforeFailure", "set");
        throw new Error("post-response-boom");
        pm.test("不应执行", () => {
            pm.expect(1).to.eql(1);
        });
    "#;
    let result = run_post_response_scripts(&[script], &mut context, "Collection / Me", &config);
    let failure = result.failure.expect("响应脚本异常必须报告");
    assert_eq!(failure.kind, ScriptFailureKind::Exception);
    assert!(failure.message.contains("post-response-boom"));
    assert_eq!(failure.stage, ScriptStage::PostResponse);
    assert_eq!(failure.path, "Collection / Me");
    assert!(!result.passed);
    // Response stays available for display and assertions collected before the
    // failure remain in the result.
    assert_eq!(context.response.as_ref(), Some(&response));
    assert_eq!(result.assertions.len(), 1);
    assert!(result.assertions[0].passed);
    assert_eq!(result.assertions[0].name, "先通过的断言");
    assert_eq!(
        context
            .variables
            .environment
            .get("beforeFailure")
            .map(String::as_str),
        Some("set")
    );
}

#[test]
fn sequences_execute_in_collection_folder_request_order_and_isolate_globals() {
    let config = ScriptConfig::default();

    let mut collection = Collection::new("Acceptance");
    collection.scripts.push_pre_request(
        r#"pm.variables.set("order", (pm.variables.get("order") || "") + "collection,");"#,
    );
    collection.scripts.push_pre_request(
        r#"pm.variables.set("order", (pm.variables.get("order") || "") + "collection2,");"#,
    );
    collection.scripts.push_post_response(
        r#"pm.environment.set("postOrder", (pm.environment.get("postOrder") || "") + "collection,");"#,
    );

    let mut inner = Folder::new("Inner");
    inner.scripts.push_pre_request(
        r#"pm.variables.set("order", (pm.variables.get("order") || "") + "inner,");"#,
    );
    inner.scripts.push_post_response(
        r#"pm.environment.set("postOrder", (pm.environment.get("postOrder") || "") + "inner,");"#,
    );
    let mut request = Request::new("Me", HttpMethod::Get, "{{baseUrl}}/me");
    request.scripts.push_pre_request(
        r#"pm.variables.set("order", (pm.variables.get("order") || "") + "request,");"#,
    );
    request.scripts.push_post_response(
        r#"pm.environment.set("postOrder", (pm.environment.get("postOrder") || "") + "request,");"#,
    );
    inner.items.push(Item::Request(request));

    let mut outer = Folder::new("Outer");
    outer.scripts.push_pre_request(
        r#"pm.variables.set("order", (pm.variables.get("order") || "") + "outer,");"#,
    );
    outer.scripts.push_post_response(
        r#"pm.environment.set("postOrder", (pm.environment.get("postOrder") || "") + "outer,");"#,
    );
    outer.items.push(Item::Folder(inner));
    collection.items.push(Item::Folder(outer));

    let flat = collection.flatten_requests();
    assert_eq!(flat.len(), 1);
    let pre_scripts = collect_scripts_in_order(&collection, &flat[0], ScriptStage::PreRequest);
    assert_eq!(pre_scripts.len(), 5);
    let post_scripts = collect_scripts_in_order(&collection, &flat[0], ScriptStage::PostResponse);
    assert_eq!(post_scripts.len(), 4);

    let mut context = ScriptContext::new();
    let pre_result = run_pre_request_scripts(&pre_scripts, &mut context, &flat[0].path, &config);
    assert!(
        pre_result.failure.is_none(),
        "failure: {:?}",
        pre_result.failure
    );
    assert!(pre_result.passed);
    assert_eq!(pre_result.executed_scripts, 5);
    assert_eq!(
        context.variables.local.get("order").map(String::as_str),
        Some("collection,collection2,outer,inner,request,")
    );

    context.set_response(json_response(200, r#"{"id":7}"#));
    let post_result =
        run_post_response_scripts(&post_scripts, &mut context, &flat[0].path, &config);
    assert!(
        post_result.failure.is_none(),
        "failure: {:?}",
        post_result.failure
    );
    assert!(post_result.passed);
    assert_eq!(
        context
            .variables
            .environment
            .get("postOrder")
            .map(String::as_str),
        Some("collection,outer,inner,request,")
    );

    // Each script executes in a fresh QuickJS context, so global state cannot
    // leak between scripts while controlled variable writes persist.
    let isolation = vec![
        r#"globalThis.__leak = "secret"; pm.variables.set("seen", "first");"#.to_string(),
        r#"
            pm.test("fresh context", () => {
                pm.expect(typeof globalThis.__leak).to.eql("undefined");
                pm.expect(pm.variables.get("seen")).to.eql("first");
            });
        "#
        .to_string(),
    ];
    let mut isolation_ctx = ScriptContext::new();
    let result = run_scripts(
        ScriptStage::PreRequest,
        &isolation,
        &mut isolation_ctx,
        "Collection / Isolation",
        &config,
    );
    assert!(result.failure.is_none(), "failure: {:?}", result.failure);
    assert!(result.passed, "assertions: {:?}", result.assertions);
    assert_eq!(result.executed_scripts, 2);

    // Execution stops at the first failing script.
    let stop_after_failure = vec![
        "pm.environment.set(\"before\", \"yes\");".to_string(),
        "pm.unsupportedExample();".to_string(),
        "pm.environment.set(\"after\", \"should-not-run\");".to_string(),
    ];
    let mut stop_ctx = ScriptContext::new();
    let result = run_scripts(
        ScriptStage::PreRequest,
        &stop_after_failure,
        &mut stop_ctx,
        "Collection / Stop",
        &config,
    );
    let failure = result.failure.expect("应失败");
    assert_eq!(failure.script_index, 1);
    assert_eq!(result.executed_scripts, 2);
    assert!(stop_ctx.variables.environment.contains_key("before"));
    assert!(!stop_ctx.variables.environment.contains_key("after"));
    assert!(!stop_ctx.request_should_send);
    stop_ctx.begin_request();
    assert!(stop_ctx.request_should_send);
    assert!(stop_ctx.variables.environment.contains_key("before"));
}

#[test]
fn timeout_interrupts_infinite_loop_and_later_scripts_still_run() {
    let config = ScriptConfig::new(120, 16 * 1024 * 1024);
    let mut context = ScriptContext::new();

    let started = Instant::now();
    let result = run_pre_request_scripts(
        &["while (true) {}"],
        &mut context,
        "Collection / Loop",
        &config,
    );
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(3),
        "死循环没有在时限内被中断，耗时 {:?}",
        elapsed
    );
    let failure = result.failure.expect("死循环必须报告超时");
    assert_eq!(failure.kind, ScriptFailureKind::Timeout, "{failure:?}");
    assert_eq!(failure.stage, ScriptStage::PreRequest);
    assert_eq!(failure.path, "Collection / Loop");
    assert!(!result.passed);
    assert!(!result.request_should_send);
    assert!(!context.request_should_send);

    // Same process (and even same context) can continue running new scripts.
    let mut next_context = ScriptContext::new();
    let result = run_pre_request_scripts(
        &[
            r#"pm.environment.set("afterTimeout", "ok");"#,
            r#"pm.test("works after timeout", () => { pm.expect(pm.environment.get("afterTimeout")).to.eql("ok"); });"#,
        ],
        &mut next_context,
        "Collection / Next",
        &config,
    );
    assert!(result.failure.is_none(), "failure: {:?}", result.failure);
    assert!(result.passed, "assertions: {:?}", result.assertions);
    assert_eq!(
        next_context
            .variables
            .environment
            .get("afterTimeout")
            .map(String::as_str),
        Some("ok")
    );
}

#[test]
fn memory_limit_failure_is_reported_and_host_remains_usable() {
    let config = ScriptConfig::new(5_000, 2 * 1024 * 1024);
    let mut context = ScriptContext::new();

    let result = run_pre_request_scripts(
        &[r#"
            let chunks = [];
            while (true) {
                chunks.push("x".repeat(256 * 1024));
            }
        "#],
        &mut context,
        "Collection / Memory",
        &config,
    );
    let failure = result.failure.expect("超过内存上限必须失败");
    assert_eq!(failure.kind, ScriptFailureKind::MemoryLimit, "{failure:?}");
    assert_eq!(failure.stage, ScriptStage::PreRequest);
    assert_eq!(failure.path, "Collection / Memory");
    assert!(!result.passed);
    assert!(!result.request_should_send);

    let mut next_context = ScriptContext::new();
    let result = run_pre_request_scripts(
        &[r#"
            pm.environment.set("memory", "still-works");
            pm.test("host usable after oom", () => {
                pm.expect(pm.environment.get("memory")).to.eql("still-works");
            });
        "#],
        &mut next_context,
        "Collection / AfterMemory",
        &config,
    );
    assert!(result.failure.is_none(), "failure: {:?}", result.failure);
    assert!(result.passed, "assertions: {:?}", result.assertions);
    assert_eq!(
        next_context
            .variables
            .environment
            .get("memory")
            .map(String::as_str),
        Some("still-works")
    );
}

#[test]
fn host_variable_and_assertion_memory_budget_triggers_memory_limit_failure() {
    let config = ScriptConfig::new(5_000, 2 * 1024 * 1024);

    // Host-side variable storage created through pm.* must be bounded by the
    // configured memory limit, not only the QuickJS heap.
    let mut context = ScriptContext::new();
    let result = run_pre_request_scripts(
        &[r#"
            const value = "x".repeat(1024);
            for (let i = 0; i < 20000; i++) {
                pm.environment.set("k" + i, value);
            }
        "#],
        &mut context,
        "Collection / HostMemoryVars",
        &config,
    );
    let failure = result.failure.expect("宿主变量存储超限必须失败");
    assert_eq!(failure.kind, ScriptFailureKind::MemoryLimit, "{failure:?}");
    assert_eq!(failure.path, "Collection / HostMemoryVars");
    assert_eq!(failure.stage, ScriptStage::PreRequest);
    assert!(!result.passed);
    assert!(!result.request_should_send);
    assert!(!context.request_should_send);
    // Failed memory-limit state is not written back to the caller context.
    assert!(context.variables.environment.is_empty());

    // Even if the script catches the bridge exception, the latched budget
    // violation must still be reported as a memory-limit failure.
    let mut caught_context = ScriptContext::new();
    let result = run_pre_request_scripts(
        &[r#"
            const value = "x".repeat(1024);
            try {
                for (let i = 0; i < 20000; i++) {
                    pm.environment.set("k" + i, value);
                }
            } catch (error) {
                // swallowed by script
            }
            pm.variables.set("afterCatch", "not-applied");
        "#],
        &mut caught_context,
        "Collection / HostMemoryCaught",
        &config,
    );
    let failure = result.failure.expect("捕获异常也不能绕过宿主内存上限");
    assert_eq!(failure.kind, ScriptFailureKind::MemoryLimit, "{failure:?}");
    assert!(caught_context.variables.environment.is_empty());
    assert!(caught_context.variables.local.is_empty());

    // Host-side assertion records are also bounded.
    let mut assertion_context = ScriptContext::new();
    let result = run_post_response_scripts(
        &[r#"
            for (let i = 0; i < 20000; i++) {
                pm.test("t" + i, () => {});
            }
        "#],
        &mut assertion_context,
        "Collection / HostMemoryAssertions",
        &config,
    );
    let failure = result.failure.expect("断言记录超限必须失败");
    assert_eq!(failure.kind, ScriptFailureKind::MemoryLimit, "{failure:?}");
    assert!(!result.passed);
    assert!(
        result.assertions.len() < 20000,
        "retained {}",
        result.assertions.len()
    );
    assert!(result.assertions.len() > 0);

    // Host remains usable after host memory budget failures.
    let mut next_context = ScriptContext::new();
    let result = run_pre_request_scripts(
        &[r#"
            pm.environment.set("ok", "yes");
            pm.test("usable", () => { pm.expect(pm.environment.get("ok")).to.eql("yes"); });
        "#],
        &mut next_context,
        "Collection / AfterHostMemory",
        &config,
    );
    assert!(result.failure.is_none(), "failure: {:?}", result.failure);
    assert!(result.passed, "assertions: {:?}", result.assertions);
}

#[test]
fn eql_handles_regexp_set_map_symbol_keys_and_missing_vs_undefined() {
    let config = ScriptConfig::default();
    let mut context = ScriptContext::new();
    let script = r#"
        const shared = Symbol("k");
        pm.test("regexp equal", () => { pm.expect(/a/g).to.eql(/a/g); });
        pm.test("regexp mismatch", () => { pm.expect(/a/).to.eql(/b/); });
        pm.test("set equal", () => { pm.expect(new Set([1, 2])).to.eql(new Set([2, 1])); });
        pm.test("set mismatch", () => { pm.expect(new Set([1])).to.eql(new Set([2])); });
        pm.test("map equal", () => {
            pm.expect(new Map([["a", 1], ["b", 2]])).to.eql(new Map([["b", 2], ["a", 1]]));
        });
        pm.test("map mismatch", () => {
            pm.expect(new Map([["a", 1]])).to.eql(new Map([["a", 2]]));
        });
        pm.test("symbol equal", () => {
            pm.expect({ a: 1, [shared]: 2 }).to.eql({ a: 1, [shared]: 2 });
        });
        pm.test("symbol mismatch", () => {
            pm.expect({ a: 1, [shared]: 2 }).to.eql({ a: 1, [shared]: 3 });
        });
        pm.test("missing key in expected", () => {
            pm.expect({ a: undefined }).to.eql({});
        });
        pm.test("missing key in actual", () => {
            pm.expect({}).to.eql({ a: undefined });
        });
    "#;
    let result = run_pre_request_scripts(&[script], &mut context, "Collection / Eql", &config);
    assert!(result.failure.is_none(), "failure: {:?}", result.failure);
    assert!(!result.passed);
    assert_eq!(result.assertions.len(), 10);

    assert!(assertion(&result, "regexp equal").passed);
    let regexp = assertion(&result, "regexp mismatch");
    assert!(!regexp.passed);
    assert_eq!(regexp.expected, Some(serde_json::json!("/b/")));
    assert_eq!(regexp.actual, Some(serde_json::json!("/a/")));

    assert!(assertion(&result, "set equal").passed);
    let set = assertion(&result, "set mismatch");
    assert!(!set.passed);
    let set_diff = set.diff.as_deref().unwrap_or("");
    assert!(set_diff.contains("expected 2"), "diff: {set_diff}");
    assert!(set_diff.contains("actual 1"), "diff: {set_diff}");
    assert_ne!(set.expected, set.actual);

    assert!(assertion(&result, "map equal").passed);
    let map = assertion(&result, "map mismatch");
    assert!(!map.passed);
    let map_diff = map.diff.as_deref().unwrap_or("");
    assert!(map_diff.contains("expected 2"), "diff: {map_diff}");
    assert!(map_diff.contains("actual 1"), "diff: {map_diff}");
    assert_ne!(map.expected, map.actual);

    assert!(assertion(&result, "symbol equal").passed);
    let symbol = assertion(&result, "symbol mismatch");
    assert!(!symbol.passed);
    let symbol_diff = symbol.diff.as_deref().unwrap_or("");
    assert!(symbol_diff.contains("Symbol(k)"), "diff: {symbol_diff}");
    assert!(symbol_diff.contains("expected 3"), "diff: {symbol_diff}");
    assert!(symbol_diff.contains("actual 2"), "diff: {symbol_diff}");
    assert_ne!(symbol.expected, symbol.actual);
    assert_eq!(
        symbol.actual,
        Some(serde_json::json!({ "a": 1, "Symbol(k)": 2 }))
    );
    assert_eq!(
        symbol.expected,
        Some(serde_json::json!({ "a": 1, "Symbol(k)": 3 }))
    );

    let missing_in_expected = assertion(&result, "missing key in expected");
    assert!(!missing_in_expected.passed);
    let diff = missing_in_expected.diff.as_deref().unwrap_or("");
    assert_eq!(diff, "$.a: expected <missing>, actual undefined");
    assert_eq!(missing_in_expected.expected, Some(serde_json::json!({})));
    assert_eq!(
        missing_in_expected.actual,
        Some(serde_json::json!({ "a": "<undefined>" }))
    );
    assert_ne!(missing_in_expected.expected, missing_in_expected.actual);

    let missing_in_actual = assertion(&result, "missing key in actual");
    assert!(!missing_in_actual.passed);
    let diff = missing_in_actual.diff.as_deref().unwrap_or("");
    assert_eq!(diff, "$.a: expected undefined, actual <missing>");
    assert_eq!(
        missing_in_actual.expected,
        Some(serde_json::json!({ "a": "<undefined>" }))
    );
    assert_eq!(missing_in_actual.actual, Some(serde_json::json!({})));
    assert_ne!(missing_in_actual.expected, missing_in_actual.actual);
}

#[test]
fn script_without_pm_and_empty_sequences_are_handled() {
    let config = ScriptConfig::default();
    let mut context = ScriptContext::new();
    let result = run_pre_request_scripts(
        &["", "   ", "const total = [1, 2, 3].reduce((a, b) => a + b, 0); if (total !== 6) throw new Error('bad');"],
        &mut context,
        "Collection / PlainJS",
        &config,
    );
    assert!(result.failure.is_none(), "failure: {:?}", result.failure);
    assert!(result.passed);
    assert_eq!(result.executed_scripts, 1);

    let empty: Vec<String> = Vec::new();
    let result = run_post_response_scripts(&empty, &mut context, "Collection / Empty", &config);
    assert!(result.passed);
    assert!(result.failure.is_none());
    assert!(result.assertions.is_empty());
    assert_eq!(result.executed_scripts, 0);
    assert!(context.request_should_send);

    // Model helper exposes a simple way to seed scopes from persisted vars.
    let mut vars = ScriptVariables::new();
    vars.load_environment(&[Variable::new("a", "1")]);
    let mut ctx = ScriptContext::with_variables(BTreeMap::new(), vars.environment, BTreeMap::new());
    let result = run_script(
        ScriptStage::PreRequest,
        "pm.test('seed', () => pm.expect(pm.environment.get('a')).to.eql('1'));",
        &mut ctx,
        "Collection / Seed",
        &config,
    );
    assert!(result.passed, "{:?}", result);
}
