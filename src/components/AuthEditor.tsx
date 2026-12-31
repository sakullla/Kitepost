import { authSummary } from "../lib";
import type { Auth } from "../types";

interface AuthEditorProps {
  auth: Auth;
  onChange: (auth: Auth) => void;
  effective?: Auth;
  inheritLabel?: string;
}

function changeType(current: Auth, type: Auth["type"]): Auth {
  switch (type) {
    case "inherit":
      return { type: "inherit" };
    case "none":
      return { type: "none" };
    case "basic":
      return current.type === "basic" ? current : { type: "basic", username: "", password: "" };
    case "bearer":
      return current.type === "bearer" ? current : { type: "bearer", token: "" };
    case "api_key":
      return current.type === "api_key"
        ? current
        : { type: "api_key", location: "header", key: "", value: "" };
  }
}

export function AuthEditor({
  auth,
  onChange,
  effective,
  inheritLabel = "上级配置",
}: AuthEditorProps) {
  return (
    <div className="auth-editor">
      <label className="field">
        <span>鉴权类型</span>
        <select
          aria-label="鉴权类型"
          value={auth.type}
          onChange={(event) => onChange(changeType(auth, event.target.value as Auth["type"]))}
        >
          <option value="inherit">继承上级</option>
          <option value="none">无鉴权（显式）</option>
          <option value="basic">Basic 认证</option>
          <option value="bearer">Bearer Token</option>
          <option value="api_key">API Key</option>
        </select>
      </label>

      {auth.type === "inherit" && (
        <p className="hint" data-testid="effective-auth">
          继承{inheritLabel}：{authSummary(effective ?? { type: "none" })}
        </p>
      )}
      {auth.type === "none" && (
        <p className="hint" data-testid="effective-auth">
          显式无鉴权：不发送任何继承的凭据
        </p>
      )}

      {auth.type === "basic" && (
        <div className="field-row">
          <label className="field">
            <span>用户名</span>
            <input
              aria-label="Basic 用户名"
              value={auth.username}
              placeholder="用户名或 {{变量}}"
              onChange={(event) => onChange({ ...auth, username: event.target.value })}
            />
          </label>
          <label className="field">
            <span>密码</span>
            <input
              aria-label="Basic 密码"
              type="password"
              value={auth.password}
              placeholder="密码或 {{变量}}"
              onChange={(event) => onChange({ ...auth, password: event.target.value })}
            />
          </label>
        </div>
      )}

      {auth.type === "bearer" && (
        <label className="field">
          <span>Token</span>
          <input
            aria-label="Bearer Token"
            type="password"
            value={auth.token}
            placeholder="{{token}}"
            onChange={(event) => onChange({ ...auth, token: event.target.value })}
          />
        </label>
      )}

      {auth.type === "api_key" && (
        <div className="field-row">
          <label className="field">
            <span>位置</span>
            <select
              aria-label="API Key 位置"
              value={auth.location}
              onChange={(event) =>
                onChange({
                  ...auth,
                  location: event.target.value as "header" | "query",
                })
              }
            >
              <option value="header">Header</option>
              <option value="query">Query</option>
            </select>
          </label>
          <label className="field">
            <span>名称</span>
            <input
              aria-label="API Key 名称"
              value={auth.key}
              placeholder="例如 X-API-Key"
              onChange={(event) => onChange({ ...auth, key: event.target.value })}
            />
          </label>
          <label className="field">
            <span>值</span>
            <input
              aria-label="API Key 值"
              type="password"
              value={auth.value}
              placeholder="值或 {{变量}}"
              onChange={(event) => onChange({ ...auth, value: event.target.value })}
            />
          </label>
        </div>
      )}
    </div>
  );
}
