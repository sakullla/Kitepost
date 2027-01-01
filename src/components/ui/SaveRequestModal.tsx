import { useEffect, useMemo, useState } from "react";

import type { Collection, Folder, Item } from "../../types";
import { Modal } from "../Modal";
import { FolderPlus, Layers, Plus, Save, X } from "./Icons";
import { SelectMenu, type SelectOption } from "./SelectMenu";

export interface SaveRequestTarget {
  name: string;
  collectionId: string;
  parentFolderId: string | null;
}

interface SaveRequestModalProps {
  title?: string;
  initialName: string;
  collections: Collection[];
  initialCollectionId?: string | null;
  saving?: boolean;
  onCreateCollection: (name: string) => Promise<Collection | null>;
  onSave: (target: SaveRequestTarget) => Promise<boolean> | boolean;
  onClose: () => void;
}

function flattenFoldersWithDepth(collection: Collection): Array<{ folder: Folder; depth: number; path: string }> {
  const out: Array<{ folder: Folder; depth: number; path: string }> = [];
  const walk = (items: Item[], depth: number, prefix: string[]) => {
    for (const item of items) {
      if (item.type === "folder") {
        const nextPrefix = [...prefix, item.name];
        out.push({ folder: item, depth, path: nextPrefix.join(" / ") });
        walk(item.items, depth + 1, nextPrefix);
      }
    }
  };
  walk(collection.items, 0, []);
  return out;
}

export function SaveRequestModal({
  title = "保存请求到集合",
  initialName,
  collections,
  initialCollectionId = null,
  saving = false,
  onCreateCollection,
  onSave,
  onClose,
}: SaveRequestModalProps) {
  const [name, setName] = useState(initialName.trim() || "未命名请求");
  const [collectionId, setCollectionId] = useState<string>(
    initialCollectionId && collections.some((c) => c.id === initialCollectionId)
      ? initialCollectionId
      : collections[0]?.id ?? "",
  );
  const [folderId, setFolderId] = useState<string>("");
  const [creatingCollection, setCreatingCollection] = useState(collections.length === 0);
  const [newCollectionName, setNewCollectionName] = useState("");
  const [creatingBusy, setCreatingBusy] = useState(false);

  useEffect(() => {
    if (!collectionId && collections.length > 0) {
      setCollectionId(collections[0].id);
    }
  }, [collectionId, collections]);

  const selectedCollection = useMemo(
    () => collections.find((c) => c.id === collectionId) ?? null,
    [collectionId, collections],
  );

  const collectionOptions = useMemo<SelectOption[]>(
    () =>
      collections.map((c) => ({
        value: c.id,
        label: c.name,
      })),
    [collections],
  );

  const folderOptions = useMemo<SelectOption[]>(() => {
    const base: SelectOption[] = [{ value: "", label: "集合根目录" }];
    if (!selectedCollection) return base;
    for (const { folder, depth, path } of flattenFoldersWithDepth(selectedCollection)) {
      base.push({
        value: folder.id,
        label: `${"　".repeat(depth)}${folder.name}`,
        description: depth > 0 ? path : undefined,
      });
    }
    return base;
  }, [selectedCollection]);

  const handleCollectionChange = (nextId: string) => {
    setCollectionId(nextId);
    setFolderId("");
  };

  const handleCreateInlineCollection = async () => {
    const trimmed = newCollectionName.trim();
    if (!trimmed || creatingBusy) return;
    setCreatingBusy(true);
    try {
      const created = await onCreateCollection(trimmed);
      if (created) {
        setCollectionId(created.id);
        setFolderId("");
        setNewCollectionName("");
        setCreatingCollection(false);
      }
    } finally {
      setCreatingBusy(false);
    }
  };

  const handleSubmit = async (event: React.FormEvent) => {
    event.preventDefault();
    if (saving || creatingBusy) return;
    const trimmedName = name.trim();
    if (!trimmedName) return;

    let targetCollectionId = collectionId;
    let targetFolderId: string | null = folderId || null;

    if (creatingCollection) {
      const trimmedCollectionName = newCollectionName.trim();
      if (!trimmedCollectionName) return;
      setCreatingBusy(true);
      try {
        const created = await onCreateCollection(trimmedCollectionName);
        if (!created) return;
        targetCollectionId = created.id;
        targetFolderId = null;
        setCollectionId(created.id);
        setFolderId("");
        setNewCollectionName("");
        setCreatingCollection(false);
      } finally {
        setCreatingBusy(false);
      }
    }
    if (!targetCollectionId) return;

    const ok = await onSave({
      name: trimmedName,
      collectionId: targetCollectionId,
      parentFolderId: targetFolderId,
    });
    if (ok) {
      onClose();
    }
  };

  const canSubmit =
    Boolean(name.trim()) &&
    (creatingCollection ? Boolean(newCollectionName.trim()) : Boolean(collectionId));

  return (
    <Modal label={title} className="save-request-modal" onClose={onClose}>
      <div className="modal-header">
        <div className="modal-title-with-icon">
          <Save size={16} strokeWidth={1.8} aria-hidden="true" />
          <h2>{title}</h2>
        </div>
        <button
          type="button"
          className="icon-ghost-button"
          aria-label="关闭弹窗"
          onClick={onClose}
        >
          <X size={15} strokeWidth={1.8} aria-hidden="true" />
        </button>
      </div>

      <form className="modal-body save-request-form" onSubmit={(event) => void handleSubmit(event)}>
        <label className="field">
          <span>请求名称</span>
          <input
            autoFocus
            type="text"
            aria-label="保存请求名称"
            placeholder="输入请求名称"
            value={name}
            onChange={(event) => setName(event.target.value)}
          />
        </label>

        <div className="field">
          <div className="field-label-row">
            <span>目标集合</span>
            {collections.length > 0 && (
              <button
                type="button"
                className="link-button inline-icon-link"
                onClick={() => setCreatingCollection((open) => !open)}
              >
                <FolderPlus size={13} strokeWidth={1.8} aria-hidden="true" />
                {creatingCollection ? "选择已有集合" : "新建集合"}
              </button>
            )}
          </div>

          {creatingCollection ? (
            <div className="inline-create-collection">
              <input
                type="text"
                aria-label="新建集合名称"
                placeholder="输入新集合名称，例如：用户服务"
                value={newCollectionName}
                onChange={(event) => setNewCollectionName(event.target.value)}
              />
              {collections.length > 0 && (
                <button
                  type="button"
                  className="secondary-button small"
                  disabled={!newCollectionName.trim() || creatingBusy}
                  onClick={() => void handleCreateInlineCollection()}
                >
                  <Plus size={13} strokeWidth={2} aria-hidden="true" />
                  创建并选中
                </button>
              )}
            </div>
          ) : (
            <SelectMenu
              ariaLabel="目标集合"
              value={collectionId}
              options={collectionOptions}
              placeholder="选择集合…"
              leading={<Layers size={13} strokeWidth={1.8} aria-hidden="true" />}
              onChange={handleCollectionChange}
            />
          )}
        </div>

        {!creatingCollection && selectedCollection && (
          <div className="field">
            <span>目标文件夹（可选）</span>
            <SelectMenu
              ariaLabel="目标保存文件夹"
              value={folderId}
              options={folderOptions}
              onChange={setFolderId}
            />
          </div>
        )}

        <div className="modal-footer-actions">
          <button type="button" className="secondary-button" onClick={onClose}>
            取消
          </button>
          <button
            type="submit"
            className="primary-button"
            disabled={!canSubmit || saving || creatingBusy}
          >
            {saving || creatingBusy ? "正在保存…" : "确认保存"}
          </button>
        </div>
      </form>
    </Modal>
  );
}
