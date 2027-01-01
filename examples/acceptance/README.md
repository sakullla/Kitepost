# Kitepost 验收样例

本目录提供需求文档“端到端验收样例”的可复现输入、仅用 Node.js 标准库实现的本机回环测试服务，以及验收脚本使用的导入/导出辅助程序。

## 文件

| 文件 | 说明 |
| --- | --- |
| `collection.json` | Collection v2.1 样例：`Login`（前置脚本设置局部变量 `client=web`，响应脚本写入 `pm.environment.set("token", ...)`）与 `Me`（Bearer `{{token}}`，两条具名断言 `status 200`、`id matches expected`） |
| `environment.json` | 环境 `Kitepost Acceptance`，定义 `baseUrl=http://127.0.0.1:8787`，初始不含 `token` |
| `secret-collection.json` | 敏感变量样例集合：集合变量 `apiKey` 标记为 `secret`，请求头 `X-Api-Key: {{apiKey}}`，含一条故意失败的断言用于验证输出脱敏 |
| `secret-environment.json` | 敏感变量样例环境：`apiKey` 标记为 `type: "secret"` 的环境变量 |
| `server.mjs` | 仅使用 `node:http` 等标准库的本地回环测试服务 |
| `tool/` | 验收辅助程序（链接真实 `kitepost-core`），用于把上述 Postman JSON 导入临时工作区并生成默认导出内容；**不是产品交付二进制** |

## 本地测试服务

```bash
# 默认 127.0.0.1:8787，默认期望 token=demo-token
node examples/acceptance/server.mjs

# 自定义端口、/secure 期望密钥与 /cookie/login 期望会话 Cookie
node examples/acceptance/server.mjs --port 8787 \
  --expected-secret ENV_SECRET_PLAINTEXT_d4e5f6 \
  --expected-cookie SESSION_COOKIE_SECRET_9c8b7a
```

首行 stdout 输出 `KITEPOST_ACCEPTANCE_SERVER_READY {"host":"127.0.0.1","port":...,"url":"..."}`，便于脚本解析动态端口（`--port 0`）。

| 端点 | 行为 |
| --- | --- |
| `GET /health` | `200 {"ok":true}` |
| `POST /login` | 校验 `X-Client: web`，返回 `200 {"token":"demo-token"}`，否则 `401` |
| `GET /me` | 校验 `Authorization: Bearer demo-token`，返回 `200 {"id":7,"name":"demo"}`，否则 `401` |
| `GET /secure` | 校验 `X-Api-Key` 等于启动时 `--expected-secret`，成功 `200 {"ok":true}`，否则 `403` |
| `GET /redirect/1` | 返回 `302` 与 `Location: /redirect/final` |
| `GET /redirect/final` | 返回 `200 {"reached":"final","ok":true}` |
| `POST /cookie/login` | 返回 `200 {"logged_in":true}` 并下发 `Set-Cookie: sid=<expectedCookie>; Path=/; HttpOnly` |
| `GET /cookie/whoami` | 校验请求 `Cookie` 含 `sid=<expectedCookie>`，匹配返回 `200`，否则 `401` |
| `POST /binary-echo` | 回显原始请求字节的 `content_type`、`byte_length`、`sha256` 与 `base64` |
| `GET /binary-sample` | 返回 `200` 原始 1×1 PNG 图片字节（`image/png`） |
| 任意方法 `/echo`、`/echo/*` | 回显 `{method,target,path,query,queryParams,headers,body}` |
| `/error/401`、`/error/500`、`/error/<400-599>` | 返回对应状态码与 JSON 错误正文 |
| `GET /slow?ms=500` | 延迟后返回 `200`（用于超时/取消验证） |
| `GET /__requests` | 返回服务已记录的应用请求（含 `body_base64` 与 `body_bytes`） |
| `POST /__requests/reset` | 清空已记录请求 |
| `POST /__shutdown` | 返回后优雅关闭服务（也处理 `SIGINT`/`SIGTERM`） |

## 用法

- 自动化验收：在仓库根目录运行 `node scripts/acceptance.mjs`（会构建 `kitepost-cli` 与 `tool/` 辅助程序、启动服务并执行 8 个验收场景，含重定向、Cookie、二进制请求体、路径参数与动态变量脱敏校验）。
- 桌面端人工验收：按仓库根目录 `README.md` 的“桌面端离线回环验收步骤”导入 `collection.json` 与 `environment.json` 后运行。
- 直接使用辅助程序（示例）：

```bash
cargo run --manifest-path examples/acceptance/tool/Cargo.toml -- \
  import --workspace /tmp/kp-ws \
  --collection examples/acceptance/collection.json \
  --environment examples/acceptance/environment.json \
  --set baseUrl=http://127.0.0.1:8787

cargo run --manifest-path examples/acceptance/tool/Cargo.toml -- \
  export-defaults --workspace /tmp/kp-ws \
  --collection "Kitepost Acceptance Secret" \
  --environment "Kitepost Acceptance Secret" --request Secure \
  --out-dir /tmp/kp-ws/exports
```

`tool/Cargo.lock` 固定辅助程序的依赖版本，确保离线/CI 可复现。
