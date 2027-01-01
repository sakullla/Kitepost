import { maskValue } from "./lib";
import type { Param } from "./types";

const SECRET_MASK = maskValue("");

export interface UrlParts {
  base: string;
  query: string | null;
  hash: string;
}

export interface QueryPair {
  key: string;
  value: string;
}

/**
 * Split a URL template into base, raw query string (without `?`), and hash
 * fragment (with leading `#`). Handles `{{variable}}` placeholders without
 * failing on invalid RFC 3986 syntax.
 */
export function splitUrlParts(rawUrl: string): UrlParts {
  const hashIndex = rawUrl.indexOf("#");
  const beforeHash = hashIndex >= 0 ? rawUrl.slice(0, hashIndex) : rawUrl;
  const hash = hashIndex >= 0 ? rawUrl.slice(hashIndex) : "";

  const queryIndex = beforeHash.indexOf("?");
  if (queryIndex < 0) {
    return { base: beforeHash, query: null, hash };
  }
  return {
    base: beforeHash.slice(0, queryIndex),
    query: beforeHash.slice(queryIndex + 1),
    hash,
  };
}

/**
 * Percent-decode valid UTF-8 `%XX` sequences while leaving malformed `%`
 * sequences and `{{variable}}` placeholders untouched.
 */
export function safeDecodeQueryComponent(input: string): string {
  if (!input.includes("%")) {
    return input;
  }
  try {
    return decodeURIComponent(input);
  } catch {
    return input.replace(/(?:%[0-9A-Fa-f]{2})+/g, (chunk) => {
      try {
        return decodeURIComponent(chunk);
      } catch {
        return chunk;
      }
    });
  }
}

function escapeQueryLiteral(segment: string, isKey: boolean): string {
  let out = "";
  for (let i = 0; i < segment.length; i += 1) {
    const ch = segment[i];
    if (ch === "%") {
      out += "%25";
    } else if (ch === "&") {
      out += "%26";
    } else if (ch === "#") {
      out += "%23";
    } else if (ch === " ") {
      out += "%20";
    } else if (isKey && ch === "=") {
      out += "%3D";
    } else {
      out += ch;
    }
  }
  return out;
}

/**
 * Format a single query key or value for display in the URL bar, preserving
 * `{{variable}}` segments literally while escaping query delimiter characters
 * (`&`, `#`, `%`, space, and `=` in keys) to avoid corruption or double encoding.
 */
export function formatQueryComponent(input: string, isKey: boolean): string {
  if (!input) return "";
  const templatePattern = /\{\{[^{}]*\}\}/g;
  let result = "";
  let lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = templatePattern.exec(input)) !== null) {
    if (match.index > lastIndex) {
      result += escapeQueryLiteral(input.slice(lastIndex, match.index), isKey);
    }
    result += match[0];
    lastIndex = match.index + match[0].length;
  }
  if (lastIndex < input.length) {
    result += escapeQueryLiteral(input.slice(lastIndex), isKey);
  }
  return result;
}

/**
 * Parse a raw query string (without leading `?`) into key/value pairs.
 */
export function parseQueryString(queryStr: string): QueryPair[] {
  if (!queryStr) return [];
  const pairs: QueryPair[] = [];
  for (const segment of queryStr.split("&")) {
    if (!segment) continue;
    const eqIndex = segment.indexOf("=");
    if (eqIndex >= 0) {
      pairs.push({
        key: safeDecodeQueryComponent(segment.slice(0, eqIndex)),
        value: safeDecodeQueryComponent(segment.slice(eqIndex + 1)),
      });
    } else {
      pairs.push({
        key: safeDecodeQueryComponent(segment),
        value: "",
      });
    }
  }
  return pairs;
}

/**
 * Merge any legacy raw `?query` embedded in `baseUrl` with structured `query`
 * params for display and table editing without mutating the request until edited.
 */
export function mergeLegacyUrlQuery(baseUrl: string, query: Param[]): Param[] {
  const { query: rawQuery } = splitUrlParts(baseUrl);
  if (!rawQuery) {
    return query;
  }
  const legacyPairs = parseQueryString(rawQuery);
  if (legacyPairs.length === 0) {
    return query;
  }
  const legacyParams: Param[] = legacyPairs.map(({ key, value }) => ({
    key,
    value,
    enabled: true,
    secret: false,
  }));
  return [...legacyParams, ...query];
}

/**
 * Combine a base URL with enabled query parameters for display in the URL bar.
 * Preserves any existing raw query on `baseUrl` (for legacy requests), masks
 * `secret: true` parameters so plaintext secrets never leak into the URL bar,
 * and keeps `{{variable}}` syntax readable.
 */
export function formatUrlWithQuery(baseUrl: string, query: Param[]): string {
  const enabled = query.filter((param) => param.enabled && param.key !== "");
  if (enabled.length === 0) {
    return baseUrl;
  }
  const { base, query: existingQuery, hash } = splitUrlParts(baseUrl);
  const serialized = enabled
    .map((param) => {
      const displayValue = param.secret ? SECRET_MASK : param.value;
      return `${formatQueryComponent(param.key, true)}=${formatQueryComponent(displayValue, false)}`;
    })
    .join("&");

  const combinedQuery =
    existingQuery && existingQuery.length > 0 ? `${existingQuery}&${serialized}` : serialized;
  return `${base}?${combinedQuery}${hash}`;
}

/**
 * Synchronize edits made in the URL input back into `(draft.url, draft.query)`:
 * - Stores the base URL (without `?query`) in `url` so `kitepost-core` does not
 *   append query parameters twice when sending.
 * - Preserves all disabled rows in `existingQuery` at their relative positions.
 * - Preserves `secret` flags and original secret values when the URL holds the
 *   mask placeholder (`••••••••`).
 */
export function syncUrlToQuery(
  rawUrl: string,
  existingQuery: Param[],
): { url: string; query: Param[] } {
  const { base, query: queryStr, hash } = splitUrlParts(rawUrl);
  const baseUrl = `${base}${hash}`;

  // Record each disabled row together with how many enabled non-empty rows preceded it.
  const disabledPositions: Array<{ beforeEnabled: number; param: Param }> = [];
  const enabledPool = new Map<string, Param[]>();
  let enabledCount = 0;

  for (const param of existingQuery) {
    if (!param.enabled) {
      disabledPositions.push({ beforeEnabled: enabledCount, param });
    } else if (param.key !== "") {
      enabledCount += 1;
      const list = enabledPool.get(param.key) ?? [];
      list.push(param);
      enabledPool.set(param.key, list);
    }
  }

  if (queryStr === null) {
    return {
      url: baseUrl,
      query: disabledPositions.map((entry) => entry.param),
    };
  }

  const parsedPairs = parseQueryString(queryStr);
  const nextEnabled: Param[] = parsedPairs.map(({ key, value }) => {
    const candidates = enabledPool.get(key);
    let matched: Param | undefined;
    if (candidates && candidates.length > 0) {
      // Prefer exact value match; if value is the secret mask placeholder, prefer
      // matching an existing secret parameter so its real value is preserved.
      const exactIdx = candidates.findIndex((item) => item.value === value);
      if (exactIdx >= 0) {
        matched = candidates.splice(exactIdx, 1)[0];
      } else if (value === SECRET_MASK) {
        const secretIdx = candidates.findIndex((item) => item.secret);
        if (secretIdx >= 0) {
          matched = candidates.splice(secretIdx, 1)[0];
        } else {
          matched = candidates.shift();
        }
      } else {
        matched = candidates.shift();
      }
    }
    const secret = matched?.secret ?? false;
    const resolvedValue =
      secret && value === SECRET_MASK && matched ? matched.value : value;
    return {
      key,
      value: resolvedValue,
      enabled: true,
      secret,
    };
  });

  // Interleave preserved disabled rows at their original relative positions.
  const merged: Param[] = [];
  let disabledCursor = 0;
  for (let i = 0; i <= nextEnabled.length; i += 1) {
    while (
      disabledCursor < disabledPositions.length &&
      (i === nextEnabled.length || disabledPositions[disabledCursor].beforeEnabled <= i)
    ) {
      merged.push(disabledPositions[disabledCursor].param);
      disabledCursor += 1;
    }
    if (i < nextEnabled.length) {
      merged.push(nextEnabled[i]);
    }
  }

  return {
    url: baseUrl,
    query: merged,
  };
}

/**
 * Strip any raw `?query` that may already be embedded in `url` when the user
 * edits query parameters in the table, preventing stale query segments in `url`
 * from duplicating with `query`.
 */
export function stripRawQueryFromUrl(rawUrl: string): string {
  const { base, hash } = splitUrlParts(rawUrl);
  return `${base}${hash}`;
}

/**
 * Detect whether pasted text looks like a shell `curl` command.
 */
export function isCurlCommand(text: string): boolean {
  const trimmed = text.trim();
  if (!trimmed) return false;
  return /^(?:\$\s*)?curl(?:\s+|$)/i.test(trimmed) && /\s/.test(trimmed);
}
