import type { Collection, Environment, Folder, Variable } from "./types";

export const REDACTED_VALUE = "***REDACTED***";
const MAX_RESOLVE_DEPTH = 32;

export type VariableSourceKind = "environment" | "folder" | "collection";

export type VariableTokenStatus = "resolved" | "secret" | "missing" | "dynamic";

export interface DynamicVariableInfo {
  key: string;
  label: string;
  description: string;
  example: string;
}

export const BUILTIN_DYNAMIC_VARIABLES: readonly DynamicVariableInfo[] = [
  {
    key: "$uuid",
    label: "UUID v4",
    description: "发送时动态生成随机 UUID v4",
    example: "550e8400-e29b-41d4-a716-446655440000",
  },
  {
    key: "$guid",
    label: "GUID",
    description: "发送时动态生成随机 UUID v4（$uuid 别名）",
    example: "550e8400-e29b-41d4-a716-446655440000",
  },
  {
    key: "$timestamp",
    label: "Unix 秒级时间戳",
    description: "发送时动态生成当前 Unix 时间戳（秒）",
    example: "1735689600",
  },
  {
    key: "$timestampMs",
    label: "Unix 毫秒时间戳",
    description: "发送时动态生成当前 Unix 时间戳（毫秒）",
    example: "1735689600123",
  },
  {
    key: "$isoTimestamp",
    label: "ISO 8601 UTC 时间",
    description: "发送时动态生成 RFC 3339 UTC 时间",
    example: "2027-01-01T00:00:00.000Z",
  },
  {
    key: "$randomInt",
    label: "随机整数",
    description: "发送时动态生成 0–1000 随机整数",
    example: "427",
  },
  {
    key: "$randomString",
    label: "随机字符串",
    description: "发送时动态生成 16 位字母数字串",
    example: "aB9xK2mP7qR4tW1z",
  },
  {
    key: "$randomEmail",
    label: "随机邮箱",
    description: "发送时动态生成随机测试邮箱",
    example: "user_a8f2k9m1@example.com",
  },
  {
    key: "$randomBoolean",
    label: "随机布尔值",
    description: "发送时动态生成 true 或 false",
    example: "true",
  },
];

const DYNAMIC_VAR_MAP = new Map<string, DynamicVariableInfo>(
  BUILTIN_DYNAMIC_VARIABLES.map((item) => [item.key, item]),
);

export function getDynamicVariableInfo(name: string): DynamicVariableInfo | undefined {
  return DYNAMIC_VAR_MAP.get(name);
}

export function isBuiltinDynamicVariable(name: string): boolean {
  return DYNAMIC_VAR_MAP.has(name);
}

export function filterDynamicVariables(query: string): DynamicVariableInfo[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return [...BUILTIN_DYNAMIC_VARIABLES];
  const matches = BUILTIN_DYNAMIC_VARIABLES.filter(
    (item) =>
      item.key.toLowerCase().includes(needle) ||
      item.label.toLowerCase().includes(needle) ||
      item.description.toLowerCase().includes(needle),
  );
  matches.sort((a, b) => {
    const aKey = a.key.toLowerCase();
    const bKey = b.key.toLowerCase();
    const aPrefix = aKey.startsWith(needle) || aKey.slice(1).startsWith(needle) ? 0 : 1;
    const bPrefix = bKey.startsWith(needle) || bKey.slice(1).startsWith(needle) ? 0 : 1;
    if (aPrefix !== bPrefix) return aPrefix - bPrefix;
    return a.key.localeCompare(b.key);
  });
  return matches;
}

export interface ClassifiedVariableToken {
  name: string;
  status: VariableTokenStatus;
  secret: boolean;
  resolved?: ResolvedVariable;
  dynamic?: DynamicVariableInfo;
}

/**
 * Classify a `{{name}}` token using exact `kitepost-core::template` precedence:
 * 1. User-defined variable in scope (shadows built-in dynamic variables)
 * 2. Built-in dynamic variable (`$uuid`, `$timestamp`, etc.)
 * 3. Missing variable (including unknown `$foo` variables)
 */
export function classifyVariableToken(
  name: string,
  scope?: Map<string, ResolvedVariable>,
  fieldSecret = false,
): ClassifiedVariableToken {
  const resolved = scope?.get(name);
  if (resolved) {
    const secret = fieldSecret || resolved.secret;
    return {
      name,
      status: secret ? "secret" : "resolved",
      secret,
      resolved,
    };
  }
  const dynamic = getDynamicVariableInfo(name);
  if (dynamic) {
    return {
      name,
      status: "dynamic",
      secret: fieldSecret,
      dynamic,
    };
  }
  return {
    name,
    status: "missing",
    secret: false,
  };
}

export interface ResolvedVariable {
  key: string;
  rawValue: string;
  /** Resolved string value. Never render directly when `secret` is true. */
  resolvedValue: string;
  /** True if this variable or any nested variable it references is secret. */
  secret: boolean;
  sourceKind: VariableSourceKind;
  sourceName: string;
  sourceLabel: string;
  sourceId: string;
  hasCycle?: boolean;
  missingDeps?: string[];
}

export interface TemplateToken {
  type: "text" | "variable";
  text: string;
  name?: string;
  start: number;
  end: number;
}

export interface CompletionTrigger {
  query: string;
  start: number;
  end: number;
}

/**
 * Scan `input` for `{{name}}` variable placeholders using the same matching
 * semantics as `kitepost-core::template`.
 */
export function parseTemplateTokens(input: string): TemplateToken[] {
  if (!input) return [];
  const tokens: TemplateToken[] = [];
  let index = 0;
  let textStart = 0;

  const pushText = (end: number) => {
    if (end > textStart) {
      tokens.push({
        type: "text",
        text: input.slice(textStart, end),
        start: textStart,
        end,
      });
    }
  };

  while (index < input.length) {
    if (input[index] === "{" && input[index + 1] === "{") {
      const closeIndex = input.indexOf("}}", index + 2);
      if (closeIndex >= 0) {
        const inner = input.slice(index + 2, closeIndex);
        const name = inner.trim();
        if (name.length > 0 && !inner.includes("{") && !inner.includes("}")) {
          pushText(index);
          const end = closeIndex + 2;
          tokens.push({
            type: "variable",
            text: input.slice(index, end),
            name,
            start: index,
            end,
          });
          index = end;
          textStart = end;
          continue;
        }
      }
    }
    index += 1;
  }

  pushText(input.length);
  return tokens;
}

export function extractVariableNames(input: string): string[] {
  const seen = new Set<string>();
  const names: string[] = [];
  for (const token of parseTemplateTokens(input)) {
    if (token.type === "variable" && token.name && !seen.has(token.name)) {
      seen.add(token.name);
      names.push(token.name);
    }
  }
  return names;
}

interface RawScopeEntry {
  key: string;
  value: string;
  secret: boolean;
  sourceKind: VariableSourceKind;
  sourceName: string;
  sourceLabel: string;
  sourceId: string;
}

function applyLayer(
  map: Map<string, RawScopeEntry>,
  variables: Variable[],
  sourceKind: VariableSourceKind,
  sourceName: string,
  sourceId: string,
) {
  const kindPrefix =
    sourceKind === "environment" ? "环境" : sourceKind === "folder" ? "文件夹" : "集合";
  const sourceLabel = `${kindPrefix} · ${sourceName}`;
  for (const variable of variables) {
    if (!variable.enabled || !variable.key.trim()) continue;
    const key = variable.key;
    map.set(key, {
      key,
      value: variable.value,
      secret: variable.secret,
      sourceKind,
      sourceName,
      sourceLabel,
      sourceId,
    });
  }
}

/**
 * Build the effective edit-time variable scope map matching `kitepost-core`
 * precedence: active environment → innermost folder → ... → outermost folder → collection.
 *
 * Performs recursive expansion with cycle detection and secret taint propagation
 * so a non-secret variable referencing a secret variable is also treated as secret
 * during preview.
 */
export function resolveScopeMap(params: {
  environments: Environment[];
  activeEnvironmentId: string | null;
  collection?: Collection | null;
  folders?: Folder[];
}): Map<string, ResolvedVariable> {
  const raw = new Map<string, RawScopeEntry>();

  // Lowest priority first: collection -> outer..inner folders -> active environment.
  if (params.collection) {
    applyLayer(
      raw,
      params.collection.variables,
      "collection",
      params.collection.name,
      params.collection.id,
    );
  }
  if (params.folders && params.folders.length > 0) {
    for (const folder of params.folders) {
      applyLayer(raw, folder.variables, "folder", folder.name, folder.id);
    }
  }
  if (params.activeEnvironmentId) {
    const activeEnv = params.environments.find((env) => env.id === params.activeEnvironmentId);
    if (activeEnv) {
      applyLayer(raw, activeEnv.variables, "environment", activeEnv.name, activeEnv.id);
    }
  }

  const expand = (
    text: string,
    stack: string[],
  ): { value: string; secret: boolean; hasCycle: boolean; missingDeps: string[] } => {
    if (stack.length > MAX_RESOLVE_DEPTH) {
      return { value: text, secret: false, hasCycle: true, missingDeps: [] };
    }
    const tokens = parseTemplateTokens(text);
    if (tokens.length === 0) {
      return { value: text, secret: false, hasCycle: false, missingDeps: [] };
    }
    let out = "";
    let taintedSecret = false;
    let hasCycle = false;
    const missingDeps: string[] = [];

    for (const token of tokens) {
      if (token.type === "text" || !token.name) {
        out += token.text;
        continue;
      }
      const refName = token.name;
      if (stack.includes(refName)) {
        hasCycle = true;
        out += token.text;
        continue;
      }
      const entry = raw.get(refName);
      if (!entry) {
        if (!missingDeps.includes(refName)) {
          missingDeps.push(refName);
        }
        out += token.text;
        continue;
      }
      if (entry.secret) {
        taintedSecret = true;
      }
      const nested = expand(entry.value, [...stack, refName]);
      if (nested.secret) taintedSecret = true;
      if (nested.hasCycle) hasCycle = true;
      for (const dep of nested.missingDeps) {
        if (!missingDeps.includes(dep)) missingDeps.push(dep);
      }
      out += nested.value;
    }

    return { value: out, secret: taintedSecret, hasCycle, missingDeps };
  };

  const resolved = new Map<string, ResolvedVariable>();
  for (const [key, entry] of raw.entries()) {
    const expanded = expand(entry.value, [key]);
    const effectiveSecret = entry.secret || expanded.secret;
    resolved.set(key, {
      key,
      rawValue: entry.value,
      // Avoid even storing plaintext in `resolvedValue` when tainted secret.
      resolvedValue: effectiveSecret ? REDACTED_VALUE : expanded.value,
      secret: effectiveSecret,
      sourceKind: entry.sourceKind,
      sourceName: entry.sourceName,
      sourceLabel: entry.sourceLabel,
      sourceId: entry.sourceId,
      hasCycle: expanded.hasCycle || undefined,
      missingDeps: expanded.missingDeps.length > 0 ? expanded.missingDeps : undefined,
    });
  }

  return resolved;
}

/**
 * Return a strictly safe display string for variable previews and autocompletion.
 * Never returns plaintext for secret variables or secret fields.
 */
export function getSafePreviewValue(
  variable: ResolvedVariable,
  fieldSecret = false,
): { text: string; redacted: boolean } {
  if (fieldSecret || variable.secret) {
    return { text: REDACTED_VALUE, redacted: true };
  }
  if (variable.hasCycle) {
    return { text: "（存在循环引用）", redacted: false };
  }
  return { text: variable.resolvedValue, redacted: false };
}

/**
 * Detect whether the cursor sits inside an unclosed `{{...` template trigger.
 */
export function findCompletionTrigger(text: string, cursorPos: number): CompletionTrigger | null {
  const safePos = Math.max(0, Math.min(cursorPos, text.length));
  const before = text.slice(0, safePos);
  const openIdx = before.lastIndexOf("{{");
  if (openIdx < 0) return null;
  const between = before.slice(openIdx + 2);
  if (between.includes("}}") || between.includes("{") || between.includes("}")) {
    return null;
  }
  // If `}}` immediately follows cursor, consume it when inserting completion.
  let end = safePos;
  if (text.slice(safePos, safePos + 2) === "}}") {
    end = safePos + 2;
  }
  return {
    query: between.trimStart(),
    start: openIdx,
    end,
  };
}

const SOURCE_RANK: Record<VariableSourceKind, number> = {
  environment: 0,
  folder: 1,
  collection: 2,
};

export function filterScopeVariables(
  scope: Map<string, ResolvedVariable>,
  query: string,
): ResolvedVariable[] {
  const needle = query.trim().toLowerCase();
  const list = Array.from(scope.values()).filter((item) =>
    needle ? item.key.toLowerCase().includes(needle) : true,
  );
  list.sort((a, b) => {
    if (needle) {
      const aPrefix = a.key.toLowerCase().startsWith(needle) ? 0 : 1;
      const bPrefix = b.key.toLowerCase().startsWith(needle) ? 0 : 1;
      if (aPrefix !== bPrefix) return aPrefix - bPrefix;
    }
    const rankDiff = SOURCE_RANK[a.sourceKind] - SOURCE_RANK[b.sourceKind];
    if (rankDiff !== 0) return rankDiff;
    return a.key.localeCompare(b.key);
  });
  return list;
}

export function sourceKindShortLabel(kind: VariableSourceKind): string {
  switch (kind) {
    case "environment":
      return "环境";
    case "folder":
      return "文件夹";
    case "collection":
      return "集合";
  }
}
