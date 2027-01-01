/**
 * Pure TypeScript, zero-dependency JSONPath evaluator & assertion generator
 * for real-time JSON response filtering and one-click pm.test generation.
 *
 * Supported syntax:
 *   - Root: `$`
 *   - Dot property: `$.a.b`, `$.items`
 *   - Bracket property: `$['user-name']`, `$["a.b"]`
 *   - Array index (including negative): `$.items[0]`, `$.items[-1]`
 *   - Array slice: `$.items[0:2]`, `$.items[:3]`, `$.items[1:]`, `$.items[::2]`
 *   - Wildcards: `$.*`, `$[*]`, `$.items[*].id`
 *   - Unions: `$.items[0,2]`, `$['a','b']`
 *   - Recursive descent: `$..id`, `$..items[*].name`, `$..['token']`
 *   - Basic filters: `$.items[?(@.active == true)]`, `$.items[?(@.id > 1)]`,
 *     `$.items[?(@.name == "alice")]`, `$.items[?(@.token)]`
 */

export interface JsonPathMatch {
  path: string;
  value: unknown;
}

export type JsonPathEvalResult =
  | {
      ok: true;
      matches: JsonPathMatch[];
      values: unknown[];
      isMultiSelector: boolean;
    }
  | {
      ok: false;
      error: string;
    };

type FilterOperator = "==" | "!=" | ">" | ">=" | "<" | "<=";

interface FilterExpr {
  pathTokens: (string | number)[];
  op?: FilterOperator;
  literal?: unknown;
}

type Segment =
  | { kind: "prop"; key: string }
  | { kind: "index"; index: number }
  | { kind: "wildcard" }
  | { kind: "slice"; start: number | null; end: number | null; step: number }
  | { kind: "union"; items: Array<{ kind: "prop"; key: string } | { kind: "index"; index: number }> }
  | { kind: "recursive"; target: { kind: "prop"; key: string } | { kind: "wildcard" } }
  | { kind: "filter"; expr: FilterExpr };

const SIMPLE_IDENTIFIER_RE = /^[A-Za-z_$][A-Za-z0-9_$]*$/;

export function formatJsonPathSegment(parentPath: string, key: string | number): string {
  if (typeof key === "number") {
    return `${parentPath}[${key}]`;
  }
  if (SIMPLE_IDENTIFIER_RE.test(key)) {
    return `${parentPath}.${key}`;
  }
  const escaped = key.replace(/\\/g, "\\\\").replace(/'/g, "\\'");
  return `${parentPath}['${escaped}']`;
}

function readQuotedString(input: string, start: number): { value: string; next: number } | { error: string } {
  const quote = input[start];
  let i = start + 1;
  let out = "";
  while (i < input.length) {
    const ch = input[i];
    if (ch === "\\") {
      if (i + 1 >= input.length) {
        return { error: "字符串转义未结束" };
      }
      const next = input[i + 1];
      if (next === "n") out += "\n";
      else if (next === "r") out += "\r";
      else if (next === "t") out += "\t";
      else out += next;
      i += 2;
      continue;
    }
    if (ch === quote) {
      return { value: out, next: i + 1 };
    }
    out += ch;
    i += 1;
  }
  return { error: "引号未闭合" };
}

function parseFilterLiteral(raw: string): { ok: true; value: unknown } | { ok: false; error: string } {
  const trimmed = raw.trim();
  if (!trimmed) return { ok: false, error: "过滤条件缺少比较值" };
  if ((trimmed.startsWith("'") && trimmed.endsWith("'")) || (trimmed.startsWith('"') && trimmed.endsWith('"'))) {
    const parsed = readQuotedString(trimmed, 0);
    if ("error" in parsed || parsed.next !== trimmed.length) {
      return { ok: false, error: "过滤条件字符串字面量无效" };
    }
    return { ok: true, value: parsed.value };
  }
  if (trimmed === "true") return { ok: true, value: true };
  if (trimmed === "false") return { ok: true, value: false };
  if (trimmed === "null") return { ok: true, value: null };
  if (/^-?\d+(?:\.\d+)?$/.test(trimmed)) {
    return { ok: true, value: Number(trimmed) };
  }
  return { ok: false, error: `不支持的过滤值：${trimmed}` };
}

function parseRelativePath(raw: string): { ok: true; tokens: (string | number)[] } | { ok: false; error: string } {
  const trimmed = raw.trim();
  if (!trimmed.startsWith("@")) {
    return { ok: false, error: "过滤条件必须以 @ 开头" };
  }
  const tokens: (string | number)[] = [];
  let i = 1;
  while (i < trimmed.length) {
    if (trimmed[i] === ".") {
      i += 1;
      const start = i;
      while (i < trimmed.length && /[A-Za-z0-9_$-]/.test(trimmed[i])) i += 1;
      if (i === start) return { ok: false, error: "过滤路径缺少属性名" };
      tokens.push(trimmed.slice(start, i));
    } else if (trimmed[i] === "[") {
      i += 1;
      while (i < trimmed.length && /\s/.test(trimmed[i])) i += 1;
      if (trimmed[i] === "'" || trimmed[i] === '"') {
        const str = readQuotedString(trimmed, i);
        if ("error" in str) return { ok: false, error: str.error };
        tokens.push(str.value);
        i = str.next;
      } else {
        const numStart = i;
        while (i < trimmed.length && /[-0-9]/.test(trimmed[i])) i += 1;
        const numStr = trimmed.slice(numStart, i);
        if (!/^-?\d+$/.test(numStr)) return { ok: false, error: "过滤路径索引无效" };
        tokens.push(Number(numStr));
      }
      while (i < trimmed.length && /\s/.test(trimmed[i])) i += 1;
      if (trimmed[i] !== "]") return { ok: false, error: "过滤路径缺少 ]" };
      i += 1;
    } else {
      return { ok: false, error: `过滤路径存在非法字符：${trimmed.slice(i)}` };
    }
  }
  return { ok: true, tokens };
}

function parseFilterExpression(inner: string): { ok: true; expr: FilterExpr } | { ok: false; error: string } {
  let body = inner.trim();
  if (body.startsWith("(") && body.endsWith(")")) {
    body = body.slice(1, -1).trim();
  }
  if (!body) {
    return { ok: false, error: "过滤表达式不能为空" };
  }

  // Locate comparison operator outside quotes.
  const ops: FilterOperator[] = ["==", "!=", ">=", "<=", ">", "<"];
  let inQuote: string | null = null;
  let foundOp: FilterOperator | null = null;
  let opIndex = -1;

  for (let i = 0; i < body.length; i += 1) {
    const ch = body[i];
    if (inQuote) {
      if (ch === "\\") {
        i += 1;
      } else if (ch === inQuote) {
        inQuote = null;
      }
      continue;
    }
    if (ch === "'" || ch === '"') {
      inQuote = ch;
      continue;
    }
    for (const op of ops) {
      if (body.startsWith(op, i)) {
        foundOp = op;
        opIndex = i;
        break;
      }
    }
    if (foundOp) break;
  }

  if (!foundOp) {
    const pathRes = parseRelativePath(body);
    if (!pathRes.ok) return pathRes;
    return { ok: true, expr: { pathTokens: pathRes.tokens } };
  }

  const lhs = body.slice(0, opIndex).trim();
  const rhs = body.slice(opIndex + foundOp.length).trim();
  const pathRes = parseRelativePath(lhs);
  if (!pathRes.ok) return pathRes;
  const litRes = parseFilterLiteral(rhs);
  if (!litRes.ok) return litRes;
  return {
    ok: true,
    expr: {
      pathTokens: pathRes.tokens,
      op: foundOp,
      literal: litRes.value,
    },
  };
}

function parseJsonPath(
  rawExpression: string,
): { ok: true; segments: Segment[]; isMultiSelector: boolean } | { ok: false; error: string } {
  const expr = rawExpression.trim();
  if (!expr) {
    return { ok: false, error: "请输入 JSONPath 表达式（以 $ 开头）" };
  }
  if (!expr.startsWith("$")) {
    return { ok: false, error: "JSONPath 必须以 $ 开头，例如 $.data.items[*].id" };
  }

  const segments: Segment[] = [];
  let isMultiSelector = false;
  let i = 1;

  while (i < expr.length) {
    const ch = expr[i];

    // Recursive descent: `..`
    if (ch === "." && expr[i + 1] === ".") {
      isMultiSelector = true;
      i += 2;
      if (i >= expr.length) {
        return { ok: false, error: "递归下降 .. 后缺少属性名或通配符" };
      }
      if (expr[i] === "*") {
        segments.push({ kind: "recursive", target: { kind: "wildcard" } });
        i += 1;
        continue;
      }
      if (expr[i] === "[") {
        // Parse bracketed key after `..`
        i += 1;
        while (i < expr.length && /\s/.test(expr[i])) i += 1;
        if (expr[i] === "'" || expr[i] === '"') {
          const str = readQuotedString(expr, i);
          if ("error" in str) return { ok: false, error: str.error };
          i = str.next;
          while (i < expr.length && /\s/.test(expr[i])) i += 1;
          if (expr[i] !== "]") return { ok: false, error: "方括号未闭合" };
          i += 1;
          segments.push({ kind: "recursive", target: { kind: "prop", key: str.value } });
          continue;
        }
        return { ok: false, error: "递归下降后仅支持属性名、* 或 ['key']" };
      }
      const start = i;
      while (i < expr.length && expr[i] !== "." && expr[i] !== "[") i += 1;
      const key = expr.slice(start, i).trim();
      if (!key || /\s/.test(key)) {
        return { ok: false, error: `无效的递归属性名：${key || "(空)"}` };
      }
      segments.push({ kind: "recursive", target: { kind: "prop", key } });
      continue;
    }

    // Dot child: `.key` or `.*`
    if (ch === ".") {
      i += 1;
      if (i >= expr.length) {
        return { ok: false, error: "点号 . 后缺少属性名" };
      }
      if (expr[i] === "*") {
        isMultiSelector = true;
        segments.push({ kind: "wildcard" });
        i += 1;
        continue;
      }
      const start = i;
      while (i < expr.length && expr[i] !== "." && expr[i] !== "[") i += 1;
      const key = expr.slice(start, i);
      if (!key || /[\s\]}]/.test(key)) {
        return { ok: false, error: `无效的属性名：${key || "(空)"}` };
      }
      segments.push({ kind: "prop", key });
      continue;
    }

    // Bracket expression: `[...]`
    if (ch === "[") {
      i += 1;
      // Find matching closing `]` respecting quotes and parentheses.
      let depth = 1;
      let inQuote: string | null = null;
      const contentStart = i;
      while (i < expr.length && depth > 0) {
        const cur = expr[i];
        if (inQuote) {
          if (cur === "\\") {
            i += 2;
            continue;
          }
          if (cur === inQuote) {
            inQuote = null;
          }
        } else {
          if (cur === "'" || cur === '"') inQuote = cur;
          else if (cur === "[") depth += 1;
          else if (cur === "]") depth -= 1;
        }
        i += 1;
      }
      if (depth !== 0) {
        return { ok: false, error: "方括号 [ 未闭合" };
      }
      const inner = expr.slice(contentStart, i - 1).trim();
      if (!inner) {
        return { ok: false, error: "方括号内不能为空" };
      }

      if (inner === "*") {
        isMultiSelector = true;
        segments.push({ kind: "wildcard" });
        continue;
      }

      // Filter expression `[?(...)]`
      if (inner.startsWith("?")) {
        isMultiSelector = true;
        const filterRes = parseFilterExpression(inner.slice(1));
        if (!filterRes.ok) return filterRes;
        segments.push({ kind: "filter", expr: filterRes.expr });
        continue;
      }

      // Slice `[start:end:step]` (only when not quoted)
      if (!inner.startsWith("'") && !inner.startsWith('"') && inner.includes(":") && !inner.includes(",")) {
        const parts = inner.split(":");
        if (parts.length < 2 || parts.length > 3) {
          return { ok: false, error: `无效的数组切片语法：[${inner}]` };
        }
        const parseOptInt = (val: string): number | null | "bad" => {
          const t = val.trim();
          if (t === "") return null;
          if (!/^-?\d+$/.test(t)) return "bad";
          return Number(t);
        };
        const s = parseOptInt(parts[0]);
        const e = parseOptInt(parts[1]);
        const st = parts.length === 3 ? parseOptInt(parts[2]) : null;
        if (s === "bad" || e === "bad" || st === "bad" || st === 0) {
          return { ok: false, error: `无效的数组切片参数：[${inner}]` };
        }
        isMultiSelector = true;
        segments.push({ kind: "slice", start: s, end: e, step: st ?? 1 });
        continue;
      }

      // Single item or comma-separated union
      const unionItems: Array<{ kind: "prop"; key: string } | { kind: "index"; index: number }> = [];
      let pos = 0;
      while (pos < inner.length) {
        while (pos < inner.length && /\s/.test(inner[pos])) pos += 1;
        if (pos >= inner.length) break;
        if (inner[pos] === "'" || inner[pos] === '"') {
          const str = readQuotedString(inner, pos);
          if ("error" in str) return { ok: false, error: str.error };
          unionItems.push({ kind: "prop", key: str.value });
          pos = str.next;
        } else {
          const tokenStart = pos;
          while (pos < inner.length && inner[pos] !== ",") pos += 1;
          const token = inner.slice(tokenStart, pos).trim();
          if (!/^-?\d+$/.test(token)) {
            return { ok: false, error: `无效的索引或键名：${token}` };
          }
          unionItems.push({ kind: "index", index: Number(token) });
        }
        while (pos < inner.length && /\s/.test(inner[pos])) pos += 1;
        if (pos < inner.length) {
          if (inner[pos] !== ",") {
            return { ok: false, error: `方括号语法错误：[${inner}]` };
          }
          pos += 1;
        }
      }

      if (unionItems.length === 0) {
        return { ok: false, error: "方括号内不能为空" };
      }
      if (unionItems.length === 1) {
        segments.push(unionItems[0]);
      } else {
        isMultiSelector = true;
        segments.push({ kind: "union", items: unionItems });
      }
      continue;
    }

    return { ok: false, error: `无法解析的位置：${expr.slice(i)}` };
  }

  return { ok: true, segments, isMultiSelector };
}

function readRelativeValue(root: unknown, tokens: (string | number)[]): unknown {
  let cur: unknown = root;
  for (const token of tokens) {
    if (cur === null || cur === undefined || typeof cur !== "object") {
      return undefined;
    }
    if (Array.isArray(cur)) {
      if (typeof token !== "number") return undefined;
      const idx = token < 0 ? cur.length + token : token;
      cur = cur[idx];
    } else {
      cur = (cur as Record<string, unknown>)[String(token)];
    }
  }
  return cur;
}

function matchesFilter(item: unknown, expr: FilterExpr): boolean {
  const actual = readRelativeValue(item, expr.pathTokens);
  if (!expr.op) {
    return Boolean(actual);
  }
  const target = expr.literal;
  switch (expr.op) {
    case "==":
      return actual === target;
    case "!=":
      return actual !== target;
    case ">":
      return typeof actual === "number" && typeof target === "number" && actual > target;
    case ">=":
      return typeof actual === "number" && typeof target === "number" && actual >= target;
    case "<":
      return typeof actual === "number" && typeof target === "number" && actual < target;
    case "<=":
      return typeof actual === "number" && typeof target === "number" && actual <= target;
  }
}

function collectRecursive(
  node: JsonPathMatch,
  target: { kind: "prop"; key: string } | { kind: "wildcard" },
  out: JsonPathMatch[],
): void {
  const val = node.value;
  if (val === null || val === undefined || typeof val !== "object") {
    return;
  }
  if (Array.isArray(val)) {
    for (let idx = 0; idx < val.length; idx += 1) {
      const child: JsonPathMatch = {
        path: formatJsonPathSegment(node.path, idx),
        value: val[idx],
      };
      if (target.kind === "wildcard") {
        out.push(child);
      }
      collectRecursive(child, target, out);
    }
    return;
  }
  for (const [k, v] of Object.entries(val as Record<string, unknown>)) {
    const child: JsonPathMatch = {
      path: formatJsonPathSegment(node.path, k),
      value: v,
    };
    if (target.kind === "wildcard" || target.key === k) {
      out.push(child);
    }
    collectRecursive(child, target, out);
  }
}

function applySegment(nodes: JsonPathMatch[], segment: Segment): JsonPathMatch[] {
  const next: JsonPathMatch[] = [];

  for (const node of nodes) {
    const val = node.value;
    switch (segment.kind) {
      case "prop": {
        if (val && typeof val === "object" && !Array.isArray(val)) {
          const rec = val as Record<string, unknown>;
          if (Object.prototype.hasOwnProperty.call(rec, segment.key)) {
            next.push({
              path: formatJsonPathSegment(node.path, segment.key),
              value: rec[segment.key],
            });
          }
        }
        break;
      }
      case "index": {
        if (Array.isArray(val)) {
          const idx = segment.index < 0 ? val.length + segment.index : segment.index;
          if (idx >= 0 && idx < val.length) {
            next.push({
              path: formatJsonPathSegment(node.path, idx),
              value: val[idx],
            });
          }
        }
        break;
      }
      case "wildcard": {
        if (Array.isArray(val)) {
          for (let idx = 0; idx < val.length; idx += 1) {
            next.push({
              path: formatJsonPathSegment(node.path, idx),
              value: val[idx],
            });
          }
        } else if (val && typeof val === "object") {
          for (const [k, v] of Object.entries(val as Record<string, unknown>)) {
            next.push({
              path: formatJsonPathSegment(node.path, k),
              value: v,
            });
          }
        }
        break;
      }
      case "slice": {
        if (Array.isArray(val)) {
          const len = val.length;
          const step = segment.step;
          const normalize = (n: number) => {
            const v = n < 0 ? len + n : n;
            return Math.max(0, Math.min(len, v));
          };
          if (step > 0) {
            const start = segment.start === null ? 0 : normalize(segment.start);
            const end = segment.end === null ? len : normalize(segment.end);
            for (let idx = start; idx < end; idx += step) {
              next.push({ path: formatJsonPathSegment(node.path, idx), value: val[idx] });
            }
          } else {
            const start =
              segment.start === null
                ? len - 1
                : Math.min(len - 1, Math.max(-1, segment.start < 0 ? len + segment.start : segment.start));
            const end =
              segment.end === null
                ? -1
                : Math.min(len - 1, Math.max(-1, segment.end < 0 ? len + segment.end : segment.end));
            for (let idx = start; idx > end; idx += step) {
              next.push({ path: formatJsonPathSegment(node.path, idx), value: val[idx] });
            }
          }
        }
        break;
      }
      case "union": {
        for (const item of segment.items) {
          next.push(...applySegment([node], item));
        }
        break;
      }
      case "recursive": {
        collectRecursive(node, segment.target, next);
        break;
      }
      case "filter": {
        if (Array.isArray(val)) {
          for (let idx = 0; idx < val.length; idx += 1) {
            if (matchesFilter(val[idx], segment.expr)) {
              next.push({
                path: formatJsonPathSegment(node.path, idx),
                value: val[idx],
              });
            }
          }
        } else if (val && typeof val === "object") {
          for (const [k, v] of Object.entries(val as Record<string, unknown>)) {
            if (matchesFilter(v, segment.expr)) {
              next.push({
                path: formatJsonPathSegment(node.path, k),
                value: v,
              });
            }
          }
        }
        break;
      }
    }
  }

  return next;
}

export function evaluateJsonPath(data: unknown, expression: string): JsonPathEvalResult {
  const parsed = parseJsonPath(expression);
  if (!parsed.ok) {
    return parsed;
  }

  let current: JsonPathMatch[] = [{ path: "$", value: data }];
  for (const segment of parsed.segments) {
    current = applySegment(current, segment);
    if (current.length === 0) break;
  }

  return {
    ok: true,
    matches: current,
    values: current.map((item) => item.value),
    isMultiSelector: parsed.isMultiSelector,
  };
}

/**
 * Convert a definite JSONPath (e.g. `$.data.items[0]['user-name']`) into a safe
 * JS accessor expression against `data` (e.g. `data?.data?.items?.[0]?.["user-name"]`).
 */
export function jsonPathToJsAccessor(jsonPath: string, rootVar = "data"): string {
  const parsed = parseJsonPath(jsonPath);
  if (!parsed.ok) {
    return rootVar;
  }
  let expr = rootVar;
  for (const seg of parsed.segments) {
    if (seg.kind === "prop") {
      if (SIMPLE_IDENTIFIER_RE.test(seg.key)) {
        expr += `?.${seg.key}`;
      } else {
        expr += `?.[${JSON.stringify(seg.key)}]`;
      }
    } else if (seg.kind === "index") {
      expr += `?.[${seg.index}]`;
    }
  }
  return expr;
}

/**
 * Build a runnable `pm.test(...)` assertion script for Kitepost's script sandbox.
 */
export function buildAssertionSnippet(jsonPath: string, value: unknown): string {
  const accessor = jsonPathToJsAccessor(jsonPath, "data");
  const expectedLiteral = JSON.stringify(value, null, 2);
  const testName = `校验 ${jsonPath}`;
  return [
    `pm.test(${JSON.stringify(testName)}, () => {`,
    `  const data = pm.response.json();`,
    `  pm.expect(${accessor}).to.eql(${expectedLiteral});`,
    `});`,
  ].join("\n");
}

/**
 * Suggest a clean environment variable name from a JSONPath leaf key.
 */
export function suggestVariableNameFromPath(jsonPath: string): string {
  const parsed = parseJsonPath(jsonPath);
  if (parsed.ok && parsed.segments.length > 0) {
    for (let i = parsed.segments.length - 1; i >= 0; i -= 1) {
      const seg = parsed.segments[i];
      if (seg.kind === "prop") {
        const cleaned = seg.key.replace(/[^A-Za-z0-9_]/g, "_").replace(/^_+/, "");
        if (cleaned) return cleaned;
      }
    }
  }
  return "extracted_value";
}
