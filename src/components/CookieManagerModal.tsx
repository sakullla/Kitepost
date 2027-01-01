import { useCallback, useEffect, useMemo, useState } from "react";
import { Cookie, Eye, EyeOff, Pencil, Plus, RefreshCw, Trash2, X } from "lucide-react";

import type { Backend } from "../backend";
import { errorKindLabel, formatTimestamp, maskValue, normalizeError } from "../lib";
import type { KitepostError, StoredCookie } from "../types";
import { Modal } from "./Modal";
import { SelectMenu, type SelectOption } from "./ui/SelectMenu";

const SAME_SITE_OPTIONS: SelectOption[] = [
  { value: "", label: "未指定" },
  { value: "Lax", label: "Lax" },
  { value: "Strict", label: "Strict" },
  { value: "None", label: "None" },
];

interface CookieManagerModalProps {
  backend: Backend;
  onClose: () => void;
}

interface CookieIdentity {
  domain: string;
  path: string;
  name: string;
}

interface CookieFormState {
  domain: string;
  path: string;
  name: string;
  value: string;
  expiresInput: string;
  http_only: boolean;
  secure: boolean;
  host_only: boolean;
  same_site: string;
  editingOriginal: CookieIdentity | null;
}

const EMPTY_FORM: CookieFormState = {
  domain: "",
  path: "/",
  name: "",
  value: "",
  expiresInput: "",
  http_only: false,
  secure: false,
  host_only: true,
  same_site: "",
  editingOriginal: null,
};

function normalizeCookieDomain(raw: string): string {
  return raw.trim().replace(/^\.+|\.+$/g, "").toLowerCase();
}

function normalizeCookiePath(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return "/";
  return trimmed.startsWith("/") ? trimmed : `/${trimmed}`;
}

function cookieKey(cookie: Pick<StoredCookie, "domain" | "path" | "name">): string {
  return `${cookie.domain}::${cookie.path}::${cookie.name}`;
}

export function CookieManagerModal({ backend, onClose }: CookieManagerModalProps) {
  const [cookies, setCookies] = useState<StoredCookie[]>([]);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [search, setSearch] = useState("");
  const [error, setError] = useState<KitepostError | null>(null);
  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  const [revealed, setRevealed] = useState<Set<string>>(new Set());
  const [showForm, setShowForm] = useState(false);
  const [form, setForm] = useState<CookieFormState>(EMPTY_FORM);
  const [showFormValue, setShowFormValue] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const list = await backend.listCookies();
      setCookies(list);
    } catch (err) {
      setError(normalizeError(err));
    } finally {
      setLoading(false);
    }
  }, [backend]);

  useEffect(() => {
    void load();
  }, [load]);

  const term = search.trim().toLowerCase();
  const grouped = useMemo(() => {
    const filtered = !term
      ? cookies
      : cookies.filter((cookie) =>
          `${cookie.domain} ${cookie.path} ${cookie.name}`.toLowerCase().includes(term),
        );
    const map = new Map<string, StoredCookie[]>();
    for (const cookie of filtered) {
      const list = map.get(cookie.domain) ?? [];
      list.push(cookie);
      map.set(cookie.domain, list);
    }
    return Array.from(map.entries()).sort(([a], [b]) => a.localeCompare(b));
  }, [cookies, term]);

  const toggleReveal = (key: string) => {
    setRevealed((current) => {
      const next = new Set(current);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  };

  const openCreateForm = () => {
    setForm(EMPTY_FORM);
    setShowFormValue(false);
    setShowForm(true);
    setError(null);
  };

  const openEditForm = (cookie: StoredCookie) => {
    setForm({
      domain: cookie.domain,
      path: cookie.path || "/",
      name: cookie.name,
      value: cookie.value,
      expiresInput: cookie.expires_at_ms ? new Date(cookie.expires_at_ms).toISOString() : "",
      http_only: cookie.http_only,
      secure: cookie.secure,
      host_only: cookie.host_only,
      same_site: cookie.same_site ?? "",
      editingOriginal: {
        domain: cookie.domain,
        path: cookie.path || "/",
        name: cookie.name,
      },
    });
    setShowFormValue(false);
    setShowForm(true);
    setError(null);
  };

  const handleSaveCookie = async () => {
    if (busy) return;
    setError(null);
    setStatusMessage(null);

    const domain = normalizeCookieDomain(form.domain);
    const name = form.name.trim();
    if (!domain) {
      setError({ kind: "input", message: "请填写 Cookie 域名（如 127.0.0.1 或 example.com）。" });
      return;
    }
    if (!name) {
      setError({ kind: "input", message: "请填写 Cookie 名称。" });
      return;
    }

    let expiresAtMs: number | null = null;
    if (form.expiresInput.trim()) {
      const parsed = Date.parse(form.expiresInput.trim());
      if (Number.isNaN(parsed)) {
        setError({ kind: "input", message: "过期时间格式无效，请填写 ISO 日期时间或留空表示会话 Cookie。" });
        return;
      }
      expiresAtMs = parsed;
    }

    const payload: StoredCookie = {
      domain,
      path: normalizeCookiePath(form.path),
      name,
      value: form.value,
      host_only: form.host_only,
      expires_at_ms: expiresAtMs,
      http_only: form.http_only,
      secure: form.secure,
      same_site: form.same_site || null,
    };

    const orig = form.editingOriginal;
    const keyChanged =
      orig !== null &&
      (normalizeCookieDomain(orig.domain) !== payload.domain ||
        normalizeCookiePath(orig.path) !== payload.path ||
        orig.name.trim() !== payload.name);

    setBusy(true);
    try {
      const updated = await backend.upsertCookie(payload);
      if (keyChanged && orig) {
        await backend.deleteCookie(orig.domain, orig.path, orig.name);
        const refreshed = await backend.listCookies();
        setCookies(refreshed);
      } else {
        setCookies(updated);
      }
      setShowForm(false);
      setForm(EMPTY_FORM);
      setShowFormValue(false);
      setStatusMessage(`已保存 Cookie「${payload.name}」`);
    } catch (err) {
      setError(normalizeError(err));
    } finally {
      setBusy(false);
    }
  };

  const handleDeleteCookie = async (cookie: StoredCookie) => {
    if (busy) return;
    setBusy(true);
    setError(null);
    setStatusMessage(null);
    try {
      await backend.deleteCookie(cookie.domain, cookie.path, cookie.name);
      await load();
      setStatusMessage(`已删除 Cookie「${cookie.name}」`);
    } catch (err) {
      setError(normalizeError(err));
    } finally {
      setBusy(false);
    }
  };

  const handleClearDomain = async (domain: string) => {
    if (busy) return;
    setBusy(true);
    setError(null);
    setStatusMessage(null);
    try {
      const removed = await backend.clearCookies(domain);
      await load();
      setStatusMessage(`已清空域名 ${domain} 下的 ${removed} 条 Cookie`);
    } catch (err) {
      setError(normalizeError(err));
    } finally {
      setBusy(false);
    }
  };

  const handleClearAll = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    setStatusMessage(null);
    try {
      const removed = await backend.clearCookies(null);
      await load();
      setRevealed(new Set());
      setStatusMessage(`已清空全部 ${removed} 条 Cookie`);
    } catch (err) {
      setError(normalizeError(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal label="Cookie 管理器" className="wide cookie-manager-modal" onClose={onClose}>
      <div className="modal-header">
        <div className="modal-title-with-icon">
          <Cookie size={16} strokeWidth={1.85} aria-hidden="true" />
          <h2>Cookie 管理器</h2>
        </div>
        <button type="button" className="secondary-button small" onClick={onClose}>
          <X size={13} strokeWidth={1.9} aria-hidden="true" />
          关闭
        </button>
      </div>

      <div className="modal-body">
        <div className="cookie-toolbar">
          <input
            type="search"
            aria-label="搜索 Cookie"
            placeholder="按域名、名称或路径搜索 Cookie…"
            value={search}
            onChange={(event) => setSearch(event.target.value)}
          />
          <div className="button-row">
            <button type="button" className="primary-button small" onClick={openCreateForm}>
              <Plus size={13} strokeWidth={2} aria-hidden="true" />
              新建 Cookie
            </button>
            <button
              type="button"
              className="secondary-button small"
              disabled={loading || busy}
              onClick={() => void load()}
            >
              <RefreshCw size={12} strokeWidth={1.85} className={loading ? "spin" : ""} aria-hidden="true" />
              刷新
            </button>
            <button
              type="button"
              className="secondary-button small danger-outline"
              disabled={busy || cookies.length === 0}
              onClick={() => void handleClearAll()}
            >
              <Trash2 size={12} strokeWidth={1.85} aria-hidden="true" />
              清空全部 Cookie
            </button>
          </div>
        </div>

        <p className="hint">
          Cookie 值视为敏感数据，默认遮罩展示；不会写入 history/ 或默认导出文件。
        </p>

        {error && (
          <div className="banner error" role="alert" data-testid="cookie-manager-error">
            <strong>{errorKindLabel(error)}</strong>
            <p>{error.message}</p>
          </div>
        )}

        {statusMessage && (
          <div className="banner success" role="status" data-testid="cookie-manager-status">
            {statusMessage}
          </div>
        )}

        {showForm && (
          <form
            className="cookie-editor-form"
            data-testid="cookie-editor-form"
            onSubmit={(event) => {
              event.preventDefault();
              void handleSaveCookie();
            }}
          >
            <h3>{form.editingOriginal ? "编辑 Cookie" : "新建 Cookie"}</h3>
            <div className="settings-grid">
              <label className="field">
                <span>域名（Domain）</span>
                <input
                  type="text"
                  aria-label="Cookie 域名"
                  placeholder="例如 127.0.0.1 或 api.example.com"
                  value={form.domain}
                  onChange={(event) => setForm((cur) => ({ ...cur, domain: event.target.value }))}
                />
              </label>
              <label className="field">
                <span>路径（Path）</span>
                <input
                  type="text"
                  aria-label="Cookie 路径"
                  placeholder="/"
                  value={form.path}
                  onChange={(event) => setForm((cur) => ({ ...cur, path: event.target.value }))}
                />
              </label>
              <label className="field">
                <span>名称（Name）</span>
                <input
                  type="text"
                  aria-label="Cookie 名称"
                  placeholder="例如 sid"
                  value={form.name}
                  onChange={(event) => setForm((cur) => ({ ...cur, name: event.target.value }))}
                />
              </label>
              <label className="field">
                <span>值（Value）</span>
                <div className="password-field-row">
                  <input
                    type={showFormValue ? "text" : "password"}
                    aria-label="Cookie 值"
                    value={form.value}
                    onChange={(event) => setForm((cur) => ({ ...cur, value: event.target.value }))}
                  />
                  <button
                    type="button"
                    className="secondary-button small"
                    aria-label={showFormValue ? "隐藏表单 Cookie 值" : "显示表单 Cookie 值"}
                    onClick={() => setShowFormValue((v) => !v)}
                  >
                    {showFormValue ? (
                      <EyeOff size={13} strokeWidth={1.85} aria-hidden="true" />
                    ) : (
                      <Eye size={13} strokeWidth={1.85} aria-hidden="true" />
                    )}
                    {showFormValue ? "隐藏" : "显示"}
                  </button>
                </div>
              </label>
              <label className="field">
                <span>过期时间（可选，ISO 格式；留空为会话 Cookie）</span>
                <input
                  type="text"
                  aria-label="Cookie 过期时间"
                  placeholder="例如 2027-12-31T23:59:59Z"
                  value={form.expiresInput}
                  onChange={(event) =>
                    setForm((cur) => ({ ...cur, expiresInput: event.target.value }))
                  }
                />
              </label>
              <div className="field">
                <span>SameSite</span>
                <SelectMenu
                  ariaLabel="Cookie SameSite"
                  value={form.same_site}
                  options={SAME_SITE_OPTIONS}
                  onChange={(next) => setForm((cur) => ({ ...cur, same_site: next }))}
                />
              </div>
            </div>
            <div className="button-row">
              <label className="checkbox-field">
                <input
                  type="checkbox"
                  checked={form.http_only}
                  onChange={(event) =>
                    setForm((cur) => ({ ...cur, http_only: event.target.checked }))
                  }
                />
                HttpOnly
              </label>
              <label className="checkbox-field">
                <input
                  type="checkbox"
                  checked={form.secure}
                  onChange={(event) =>
                    setForm((cur) => ({ ...cur, secure: event.target.checked }))
                  }
                />
                Secure
              </label>
              <label className="checkbox-field">
                <input
                  type="checkbox"
                  checked={form.host_only}
                  onChange={(event) =>
                    setForm((cur) => ({ ...cur, host_only: event.target.checked }))
                  }
                />
                HostOnly（仅匹配精确主机）
              </label>
            </div>
            <div className="button-row">
              <button type="submit" className="primary-button small" disabled={busy}>
                保存 Cookie
              </button>
              <button
                type="button"
                className="secondary-button small"
                onClick={() => {
                  setShowForm(false);
                  setForm(EMPTY_FORM);
                }}
              >
                取消
              </button>
            </div>
          </form>
        )}

        {loading ? (
          <p className="muted">正在加载 Cookie…</p>
        ) : cookies.length === 0 ? (
          <p className="muted" data-testid="cookie-empty">
            当前会话暂无 Cookie。发送返回 Set-Cookie 的请求后会自动收集，也可点击「新建 Cookie」手动添加。
          </p>
        ) : grouped.length === 0 ? (
          <p className="muted">没有匹配的 Cookie。</p>
        ) : (
          <div className="cookie-groups" data-testid="cookie-groups">
            {grouped.map(([domain, domainCookies]) => (
              <section key={domain} className="cookie-domain-group" data-testid="cookie-domain-group">
                <div className="cookie-domain-head">
                  <div className="button-row">
                    <strong>{domain}</strong>
                    <span className="meta-chip">{domainCookies.length} 条</span>
                  </div>
                  <button
                    type="button"
                    className="link-button danger"
                    aria-label={`清空域名 ${domain} 的 Cookie`}
                    disabled={busy}
                    onClick={() => void handleClearDomain(domain)}
                  >
                    清空此域名
                  </button>
                </div>
                <div className="table-scroll">
                  <table className="headers-table">
                    <thead>
                      <tr>
                        <th>Name</th>
                        <th>Value</th>
                        <th>Path</th>
                        <th>Expires</th>
                        <th>属性</th>
                        <th className="action-col">操作</th>
                      </tr>
                    </thead>
                    <tbody>
                      {domainCookies.map((cookie) => {
                        const key = cookieKey(cookie);
                        const isRevealed = revealed.has(key);
                        const flags = [
                          cookie.http_only ? "HttpOnly" : "",
                          cookie.secure ? "Secure" : "",
                          cookie.same_site ? `SameSite=${cookie.same_site}` : "",
                          cookie.host_only ? "HostOnly" : "Domain",
                        ].filter(Boolean);
                        return (
                          <tr key={key} data-testid="cookie-row">
                            <th>{cookie.name}</th>
                            <td>
                              <div className="cookie-value-cell">
                                <code>{isRevealed ? cookie.value : maskValue(cookie.value)}</code>
                                <button
                                  type="button"
                                  className="link-button"
                                  aria-label={`${isRevealed ? "隐藏" : "显示"} Cookie ${cookie.name} 值`}
                                  onClick={() => toggleReveal(key)}
                                >
                                  {isRevealed ? "隐藏" : "显示"}
                                </button>
                              </div>
                            </td>
                            <td>{cookie.path}</td>
                            <td>
                              {cookie.expires_at_ms ? formatTimestamp(cookie.expires_at_ms) : "会话"}
                            </td>
                            <td>{flags.join(" · ") || "—"}</td>
                            <td className="action-col">
                              <div className="button-row">
                                <button
                                  type="button"
                                  className="link-button"
                                  aria-label={`编辑 Cookie ${cookie.name}`}
                                  disabled={busy}
                                  onClick={() => openEditForm(cookie)}
                                >
                                  <Pencil size={11} strokeWidth={1.9} aria-hidden="true" />
                                  编辑
                                </button>
                                <button
                                  type="button"
                                  className="link-button danger"
                                  aria-label={`删除 Cookie ${cookie.name}`}
                                  disabled={busy}
                                  onClick={() => void handleDeleteCookie(cookie)}
                                >
                                  <Trash2 size={11} strokeWidth={1.9} aria-hidden="true" />
                                  删除
                                </button>
                              </div>
                            </td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                </div>
              </section>
            ))}
          </div>
        )}
      </div>
    </Modal>
  );
}
