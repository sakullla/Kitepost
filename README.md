# 鸢邮（Kitepost）

Kitepost 是面向个人开发者的本地优先、免登录开源 API 调试与自动化测试工具：

- 桌面端：Tauri 2（Rust）应用壳 + React / TypeScript / Vite / CodeMirror 6 界面，支持浅色/深色/跟随系统主题、多标签页工作台、可拖拽/可切换方向分栏布局与全局命令面板；
- 核心：`kitepost-core`（Rust）承载数据模型、变量模板、鉴权继承、HTTP/HTTPS 传输选项（重定向/TLS 校验/系统与自定义代理含 SOCKS5）、RFC 6265 Cookie Jar、QuickJS 脚本与断言、Postman v2.1 与 OpenAPI 3.x/Swagger 2.0 导入、6 语言代码片段生成、批量运行、统一脱敏与报告；
- 命令行：`kitepost`（`kitepost-cli`）复用同一 `kitepost-core` 管线，可在无登录、无交互终端中运行集合、覆盖传输选项并输出文本/JSON 报告；
- 数据：可读的本地 JSON 工作区目录（支持多本地工作区切换），桌面端与 CLI 共用同一目录格式；
- 许可证：GNU General Public License v3（SPDX：`GPL-3.0-only`，见 [`LICENSE`](LICENSE)）。

需求与演进文档见 `docs/requirements/2026-12-31-Postman开源替代.md` 与 `docs/requirements/2027-01-01-产品体验升级与能力补齐.md`。

## 范围边界

本仓库**不包含**以下能力，也未实现相关入口或依赖：

- 账号体系、登录/注册、云同步、团队权限、自托管协作平台、独立 Web 端、移动端；
- GraphQL、WebSocket、gRPC、SSE 专用调试功能（HTTP/HTTPS 请求模型仍可调用返回这些内容的接口，但不提供专用协议编辑器）；
- 将工作区本地存储破坏性重构为非 JSON 格式（继续保持既有 JSON 目录格式，确保桌面端与 CLI 零迁移兼容）；
- 完整 Postman 沙箱或全部 Postman 扩展脚本 API（只实现既有 `pm.*` 兼容基线）；
- 遥测、崩溃上报、自动更新检查、云端代理中转或内置 AI；除用户主动发起的请求与本地文件/回环操作外不进行网络访问。

## 目录结构

```text
Cargo.toml                     Cargo 工作区（core / cli / Tauri app）
crates/kitepost-core/          共享核心：模型、存储、HTTP、模板、鉴权、脚本、运行器、导入导出、报告、脱敏
crates/kitepost-cli/           kitepost 命令行（无 Tauri 依赖）
src-tauri/                     Tauri 2 桌面后端（commands / service）
src/                           React + TypeScript 前端与 Vitest 测试
examples/acceptance/           端到端验收样例（Postman Collection v2.1 / 环境 JSON、本地回环测试服务）
scripts/acceptance.mjs         自动化验收脚本
scripts/third-party.mjs        THIRD_PARTY.md 生成脚本
.github/workflows/ci.yml       三平台 CI
.github/workflows/release.yml  GitHub Release 发布与手动试打包
scripts/package-release.ps1    整理桌面安装包与 CLI 压缩包
README.md / THIRD_PARTY.md / LICENSE
```

## 下载与发布

从 [GitHub Releases](https://github.com/sakullla/Kitepost/releases) 选择对应平台的文件。桌面端文件名以 `Kitepost-` 开头，CLI 压缩包以 `kitepost-cli-` 开头。文件名中的 Rust 目标三元组标明系统和 CPU 架构。

| 平台 | 桌面端 | CLI |
| --- | --- | --- |
| Windows | NSIS 安装程序 `.exe` | `.zip` |
| macOS | `.dmg` | `.tar.gz` |
| Linux（Debian / Ubuntu） | `.deb` | `.tar.gz` |

每个平台使用 GitHub 托管运行器的原生架构。当前未配置 Windows 证书签名或 macOS Developer ID 签名及公证。下载后可用 `Get-FileHash 文件名 -Algorithm SHA256`、`shasum -a 256 文件名` 或 `sha256sum 文件名` 对照发布页的 `SHA256SUMS`。

### 维护者发布流程

1. 同步根目录 `Cargo.toml` 的工作区版本、`src-tauri/tauri.conf.json`、`package.json` 和 `package-lock.json` 的版本。更新并提交 Cargo 锁文件，包括 `examples/acceptance/tool/Cargo.lock`。运行 `node scripts/third-party.mjs` 更新依赖清单。
2. 可先在 **Actions → Release → Run workflow** 手动试打包。流水线复用三平台 CI，执行测试、回环验收和安装包构建，产物保存在该次运行的 Artifacts 中。手动运行不会创建 Release。
3. 确认版本提交后推送对应的版本标签，例如版本为 `0.1.0` 时执行以下命令。

```bash
git tag -a v0.1.0 -m "Kitepost v0.1.0"
git push origin v0.1.0
```

标签与项目版本不一致会中止发布。三个平台全部成功后，发布任务使用内置 `GITHUB_TOKEN` 的 `contents: write` 权限创建 Release，附上自动生成的说明、六个产物和校验清单。带预发布后缀的版本（如 `v0.2.0-rc.1`）会标记为预发布。流水线不会覆盖已发布的同名版本。

## 桌面调试

首次启动时可直接点击「新建临时请求」，填写 URL 后发送，无需先建集合；要长期保留时再新建集合并保存。工作台支持同时打开多个请求、集合、文件夹、环境与历史草稿标签页，切换标签保留各自草稿与响应，且不会取消其他标签页正在进行中的请求。

### 快捷键

| 操作 | Windows / Linux | macOS |
| --- | --- | --- |
| 打开全局命令面板 | Ctrl + K | ⌘ + K |
| 新建临时请求 | Ctrl + N | ⌘ + N |
| 关闭当前标签页 | Ctrl + W | ⌘ + W |
| 切换下一个 / 上一个标签页 | Ctrl + Tab / Ctrl + Shift + Tab | ⌃ + Tab / ⌃ + ⇧ + Tab（或 ⌘ + ⌥ + → / ←） |
| 聚焦 URL 输入框 | Ctrl + L | ⌘ + L |
| 发送 / 取消当前请求 | Ctrl + Enter | ⌘ + Enter |
| 保存当前编辑（临时请求需有目标集合） | Ctrl + S | ⌘ + S |
| 展开 / 折叠侧栏 | Ctrl + B | ⌘ + B |
| 切换左右 / 上下分栏布局 | Ctrl + \ | ⌘ + \ |
| 打开工作区设置 | Ctrl + , | ⌘ + , |
| 查找响应正文 | Ctrl + F | ⌘ + F |
| 定位下一个 / 上一个响应匹配 | Enter / Shift + Enter | Enter / Shift + Enter |

快捷键会自动避让中文输入法组合态（IME）与打开的模态弹窗。

### 主要能力

- **主题、多标签与分栏布局**　支持「浅色 / 深色 / 跟随系统」主题切换并持久化；侧栏宽度与请求/响应分栏比例支持拖拽缩放及左右/上下一键切换；关闭含未保存修改的标签页会弹出确认提示，支持中键与右键批量关闭。
- **全局命令面板**　按 `Ctrl/⌘ + K` 唤起，支持中英文模糊搜索跳转任意请求/文件夹、快速切换活动环境、切换主题/布局以及打开设置、导入/导出、cURL 导入与 Cookie 管理器。
- **请求构建与 CodeMirror 6 编辑器**　Raw 请求体与前置/响应脚本集成 CodeMirror 6（支持 JSON / JavaScript / XML / HTML / 纯文本语法高亮、行号、折叠、查找与主题联动）；无损 JSON 格式化保留大整数与重复键；脚本编辑器支持一键插入常用 `pm.*` 片段。URL 与 Query 参数表双向同步并保留禁用行与 `{{变量}}`；URL 栏粘贴 `curl ` 命令自动提示一键导入；参数/请求头支持表格与 Bulk Edit 批量文本切换、常见 Header 补全与行顺序调整；支持 `binary` 本地文件请求体与 Auth 密码/Token 显隐切换。
- **变量智能提示与独立环境管理**　在 URL、参数、请求头、请求体与鉴权输入框中高亮区分已定义与缺失的 `{{变量}}`，输入 `{{` 提供作用域补全，悬停预览显示来源与值（敏感变量严格脱敏，绝不暴露明文），缺失变量支持一键跳转补充。环境变量编辑迁移至主区宽敞标签页，支持搜索筛选、批量编辑、复制环境与切走自动重遮罩；顶栏提供当前环境只读变量快查。
- **响应 6 标签页与富媒体预览**　响应区包含顶部状态摘要栏与 6 个标签页：`正文`（CodeMirror 只读高亮/折叠/换行/查找、图片内联预览、沙箱化 HTML 静态预览、超过 2 MiB 自动截断保护并支持查看完整文本或保存原始字节）、`响应头`、`Cookie`、`断言`（支持全部/仅失败筛选）、`脚本与错误`、`请求详情`（展示脱敏后的实际方法、最终 URL 与请求头）。响应原始字节仅暂存内存并随标签释放，绝不写入 `history/`。
- **集合组织、工作区设置与多本地工作区**　侧栏集合树支持同集合内拖拽移动/排序（自动阻止拖入自身子树）、右键菜单、全部展开/折叠、HTTP 方法过滤与历史状态码区间过滤。顶部「设置」面板提供工作区默认超时、重定向、TLS 校验、代理、Cookie 策略、外观与布局偏好、目录复制/系统打开、多本地工作区切换与脱敏诊断日志查看。
- **HTTP 传输选项与 Cookie 管理器**　支持工作区默认与单请求覆盖：重定向开关与最大次数、TLS 证书校验开关（默认严格校验，跳过时在界面醒目提示）、系统/直连/自定义代理（HTTP/HTTPS/SOCKS5 与 `no_proxy`，凭据统一脱敏）。内置 RFC 6265 Cookie Jar 支持自动收发与 Cookie 管理器按域增删清，默认仅内存会话保留，可在设置中显式开启持久化至工作区 `cookies.json`。
- **导入导出与 6 语言代码片段**　支持本地导入 Postman Collection v2.1 / 环境 JSON 以及 OpenAPI 3.0 / 3.1 / Swagger 2.0（JSON 与 YAML，支持按 Tag 或路径分组并展示 `ImportWarning`）。「代码片段」弹窗支持实时生成 cURL、JavaScript (fetch)、Python (requests)、Go (net/http)、Rust (reqwest) 与 HTTP 原始报文 6 种代码，默认保留 `{{变量}}` 并脱敏敏感字面值，显式勾选后才包含明文。
- **批量运行与报告导出**　支持在顶部按钮或集合/文件夹右键触发批量运行，以可收起抽屉展示进度与结果；支持按全部/仅失败/仅通过筛选、查看响应摘要，并直接导出脱敏后的 Text 或 JSON 报告文件（复用 `kitepost-core::report`）。桌面服务在内存中保留最近 32 份运行报告，重启后清空。

## 环境依赖

本机已验证环境：Windows 11 x64、rustc/cargo 1.100.1、Node.js v26.15.0、npm 11.21.3；macOS / Linux 本机未实测，依赖 CI 或对应机器补验。

通用要求：

- Rust stable 工具链（含 `cargo`；Windows 使用 MSVC 目标 `stable-x86_64-pc-windows-msvc`）；
- Node.js `>= 22.12`（Vitest 5 要求 `^22.12.0 || ^24.0.0 || >=26.0.0`，Vite 8 要求 `^20.19.0 || >=22.12.0`）与 npm；
- 本仓库使用 npm 与已提交的 `package-lock.json` / `Cargo.lock`；无需安装全局 `cargo-tauri`（`@tauri-apps/cli` 为 npm devDependency）。

各平台系统依赖：

- **Windows**：Visual Studio Build Tools 2022 的 "使用 C++ 的桌面开发"（MSVC x64 工具链）；WebView2 Runtime（Windows 11 通常已自带）；Rust MSVC 目标。
- **macOS**：Xcode Command Line Tools（`xcode-select --install`）；Rust stable。Tauri 2 使用系统 WebKit。
- **Linux（Debian/Ubuntu 系，Tauri 2 要求）**：
  ```bash
  sudo apt-get update
  sudo apt-get install -y \
    libwebkit2gtk-4.1-dev build-essential curl wget file \
    libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev patchelf
  ```
  其他发行版请安装对应的 WebKitGTK 4.1、GTK 3、librsvg、libayatana-appindicator3 与 xdotool 开发包。

## 从源码构建

通用准备（三平台一致）：

```bash
npm ci
```

### 1. 构建 CLI

```bash
cargo build --release -p kitepost-cli
```

产物为 `target/release/kitepost`（Windows 为 `target\release\kitepost.exe`）。若环境设置了 `CARGO_TARGET_DIR`（例如用户级 `~/.cargo/config.toml` 指定了 `target-dir`），产物位于该目录下的 `release/` 中。

也可构建整个 Rust 工作区：

```bash
cargo build --release --workspace
```

### 2. 构建前端

```bash
npm run build     # tsc --noEmit && vite build，产物在 dist/
```

### 3. 构建桌面端

桌面端构建脚本会先执行 `npm run build`（`tauri.conf.json` 的 `beforeBuildCommand`）：

```bash
# 生成安装包/应用包（平台默认 bundle 目标）
npx tauri build

# 仅验证桌面二进制编译、不生成安装包（更快，CI 验证使用）
npx tauri build --no-bundle
```

平台产物说明：

- **Windows**：`target/release/kitepost-app.exe`（`--no-bundle`）或 MSI/NSIS 安装包（默认 bundle，取决于本机工具）；需要 WebView2 Runtime 与 MSVC 运行时。
- **macOS**：`target/release/bundle/macos/Kitepost.app` 或 DMG；需要 Xcode Command Line Tools。
- **Linux**：`target/release/bundle/` 下的 `.deb` / AppImage / rpm 等；需先安装上一节 WebKitGTK 等系统包。

开发模式（可选）：

```bash
npx tauri dev
```

### 4. 运行测试

```bash
cargo fmt --all -- --check      # Rust 代码格式检查
cargo test --workspace --locked # Rust 核心、CLI 集成、Tauri service 单元测试
npm test                        # Vitest + React Testing Library 前端测试
npm run build                   # 前端类型检查与生产构建
node scripts/acceptance.mjs     # 构建 CLI/验收辅助程序并执行离线回环端到端验收
```

## 本地工作区与数据目录

工作区为可读的 JSON 目录，桌面端与 CLI 完全共用：

```text
<workspace>/
  collections/<uuid>.json          # 集合（含文件夹、请求、脚本、鉴权、变量、HTTP 覆盖选项）
  environments/<uuid>.json         # 环境（含变量 enabled / secret 标记）
  history/<sent_at_ms>-<uuid>.json # 历史（仅脱敏请求快照，不含响应正文与 Cookie 明文）
  settings.json                    # 当前环境、默认超时、重定向/TLS/代理与 Cookie 策略
  cookies.json                     # 可选：仅当显式开启 persist_cookies 时生成的本地 Cookie 存储
```

- 桌面端默认数据目录来自 Tauri `app.path().app_data_dir()`，即系统应用数据目录下标识 `dev.kitepost.app` 的目录（Windows 通常为 `%APPDATA%\dev.kitepost.app`，macOS 通常为 `~/Library/Application Support/dev.kitepost.app`，Linux 通常为 `$XDG_DATA_HOME/dev.kitepost.app` 或 `~/.local/share/dev.kitepost.app`）；也可在界面顶部工作区指示器或「设置」中切换到任意本地目录作为工作区，或一键切回默认工作区。
- 应用级界面偏好（主题、侧栏宽度、分栏方向与比例、最近工作区路径列表）保存在系统 `app_config_dir()` 下的独立 `preferences.json`，不污染项目工作区目录，便于将项目工作区纳入 Git 管理。
- CLI 使用 `--workspace <dir>`（别名 `--data-dir <dir>`）指向同一目录。
- 写入采用同目录临时文件 + 原子重命名；损坏文件、非法导入或切换到含损坏 JSON 的工作区目录不会改动已有工作区文件；同名集合/环境默认拒绝覆盖。
- 清空历史只删除 `history/` 下文件，不影响集合与环境。
- 桌面端“导入/导出”对话框支持导入 Postman Collection v2.1、环境 JSON 以及 OpenAPI 3.0/3.1 / Swagger 2.0（JSON/YAML）并写入该工作区；CLI 直接读取工作区运行（当前不提供独立 `import` 子命令，导入由桌面端或核心导入器完成）。

## CLI 用法（`kitepost`）

```text
kitepost run --workspace <dir> --collection <id|name> [--folder <path>] \
  --environment <id|name> \
  [--secret NAME=VALUE]... [--secret-file <path>] \
  [--report text|json] [--report-file <path>] \
  [--insecure] [--no-follow-redirects] [--proxy <url>]
kitepost --help | --version
```

选项说明：

| 选项 | 说明 |
| --- | --- |
| `--workspace, --data-dir <dir>` | 本地 JSON 工作区目录（与桌面端数据目录兼容） |
| `--collection <id\|name>` | 要运行的集合（UUID 或集合名） |
| `--folder <path>` | 仅运行指定文件夹子树，如 `Parent/Child`（可省略开头的集合名） |
| `--environment <id\|name>` | 使用的环境（UUID 或环境名） |
| `--secret <NAME=VALUE>` | 运行时注入敏感值，可重复；同名以最后一次为准；不写入工作区文件 |
| `--secret-file <path>` | 从文件读取敏感值：每行 `NAME=VALUE`（`#` 注释、空行忽略）或 JSON 对象；按出现顺序合并，后面的 `--secret`/文件覆盖前面的同名值 |
| `--report <text\|json>` | 报告格式，默认 `text`；`json` 输出稳定 schema 便于 CI 读取 |
| `--report-file <path>` | 将渲染后的报告额外写入文件（原子写入） |
| `--insecure` | 跳过 TLS 证书校验（覆盖工作区默认设置，仅限可信本地自签调试） |
| `--no-follow-redirects` | 禁止自动跟随 HTTP 重定向（覆盖工作区默认设置） |
| `--proxy <url>` | 使用自定义代理（支持 `http://`、`https://`、`socks5://`、`socks5h://`），凭据自动纳入统一脱敏 |

行为要点：

- 无交互、无登录；按保存顺序串行执行所选集合或文件夹中的请求，默认继承工作区 `settings.json` 中的超时、重定向、TLS、代理与 Cookie 策略，并在单次运行会话内自动传递 Cookie（仅当 `persist_cookies=true` 时才写回 `cookies.json`）；
- 运行时注入的敏感值与代理密码始终登记到统一脱敏器：终端输出、错误信息、报告文件与写入的历史中不出现该明文；不写回环境的 workspace 文件；
- 脚本通过 `pm.environment.set` 修改的环境值只在本次运行内存中生效，CLI 不回写环境文件；
- 报告包含每个请求的路径、状态、耗时、HTTP 状态、逐条断言、脚本错误（阶段/调用名/原因）与错误分类；`json` 报告附加 `exit_code` 与 `exit_reason`；
- 支持 Ctrl+C 停止：当前请求被取消，后续请求标记 `not_executed`，退出码按请求失败处理（3）。

### 退出码

| 退出码 | 含义 |
| --- | --- |
| `0` | 全部请求与断言通过 |
| `1` | 存在断言失败 |
| `2` | 脚本异常、不支持的脚本调用、脚本超时/内存超限 |
| `3` | 请求发送失败（连接/超时/TLS 证书校验/取消）或运行被停止 |
| `4` | 输入无效（参数、工作区、集合/环境/文件夹不存在、报告写入、secret 文件格式等） |
| `5` | 缺少必需变量或请求前置校验阻止发送 |

多个失败同时出现时按脚本失败(2) → 请求发送失败/停止(3) → 缺少变量/前置校验(5) → 断言失败(1) 的优先级归类；输入错误(4) 在运行开始前直接返回。终端与报告会列出各请求的具体失败位置与原因。

### 凭据注入示例

```bash
kitepost run \
  --workspace ./my-workspace \
  --collection "Kitepost Acceptance Secret" \
  --environment "Kitepost Acceptance Secret" \
  --secret apiKey=my-runtime-secret \
  --report json --report-file ./report.json
```

`--secret-file` 示例（`secrets.env`）：

```dotenv
# 注释
apiKey=my-runtime-secret
```

或 JSON：`{"apiKey":"my-runtime-secret"}`。

## 验收样例与本地测试服务

`examples/acceptance/` 提供：

- `collection.json`：需求文末样例 Collection v2.1（`Login` 前置脚本设置局部变量 `client=web`，响应脚本写入 `pm.environment.set("token", ...)`；`Me` 使用 Bearer `{{token}}` 并含 `status 200`、`id matches expected` 两条具名断言）；
- `environment.json`：环境 `Kitepost Acceptance`，定义 `baseUrl=http://127.0.0.1:8787`，初始不包含 `token`；
- `secret-collection.json` / `secret-environment.json`：敏感变量样例（`apiKey` 标记为 secret、请求头使用 `{{apiKey}}` 引用，含一条故意失败以验证报告脱敏的断言）；
- `server.mjs`：仅用 Node.js 标准库实现的本机回环测试服务（默认绑定 `127.0.0.1`，不访问外网）；
- `tool/`：仅用于验收脚本的小型 Rust 辅助程序，链接真实 `kitepost-core` 执行 Postman 导入与默认导出，不是产品交付二进制。

启动测试服务：

```bash
node examples/acceptance/server.mjs --port 8787
# 需要敏感样例时可指定期望密钥：
node examples/acceptance/server.mjs --port 8787 --expected-secret ENV_SECRET_PLAINTEXT_d4e5f6
```

服务端点：

| 端点 | 行为 |
| --- | --- |
| `POST /login` | 校验 `X-Client: web`，成功返回 `200 {"token":"demo-token"}`，否则 `401` |
| `GET /me` | 校验 `Authorization: Bearer demo-token`，成功返回 `200 {"id":7,"name":"demo"}`，否则 `401` |
| `GET /secure` | 校验 `X-Api-Key` 等于服务启动时 `--expected-secret`（默认 `acceptance-runtime-secret-7f8e9d`），成功 `200`，否则 `403` |
| `GET /redirect/1` / `GET /redirect/final` | `/redirect/1` 返回 `302` 与 `Location: /redirect/final`；`/redirect/final` 返回 `200 {"reached":"final","ok":true}` |
| `POST /cookie/login` / `GET /cookie/whoami` | 登录响应下发 `Set-Cookie: sid=<expectedCookie>; Path=/; HttpOnly`；`/cookie/whoami` 校验对应 Cookie 返回 `200` 或 `401` |
| `POST /binary-echo` / `GET /binary-sample` | `/binary-echo` 回显原始请求字节长度、SHA-256 与 Base64；`/binary-sample` 返回 1×1 PNG 二进制响应 |
| 任意方法 `/echo` | 返回方法、目标、路径、查询、请求头数组与正文 JSON |
| `/error/401`、`/error/500`、`/error/<400-599>` | 返回对应状态码的 JSON 错误正文 |
| `GET /slow?ms=500` | 延迟后返回 `200`（用于超时/取消验证） |
| `GET /__requests`、`POST /__requests/reset` | 读取/清空已记录的应用请求，供验收断言 |
| `POST /__shutdown` | 优雅关闭服务；也响应 `SIGINT` / `SIGTERM` |

自动化验收（脚本会构建并调用 `kitepost-cli`、启动本地服务并执行 7 个场景）：

```bash
node scripts/acceptance.mjs
```

覆盖内容：

1. 导入样例并运行：2 请求 / 2 断言通过，退出码 0；服务收到 `POST /login`（`X-Client: web`）与 `GET /me`（`Authorization: Bearer`）；
2. 把 `Me` 断言期望 ID 改为 8：仅 `id matches expected` 失败，退出码 1；
3. 登录前置脚本改为 `pm.unsupportedExample()`：服务未收到 `/login`，报告输出阶段 `pre-request` 与调用名 `pm.unsupportedExample`，退出码 2；
4. 敏感变量：带 `--secret` 运行时注入的值实际到达 `/secure`；历史、终端输出、报告、默认 cURL 及 6 语言代码片段导出、默认集合/环境导出中检索不到集合/环境/运行时明文，失败断言的 `actual` 被替换为 `***REDACTED***`；
5. 重定向控制：默认跟随重定向到达 `/redirect/final`（200）；传入 `--no-follow-redirects` 时停留在 `302` 并保留 `Location: /redirect/final`；
6. Cookie 会话与脱敏：批量运行中 `POST /cookie/login` 下发的 `Set-Cookie` 自动传递至 `GET /cookie/whoami`（200），默认内存模式不写入 `cookies.json`，单请求设置 `auto_send_cookies: false` 可禁止携带，历史/报告/终端均零明文泄露；
7. Binary 请求体与代理脱敏：发送含非 UTF-8 字节的本地二进制文件至 `/binary-echo`，服务端校验字节长度、SHA-256、Base64 与 `Content-Type` 完全一致；通过不可达本机回环 `--proxy` 触发失败（退出码 3）时，代理密码绝不出现在终端输出、报告与历史中。

设置环境变量 `KITEPOST_ACCEPTANCE_KEEP=1` 可保留脚本创建的临时工作区以便排查。

## 桌面端离线回环验收步骤

1. 断开外网（保留本机回环网络），启动本地服务：`node examples/acceptance/server.mjs --port 8787`。
2. 启动桌面端（`npx tauri dev` 或已构建应用）。首次启动为空工作区，无需登录。
3. 在“导入/导出”对话框导入 `examples/acceptance/collection.json` 与 `examples/acceptance/environment.json`；选择环境 `Kitepost Acceptance`（`baseUrl=http://127.0.0.1:8787`）。
4. 打开批量运行面板运行集合：应显示 2 个请求完成、2 条断言通过；`Login` 返回 200 并写入 `token`，`Me` 使用 `Bearer {{token}}` 返回 200，`status 200` 与 `id matches expected` 均通过。
5. 退出并重开桌面端，集合与环境仍存在（数据目录持久化）；把界面标题悬停提示中的数据目录（或上述系统默认路径）交给 CLI：`kitepost run --workspace <数据目录> --collection "Kitepost Acceptance" --environment "Kitepost Acceptance" --report json`，结果应与桌面端一致（2 请求/2 断言通过，退出码 0）。
6. 将 `Me` 响应脚本的 `to.eql(7)` 改为 `to.eql(8)` 后重跑：仅 `id matches expected` 失败，其余通过。
7. 还原 ID，将 `Login` 前置脚本改为 `pm.unsupportedExample();` 后重跑：本地服务未收到 `/login` 请求，界面报告请求路径、阶段 `pre-request` 与调用名 `pm.unsupportedExample`，整轮失败；之后恢复原脚本。
8. 集合/历史：把某请求发送两次并修改参数，打开第一条历史应恢复当时非敏感参数，修改草稿不改写原集合；清空历史后已保存请求仍可用。
9. 环境/鉴权/响应：切换到另一个环境时只发送所选环境的地址与凭据；请求显式选择无鉴权时不发送继承凭据；401/500 显示实际状态码与错误正文；连接失败、超时、TLS 校验失败、取消分别提示不同原因；JSON 可切换原文/格式化。
10. 敏感样例：另起服务 `node examples/acceptance/server.mjs --port 8787 --expected-secret ENV_SECRET_PLAINTEXT_d4e5f6`，导入 `secret-collection.json` 与 `secret-environment.json`。环境中的 `apiKey` 应默认遮罩显示、可显式查看；运行 `Secure` 到达 `/secure`（200），故意失败的断言中实际值应显示为 `***REDACTED***`；导出集合、环境与默认 cURL 中不应出现 `COLL_SECRET_PLAINTEXT_a1b2c3` / `ENV_SECRET_PLAINTEXT_d4e5f6`，且保留 `{{apiKey}}` 引用与 secret 标记。
11. cURL：从请求导出 cURL；导入含空格、引号、查询参数、自定义头与 JSON 正文的命令应得到等价请求；对不支持的选项（如 `-L`）显示警告并在用户确认处理前阻止发送。

## 需求核对（R1–R13）与已知限制

| 需求 | 实现与验证证据 | 已知限制 / 待补验 |
| --- | --- | --- |
| R1 三端本地使用 | 本地 JSON 工作区与桌面数据目录；CLI 与桌面共用工作区；无账号与云端中转；`node scripts/acceptance.mjs` 展示离线回环完整流程；CI 三平台矩阵 | 本机仅 Windows 实测；macOS/Linux 运行与打包需 CI 或对应机器补验；桌面真实窗口人工操作步骤见上节 |
| R2 HTTP 请求编辑与发送 | `kitepost-core/tests/http.rs` 覆盖方法、查询/头顺序与禁用项、JSON/文本/urlencoded/multipart 文件回显、HTTPS、自签证书失败、超时、取消；前端测试覆盖取消/竞态与迟到结果丢弃 | 真实桌面窗口交互与视觉布局未手工验收 |
| R3 响应查看与错误定位 | `http.rs`/`runner.rs` 区分连接失败、超时、TLS、取消；前端 `ResponsePanel`/测试覆盖 401/500 正文、错误清空旧响应、JSON 原文/格式化切换 | 同上（真实 GUI 视觉待人工） |
| R4 集合与历史 | `store.rs` + `tests/store.rs` 原子写入、重载、历史隔离与清空；前端测试覆盖历史草稿独立、清空历史不影响已保存请求 | 真实 GUI 拖拽/编辑器交互待人工验证 |
| R5 环境变量与鉴权 | `template.rs`/`auth.rs`/`http.rs` 测试覆盖变量位置、递归/环检测、缺失阻止发送、请求→内层→外层→集合继承与显式无鉴权；前端测试覆盖环境切换与继承 | 真实 GUI 遮罩切换视觉待人工 |
| R6 Postman 导入 | `import_postman.rs` + `tests/io_roundtrip.rs` 覆盖 v2.1/环境映射、警告路径/原因、损坏/同名保护、不执行脚本；验收工具经核心导入样例且无警告 | 桌面原生文件对话框交互未在本机无头环境点击验证 |
| R7 cURL 导入导出 | `curl.rs` + `io_roundtrip.rs` + `runner_cli.rs` 覆盖手写解析、引号/续行/选项警告阻塞、回显等价与默认脱敏导出；验收脚本校验默认 cURL 无明文 | 真实 GUI 对话框交互待人工 |
| R8 脚本与断言 | `script.rs` + `tests/script.rs` + `runner_cli.rs` + 验收场景覆盖 `pm.*` 基线、三层顺序、逐条断言与差异、未知调用阶段/调用名；`pm.unsupportedExample()` 验收退出码 2 | 仅实现 R8 基线 API 子集，不等同完整 Postman 沙箱；真实 GUI 脚本编辑体验待人工 |
| R9 桌面批量运行 | 运行器与 Tauri service 测试覆盖进度/事件/停止/未执行标记/汇总定位；前端测试覆盖运行停止与汇总 | 真实窗口内点击停止与进度视觉待人工；自动验收覆盖 CLI/核心路径 |
| R10 CLI 与 CI | `crates/kitepost-cli/tests/cli_run.rs` + `node scripts/acceptance.mjs` 覆盖退出码 0/1/2/3/4/5、JSON 报告、工作区共享、与核心一致判定；`.github/workflows/ci.yml` 覆盖三平台 | 本机仅 Windows 运行 CLI 验收；macOS/Linux CI 结果待实际流水线运行 |
| R11 凭据与脚本边界 | `redact.rs` 统一脱敏，历史/报告/终端/默认 cURL/集合导出脱敏测试；验收秘密样例验证运行时注入与全通道无明文；`script.rs` 沙箱、超时/内存限制测试 | 真实 GUI 遮罩显示待人工；本机未对所有第三方 QuickJS 边界做穷举安全审计 |
| R12 技术栈与开源交付 | Tauri 2 + Rust 核心 + React/TS/Vite/CodeMirror；GPLv3 `LICENSE`；`README.md` 三端构建步骤；`THIRD_PARTY.md` 完整 Rust/npm 依赖与许可证；`examples/acceptance` 样例；CI 矩阵 | 本机仅 Windows 实测完整构建；macOS/Linux 构建与安装包需 CI/对应机器补验 |
| R13 范围边界 | 见上文“首版范围边界”，未引入账号/云同步/团队/Web/移动端或 GraphQL/WebSocket/gRPC/SSE 专用模块 | 边界按需求保留；如后续扩大脚本 API 需另行评审 |

其他已知限制：

- 工作区按单用户串行访问设计，桌面端与 CLI 同时写同一目录不提供文件锁/合并（见技术方案第 10 节）；并发写入需人工避免或后续增加锁与冲突策略。
- 脚本默认超时 5 秒、内存上限 64 MiB（`ScriptConfig` 默认值），通过独立 QuickJS context 执行；不支持外部脚本 `src`、`require`、文件/进程/系统环境变量/网络访问。
- Windows 本机使用独立测试工作区验证了 Tauri WebView2 下的导入、发送、超时、取消、批量运行与历史恢复。原生文件对话框、安装器交互和 macOS / Linux 桌面行为仍需对应平台实测。

## 许可证

Kitepost 以 GNU General Public License v3（SPDX：`GPL-3.0-only`）发布，完整许可证文本见 [`LICENSE`](LICENSE)。第三方 Rust crate 与 npm 包列表及其许可证见 [`THIRD_PARTY.md`](THIRD_PARTY.md)（可用 `node scripts/third-party.mjs` 重新生成）。
