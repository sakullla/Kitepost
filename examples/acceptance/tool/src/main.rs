//! Tiny acceptance fixture helper built on the real `kitepost-core` crate.
//!
//! It is intentionally not part of the shipped product. `scripts/acceptance.mjs`
//! uses it to:
//!
//! * import the Postman Collection v2.1 / environment sample through the same
//!   importer the desktop app and tests use (`import`), then
//! * produce default (redacted) collection / environment / cURL exports from a
//!   seeded workspace (`export-defaults`) so the acceptance script can verify
//!   that secret plaintext never appears in default exports.
//!
//! Usage:
//!   kitepost-acceptance-tool import --workspace <dir> --collection <json>
//!       --environment <json> [--set KEY=VALUE]...
//!   kitepost-acceptance-tool export-defaults --workspace <dir>
//!       --collection <name> --environment <name> --request <name> --out-dir <dir>

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use kitepost_core::curl::export_curl;
use kitepost_core::import_postman::{
    export_collection_json, export_environment_json, import_collection_json,
    import_environment_json, ImportWarning,
};
use kitepost_core::model::Variable;
use kitepost_core::snippets::{generate_snippet_for_collection, SnippetOptions, SnippetTarget};
use kitepost_core::store::Workspace;
use serde_json::{json, Value};

const USAGE: &str = "usage:\n  kitepost-acceptance-tool import --workspace <dir> --collection <json> --environment <json> [--set KEY=VALUE]...\n  kitepost-acceptance-tool export-defaults --workspace <dir> --collection <name> --environment <name> --request <name> --out-dir <dir>";

struct Options {
    values: Vec<(String, String)>,
}

impl Options {
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut values = Vec::new();
        let mut index = 0usize;
        while index < args.len() {
            let arg = &args[index];
            let (name, inline) = match arg.split_once('=') {
                Some((name, value)) if name.starts_with("--") => {
                    (name.to_string(), Some(value.to_string()))
                }
                _ => (arg.clone(), None),
            };
            if !name.starts_with("--") {
                return Err(format!("unexpected argument: {arg}"));
            }
            let value = match inline {
                Some(value) => value,
                None => {
                    index += 1;
                    args.get(index)
                        .cloned()
                        .ok_or_else(|| format!("missing value for {name}"))?
                }
            };
            values.push((name, value));
            index += 1;
        }
        Ok(Self { values })
    }

    fn all(&self, name: &str) -> Vec<&str> {
        self.values
            .iter()
            .filter(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
            .collect()
    }

    fn required(&self, name: &str) -> Result<&str, String> {
        self.all(name)
            .into_iter()
            .last()
            .ok_or_else(|| format!("missing required option {name}"))
    }
}

fn warnings_to_json(warnings: &[ImportWarning]) -> Value {
    Value::Array(
        warnings
            .iter()
            .map(|warning| json!({ "path": warning.path, "reason": warning.reason }))
            .collect(),
    )
}

fn command_import(args: &[String]) -> Result<Value, String> {
    let options = Options::parse(args)?;
    let workspace_dir = PathBuf::from(options.required("--workspace")?);
    let collection_path = PathBuf::from(options.required("--collection")?);
    let environment_path = PathBuf::from(options.required("--environment")?);

    let collection_text = fs::read_to_string(&collection_path)
        .map_err(|error| format!("read {}: {error}", collection_path.display()))?;
    let environment_text = fs::read_to_string(&environment_path)
        .map_err(|error| format!("read {}: {error}", environment_path.display()))?;

    let imported_collection = import_collection_json(&collection_text)
        .map_err(|error| format!("import collection: {error}"))?;
    let mut imported_environment = import_environment_json(&environment_text)
        .map_err(|error| format!("import environment: {error}"))?;

    for assignment in options.all("--set") {
        let Some((key, value)) = assignment.split_once('=') else {
            return Err(format!("--set expects KEY=VALUE, got {assignment}"));
        };
        if let Some(variable) = imported_environment
            .environment
            .variables
            .iter_mut()
            .find(|variable| variable.key == key)
        {
            variable.value = value.to_string();
        } else {
            imported_environment
                .environment
                .variables
                .push(Variable::new(key, value));
        }
    }
    let mut workspace =
        Workspace::open(&workspace_dir).map_err(|error| format!("open workspace: {error}"))?;
    workspace
        .save_collection(imported_collection.collection.clone())
        .map_err(|error| format!("save collection: {error}"))?;
    workspace
        .save_environment(imported_environment.environment.clone())
        .map_err(|error| format!("save environment: {error}"))?;

    let warnings = json!({
        "collection": warnings_to_json(&imported_collection.warnings),
        "environment": warnings_to_json(&imported_environment.warnings),
    });

    Ok(json!({
        "collection_id": imported_collection.collection.id.to_string(),
        "collection_name": imported_collection.collection.name,
        "environment_id": imported_environment.environment.id.to_string(),
        "environment_name": imported_environment.environment.name,
        "warnings": warnings,
    }))
}

fn command_export_defaults(args: &[String]) -> Result<Value, String> {
    let options = Options::parse(args)?;
    let workspace_dir = PathBuf::from(options.required("--workspace")?);
    let collection_name = options.required("--collection")?;
    let environment_name = options.required("--environment")?;
    let request_name = options.required("--request")?;
    let out_dir = PathBuf::from(options.required("--out-dir")?);

    let workspace =
        Workspace::open(&workspace_dir).map_err(|error| format!("open workspace: {error}"))?;
    let collection = workspace
        .resolve_collection(collection_name)
        .map_err(|error| format!("resolve collection: {error}"))?;
    let environment = workspace
        .resolve_environment(environment_name)
        .map_err(|error| format!("resolve environment: {error}"))?;
    let flat = collection
        .flatten_requests()
        .into_iter()
        .find(|flat| flat.request.name == request_name)
        .ok_or_else(|| format!("request not found in collection: {request_name}"))?;

    let collection_json = export_collection_json(collection)
        .map_err(|error| format!("export collection: {error}"))?;
    let environment_json = export_environment_json(environment)
        .map_err(|error| format!("export environment: {error}"))?;
    let curl_text = export_curl(flat.request);
    let redactor = workspace.redactor();

    fs::create_dir_all(&out_dir)
        .map_err(|error| format!("create {}: {error}", out_dir.display()))?;
    let collection_file = out_dir.join("collection.default.json");
    let environment_file = out_dir.join("environment.default.json");
    let curl_file = out_dir.join("request.default.curl");
    write_file(&collection_file, &collection_json)?;
    write_file(&environment_file, &environment_json)?;
    write_file(&curl_file, &curl_text)?;

    let mut snippet_paths = serde_json::Map::new();
    for target in SnippetTarget::ALL {
        let snippet_text = generate_snippet_for_collection(
            collection,
            &flat.folders,
            flat.request,
            &redactor,
            target,
            SnippetOptions::default(),
        );
        let snippet_file = out_dir.join(format!("request.default.{}.txt", target.as_str()));
        write_file(&snippet_file, &snippet_text)?;
        snippet_paths.insert(
            target.as_str().to_string(),
            Value::String(snippet_file.display().to_string()),
        );
    }

    Ok(json!({
        "collection_path": collection_file.display().to_string(),
        "environment_path": environment_file.display().to_string(),
        "curl_path": curl_file.display().to_string(),
        "snippet_paths": snippet_paths,
        "request_path": flat.path,
    }))
}

fn write_file(path: &Path, content: &str) -> Result<(), String> {
    fs::write(path, content).map_err(|error| format!("write {}: {error}", path.display()))
}

fn run() -> Result<Value, String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(command) = args.first().map(String::as_str) else {
        return Err(USAGE.to_string());
    };
    match command {
        "import" => command_import(&args[1..]),
        "export-defaults" => command_export_defaults(&args[1..]),
        "--help" | "-h" | "help" => Err(USAGE.to_string()),
        other => Err(format!("unknown command: {other}\n{USAGE}")),
    }
}

fn main() {
    match run() {
        Ok(value) => {
            println!(
                "{}",
                serde_json::to_string(&value).unwrap_or_else(|_| "{}".to_string())
            );
        }
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(1);
        }
    }
}
