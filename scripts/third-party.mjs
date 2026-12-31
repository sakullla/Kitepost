#!/usr/bin/env node
// Regenerate THIRD_PARTY.md from Cargo.lock (via cargo metadata) and
// package-lock.json. Only Node.js standard library modules are used.

import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "..");

const metadataResult = spawnSync(
  "cargo",
  ["metadata", "--format-version", "1", "--locked"],
  {
    cwd: REPO_ROOT,
    encoding: "utf8",
    maxBuffer: 256 * 1024 * 1024,
    env: { ...process.env, CARGO_TERM_COLOR: "never" },
  },
);
if (metadataResult.error) {
  throw metadataResult.error;
}
if (metadataResult.status !== 0) {
  process.stderr.write(metadataResult.stderr);
  process.exit(metadataResult.status ?? 1);
}
const metadata = JSON.parse(metadataResult.stdout);
const workspaceIds = new Set(metadata.workspace_members);
const workspacePackages = metadata.packages.filter((pkg) => workspaceIds.has(pkg.id));
const rustPackages = metadata.packages
  .filter((pkg) => !workspaceIds.has(pkg.id))
  .map((pkg) => ({
    name: pkg.name,
    version: pkg.version,
    license: pkg.license || "见上游仓库",
  }))
  .sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));

const lock = JSON.parse(
  fs.readFileSync(path.join(REPO_ROOT, "package-lock.json"), "utf8"),
);
const npmPackages = Object.entries(lock.packages ?? {})
  .filter(([key]) => key !== "")
  .map(([key, entry]) => {
    const marker = "node_modules/";
    const index = key.lastIndexOf(marker);
    const name = index >= 0 ? key.slice(index + marker.length) : key;
    const scopes = [];
    if (!entry.dev) scopes.push("runtime");
    if (entry.dev) scopes.push("dev");
    if (entry.optional) scopes.push("optional");
    return {
      name,
      path: key,
      version: entry.version ?? "",
      license: entry.license || "见上游仓库",
      scope: scopes.join("/") || "runtime",
    };
  })
  .sort((a, b) => a.path.localeCompare(b.path));

function cell(text) {
  return String(text).replace(/\|/g, "\\|").replace(/\r?\n/g, " ");
}

const lines = [];
lines.push("# 第三方依赖与许可证（THIRD_PARTY）");
lines.push("");
lines.push(
  "本文件由 `node scripts/third-party.mjs` 根据 `Cargo.lock`（`cargo metadata --locked`）与 `package-lock.json` 生成。",
);
lines.push("");
lines.push(
  "Kitepost 本仓库代码按 GNU GPL v3（SPDX：`GPL-3.0-only`）发布；下方第三方组件分别保留其各自许可证。分发桌面端或 CLI 二进制、安装包或源码时，请同时遵守各第三方许可证的署名、许可证副本与再分发要求。各组件完整许可证文本位于对应 crate 源码包或 `node_modules/<package>/` 目录中。",
);
lines.push("");
lines.push(`## Rust 依赖（${rustPackages.length} 个第三方 crate）`);
lines.push("");
lines.push(
  `工作区自有 crate 不计入第三方列表：${workspacePackages
    .map((pkg) => `\`${pkg.name}\` ${pkg.version}`)
    .join("、")}。列表覆盖 \`Cargo.lock\` 中解析到的全部第三方依赖（含平台相关、构建期与测试依赖）。`,
);
lines.push("");
lines.push("| Crate | 版本 | 许可证 |");
lines.push("| --- | --- | --- |");
for (const pkg of rustPackages) {
  lines.push(`| ${cell(pkg.name)} | ${cell(pkg.version)} | ${cell(pkg.license)} |`);
}
lines.push("");
lines.push(`## npm 依赖（${npmPackages.length} 个包）`);
lines.push("");
lines.push(
  "列表覆盖 `package-lock.json` 中全部已锁定包（含运行时、开发与可选平台包）；`Scope` 中 `dev` 表示仅开发/测试/构建期使用。",
);
lines.push("");
lines.push("| 包 | 版本 | 许可证 | Scope |");
lines.push("| --- | --- | --- | --- |");
for (const pkg of npmPackages) {
  lines.push(
    `| ${cell(pkg.path)} | ${cell(pkg.version)} | ${cell(pkg.license)} | ${cell(pkg.scope)} |`,
  );
}
lines.push("");

const outputPath = path.join(REPO_ROOT, "THIRD_PARTY.md");
fs.writeFileSync(outputPath, lines.join("\n"), "utf8");
process.stdout.write(
  `Wrote ${outputPath} (${rustPackages.length} Rust crates, ${npmPackages.length} npm packages)\n`,
);
