#!/usr/bin/env node
// Minimal local loopback test server for the Kitepost acceptance samples.
//
// It only uses Node.js standard library modules, binds to 127.0.0.1 by default
// and never talks to the network. Endpoints:
//
//   GET  /health             -> 200 {"ok":true}
//   POST /login              -> requires `X-Client: web`, returns {"token":...}
//   GET  /me                 -> requires `Authorization: Bearer <token>`, returns {"id":7,...}
//   GET  /secure             -> requires matching `X-Api-Key`, returns {"ok":true}
//   ANY  /echo               -> echoes method, path, query, headers and body
//   GET  /error/401          -> 401 JSON error body
//   GET  /error/500          -> 500 JSON error body
//   GET  /error/<code>       -> arbitrary 400-599 JSON error body
//   GET  /slow?ms=500        -> delayed 200 response (for timeout/cancel checks)
//   GET  /__requests         -> recorded requests (for assertions)
//   POST /__requests/reset   -> clear recorded requests
//   POST /__shutdown         -> respond then gracefully close the listener
//
// Run directly:
//   node examples/acceptance/server.mjs --port 8787 --expected-secret <value>
//
// The first stdout line is `KITEPOST_ACCEPTANCE_SERVER_READY {json}`.

import http from "node:http";
import process from "node:process";
import { URL } from "node:url";

const DEFAULT_TOKEN = "demo-token";
const DEFAULT_SECRET = "acceptance-runtime-secret-7f8e9d";
const DEFAULT_HOST = "127.0.0.1";
const DEFAULT_PORT = 8787;
const MAX_BODY_BYTES = 2 * 1024 * 1024;

function headerValue(rawHeaders, name) {
  const wanted = name.toLowerCase();
  for (let index = 0; index < rawHeaders.length; index += 2) {
    if (rawHeaders[index].toLowerCase() === wanted) {
      return rawHeaders[index + 1] ?? "";
    }
  }
  return "";
}

function headerPairs(rawHeaders) {
  const pairs = [];
  for (let index = 0; index < rawHeaders.length; index += 2) {
    pairs.push([rawHeaders[index].toLowerCase(), rawHeaders[index + 1] ?? ""]);
  }
  return pairs;
}

function sendJson(res, status, payload, extraHeaders = {}) {
  const body = JSON.stringify(payload);
  const headers = {
    "Content-Type": "application/json; charset=utf-8",
    "Content-Length": Buffer.byteLength(body),
    Connection: "close",
    ...extraHeaders,
  };
  res.writeHead(status, headers);
  res.end(body);
}

function readBody(req) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    let total = 0;
    req.on("data", (chunk) => {
      total += chunk.length;
      if (total > MAX_BODY_BYTES) {
        reject(new Error("request body too large"));
        req.destroy();
        return;
      }
      chunks.push(chunk);
    });
    req.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
    req.on("error", reject);
  });
}

export function createAcceptanceServer(options = {}) {
  const expectedToken = options.expectedToken ?? DEFAULT_TOKEN;
  const expectedSecret = options.expectedSecret ?? DEFAULT_SECRET;
  const recorded = [];
  let closing = null;

  const server = http.createServer((req, res) => {
    void handle(req, res).catch((error) => {
      if (!res.headersSent) {
        sendJson(res, 500, { error: "server error", detail: String(error) });
      } else {
        res.destroy();
      }
    });
  });

  async function handle(req, res) {
    const method = (req.method ?? "GET").toUpperCase();
    const target = req.url ?? "/";
    const parsed = new URL(target, "http://127.0.0.1");
    const path = parsed.pathname;
    const query = parsed.search ? parsed.search.slice(1) : "";
    const rawHeaders = req.rawHeaders ?? [];
    const headers = headerPairs(rawHeaders);
    const body = await readBody(req);

    // Internal helpers are not part of the recorded application traffic.
    if (path === "/health" && method === "GET") {
      sendJson(res, 200, { ok: true });
      return;
    }
    if (path === "/__requests" && method === "GET") {
      sendJson(res, 200, { requests: recorded });
      return;
    }
    if (path === "/__requests/reset" && method === "POST") {
      recorded.length = 0;
      sendJson(res, 200, { ok: true, cleared: true });
      return;
    }
    if (path === "/__shutdown" && method === "POST") {
      sendJson(res, 200, { ok: true, shutting_down: true });
      setImmediate(() => void close());
      return;
    }

    const record = {
      method,
      target,
      path,
      query,
      headers,
      body,
      received_at_ms: Date.now(),
    };
    recorded.push(record);

    if (path === "/login" && method === "POST") {
      if (headerValue(rawHeaders, "x-client") === "web") {
        sendJson(res, 200, { token: expectedToken });
      } else {
        sendJson(res, 401, { error: "missing or invalid X-Client" });
      }
      return;
    }

    if (path === "/me" && method === "GET") {
      if (headerValue(rawHeaders, "authorization") === `Bearer ${expectedToken}`) {
        sendJson(res, 200, { id: 7, name: "demo" });
      } else {
        sendJson(res, 401, { error: "unauthorized" });
      }
      return;
    }

    if (path === "/secure" && method === "GET") {
      if (headerValue(rawHeaders, "x-api-key") === expectedSecret) {
        sendJson(res, 200, { ok: true });
      } else {
        sendJson(res, 403, { error: "forbidden" });
      }
      return;
    }

    if (path === "/echo") {
      sendJson(res, 200, {
        method,
        target,
        path,
        query,
        queryParams: [...parsed.searchParams.entries()],
        headers,
        body,
      });
      return;
    }

    if (path === "/slow" && method === "GET") {
      const requested = Number.parseInt(parsed.searchParams.get("ms") ?? "500", 10);
      const delay = Number.isFinite(requested) ? Math.min(Math.max(requested, 0), 60_000) : 500;
      const timer = setTimeout(() => {
        if (!res.writableEnded) {
          sendJson(res, 200, { slow: true, delayed_ms: delay });
        }
      }, delay);
      res.on("close", () => clearTimeout(timer));
      return;
    }

    const errorMatch = /^\/error\/(\d{3})$/.exec(path);
    if (errorMatch) {
      const code = Number.parseInt(errorMatch[1], 10);
      if (code >= 400 && code <= 599) {
        const label = code === 401 ? "unauthorized" : code === 500 ? "internal server error" : `error ${code}`;
        sendJson(res, code, { error: label, status: code });
      } else {
        sendJson(res, 400, { error: "unsupported status code (expected 400-599)" });
      }
      return;
    }

    sendJson(res, 404, { error: "not found", path });
  }

  function close() {
    if (!closing) {
      closing = new Promise((resolve) => {
        server.closeAllConnections?.();
        server.close(() => resolve());
      });
    }
    return closing;
  }

  return {
    server,
    recorded,
    expectedToken,
    expectedSecret,
    reset() {
      recorded.length = 0;
    },
    close,
  };
}

export function startAcceptanceServer(options = {}) {
  const host = options.host ?? DEFAULT_HOST;
  const port = options.port ?? 0;
  const instance = createAcceptanceServer(options);
  return new Promise((resolve, reject) => {
    const onError = (error) => {
      instance.server.off("listening", onListening);
      reject(error);
    };
    const onListening = () => {
      instance.server.off("error", onError);
      const address = instance.server.address();
      const actualPort = typeof address === "object" && address ? address.port : port;
      resolve({
        ...instance,
        host,
        port: actualPort,
        url: `http://${host}:${actualPort}`,
      });
    };
    instance.server.once("error", onError);
    instance.server.once("listening", onListening);
    instance.server.listen(port, host);
  });
}

function parseCliArgs(argv) {
  const options = {
    host: DEFAULT_HOST,
    port: DEFAULT_PORT,
    expectedToken: DEFAULT_TOKEN,
    expectedSecret: process.env.KITEPOST_ACCEPTANCE_SECRET || DEFAULT_SECRET,
  };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    const readValue = () => {
      index += 1;
      if (index >= argv.length) {
        throw new Error(`missing value for ${arg}`);
      }
      return argv[index];
    };
    if (arg === "--port") {
      options.port = Number.parseInt(readValue(), 10);
      if (!Number.isInteger(options.port) || options.port < 0 || options.port > 65535) {
        throw new Error("--port must be an integer between 0 and 65535");
      }
    } else if (arg === "--host") {
      options.host = readValue();
    } else if (arg === "--expected-token") {
      options.expectedToken = readValue();
    } else if (arg === "--expected-secret") {
      options.expectedSecret = readValue();
    } else if (arg === "--help" || arg === "-h") {
      process.stdout.write(
        "usage: node examples/acceptance/server.mjs [--host 127.0.0.1] [--port 8787] " +
          "[--expected-token demo-token] [--expected-secret <value>]\n",
      );
      process.exit(0);
    } else {
      throw new Error(`unknown argument: ${arg}`);
    }
  }
  return options;
}

const isMain = (() => {
  if (!process.argv[1]) return false;
  try {
    return new URL(import.meta.url).pathname === new URL(`file://${process.argv[1].replace(/\\/g, "/")}`).pathname
      || process.argv[1].endsWith("server.mjs");
  } catch {
    return false;
  }
})();

if (isMain) {
  try {
    const options = parseCliArgs(process.argv.slice(2));
    const started = await startAcceptanceServer(options);
    process.stdout.write(
      `KITEPOST_ACCEPTANCE_SERVER_READY ${JSON.stringify({
        host: started.host,
        port: started.port,
        url: started.url,
      })}\n`,
    );
    const shutdown = () => {
      void started.close().then(() => process.exit(0));
      setTimeout(() => process.exit(0), 1000).unref();
    };
    process.on("SIGINT", shutdown);
    process.on("SIGTERM", shutdown);
  } catch (error) {
    process.stderr.write(`failed to start acceptance server: ${error instanceof Error ? error.message : String(error)}\n`);
    process.exit(1);
  }
}
