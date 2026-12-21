import assert from "node:assert/strict";
import test from "node:test";
import { createWebApi, pairingCode } from "./webApi.ts";

const code = "a1".repeat(16);
const link = "http://127.0.0.1:19829/#pair=" + code;
const info = { version: "test", platform: "android", capabilities: { ssh: true, desktop: false } };

test("accept only a complete code or a link ending with the pairing fragment", () => {
  assert.equal(pairingCode("  " + code + "  "), code);
  assert.equal(pairingCode(link), code);
  for (const invalid of ["", "a".repeat(31), "g".repeat(32), code + "0", link + "&extra", "?pair=" + code]) {
    assert.throws(() => pairingCode(invalid));
  }
});

function mockBrowser(t) {
  const values = new Map();
  const requests = [];
  const responses = [];
  const globals = {
    window: globalThis,
    sessionStorage: {
      getItem: key => values.get(key) ?? null,
      setItem: (key, value) => values.set(key, value),
      removeItem: key => values.delete(key),
    },
    fetch: async (path, options) => {
      requests.push({ path, ...options });
      return responses.shift();
    },
  };
  for (const [key, value] of Object.entries(globals)) {
    const original = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, { configurable: true, value });
    t.after(() => {
      if (original) Object.defineProperty(globalThis, key, original);
      else delete globalThis[key];
    });
  }
  return { values, requests, responses };
}

test("pairing, reload and logout use local POSTs and only store the session token", async t => {
  const { values, requests, responses } = mockBrowser(t);
  const first = createWebApi(assert.fail);
  await assert.rejects(first.api("/api/web/info", {}));
  assert.equal(requests.length, 0);
  responses.push(Response.json({ ...info, token: "test-session" }));
  assert.deepEqual(await first.pair(link), info);
  assert.deepEqual([...values.values()], ["test-session"]);
  const restored = createWebApi(assert.fail);
  await assert.rejects(restored.api("https://example.invalid/api/web/info", {}));
  responses.push(Response.json(info), Response.json({}), new Response(null, { status: 204 }));
  assert.deepEqual(await restored.api("/api/web/info", {}), info);
  await restored.api("/api/web/control", { op: "release" }, true);
  await restored.logout();
  assert.equal(restored.hasSession(), false);
  assert.equal(values.size, 0);
  assert.deepEqual(requests.map(req => req.path), ["pair", "info", "control", "logout"].map(op => "/api/web/" + op));
  assert.equal(requests[0].headers.Authorization, undefined);
  assert.deepEqual(JSON.parse(requests[0].body), { code });
  assert.equal(requests[2].keepalive, true);
  for (const request of requests) {
    assert.equal(request.method, "POST");
    assert.equal(request.mode, "same-origin");
    assert.equal(request.redirect, "error");
    assert.equal(request.credentials, "omit");
    assert.equal(request.cache, "no-store");
    assert.equal(request.headers["Content-Type"], "application/json");
    if (request !== requests[0]) assert.equal(request.headers.Authorization, "Bearer test-session");
  }
});

test("a failed command is never replayed and 401 clears the session before notifying the UI", async t => {
  const { values, requests, responses } = mockBrowser(t);
  let expired = 0;
  const session = createWebApi(() => {
    assert.equal(values.size, 0);
    expired++;
  });
  responses.push(Response.json({ ...info, token: "test" }), new Response(null, { status: 503 }), new Response(null, { status: 401 }));
  await session.pair(code);
  await assert.rejects(session.api("/api/web/control", { op: "input" }));
  assert.equal(requests.length, 2);
  assert.equal(expired, 0);
  await assert.rejects(session.api("/api/web/info", {}));
  assert.equal(expired, 1);
  await assert.rejects(session.api("/api/web/info", {}));
  assert.equal(requests.length, 3);
});
