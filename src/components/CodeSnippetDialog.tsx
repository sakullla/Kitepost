import { useEffect, useState } from "react";
import { Check, Code2, Copy, X } from "lucide-react";

import type { Backend } from "../backend";
import { errorKindLabel, normalizeError } from "../lib";
import { SNIPPET_TARGETS, type KitepostError, type Request, type SnippetTarget } from "../types";
import { CodeEditor, type CodeLanguage } from "./CodeEditor";
import { Modal } from "./Modal";

interface CodeSnippetDialogProps {
  onClose: () => void;
  backend: Backend;
  request: Request | null;
  collectionId?: string | null;
  environmentId?: string | null;
  initialTarget?: SnippetTarget;
}

function targetToCodeLanguage(target: SnippetTarget): CodeLanguage {
  switch (target) {
    case "curl":
      return "shell";
    case "js_fetch":
      return "javascript";
    case "python_requests":
      return "python";
    case "go_net_http":
      return "go";
    case "rust_reqwest":
      return "rust";
    case "http_raw":
      return "http";
  }
}

export function CodeSnippetDialog({
  onClose,
  backend,
  request,
  collectionId = null,
  environmentId = null,
  initialTarget = "curl",
}: CodeSnippetDialogProps) {
  const [target, setTarget] = useState<SnippetTarget>(initialTarget);
  const [includeSecrets, setIncludeSecrets] = useState(false);
  const [code, setCode] = useState("");
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<KitepostError | null>(null);
  const [copyStatus, setCopyStatus] = useState("");

  useEffect(() => {
    if (!request) {
      setCode("");
      return;
    }
    let cancelled = false;
    setLoading(true);
    setError(null);
    const redactSecrets = !includeSecrets;
    const promise =
      target === "curl"
        ? backend.exportCurl(request, redactSecrets, collectionId, environmentId)
        : backend.generateSnippet({
            request,
            target,
            collection_id: collectionId,
            environment_id: environmentId,
            redact_secrets: redactSecrets,
          });
    promise
      .then((text) => {
        if (!cancelled) {
          setCode(text);
        }
      })
      .catch((err) => {
        if (!cancelled) {
          setError(normalizeError(err));
        }
      })
      .finally(() => {
        if (!cancelled) {
          setLoading(false);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [backend, collectionId, environmentId, includeSecrets, request, target]);

  useEffect(() => {
    if (!copyStatus) return;
    const timer = window.setTimeout(() => setCopyStatus(""), 2200);
    return () => window.clearTimeout(timer);
  }, [copyStatus]);

  const copy = async () => {
    if (!code) return;
    try {
      await navigator.clipboard.writeText(code);
      setCopyStatus("已复制");
    } catch {
      setCopyStatus("无法访问剪贴板，请手动复制");
    }
  };

  const activeTargetInfo = SNIPPET_TARGETS.find((item) => item.id === target) ?? SNIPPET_TARGETS[0];

  return (
    <Modal label="代码片段" className="wide code-snippet-modal" onClose={onClose}>
      <div className="modal-header">
        <div className="modal-title-with-icon">
          <Code2 size={16} strokeWidth={1.85} aria-hidden="true" />
          <h2>代码片段（{activeTargetInfo.label}）</h2>
        </div>
        <button type="button" className="secondary-button small" onClick={onClose}>
          <X size={13} strokeWidth={1.9} aria-hidden="true" />
          关闭
        </button>
      </div>

      <div className="modal-body">
        {!request ? (
          <p className="muted">当前没有可生成代码片段的请求。</p>
        ) : (
          <>
            <div className="subtabs snippet-target-tabs" role="tablist" aria-label="代码片段语言">
              {SNIPPET_TARGETS.map((item) => (
                <button
                  key={item.id}
                  type="button"
                  role="tab"
                  aria-selected={target === item.id}
                  className={`subtab${target === item.id ? " active" : ""}`}
                  onClick={() => {
                    setCopyStatus("");
                    setTarget(item.id);
                  }}
                >
                  {item.label}
                </button>
              ))}
            </div>

            <div className="snippet-controls-row">
              <label className="checkbox-field">
                <input
                  type="checkbox"
                  aria-label="cURL 包含敏感明文"
                  checked={includeSecrets}
                  onChange={(event) => {
                    setCode("");
                    setCopyStatus("");
                    setIncludeSecrets(event.target.checked);
                  }}
                />
                包含敏感明文（默认保留 {"{{变量}}"} 引用并脱敏敏感值）
              </label>
              <span className="hint">自动体现继承鉴权与当前启用项</span>
            </div>

            {includeSecrets && (
              <div className="banner warning" role="status" data-testid="snippet-secret-warning">
                <strong>注意：当前代码片段包含敏感明文</strong>
                <p>请勿将包含明文密钥或密码的代码片段直接分享到公开渠道或提交至代码仓库。</p>
              </div>
            )}

            {error && (
              <div className="banner error" role="alert">
                <strong>{errorKindLabel(error)}</strong>
                <p>{error.message}</p>
              </div>
            )}

            <CodeEditor
              value={code}
              language={targetToCodeLanguage(target)}
              readOnly
              lineWrap
              minHeight={220}
              maxHeight={420}
              ariaLabel={target === "curl" ? "cURL 命令输出" : "代码片段输出"}
              dataTestId="code-snippet-output"
            />

            <div className="button-row">
              <button
                type="button"
                className="primary-button small"
                disabled={!code || loading}
                onClick={() => void copy()}
              >
                {copyStatus === "已复制" ? (
                  <Check size={12} strokeWidth={2.2} aria-hidden="true" />
                ) : (
                  <Copy size={12} strokeWidth={1.85} aria-hidden="true" />
                )}
                复制代码片段
              </button>
              <button type="button" className="secondary-button small" onClick={onClose}>
                关闭
              </button>
              {copyStatus && (
                <span className="hint" role="status">
                  {copyStatus}
                </span>
              )}
            </div>
          </>
        )}
      </div>
    </Modal>
  );
}
