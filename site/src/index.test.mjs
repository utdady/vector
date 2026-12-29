import assert from "node:assert/strict";
import { afterEach, beforeEach, test } from "node:test";
import worker from "./index.js";

const ORIGIN = "https://vector.utdady.workers.dev";

function kv() {
  const store = new Map();
  return {
    async get(key) {
      return store.has(key) ? store.get(key) : null;
    },
    async put(key, value) {
      store.set(key, value);
    },
    async delete(key) {
      store.delete(key);
    },
  };
}

function cache() {
  const store = new Map();
  return {
    async match(request) {
      const hit = store.get(request.url);
      return hit ? hit.clone() : undefined;
    },
    async put(request, response) {
      store.set(request.url, response.clone());
    },
  };
}

function env() {
  return {
    WAITLIST: kv(),
    ASSETS: { fetch: async () => new Response("missing", { status: 404 }) },
  };
}

function waitlistRequest(body) {
  const text = typeof body === "string" ? body : JSON.stringify(body);
  return new Request(`${ORIGIN}/api/waitlist`, {
    method: "POST",
    headers: {
      Origin: ORIGIN,
      "content-type": "application/json",
      "cf-connecting-ip": "203.0.113.10",
    },
    body: text,
  });
}

const originalFetch = globalThis.fetch;

beforeEach(() => {
  globalThis.caches = { default: cache() };
});

afterEach(() => {
  globalThis.fetch = originalFetch;
});

test("releases rejects methods other than GET or HEAD", async () => {
  const response = await worker.fetch(new Request(`${ORIGIN}/api/releases`, { method: "POST" }), env());
  assert.equal(response.status, 405);
  const body = await response.json();
  assert.equal(body.error, "Use GET.");
});

test("releases returns 502 when GitHub fetch throws", async () => {
  globalThis.fetch = async () => {
    throw new Error("network down");
  };
  const response = await worker.fetch(new Request(`${ORIGIN}/api/releases`), env());
  assert.equal(response.status, 502);
  const body = await response.json();
  assert.equal(body.error, "releases unavailable");
});

test("releases returns GitHub JSON on GET", async () => {
  globalThis.fetch = async (url) => {
    assert.match(String(url), /api\.github\.com/);
    return new Response(JSON.stringify([{ tag_name: "v0.1.22" }]), {
      status: 200,
      headers: { "content-type": "application/json" },
    });
  };
  const response = await worker.fetch(new Request(`${ORIGIN}/api/releases`), env());
  assert.equal(response.status, 200);
  const body = await response.json();
  assert.equal(body[0].tag_name, "v0.1.22");
});

test("waitlist returns 413 for an oversized JSON body", async () => {
  const response = await worker.fetch(
    waitlistRequest({ email: "ada@example.com", pad: "x".repeat(3000) }),
    env(),
  );
  assert.equal(response.status, 413);
  const body = await response.json();
  assert.equal(body.error, "That form is too large.");
});

