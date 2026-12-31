import { useEffect, useState } from "react";

import type { Backend } from "../backend";
import { errorKindLabel, normalizeError } from "../lib";
import type { CurlImportDto, KitepostError, Request } from "../types";

interface CurlImportDialogProps {
  open: boolean;
  onClose: () => void;
  backend: Backend;
  onImported: (result: CurlImportDto) => void;
}

export function CurlImportDialog({
  open,
  onClose,
  backend,
  onImported,
}: CurlImportDialogProps) {
  const [command, setCommand] = useState("");
  const [error, setError] = useState<KitepostError | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (open) {
      setError(null);
    }
  }, [open]);

  if (!open) {
    return null;
  }

  const parse = async () => {
    if (!command.trim() || busy) {
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const result = await backend.importCurl(command);
      onImported(result);
      onClose();
    } catch (err) {
      setError(normalizeError(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="modal-backdrop" role="dialog" aria-modal="true" aria-label="导入 cURL">
      <div className="modal-card">
        <div className="modal-header">
          <h2>导入 cURL</h2>
          <button type="button" className="link-button" onClick={onClose}>
            关闭
          </button>
        </div>
        <div className="modal-body">
          <textarea
            className="code-textarea"
            aria-label="cURL 命令"
            rows={8}
            spellCheck={false}
            placeholder="粘贴 cURL 命令，例如：curl -X POST https://example.com/api -H 'Content-Type: application/json' -d '{&quot;a&quot;:1}'"
            value={command}
            onChange={(event) => setCommand(event.target.value)}
          />
          {error && (
            <div className="banner error" role="alert" data-testid="curl-import-error">
              <strong>{errorKindLabel(error)}</strong>
              <p>{error.message}</p>
            </div>
          )}
          <p className="hint">
            仅解析文本，不会调用系统 Shell。无法等价表示的选项会以警告列出并阻止发送。
          </p>
          <div className="button-row">
            <button
              type="button"
              className="primary-button"
              disabled={busy || !command.trim()}
              onClick={() => void parse()}
            >
              解析并载入
            </button>
            <button type="button" className="secondary-button" onClick={onClose}>
              取消
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}

interface CurlExportDialogProps {
  open: boolean;
  onClose: () => void;
  backend: Backend;
  request: Request | null;
}

export function CurlExportDialog({
  open,
  onClose,
  backend,
  request,
}: CurlExportDialogProps) {
  const [includeSecrets, setIncludeSecrets] = useState(false);
  const [command, setCommand] = useState("");
  const [error, setError] = useState<KitepostError | null>(null);
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    if (!open) {
      return;
    }
    setIncludeSecrets(false);
    setCopied(false);
  }, [open]);

  useEffect(() => {
    if (!open || !request) {
      return;
    }
    let cancelled = false;
    setError(null);
    backend
      .exportCurl(request, !includeSecrets)
      .then((text) => {
        if (!cancelled) {
          setCommand(text);
        }
      })
      .catch((err) => {
        if (!cancelled) {
          setError(normalizeError(err));
        }
      });
    return () => {
      cancelled = true;
    };
  }, [open, request, includeSecrets, backend]);

  if (!open) {
    return null;
  }

  const copy = async () => {
    try {
      if (typeof navigator !== "undefined" && navigator.clipboard) {
        await navigator.clipboard.writeText(command);
      }
      setCopied(true);
    } catch {
      setCopied(false);
    }
  };

  return (
    <div className="modal-backdrop" role="dialog" aria-modal="true" aria-label="导出 cURL">
      <div className="modal-card">
        <div className="modal-header">
          <h2>导出 cURL</h2>
          <button type="button" className="link-button" onClick={onClose}>
            关闭
          </button>
        </div>
        <div className="modal-body">
          {!request && <p className="muted">当前没有可导出的请求。</p>}
          {request && (
            <>
              <label className="checkbox-field">
                <input
                  type="checkbox"
                  aria-label="cURL 包含敏感明文"
                  checked={includeSecrets}
                  onChange={(event) => setIncludeSecrets(event.target.checked)}
                />
                包含敏感明文（默认保留 {"{{变量}}"} 引用并脱敏敏感值）
              </label>
              {error && (
                <div className="banner error" role="alert">
                  <strong>{errorKindLabel(error)}</strong>
                  <p>{error.message}</p>
                </div>
              )}
              <textarea
                className="code-textarea"
                aria-label="cURL 命令输出"
                rows={8}
                readOnly
                value={command}
              />
              <div className="button-row">
                <button type="button" className="primary-button small" onClick={() => void copy()}>
                  复制 cURL
                </button>
                <button type="button" className="secondary-button small" onClick={onClose}>
                  关闭
                </button>
                {copied && <span className="hint">已复制</span>}
              </div>
            </>
          )}
        </div>
      </div>
    </div>
  );
}
