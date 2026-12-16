import { invoke } from "@tauri-apps/api/core";

interface DaemonAuthInfo {
  base_url: string;
  token: string;
}

let cachedAuth: DaemonAuthInfo | null = null;

async function ensureAuth(): Promise<DaemonAuthInfo> {
  if (cachedAuth) return cachedAuth;
  try {
    cachedAuth = await invoke<DaemonAuthInfo>("get_daemon_auth");
  } catch {
    cachedAuth = { base_url: "http://127.0.0.1:19828", token: "" };
  }
  return cachedAuth;
}

async function authFetch(path: string, init: RequestInit = {}) {
  const { base_url, token } = await ensureAuth();
  const headers = new Headers(init.headers || {});
  if (token) {
    headers.set("Authorization", `Bearer ${token}`);
  }
  if (init.body && !headers.has("Content-Type")) {
    headers.set("Content-Type", "application/json");
  }
  const resp = await fetch(`${base_url}${path}`, { ...init, headers });
  return await resp.json();
}

export const api = {
  aiFocus: () => authFetch("/api/ai-focus"),
  view: (payload: Record<string, unknown>) => authFetch("/api/view", {
    method: "POST",
    body: JSON.stringify(payload),
    cache: "no-store",
  }),
  health: () => authFetch("/api/health"),
  monitors: () => authFetch("/api/monitors"),
  callTool: (name: string, args: Record<string, unknown> = {}) =>
    authFetch("/api/call", {
      method: "POST",
      body: JSON.stringify({ name, arguments: args }),
    }),
  patchConfig: (patch: Record<string, unknown>) =>
    authFetch("/api/config", {
      method: "POST",
      body: JSON.stringify(patch),
    }),
  runDemo: () => authFetch("/api/demo", { method: "POST" }),
  readFrame: (framePath: string) =>
    authFetch(`/api/frame?path=${encodeURIComponent(framePath)}`),
  remoteInfo: () => authFetch("/api/remote/info"),
  resetRemoteToken: () => authFetch("/api/remote/reset-token", { method: "POST" }),
  refreshTempPin: () => authFetch("/api/remote/refresh-pin", { method: "POST" }),
  listDevices: () => authFetch("/api/devices"),
  manageDevices: (payload: Record<string, unknown>) =>
    authFetch("/api/devices", {
      method: "POST",
      body: JSON.stringify(payload),
    }),
};
