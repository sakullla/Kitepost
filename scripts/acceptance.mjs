#!/usr/bin/env node
// End-to-end acceptance script for Kitepost.
//
// It builds the real `kitepost` CLI and a tiny fixture helper that links the
// real `kitepost-core` importer/exporter, starts the loopback-only test server
// from `examples/acceptance/server.mjs`, imports the sample Postman collection
// and environment into temporary workspaces, runs the CLI and verifies:
//
//   1. all pass: 2 requests / 2 assertions passed, exit code 0;
//   2. wrong expected ID: only the ID assertion fails, exit code non-zero;
//   3. unsupported login pre-request call: login request never reaches the
//      server, report contains stage + call name, exit code non-zero;
//   4. secret variable: runtime `--secret` injection reaches the server, while
//      history / terminal logs / report / default cURL & 6-language snippet
//      exports / default collection & environment exports contain no secret
//      plaintext;
//   5. HTTP redirects: default follow-redirects reaches final 200 endpoint,
//      while `--no-follow-redirects` returns 302 with Location header;
//   6. Cookie jar & redaction: `Set-Cookie` from login is automatically sent
//      to subsequent requests in batch run, per-request `auto_send_cookies`
//      override disables it, default memory-only policy does not write
//      `cookies.json`, and cookie plaintext never leaks to history/logs/report;
//   7. Binary request body & proxy password redaction: non-UTF-8 binary file
//      uploads echo exact bytes and Content-Type; custom proxy password never
//      leaks in error output, report, or history on transport failure.
//
// Only Node.js standard library modules are used. No external network access
// happens: the test server binds to 127.0.0.1.

import { spawn, spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs/promises";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "..");
const ACCEPTANCE_DIR = path.join(REPO_ROOT, "examples", "acceptance");
const SERVER_SCRIPT = path.join(ACCEPTANCE_DIR, "server.mjs");
const HELPER_MANIFEST = path.join(ACCEPTANCE_DIR, "tool", "Cargo.toml");

const MAIN_COLLECTION = "Kitepost Acceptance";
const MAIN_ENVIRONMENT = "Kitepost Acceptance";
const SECRET_COLLECTION = "Kitepost Acceptance Secret";
const SECRET_ENVIRONMENT = "Kitepost Acceptance Secret";

const COLLECTION_SECRET = "COLL_SECRET_PLAINTEXT_a1b2c3";
const ENV_SECRET = "ENV_SECRET_PLAINTEXT_d4e5f6";
const RUNTIME_SECRET = "RUNTIME_SECRET_7f8e9d";
const SESSION_COOKIE_SECRET = "SESSION_COOKIE_SECRET_9c8b7a";
const PROXY_PASSWORD_SECRET = "PROXY_SECRET_PASS_p9q8r7";
const REDACTED = "***REDACTED***";

let passedCases = 0;
const tempDirs = [];
let serverChild = null;

function log(message) {
  process.stdout.write(`${message}\n`);
}

function assert(condition, message) {
  if (!condition) {
    throw new Error(`Assertion failed: ${message}`);
  }
}

function assertEqual(actual, expected, message) {
  if (actual !== expected) {
    throw new Error(`Assertion failed: ${message}\n  expected: ${JSON.stringify(expected)}\n  actual:   ${JSON.stringify(actual)}`);
  }
}

function parseJson(text, label) {
  try {
    return JSON.parse(text);
  } catch (error) {
    throw new Error(`${label} is not valid JSON: ${error.message}\n${text}`);
  }
}

function cargoBuild(args, label) {
  const result = spawnSync(
    "cargo",
    ["build", ...args, "--message-format=json"],
    {
      cwd: REPO_ROOT,
      encoding: "utf8",
      maxBuffer: 128 * 1024 * 1024,
      env: { ...process.env, CARGO_TERM_COLOR: "never" },
    },
  );
  if (result.error) {
    throw new Error(`failed to run cargo build (${label}): ${result.error.message}`);
  }
  if (result.status !== 0) {
    throw new Error(`cargo build failed (${label}), exit ${result.status}:\n${result.stderr}\n${result.stdout}`);
  }
  let executable = null;
  for (const line of result.stdout.split(/\r?\n/)) {
    if (!line.startsWith("{")) continue;
    let message;
    try {
      message = JSON.parse(line);
    } catch {
      continue;
    }
    if (
      message.reason === "compiler-artifact" &&
      message.executable &&
      Array.isArray(message.target?.kind) &&
      message.target.kind.includes("bin")
    ) {
      executable = message.executable;
    }
  }
  if (!executable) {
    throw new Error(`cargo build did not report a binary artifact for ${label}`);
  }
  return executable;
}

function runProcess(executable, args, options = {}) {
  const result = spawnSync(executable, args, {
    cwd: options.cwd ?? REPO_ROOT,
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
    timeout: options.timeout ?? 120_000,
    env: { ...process.env, ...(options.env ?? {}) },
  });
  if (result.error) {
    throw new Error(`failed to run ${executable}: ${result.error.message}`);
  }
  return {
    status: result.status,
    stdout: result.stdout ?? "",
    stderr: result.stderr ?? "",
  };
}

function startTestServer(expectedSecret, expectedCookie) {
  return new Promise((resolve, reject) => {
    const child = spawn(
      process.execPath,
      [
        SERVER_SCRIPT,
        "--host",
        "127.0.0.1",
        "--port",
        "0",
        "--expected-secret",
        expectedSecret,
        "--expected-cookie",
        expectedCookie,
      ],
      { cwd: REPO_ROOT, stdio: ["ignore", "pipe", "pipe"] },
    );
    serverChild = child;
    let stdoutBuffer = "";
    let stderrBuffer = "";
    const timer = setTimeout(() => {
      reject(new Error(`timed out waiting for acceptance server\nstdout: ${stdoutBuffer}\nstderr: ${stderrBuffer}`));
    }, 15_000);
    const finish = (error, value) => {
      clearTimeout(timer);
      if (error) reject(error);
      else resolve(value);
    };
    child.once("error", (error) => finish(error));
    child.once("exit", (code) => {
      if (!stdoutBuffer.includes("KITEPOST_ACCEPTANCE_SERVER_READY")) {
        finish(new Error(`acceptance server exited early with code ${code}:\n${stderrBuffer}`));
      }
    });
    child.stderr.on("data", (chunk) => {
      stderrBuffer += chunk.toString("utf8");
    });
    child.stdout.on("data", (chunk) => {
      stdoutBuffer += chunk.toString("utf8");
      const lines = stdoutBuffer.split(/\r?\n/);
      for (const line of lines) {
        if (!line.startsWith("KITEPOST_ACCEPTANCE_SERVER_READY ")) continue;
        try {
          const info = JSON.parse(line.slice("KITEPOST_ACCEPTANCE_SERVER_READY ".length));
          finish(null, { child, ...info });
          return;
        } catch (error) {
          finish(new Error(`invalid server ready line: ${line}\n${error.message}`));
          return;
        }
      }
    });
  });
}

async function stopTestServer() {
  const child = serverChild;
  if (!child || child.exitCode !== null) {
    serverChild = null;
    return;
  }
  await new Promise((resolve) => {
    const done = () => resolve();
    const timer = setTimeout(() => {
      try {
        child.kill();
      } catch {
        // ignore
      }
      resolve();
    }, 3000);
    child.once("exit", () => {
      clearTimeout(timer);
      done();
    });
    try {
      const req = http.request(
        { host: "127.0.0.1", port: server.port, path: "/__shutdown", method: "POST" },
        (res) => {
          res.resume();
          res.on("end", () => {});
        },
      );
      req.on("error", () => {
        try {
          child.kill();
        } catch {
          // ignore
        }
      });
      req.end();
    } catch {
      try {
        child.kill();
      } catch {
        // ignore
      }
    }
  });
  serverChild = null;
}

let server = null;

function httpRequest(method, pathname, body) {
  return new Promise((resolve, reject) => {
    const payload = body === undefined ? undefined : Buffer.from(JSON.stringify(body), "utf8");
    const req = http.request(
      {
        host: "127.0.0.1",
        port: server.port,
        path: pathname,
        method,
        headers: payload
          ? { "Content-Type": "application/json", "Content-Length": payload.length }
          : undefined,
      },
      (res) => {
        const chunks = [];
        res.on("data", (chunk) => chunks.push(chunk));
        res.on("end", () => {
          const text = Buffer.concat(chunks).toString("utf8");
          let json;
          try {
            json = text ? JSON.parse(text) : undefined;
          } catch {
            json = undefined;
          }
          resolve({ status: res.statusCode ?? 0, text, json });
        });
      },
    );
    req.on("error", reject);
    if (payload) req.write(payload);
    req.end();
  });
}

async function resetServerRequests() {
  const response = await httpRequest("POST", "/__requests/reset", {});
  assertEqual(response.status, 200, "reset server requests");
}

async function serverRequests() {
  const response = await httpRequest("GET", "/__requests");
  assertEqual(response.status, 200, "read server requests");
  return response.json.requests;
}

function findHeaderFromPairs(pairs, name) {
  const wanted = name.toLowerCase();
  const found = (pairs ?? []).find(([key]) => String(key).toLowerCase() === wanted);
  return found ? found[1] : undefined;
}

async function makeTempDir(label) {
  const root = path.join(os.tmpdir(), `kitepost-acceptance-${process.pid}-${Date.now()}-${label}`);
  await fs.mkdir(root, { recursive: true });
  tempDirs.push(root);
  return root;
}

function runHelper(helperExe, args) {
  const result = runProcess(helperExe, args, { timeout: 60_000 });
  if (result.status !== 0) {
    throw new Error(`acceptance helper ${args.join(" ")} failed (exit ${result.status}):\n${result.stderr}\n${result.stdout}`);
  }
  return parseJson(result.stdout, `helper output for ${args[0]}`);
}

async function seedCustomWorkspace(label, { collection, environment, settings = {} }) {
  const workspace = await makeTempDir(label);
  const collectionsDir = path.join(workspace, "collections");
  const environmentsDir = path.join(workspace, "environments");
  await fs.mkdir(collectionsDir, { recursive: true });
  await fs.mkdir(environmentsDir, { recursive: true });
  await fs.writeFile(
    path.join(collectionsDir, `${collection.id}.json`),
    `${JSON.stringify(collection, null, 2)}\n`,
    "utf8",
  );
  await fs.writeFile(
    path.join(environmentsDir, `${environment.id}.json`),
    `${JSON.stringify(environment, null, 2)}\n`,
    "utf8",
  );
  await fs.writeFile(
    path.join(workspace, "settings.json"),
    `${JSON.stringify(settings, null, 2)}\n`,
    "utf8",
  );
  return { workspace };
}

function makeEnv(name, baseUrl) {
  return {
    id: crypto.randomUUID(),
    name,
    variables: [{ key: "baseUrl", value: baseUrl, enabled: true, secret: false }],
  };
}

function makeRequest(overrides) {
  return {
    type: "request",
    id: crypto.randomUUID(),
    name: "Request",
    method: "GET",
    url: "{{baseUrl}}/health",
    query: [],
    headers: [],
    body: { type: "none" },
    auth: { type: "inherit" },
    scripts: { events: [] },
    ...overrides,
  };
}

function makeCollection(name, items) {
  return {
    id: crypto.randomUUID(),
    name,
    variables: [],
    auth: { type: "none" },
    scripts: { events: [] },
    items,
  };
}

async function pathExists(targetPath) {
  try {
    await fs.access(targetPath);
    return true;
  } catch {
    return false;
  }
}

async function seedWorkspace(helperExe, label, collectionFile, environmentFile) {
  const workspace = await makeTempDir(label);
  const seeded = runHelper(helperExe, [
    "import",
    "--workspace", workspace,
    "--collection", path.join(ACCEPTANCE_DIR, collectionFile),
    "--environment", path.join(ACCEPTANCE_DIR, environmentFile),
    "--set", `baseUrl=${server.url}`,
  ]);
  return { workspace, seeded };
}

function assertNoWarnings(seeded, label) {
  assertEqual(seeded.warnings.collection.length, 0, `${label}: sample collection imports without warnings`);
  assertEqual(seeded.warnings.environment.length, 0, `${label}: sample environment imports without warnings`);
}

async function patchCollection(workspace, collectionId, mutate) {
  const file = path.join(workspace, "collections", `${collectionId}.json`);
  const text = await fs.readFile(file, "utf8");
  const collection = JSON.parse(text);
  mutate(collection);
  await fs.writeFile(file, `${JSON.stringify(collection, null, 2)}\n`, "utf8");
}

function findRequestItem(collection, name) {
  const walk = (items) => {
    for (const item of items ?? []) {
      if (item.type === "request" && item.name === name) return item;
      if (item.type === "folder") {
        const found = walk(item.items);
        if (found) return found;
      }
    }
    return null;
  };
  return walk(collection.items);
}

function findScriptEvent(requestItem, stage) {
  const event = (requestItem.scripts?.events ?? []).find((entry) => entry.stage === stage);
  assert(event, `${requestItem.name}: script event ${stage} exists`);
  return event;
}

async function scanDirFor(dir, needle) {
  const hits = [];
  async function walk(current) {
    let entries;
    try {
      entries = await fs.readdir(current, { withFileTypes: true });
    } catch {
      return;
    }
    for (const entry of entries) {
      const full = path.join(current, entry.name);
      if (entry.isDirectory()) {
        await walk(full);
      } else if (entry.isFile()) {
        try {
          const text = await fs.readFile(full, "utf8");
          if (text.includes(needle)) hits.push(full);
        } catch {
          // ignore unreadable/binary files
        }
      }
    }
  }
  await walk(dir);
  return hits;
}

function assertNoPlaintext(text, secrets, label) {
  for (const secret of secrets) {
    assert(!text.includes(secret), `${label} must not contain plaintext secret ${secret}`);
  }
}

function cliRunArgs(workspace, collection, environment, extra = []) {
  return [
    "run",
    "--workspace", workspace,
    "--collection", collection,
    "--environment", environment,
    ...extra,
  ];
}

async function caseAllPass(cliExe) {
  const { workspace, seeded } = await seedWorkspace(
    helperExeGlobal,
    "pass",
    "collection.json",
    "environment.json",
  );
  assertNoWarnings(seeded, "all-pass");
  assertEqual(seeded.collection_name, MAIN_COLLECTION, "imported collection name");
  assertEqual(seeded.environment_name, MAIN_ENVIRONMENT, "imported environment name");

  await resetServerRequests();
  const reportFile = path.join(workspace, "reports", "pass.json");
  const result = runProcess(cliExe, cliRunArgs(workspace, MAIN_COLLECTION, MAIN_ENVIRONMENT, [
    "--report", "json",
    "--report-file", reportFile,
  ]));
  assert(result.stdout.length > 0, "CLI JSON report is not empty");
  const report = parseJson(result.stdout, "pass JSON report");
  assertEqual(result.status, 0, `all-pass CLI exit code (stderr: ${result.stderr})`);
  assertEqual(report.exit_code, 0, "report.exit_code");
  assertEqual(report.exit_reason, "全部通过", "report.exit_reason");
  assertEqual(report.summary.total, 2, "summary.total");
  assertEqual(report.summary.passed, 2, "summary.passed");
  assertEqual(report.summary.failed, 0, "summary.failed");
  assertEqual(report.summary.requests_sent, 2, "summary.requests_sent");
  assertEqual(report.summary.assertions_total, 2, "summary.assertions_total");
  assertEqual(report.summary.assertions_passed, 2, "summary.assertions_passed");
  assertEqual(report.summary.assertions_failed, 0, "summary.assertions_failed");
  assertEqual(report.summary.script_failures, 0, "summary.script_failures");
  assertEqual(report.requests.length, 2, "report.requests length");
  assertEqual(report.requests[0].path, `${MAIN_COLLECTION} / Login`, "Login path");
  assertEqual(report.requests[0].status, "passed", "Login status");
  assertEqual(report.requests[0].http_status, 200, "Login HTTP status");
  assertEqual(report.requests[1].path, `${MAIN_COLLECTION} / Me`, "Me path");
  assertEqual(report.requests[1].status, "passed", "Me status");
  assertEqual(report.requests[1].http_status, 200, "Me HTTP status");
  const assertions = report.requests[1].assertions;
  assertEqual(assertions.length, 2, "Me assertions length");
  assertEqual(assertions[0].name, "status 200", "first assertion name");
  assertEqual(assertions[0].passed, true, "first assertion passed");
  assertEqual(assertions[1].name, "id matches expected", "second assertion name");
  assertEqual(assertions[1].passed, true, "second assertion passed");

  const reportOnDisk = await fs.readFile(reportFile, "utf8");
  assertEqual(reportOnDisk, result.stdout, "report file equals stdout");

  const recorded = await serverRequests();
  assertEqual(recorded.length, 2, "server received exactly two requests");
  assertEqual(recorded[0].method, "POST", "login method");
  assertEqual(recorded[0].path, "/login", "login path");
  assertEqual(findHeaderFromPairs(recorded[0].headers, "x-client"), "web", "login X-Client header");
  assertEqual(recorded[0].body, '{"user":"demo"}', "login body");
  assertEqual(findHeaderFromPairs(recorded[0].headers, "authorization"), undefined, "login must not send inherited auth");
  assertEqual(recorded[1].method, "GET", "me method");
  assertEqual(recorded[1].path, "/me", "me path");
  assertEqual(findHeaderFromPairs(recorded[1].headers, "authorization"), "Bearer demo-token", "me Authorization header");

  const textResult = runProcess(cliExe, cliRunArgs(workspace, MAIN_COLLECTION, MAIN_ENVIRONMENT, [
    "--report", "text",
  ]));
  assertEqual(textResult.status, 0, "all-pass text report exit code");
  assert(textResult.stdout.includes("请求: 共 2（通过 2，失败 0，取消 0，未执行 0；已发送 2）"), "text report request summary");
  assert(textResult.stdout.includes("断言: 共 2（通过 2，失败 0）"), "text report assertion summary");
  assert(textResult.stdout.includes("退出码: 0（全部通过）"), "text report exit code line");

  passedCases += 1;
  log("[PASS] all-pass: 2 requests / 2 assertions passed, exit 0");
}

async function caseWrongExpectedId(cliExe) {
  const { workspace, seeded } = await seedWorkspace(
    helperExeGlobal,
    "wrong-id",
    "collection.json",
    "environment.json",
  );
  assertNoWarnings(seeded, "wrong-id");
  await patchCollection(workspace, seeded.collection_id, (collection) => {
    const me = findRequestItem(collection, "Me");
    assert(me, "Me request exists in workspace collection");
    const event = findScriptEvent(me, "post_response");
    const updated = event.code.replace("to.eql(7)", "to.eql(8)");
    assert(updated !== event.code, "expected ID assertion was patched to 8");
    event.code = updated;
  });

  await resetServerRequests();
  const result = runProcess(cliExe, cliRunArgs(workspace, MAIN_COLLECTION, MAIN_ENVIRONMENT, [
    "--report", "json",
  ]));
  assertEqual(result.status, 1, `wrong-id CLI exit code (stderr: ${result.stderr})`);
  const report = parseJson(result.stdout, "wrong-id JSON report");
  assertEqual(report.exit_code, 1, "report.exit_code");
  assertEqual(report.exit_reason, "断言失败", "report.exit_reason");
  assertEqual(report.summary.total, 2, "summary.total");
  assertEqual(report.summary.passed, 1, "summary.passed");
  assertEqual(report.summary.failed, 1, "summary.failed");
  assertEqual(report.summary.assertions_total, 2, "summary.assertions_total");
  assertEqual(report.summary.assertions_passed, 1, "summary.assertions_passed");
  assertEqual(report.summary.assertions_failed, 1, "summary.assertions_failed");
  assertEqual(report.requests[0].status, "passed", "Login status");
  assertEqual(report.requests[1].status, "failed", "Me status");
  const assertions = report.requests[1].assertions;
  assertEqual(assertions.length, 2, "Me assertions length");
  assertEqual(assertions[0].name, "status 200", "first assertion name");
  assertEqual(assertions[0].passed, true, "status 200 still passes");
  assertEqual(assertions[1].name, "id matches expected", "second assertion name");
  assertEqual(assertions[1].passed, false, "id assertion fails");
  assertEqual(assertions[1].expected, 8, "id assertion expected value");
  assertEqual(assertions[1].actual, 7, "id assertion actual value");
  const failedAssertions = assertions.filter((entry) => !entry.passed);
  assertEqual(failedAssertions.length, 1, "exactly one assertion fails");
  assertEqual(failedAssertions[0].name, "id matches expected", "the only failed assertion is the ID assertion");
  assertEqual((await serverRequests()).length, 2, "wrong-id run still sent two requests");

  passedCases += 1;
  log("[PASS] wrong expected ID: only the ID assertion fails, exit 1");
}

async function caseUnsupportedPreScript(cliExe) {
  const { workspace, seeded } = await seedWorkspace(
    helperExeGlobal,
    "unsupported",
    "collection.json",
    "environment.json",
  );
  assertNoWarnings(seeded, "unsupported");
  await patchCollection(workspace, seeded.collection_id, (collection) => {
    const login = findRequestItem(collection, "Login");
    assert(login, "Login request exists in workspace collection");
    const event = findScriptEvent(login, "pre_request");
    event.code = "pm.unsupportedExample();";
  });

  await resetServerRequests();
  const result = runProcess(cliExe, cliRunArgs(workspace, MAIN_COLLECTION, MAIN_ENVIRONMENT, [
    "--report", "json",
  ]));
  assertEqual(result.status, 2, `unsupported script CLI exit code (stderr: ${result.stderr})`);
  const report = parseJson(result.stdout, "unsupported JSON report");
  assertEqual(report.exit_code, 2, "report.exit_code");
  assertEqual(report.exit_reason, "脚本异常或不兼容", "report.exit_reason");
  assertEqual(report.summary.requests_sent, 0, "no request was sent");
  assertEqual(report.requests[0].path, `${MAIN_COLLECTION} / Login`, "failed request path");
  assertEqual(report.requests[0].status, "failed", "Login status");
  assertEqual(report.requests[0].request_sent, false, "Login was not sent");
  const errors = report.requests[0].script_errors;
  assertEqual(errors.length, 1, "one script error");
  assertEqual(errors[0].kind, "unsupported", "script error kind");
  assertEqual(errors[0].stage, "pre-request", "script error stage");
  assertEqual(errors[0].call, "pm.unsupportedExample", "script error call");
  assert(result.stdout.includes("pre-request"), "output contains stage");
  assert(result.stdout.includes("pm.unsupportedExample"), "output contains call name");

  const recorded = await serverRequests();
  assert(
    recorded.every((entry) => entry.path !== "/login"),
    `server must not receive /login, got ${JSON.stringify(recorded.map((entry) => entry.path))}`,
  );
  assertEqual(recorded.length, 0, "server received no requests at all");

  passedCases += 1;
  log("[PASS] unsupported pre-request call: login not sent, stage/call reported, exit 2");
}

async function caseSecrets(cliExe, helperExe) {
  const { workspace, seeded } = await seedWorkspace(
    helperExe,
    "secret",
    "secret-collection.json",
    "secret-environment.json",
  );
  assertNoWarnings(seeded, "secret");
  assertEqual(seeded.collection_name, SECRET_COLLECTION, "secret collection name");
  assertEqual(seeded.environment_name, SECRET_ENVIRONMENT, "secret environment name");

  const exportDir = path.join(workspace, "exports");
  const exported = runHelper(helperExe, [
    "export-defaults",
    "--workspace", workspace,
    "--collection", SECRET_COLLECTION,
    "--environment", SECRET_ENVIRONMENT,
    "--request", "Secure",
    "--out-dir", exportDir,
  ]);
  const exportFiles = [exported.collection_path, exported.environment_path, exported.curl_path];
  for (const file of exportFiles) {
    const text = await fs.readFile(file, "utf8");
    assertNoPlaintext(
      text,
      [COLLECTION_SECRET, ENV_SECRET, RUNTIME_SECRET],
      `default export ${path.basename(file)}`,
    );
    if (file === exported.collection_path) {
      assert(text.includes("{{apiKey}}"), "default collection export keeps {{apiKey}} reference");
      assert(text.includes('"secret"'), "default collection export keeps secret marker");
    }
    if (file === exported.environment_path) {
      assert(text.includes("apiKey"), "default environment export keeps apiKey key");
    }
    if (file === exported.curl_path) {
      assert(text.includes("{{apiKey}}"), "default cURL export keeps {{apiKey}} reference");
      assert(text.includes("X-Api-Key"), "default cURL export keeps X-Api-Key header");
    }
  }

  const snippetEntries = Object.entries(exported.snippet_paths ?? {});
  assertEqual(snippetEntries.length, 6, "default export generates all 6 language snippets");
  for (const [lang, snippetPath] of snippetEntries) {
    const text = await fs.readFile(snippetPath, "utf8");
    assert(text.trim().length > 0, `default ${lang} snippet is not empty`);
    assertNoPlaintext(
      text,
      [COLLECTION_SECRET, ENV_SECRET, RUNTIME_SECRET],
      `default ${lang} snippet`,
    );
    assert(text.includes("{{apiKey}}"), `default ${lang} snippet keeps {{apiKey}} reference`);
    assert(text.includes("X-Api-Key"), `default ${lang} snippet keeps X-Api-Key header`);
  }

  await resetServerRequests();
  const reportFile = path.join(workspace, "reports", "secret.json");
  const result = runProcess(cliExe, cliRunArgs(workspace, SECRET_COLLECTION, SECRET_ENVIRONMENT, [
    "--secret", `apiKey=${RUNTIME_SECRET}`,
    "--report", "json",
    "--report-file", reportFile,
  ]));
  assertEqual(result.status, 1, `secret scenario exit code is 1 due to intentional mismatch assertion (stderr: ${result.stderr})`);
  const report = parseJson(result.stdout, "secret JSON report");
  assertEqual(report.exit_code, 1, "secret report exit_code");
  assertEqual(report.summary.requests_sent, 1, "secret request was sent once");
  assertEqual(report.requests[0].http_status, 200, "secret request HTTP 200");
  const assertions = report.requests[0].assertions;
  assertEqual(assertions.length, 2, "secret assertions length");
  assertEqual(assertions[0].name, "status 200", "secret status assertion name");
  assertEqual(assertions[0].passed, true, "secret status assertion passed");
  assertEqual(assertions[1].passed, false, "intentional mismatch assertion fails");
  assertEqual(assertions[1].actual, REDACTED, "failed assertion actual secret is redacted");

  const recorded = await serverRequests();
  assertEqual(recorded.length, 1, "server received one secret request");
  assertEqual(recorded[0].path, "/secure", "secret request path");
  const sentKey = findHeaderFromPairs(recorded[0].headers, "x-api-key");
  assertEqual(sentKey, RUNTIME_SECRET, "runtime --secret value reached the server");
  assert(sentKey !== ENV_SECRET && sentKey !== COLLECTION_SECRET, "persisted secret values were overridden at runtime");

  const reportText = await fs.readFile(reportFile, "utf8");
  const historyDir = path.join(workspace, "history");
  const historyFiles = await fs.readdir(historyDir);
  assert(historyFiles.length >= 1, "history snapshot was written");
  assertEqual(result.stdout, reportText, "secret report file equals stdout");
  for (const [label, text] of [
    ["stdout", result.stdout],
    ["stderr", result.stderr],
    ["report file", reportText],
  ]) {
    assertNoPlaintext(text, [COLLECTION_SECRET, ENV_SECRET, RUNTIME_SECRET], label);
  }
  assert(result.stdout.includes(REDACTED), "secret report contains redaction placeholder");
  for (const secret of [COLLECTION_SECRET, ENV_SECRET, RUNTIME_SECRET]) {
    const hits = await scanDirFor(historyDir, secret);
    assertEqual(hits.length, 0, `history must not contain plaintext secret ${secret}`);
  }

  passedCases += 1;
  log("[PASS] secret redaction: runtime injection works; history/logs/report/default cURL & 6 snippets/collection export clean");
}

async function caseRedirects(cliExe) {
  const env = makeEnv("Redirect Env", server.url);
  const followCollection = makeCollection("Redirect Follow", [
    makeRequest({
      name: "FollowRedirect",
      method: "GET",
      url: "{{baseUrl}}/redirect/1",
      scripts: {
        events: [
          {
            stage: "post_response",
            code: [
              'pm.test("status 200 after redirect", function () {',
              "  pm.expect(pm.response.code).to.eql(200);",
              "});",
              'pm.test("reached final payload", function () {',
              '  pm.expect(pm.response.json().reached).to.eql("final");',
              "});",
            ].join("\n"),
          },
        ],
      },
    }),
  ]);
  const { workspace: wsFollow } = await seedCustomWorkspace("redirect-follow", {
    collection: followCollection,
    environment: env,
  });

  await resetServerRequests();
  const followRes = runProcess(
    cliExe,
    cliRunArgs(wsFollow, followCollection.name, env.name, ["--report", "json"]),
  );
  assertEqual(followRes.status, 0, `follow-redirects CLI exit code (stderr: ${followRes.stderr})`);
  const followReport = parseJson(followRes.stdout, "follow-redirects JSON report");
  assertEqual(followReport.exit_code, 0, "follow-redirects report.exit_code");
  assertEqual(followReport.requests[0].http_status, 200, "follow-redirects final status");
  assertEqual(followReport.summary.assertions_passed, 2, "follow-redirects assertions passed");
  const followRecorded = await serverRequests();
  assertEqual(followRecorded.length, 2, "follow-redirects hits both /redirect/1 and /redirect/final");
  assertEqual(followRecorded[0].path, "/redirect/1", "first redirect hop");
  assertEqual(followRecorded[1].path, "/redirect/final", "final redirect target");

  const noFollowCollection = makeCollection("Redirect NoFollow", [
    makeRequest({
      name: "StopAtRedirect",
      method: "GET",
      url: "{{baseUrl}}/redirect/1",
      scripts: {
        events: [
          {
            stage: "post_response",
            code: [
              'pm.test("status 302 without redirect", function () {',
              "  pm.expect(pm.response.code).to.eql(302);",
              "});",
              'pm.test("location header present", function () {',
              '  pm.expect(pm.response.headers.get("location")).to.eql("/redirect/final");',
              "});",
            ].join("\n"),
          },
        ],
      },
    }),
  ]);
  const { workspace: wsNoFollow } = await seedCustomWorkspace("redirect-nofollow", {
    collection: noFollowCollection,
    environment: env,
  });

  await resetServerRequests();
  const noFollowRes = runProcess(
    cliExe,
    cliRunArgs(wsNoFollow, noFollowCollection.name, env.name, [
      "--no-follow-redirects",
      "--report",
      "json",
    ]),
  );
  assertEqual(noFollowRes.status, 0, `no-follow-redirects CLI exit code (stderr: ${noFollowRes.stderr})`);
  const noFollowReport = parseJson(noFollowRes.stdout, "no-follow-redirects JSON report");
  assertEqual(noFollowReport.exit_code, 0, "no-follow-redirects report.exit_code");
  assertEqual(noFollowReport.requests[0].http_status, 302, "no-follow-redirects HTTP 302");
  assertEqual(noFollowReport.summary.assertions_passed, 2, "no-follow-redirects assertions passed");
  const noFollowRecorded = await serverRequests();
  assertEqual(noFollowRecorded.length, 1, "no-follow-redirects only hits /redirect/1");
  assertEqual(noFollowRecorded[0].path, "/redirect/1", "no-follow-redirects path");

  passedCases += 1;
  log("[PASS] redirects: default follow reaches 200 final; --no-follow-redirects returns 302 + Location");
}

async function caseCookiesAndRedaction(cliExe) {
  const env = makeEnv("Cookie Env", server.url);
  const collection = makeCollection("Cookie Flow", [
    makeRequest({
      name: "CookieLogin",
      method: "POST",
      url: "{{baseUrl}}/cookie/login",
      scripts: {
        events: [
          {
            stage: "post_response",
            code: [
              'pm.test("cookie login 200", function () {',
              "  pm.expect(pm.response.code).to.eql(200);",
              "});",
            ].join("\n"),
          },
        ],
      },
    }),
    makeRequest({
      name: "CookieWhoami",
      method: "GET",
      url: "{{baseUrl}}/cookie/whoami",
      scripts: {
        events: [
          {
            stage: "post_response",
            code: [
              'pm.test("cookie whoami 200", function () {',
              "  pm.expect(pm.response.code).to.eql(200);",
              "});",
              'pm.test("authenticated via cookie", function () {',
              "  pm.expect(pm.response.json().authenticated).to.eql(true);",
              "});",
            ].join("\n"),
          },
        ],
      },
    }),
  ]);
  const { workspace } = await seedCustomWorkspace("cookie-flow", {
    collection,
    environment: env,
  });

  await resetServerRequests();
  const reportFile = path.join(workspace, "reports", "cookie.json");
  const result = runProcess(
    cliExe,
    cliRunArgs(workspace, collection.name, env.name, [
      "--report",
      "json",
      "--report-file",
      reportFile,
    ]),
  );
  assertEqual(result.status, 0, `cookie flow CLI exit code (stderr: ${result.stderr})`);
  const report = parseJson(result.stdout, "cookie flow JSON report");
  assertEqual(report.exit_code, 0, "cookie flow report.exit_code");
  assertEqual(report.summary.passed, 2, "cookie flow both requests passed");
  assertEqual(report.summary.assertions_passed, 3, "cookie flow all assertions passed");

  const recorded = await serverRequests();
  assertEqual(recorded.length, 2, "cookie flow sent 2 requests");
  assertEqual(recorded[0].path, "/cookie/login", "first request is cookie login");
  assertEqual(recorded[1].path, "/cookie/whoami", "second request is cookie whoami");
  const sentCookie = findHeaderFromPairs(recorded[1].headers, "cookie");
  assert(
    sentCookie && sentCookie.includes(`sid=${SESSION_COOKIE_SECRET}`),
    `CookieWhoami must send sid cookie, got ${JSON.stringify(sentCookie)}`,
  );

  // Default memory-only cookie policy must not write cookies.json to disk.
  assert(
    !(await pathExists(path.join(workspace, "cookies.json"))),
    "cookies.json must not be created when persist_cookies is not enabled",
  );

  // Cookie plaintext must never appear in stdout, stderr, report, or history.
  const reportText = await fs.readFile(reportFile, "utf8");
  for (const [label, text] of [
    ["cookie stdout", result.stdout],
    ["cookie stderr", result.stderr],
    ["cookie report file", reportText],
  ]) {
    assertNoPlaintext(text, [SESSION_COOKIE_SECRET], label);
  }
  const historyHits = await scanDirFor(path.join(workspace, "history"), SESSION_COOKIE_SECRET);
  assertEqual(historyHits.length, 0, "history must not contain plaintext session cookie");

  // Disable auto_send_cookies on CookieWhoami and verify cookie is not sent.
  await patchCollection(workspace, collection.id, (col) => {
    const whoami = findRequestItem(col, "CookieWhoami");
    assert(whoami, "CookieWhoami exists");
    whoami.http_options = { auto_send_cookies: false };
  });
  await resetServerRequests();
  const disabledResult = runProcess(
    cliExe,
    cliRunArgs(workspace, collection.name, env.name, ["--report", "json"]),
  );
  assertEqual(disabledResult.status, 1, "auto_send_cookies=false causes whoami assertion failure");
  const disabledReport = parseJson(disabledResult.stdout, "cookie disabled JSON report");
  assertEqual(disabledReport.requests[0].http_status, 200, "CookieLogin still returns 200");
  assertEqual(disabledReport.requests[1].http_status, 401, "CookieWhoami returns 401 without cookie");
  const disabledRecorded = await serverRequests();
  assertEqual(
    findHeaderFromPairs(disabledRecorded[1].headers, "cookie"),
    undefined,
    "CookieWhoami with auto_send_cookies=false must not send Cookie header",
  );

  passedCases += 1;
  log("[PASS] cookies & redaction: session Set-Cookie -> Cookie works, override disables send, no plaintext leak");
}

async function caseBinaryBodyAndProxyRedaction(cliExe) {
  const env = makeEnv("Binary Proxy Env", server.url);
  const rawBytes = Buffer.from([
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a,
    0x00, 0xff, 0xfe, 0x01, 0x80, 0x7f, 0x4b, 0x50,
  ]);
  const expectedSha256 = crypto.createHash("sha256").update(rawBytes).digest("hex");
  const expectedBase64 = rawBytes.toString("base64");

  const tempFixtureDir = await makeTempDir("binary-fixture");
  const binaryPath = path.join(tempFixtureDir, "payload.bin");
  await fs.writeFile(binaryPath, rawBytes);

  const collection = makeCollection("Binary And Proxy", [
    makeRequest({
      name: "UploadBinary",
      method: "POST",
      url: "{{baseUrl}}/binary-echo",
      body: {
        type: "binary",
        path: binaryPath,
        content_type: "application/octet-stream",
      },
      scripts: {
        events: [
          {
            stage: "post_response",
            code: [
              'pm.test("binary upload 200", function () {',
              "  pm.expect(pm.response.code).to.eql(200);",
              "});",
              'pm.test("binary length matches", function () {',
              `  pm.expect(pm.response.json().byte_length).to.eql(${rawBytes.length});`,
              "});",
              'pm.test("binary sha256 matches", function () {',
              `  pm.expect(pm.response.json().sha256).to.eql("${expectedSha256}");`,
              "});",
            ].join("\n"),
          },
        ],
      },
    }),
  ]);
  const { workspace } = await seedCustomWorkspace("binary-proxy", {
    collection,
    environment: env,
  });

  await resetServerRequests();
  const binResult = runProcess(
    cliExe,
    cliRunArgs(workspace, collection.name, env.name, ["--report", "json"]),
  );
  assertEqual(binResult.status, 0, `binary upload CLI exit code (stderr: ${binResult.stderr})`);
  const binReport = parseJson(binResult.stdout, "binary upload JSON report");
  assertEqual(binReport.exit_code, 0, "binary upload report.exit_code");
  assertEqual(binReport.summary.assertions_passed, 3, "binary upload assertions passed");

  const recorded = await serverRequests();
  assertEqual(recorded.length, 1, "binary upload sent 1 request");
  assertEqual(recorded[0].path, "/binary-echo", "binary upload path");
  assertEqual(recorded[0].body_bytes, rawBytes.length, "binary upload byte length on server");
  assertEqual(recorded[0].body_base64, expectedBase64, "binary upload exact bytes on server");
  assertEqual(
    findHeaderFromPairs(recorded[0].headers, "content-type"),
    "application/octet-stream",
    "binary upload Content-Type header",
  );

  // Verify custom proxy password redaction on local loopback connection failure (zero external traffic).
  const proxyReportFile = path.join(workspace, "reports", "proxy-fail.json");
  const proxyResult = runProcess(
    cliExe,
    cliRunArgs(workspace, collection.name, env.name, [
      "--proxy",
      `http://alice:${PROXY_PASSWORD_SECRET}@127.0.0.1:1`,
      "--report",
      "json",
      "--report-file",
      proxyReportFile,
    ]),
  );
  assertEqual(proxyResult.status, 3, `unreachable loopback proxy exit code 3 (stderr: ${proxyResult.stderr})`);
  const proxyReportText = await fs.readFile(proxyReportFile, "utf8");
  for (const [label, text] of [
    ["proxy fail stdout", proxyResult.stdout],
    ["proxy fail stderr", proxyResult.stderr],
    ["proxy fail report file", proxyReportText],
  ]) {
    assertNoPlaintext(text, [PROXY_PASSWORD_SECRET], label);
  }
  const proxyHistoryHits = await scanDirFor(path.join(workspace, "history"), PROXY_PASSWORD_SECRET);
  assertEqual(proxyHistoryHits.length, 0, "history must not contain plaintext proxy password");

  passedCases += 1;
  log("[PASS] binary body & proxy redaction: raw non-UTF-8 bytes echoed verbatim; proxy password redacted on failure");
}

let helperExeGlobal = null;

async function main() {
  log("== Kitepost acceptance ==");
  log("Building kitepost-cli ...");
  const cliExe = cargoBuild(["-p", "kitepost-cli", "--locked"], "kitepost-cli");
  log(`  CLI: ${cliExe}`);
  log("Building acceptance fixture helper (links kitepost-core) ...");
  const helperExe = cargoBuild(
    ["--manifest-path", HELPER_MANIFEST, "--locked"],
    "acceptance-tool",
  );
  helperExeGlobal = helperExe;
  log(`  Helper: ${helperExe}`);

  log("Starting loopback acceptance server ...");
  server = await startTestServer(RUNTIME_SECRET, SESSION_COOKIE_SECRET);
  log(`  Server: ${server.url} (expected secret & cookie supplied at runtime)`);
  const health = await httpRequest("GET", "/health");
  assertEqual(health.status, 200, "server health check");

  await caseAllPass(cliExe);
  await caseWrongExpectedId(cliExe);
  await caseUnsupportedPreScript(cliExe);
  await caseSecrets(cliExe, helperExe);
  await caseRedirects(cliExe);
  await caseCookiesAndRedaction(cliExe);
  await caseBinaryBodyAndProxyRedaction(cliExe);

  log(`== Acceptance passed: ${passedCases} scenarios ==`);
}

let exitCode = 0;
try {
  await main();
} catch (error) {
  exitCode = 1;
  process.stderr.write(`\n[FAIL] ${error instanceof Error ? error.stack ?? error.message : String(error)}\n`);
} finally {
  await stopTestServer().catch(() => {});
  if (process.env.KITEPOST_ACCEPTANCE_KEEP !== "1") {
    for (const dir of tempDirs) {
      try {
        await fs.rm(dir, { recursive: true, force: true });
      } catch {
        // best effort cleanup
      }
    }
  } else if (tempDirs.length > 0) {
    log(`Kept temporary directories: ${tempDirs.join(", ")}`);
  }
}
process.exit(exitCode);
