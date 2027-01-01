import { useState } from "react";

import type { Backend } from "../backend";
import { errorKindLabel, normalizeError } from "../lib";
import type { CurlImportDto, KitepostError, Request } from "../types";
import { CodeSnippetDialog } from "./CodeSnippetDialog";
import { Modal } from "./Modal";

interface CurlImportDialogProps {
  onClose: () => void;
  backend: Backend;
  onImported: (result: CurlImportDto) => void;
}

export function CurlImportDialog({
  onClose,
  backend,
  onImported,
}: CurlImportDialogProps) {
  const [command, setCommand] = useState("");
  const [error, setError] = useState<KitepostError | null>(null);
  const [busy, setBusy] = useState(false);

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
    <Modal label="导入 cURL" onClose={onClose}>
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
    </Modal>
  );
}

interface CurlExportDialogProps {
  onClose: () => void;
  backend: Backend;
  request: Request | null;
  collectionId?: string | null;
  environmentId?: string | null;
}

export function CurlExportDialog(props: CurlExportDialogProps) {
  return <CodeSnippetDialog {...props} initialTarget="curl" />;
}
