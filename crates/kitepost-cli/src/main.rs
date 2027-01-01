//! Kitepost headless CLI.
//!
//! Currently exposes `kitepost run` (batch execution without any login or
//! interactive input) plus `--help` / `--version`. All variable resolution,
//! scripting, assertions, import/export and reporting is delegated to
//! `kitepost-core`, which is the same pipeline used by the desktop backend
//! (R10).

use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;

use kitepost_core::cookies::CookieJar;
use kitepost_core::http::validate_proxy_config;
use kitepost_core::model::{ProxyConfig, ProxyMode, Settings};
use kitepost_core::redact::Redactor;
use kitepost_core::report::{classify_exit, render, write_report_file, ExitCode, ReportFormat};
use kitepost_core::runner::{
    plan_run, record_run_history, run_batch_blocking_interruptible, RunConfig,
};
use kitepost_core::store::Workspace;
use kitepost_core::{KitepostError, VERSION};

enum CliAction {
    Help,
    Version,
    Run(RunArgs),
}

enum SecretSource {
    Inline(String),
    File(PathBuf),
}

struct RunArgs {
    workspace: Option<PathBuf>,
    collection: Option<String>,
    folder: Option<String>,
    environment: Option<String>,
    secrets: Vec<SecretSource>,
    report: ReportFormat,
    report_file: Option<PathBuf>,
    insecure: bool,
    no_follow_redirects: bool,
    proxy: Option<String>,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match parse_args(&args) {
        Ok(CliAction::Help) => {
            print_help();
            ExitCode::Success.as_i32()
        }
        Ok(CliAction::Version) => {
            println!("kitepost {}", VERSION);
            ExitCode::Success.as_i32()
        }
        Ok(CliAction::Run(run_args)) => execute_run(run_args),
        Err(message) => {
            eprintln!("错误: {message}");
            eprintln!();
            print_usage();
            ExitCode::InputInvalid.as_i32()
        }
    };
    std::process::exit(code);
}

fn parse_args(args: &[String]) -> std::result::Result<CliAction, String> {
    let Some(first) = args.first() else {
        return Err("缺少子命令（支持 run）".to_string());
    };
    match first.as_str() {
        "run" => parse_run_args(&args[1..]),
        "help" | "--help" | "-h" => Ok(CliAction::Help),
        "version" | "--version" | "-V" => Ok(CliAction::Version),
        other => Err(format!("未知子命令: {other}（支持 run）")),
    }
}

fn option_value(
    name: &str,
    inline: Option<String>,
    args: &[String],
    index: &mut usize,
) -> std::result::Result<String, String> {
    if let Some(value) = inline {
        return Ok(value);
    }
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("选项 {name} 缺少参数值"))
}

fn parse_run_args(args: &[String]) -> std::result::Result<CliAction, String> {
    let mut workspace: Option<PathBuf> = None;
    let mut collection: Option<String> = None;
    let mut folder: Option<String> = None;
    let mut environment: Option<String> = None;
    let mut secrets: Vec<SecretSource> = Vec::new();
    let mut report = ReportFormat::Text;
    let mut report_file: Option<PathBuf> = None;
    let mut insecure = false;
    let mut no_follow_redirects = false;
    let mut proxy: Option<String> = None;

    let mut index = 0usize;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--help" || arg == "-h" {
            return Ok(CliAction::Help);
        }
        let (name, inline): (&str, Option<String>) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value.to_string())),
            _ => (arg.as_str(), None),
        };
        match name {
            "--workspace" | "--data-dir" => {
                let value = option_value(name, inline, args, &mut index)?;
                if value.trim().is_empty() {
                    return Err(format!("选项 {name} 不能为空"));
                }
                workspace = Some(PathBuf::from(value));
            }
            "--collection" => {
                let value = option_value(name, inline, args, &mut index)?;
                if value.trim().is_empty() {
                    return Err("选项 --collection 不能为空".to_string());
                }
                collection = Some(value);
            }
            "--folder" => {
                let value = option_value(name, inline, args, &mut index)?;
                folder = Some(value);
            }
            "--environment" => {
                let value = option_value(name, inline, args, &mut index)?;
                if value.trim().is_empty() {
                    return Err("选项 --environment 不能为空".to_string());
                }
                environment = Some(value);
            }
            "--secret" => {
                let value = option_value(name, inline, args, &mut index)?;
                secrets.push(SecretSource::Inline(value));
            }
            "--secret-file" => {
                let value = option_value(name, inline, args, &mut index)?;
                if value.trim().is_empty() {
                    return Err("选项 --secret-file 不能为空".to_string());
                }
                secrets.push(SecretSource::File(PathBuf::from(value)));
            }
            "--report" => {
                let value = option_value(name, inline, args, &mut index)?;
                report = ReportFormat::parse(&value).map_err(|error| error.message)?;
            }
            "--report-file" => {
                let value = option_value(name, inline, args, &mut index)?;
                if value.trim().is_empty() {
                    return Err("选项 --report-file 不能为空".to_string());
                }
                report_file = Some(PathBuf::from(value));
            }
            "--insecure" => {
                if inline.is_some() {
                    return Err("选项 --insecure 不接受参数值".to_string());
                }
                insecure = true;
            }
            "--no-follow-redirects" => {
                if inline.is_some() {
                    return Err("选项 --no-follow-redirects 不接受参数值".to_string());
                }
                no_follow_redirects = true;
            }
            "--proxy" => {
                let value = option_value(name, inline, args, &mut index)?;
                if value.trim().is_empty() {
                    return Err("选项 --proxy 不能为空".to_string());
                }
                proxy = Some(value);
            }
            other => {
                return Err(format!("未知选项: {other}"));
            }
        }
        index += 1;
    }

    let Some(workspace) = workspace else {
        return Err("缺少必需选项 --workspace <dir>".to_string());
    };
    let Some(collection) = collection else {
        return Err("缺少必需选项 --collection <id|name>".to_string());
    };
    let Some(environment) = environment else {
        return Err("缺少必需选项 --environment <id|name>".to_string());
    };

    Ok(CliAction::Run(RunArgs {
        workspace: Some(workspace),
        collection: Some(collection),
        folder,
        environment: Some(environment),
        secrets,
        report,
        report_file,
        insecure,
        no_follow_redirects,
        proxy,
    }))
}

fn parse_secret_assignment(text: &str) -> std::result::Result<(String, String), String> {
    let Some((name, value)) = text.split_once('=') else {
        return Err("secret 格式应为 NAME=VALUE".to_string());
    };
    let name = name.trim();
    if name.is_empty() {
        return Err("secret 名称不能为空".to_string());
    }
    Ok((name.to_string(), value.to_string()))
}

fn load_secret_file(path: &PathBuf) -> std::result::Result<Vec<(String, String)>, String> {
    let content = std::fs::read_to_string(path)
        .map_err(|error| format!("读取 secret 文件 {} 失败: {error}", path.display()))?;
    let trimmed = content.trim();
    if trimmed.starts_with('{') {
        let map: serde_json::Map<String, serde_json::Value> = serde_json::from_str(trimmed)
            .map_err(|error| format!("解析 secret 文件 {} 失败: {error}", path.display()))?;
        let mut entries = Vec::new();
        for (key, value) in map {
            let text = match value {
                serde_json::Value::String(text) => text,
                other => other.to_string(),
            };
            entries.push((key, text));
        }
        return Ok(entries);
    }
    let mut entries = Vec::new();
    for (line_index, raw) in content.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (name, value) = parse_secret_assignment(line).map_err(|error| {
            format!(
                "secret 文件 {} 第 {} 行: {error}",
                path.display(),
                line_index + 1
            )
        })?;
        entries.push((name, value));
    }
    Ok(entries)
}

/// Resolve `--secret` / `--secret-file` entries in encounter order (later
/// entries override earlier ones). Every value seen is registered with the
/// redactor, including overridden ones.
fn resolve_secrets(
    sources: &[SecretSource],
) -> std::result::Result<(BTreeMap<String, String>, Redactor), String> {
    let mut map = BTreeMap::new();
    let mut redactor = Redactor::new();
    for source in sources {
        let entries = match source {
            SecretSource::Inline(text) => vec![parse_secret_assignment(text)?],
            SecretSource::File(path) => load_secret_file(path)?,
        };
        for (name, value) in entries {
            let name = name.trim().to_string();
            if name.is_empty() {
                return Err("secret 名称不能为空".to_string());
            }
            redactor.register_value(&value);
            map.insert(name, value);
        }
    }
    Ok((map, redactor))
}

fn print_error(redactor: &Redactor, error: &KitepostError) {
    let safe = error.clone().redacted(redactor);
    eprintln!("错误 [{}]: {}", safe.kind.as_str(), safe.message);
    if let Some(path) = &safe.path {
        eprintln!("  位置: {path}");
    }
    if let Some(stage) = &safe.stage {
        eprintln!("  阶段: {stage}");
    }
    if let Some(call) = &safe.call {
        eprintln!("  调用: {call}");
    }
}

fn build_run_config(
    settings: &Settings,
    cookies: CookieJar,
    runtime_secrets: BTreeMap<String, String>,
    insecure: bool,
    no_follow_redirects: bool,
    cli_proxy: Option<ProxyConfig>,
) -> RunConfig {
    let mut config = RunConfig::default()
        .with_settings(settings)
        .with_cookie_jar(cookies)
        .with_runtime_secrets(runtime_secrets);
    if insecure {
        config.http_options.verify_tls = false;
    }
    if no_follow_redirects {
        config.http_options.follow_redirects = false;
    }
    if let Some(proxy) = cli_proxy {
        config.http_options.proxy = proxy;
    }
    config
}

fn execute_run(args: RunArgs) -> i32 {
    let workspace_path = args
        .workspace
        .expect("parse_run_args guarantees --workspace");
    let collection_ref = args
        .collection
        .expect("parse_run_args guarantees --collection");
    let environment_ref = args
        .environment
        .expect("parse_run_args guarantees --environment");

    let (runtime_secrets, mut runtime_redactor) = match resolve_secrets(&args.secrets) {
        Ok(values) => values,
        Err(message) => {
            eprintln!("错误: {message}");
            return ExitCode::InputInvalid.as_i32();
        }
    };

    let cli_proxy = match args.proxy {
        Some(raw_url) => {
            let proxy = ProxyConfig {
                mode: ProxyMode::Custom,
                url: Some(raw_url),
                username: None,
                password: None,
                no_proxy: None,
            };
            runtime_redactor.register_proxy(&proxy);
            runtime_redactor.register_url_encoded_variants_for_existing();
            if let Err(error) = validate_proxy_config(&proxy) {
                print_error(&runtime_redactor, &error);
                return ExitCode::InputInvalid.as_i32();
            }
            Some(proxy)
        }
        None => None,
    };

    let mut workspace = match Workspace::open(&workspace_path) {
        Ok(workspace) => workspace,
        Err(error) => {
            print_error(&runtime_redactor, &error);
            return ExitCode::from_error(&error).as_i32();
        }
    };
    let mut redactor = workspace.redactor();
    redactor.merge(&runtime_redactor);

    let collection = match workspace.resolve_collection(&collection_ref) {
        Ok(collection) => collection.clone(),
        Err(error) => {
            print_error(&redactor, &error);
            return ExitCode::InputInvalid.as_i32();
        }
    };
    let environment = match workspace.resolve_environment(&environment_ref) {
        Ok(environment) => environment.clone(),
        Err(error) => {
            print_error(&redactor, &error);
            return ExitCode::InputInvalid.as_i32();
        }
    };

    let config = build_run_config(
        workspace.settings(),
        workspace.cookies().clone(),
        runtime_secrets,
        args.insecure,
        args.no_follow_redirects,
        cli_proxy,
    );

    let plan = match plan_run(
        &collection,
        args.folder.as_deref(),
        Some(&environment),
        config,
    ) {
        Ok(plan) => plan,
        Err(error) => {
            print_error(&redactor, &error);
            return ExitCode::InputInvalid.as_i32();
        }
    };

    let report = match run_batch_blocking_interruptible(&plan) {
        Ok(report) => report,
        Err(error) => {
            print_error(&redactor, &error);
            return ExitCode::from_error(&error).as_i32();
        }
    };

    // Persist updated cookies only when the workspace explicitly opts in.
    if workspace.settings().persist_cookies == Some(true) {
        workspace.set_cookies(report.cookie_jar.clone());
        if let Err(error) = workspace.persist_cookies_if_enabled() {
            let safe = error.redacted(&report.redactor);
            eprintln!("警告: 保存 Cookie 失败: {}", safe.message);
        }
    }

    // Persist sanitized history snapshots for sent requests. Runtime secrets
    // are redacted before anything is written to disk.
    if let Err(error) = record_run_history(&mut workspace, &report) {
        let safe = error.redacted(&report.redactor);
        eprintln!("警告: 写入历史失败: {}", safe.message);
    }

    let rendered = match render(&report, args.report) {
        Ok(text) => text,
        Err(error) => {
            print_error(&report.redactor, &error);
            return ExitCode::from_error(&error).as_i32();
        }
    };

    if let Some(report_file) = &args.report_file {
        if let Err(error) = write_report_file(report_file, &rendered) {
            let safe = error.redacted(&report.redactor);
            eprintln!("错误: 写入报告文件失败: {}", safe.message);
            return ExitCode::InputInvalid.as_i32();
        }
    }

    let stdout = std::io::stdout();
    let mut lock = stdout.lock();
    if let Err(error) = lock.write_all(rendered.as_bytes()) {
        eprintln!("错误: 输出报告失败: {error}");
        return ExitCode::InputInvalid.as_i32();
    }
    let _ = lock.flush();

    classify_exit(&report).as_i32()
}

fn print_usage() {
    eprintln!("用法: kitepost run --workspace <dir> --collection <id|name> --environment <id|name> [选项]");
    eprintln!("运行 `kitepost --help` 查看完整说明。");
}

fn print_help() {
    println!("kitepost {VERSION} — 免登录、本地优先的 HTTP 测试 CLI\n");
    println!("用法:");
    println!(
        "  kitepost run --workspace <dir> --collection <id|name> --environment <id|name> [选项]"
    );
    println!("  kitepost --help | --version");
    println!();
    println!("选项:");
    println!("  --workspace, --data-dir <dir>   工作区目录（本地 JSON 工作区）");
    println!("  --collection <id|name>          要运行的集合（UUID 或名称）");
    println!("  --folder <path>                 仅运行指定文件夹（如 Parent/Child）");
    println!("  --environment <id|name>         使用的环境（UUID 或名称）");
    println!("  --secret <NAME=VALUE>           运行时注入敏感值，可重复；不写入文件");
    println!("  --secret-file <path>            从文件读取 NAME=VALUE 行（# 注释）或 JSON 对象");
    println!("  --report <text|json>            报告格式（默认 text）");
    println!("  --report-file <path>            额外将报告写入文件");
    println!("  --insecure                      跳过 TLS 证书校验（覆盖工作区默认配置）");
    println!("  --no-follow-redirects           禁止自动跟随 HTTP 重定向（覆盖工作区默认配置）");
    println!("  --proxy <url>                   使用自定义代理（http/https/socks5/socks5h）");
    println!("  -h, --help                      显示帮助");
    println!("  -V, --version                   显示版本");
    println!();
    println!("退出码:");
    println!("  0  全部通过");
    println!("  1  存在断言失败");
    println!("  2  脚本异常或不兼容");
    println!("  3  请求发送失败或运行被取消");
    println!("  4  输入无效（参数/工作区/集合/环境/报告写入）");
    println!("  5  缺少必需变量或请求前置校验阻止发送");
    println!();
    println!(
        "运行时注入的 --secret 值与代理密码不会写入工作区文件；报告、终端输出与历史均经过脱敏。"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vec_args(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    #[test]
    fn parse_run_args_supports_transport_overrides() {
        let action = parse_args(&vec_args(&[
            "run",
            "--workspace",
            "/tmp/ws",
            "--collection",
            "Demo",
            "--environment",
            "Dev",
            "--insecure",
            "--no-follow-redirects",
            "--proxy",
            "http://127.0.0.1:8888",
        ]))
        .expect("parse args");
        let CliAction::Run(run) = action else {
            panic!("expected Run action");
        };
        assert!(run.insecure);
        assert!(run.no_follow_redirects);
        assert_eq!(run.proxy.as_deref(), Some("http://127.0.0.1:8888"));
    }

    #[test]
    fn parse_run_args_rejects_invalid_transport_flags() {
        assert!(parse_args(&vec_args(&[
            "run",
            "--workspace",
            "/tmp/ws",
            "--collection",
            "Demo",
            "--environment",
            "Dev",
            "--insecure=true",
        ]))
        .is_err());

        assert!(parse_args(&vec_args(&[
            "run",
            "--workspace",
            "/tmp/ws",
            "--collection",
            "Demo",
            "--environment",
            "Dev",
            "--no-follow-redirects=1",
        ]))
        .is_err());

        assert!(parse_args(&vec_args(&[
            "run",
            "--workspace",
            "/tmp/ws",
            "--collection",
            "Demo",
            "--environment",
            "Dev",
            "--proxy",
            "   ",
        ]))
        .is_err());
    }

    #[test]
    fn build_run_config_reads_workspace_settings_and_applies_cli_overrides() {
        let settings = Settings {
            active_environment_id: None,
            default_timeout_ms: Some(4500),
            follow_redirects: Some(true),
            max_redirects: Some(4),
            verify_tls: Some(true),
            proxy: Some(ProxyConfig {
                mode: ProxyMode::Direct,
                url: None,
                username: None,
                password: None,
                no_proxy: None,
            }),
            auto_send_cookies: Some(false),
            auto_store_cookies: Some(false),
            persist_cookies: Some(false),
        };

        let inherited = build_run_config(
            &settings,
            CookieJar::new(),
            BTreeMap::new(),
            false,
            false,
            None,
        );
        assert_eq!(inherited.timeout_ms, Some(4500));
        assert!(inherited.http_options.follow_redirects);
        assert_eq!(inherited.http_options.max_redirects, 4);
        assert!(inherited.http_options.verify_tls);
        assert_eq!(inherited.http_options.proxy.mode, ProxyMode::Direct);
        assert!(!inherited.http_options.auto_send_cookies);
        assert!(!inherited.http_options.auto_store_cookies);

        let overridden = build_run_config(
            &settings,
            CookieJar::new(),
            BTreeMap::new(),
            true,
            true,
            Some(ProxyConfig {
                mode: ProxyMode::Custom,
                url: Some("socks5://127.0.0.1:1080".to_string()),
                username: None,
                password: None,
                no_proxy: None,
            }),
        );
        assert!(!overridden.http_options.verify_tls);
        assert!(!overridden.http_options.follow_redirects);
        assert_eq!(overridden.http_options.proxy.mode, ProxyMode::Custom);
        assert_eq!(
            overridden.http_options.proxy.url.as_deref(),
            Some("socks5://127.0.0.1:1080")
        );
    }
}
