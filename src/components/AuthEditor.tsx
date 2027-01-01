import { useEffect, useState } from "react";
import { Eye, EyeOff } from "lucide-react";

import { authSummary } from "../lib";
import type { Auth } from "../types";
import type { ResolvedVariable } from "../variables";
import { SelectMenu, type SelectOption } from "./ui/SelectMenu";
import { VariableInput } from "./VariableInput";

interface AuthEditorProps {
  auth: Auth;
  onChange: (auth: Auth) => void;
  effective?: Auth;
  inheritLabel?: string;
  variableScope?: Map<string, ResolvedVariable>;
  onAddMissingVariable?: (name: string, target: "environment" | "collection") => void;
  canAddToEnvironment?: boolean;
  canAddToCollection?: boolean;
}

const AUTH_TYPE_OPTIONS: readonly SelectOption<Auth["type"]>[] = [
  { value: "inherit", label: "继承上级", description: "沿用所属文件夹或集合的鉴权设置" },
  { value: "none", label: "无鉴权（显式）", description: "不附加任何继承凭据" },
  { value: "basic", label: "Basic 认证", description: "HTTP Basic 用户名与密码" },
  { value: "bearer", label: "Bearer Token", description: "Authorization: Bearer <token>" },
  { value: "api_key", label: "API Key", description: "通过请求头或查询参数携带密钥" },
];

const API_KEY_LOCATION_OPTIONS: readonly SelectOption<"header" | "query">[] = [
  { value: "header", label: "Header" },
  { value: "query", label: "Query" },
];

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
  variableScope,
  onAddMissingVariable,
  canAddToEnvironment = true,
  canAddToCollection = false,
}: AuthEditorProps) {
  const [showSecret, setShowSecret] = useState(false);

  // Reset visibility whenever auth type changes.
  useEffect(() => {
    setShowSecret(false);
  }, [auth.type]);

  return (
    <div className="auth-editor">
      <div className="field">
        <span>鉴权类型</span>
        <SelectMenu
          ariaLabel="鉴权类型"
          value={auth.type}
          options={AUTH_TYPE_OPTIONS}
          onChange={(nextType) => onChange(changeType(auth, nextType))}
        />
      </div>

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
            <VariableInput
              aria-label="Basic 用户名"
              value={auth.username}
              placeholder="用户名或 {{变量}}"
              variableScope={variableScope}
              onAddMissingVariable={onAddMissingVariable}
              canAddToEnvironment={canAddToEnvironment}
              canAddToCollection={canAddToCollection}
              onChange={(username) => onChange({ ...auth, username })}
            />
          </label>
          <label className="field">
            <span>密码</span>
            <div className="secret-input-row">
              <VariableInput
                aria-label="Basic 密码"
                type={showSecret ? "text" : "password"}
                value={auth.password}
                placeholder="密码或 {{变量}}"
                fieldSecret
                variableScope={variableScope}
                onAddMissingVariable={onAddMissingVariable}
                canAddToEnvironment={canAddToEnvironment}
                canAddToCollection={canAddToCollection}
                onChange={(password) => onChange({ ...auth, password })}
              />
              <button
                type="button"
                className="secondary-button small secret-toggle-button"
                aria-label={showSecret ? "隐藏 Basic 密码" : "显示 Basic 密码"}
                aria-pressed={showSecret}
                onClick={() => setShowSecret((visible) => !visible)}
              >
                {showSecret ? (
                  <EyeOff size={13} strokeWidth={1.8} aria-hidden="true" />
                ) : (
                  <Eye size={13} strokeWidth={1.8} aria-hidden="true" />
                )}
                {showSecret ? "隐藏" : "显示"}
              </button>
            </div>
          </label>
        </div>
      )}

      {auth.type === "bearer" && (
        <label className="field">
          <span>Token</span>
          <div className="secret-input-row">
            <VariableInput
              aria-label="Bearer Token"
              type={showSecret ? "text" : "password"}
              value={auth.token}
              placeholder="{{token}}"
              fieldSecret
              variableScope={variableScope}
              onAddMissingVariable={onAddMissingVariable}
              canAddToEnvironment={canAddToEnvironment}
              canAddToCollection={canAddToCollection}
              onChange={(token) => onChange({ ...auth, token })}
            />
            <button
              type="button"
              className="secondary-button small secret-toggle-button"
              aria-label={showSecret ? "隐藏 Bearer Token" : "显示 Bearer Token"}
              aria-pressed={showSecret}
              onClick={() => setShowSecret((visible) => !visible)}
            >
              {showSecret ? (
                <EyeOff size={13} strokeWidth={1.8} aria-hidden="true" />
              ) : (
                <Eye size={13} strokeWidth={1.8} aria-hidden="true" />
              )}
              {showSecret ? "隐藏" : "显示"}
            </button>
          </div>
        </label>
      )}

      {auth.type === "api_key" && (
        <div className="field-row">
          <div className="field">
            <span>位置</span>
            <SelectMenu
              ariaLabel="API Key 位置"
              value={auth.location}
              options={API_KEY_LOCATION_OPTIONS}
              onChange={(location) => onChange({ ...auth, location })}
            />
          </div>
          <label className="field">
            <span>名称</span>
            <VariableInput
              aria-label="API Key 名称"
              value={auth.key}
              placeholder="例如 X-API-Key"
              variableScope={variableScope}
              onAddMissingVariable={onAddMissingVariable}
              canAddToEnvironment={canAddToEnvironment}
              canAddToCollection={canAddToCollection}
              onChange={(key) => onChange({ ...auth, key })}
            />
          </label>
          <label className="field">
            <span>值</span>
            <div className="secret-input-row">
              <VariableInput
                aria-label="API Key 值"
                type={showSecret ? "text" : "password"}
                value={auth.value}
                placeholder="值或 {{变量}}"
                fieldSecret
                variableScope={variableScope}
                onAddMissingVariable={onAddMissingVariable}
                canAddToEnvironment={canAddToEnvironment}
                canAddToCollection={canAddToCollection}
                onChange={(value) => onChange({ ...auth, value })}
              />
              <button
                type="button"
                className="secondary-button small secret-toggle-button"
                aria-label={showSecret ? "隐藏 API Key 值" : "显示 API Key 值"}
                aria-pressed={showSecret}
                onClick={() => setShowSecret((visible) => !visible)}
              >
                {showSecret ? (
                  <EyeOff size={13} strokeWidth={1.8} aria-hidden="true" />
                ) : (
                  <Eye size={13} strokeWidth={1.8} aria-hidden="true" />
                )}
                {showSecret ? "隐藏" : "显示"}
              </button>
            </div>
          </label>
        </div>
      )}
    </div>
  );
}
