export type WebInfo = {
  version: string;
  platform: "linux" | "android" | "windows";
  capabilities: { ssh: boolean; desktop: boolean; vnc?: boolean };
};

const sessionKey = "lingkong.web.session";

export function pairingCode(input: string): string {
  const value = input.trim();
  if (/^[0-9a-f]{32}$/i.test(value)) return value;
  // Accept a locally printed link, never navigate to it or send it to a third party.
  const code = value.match(/#pair=([0-9a-f]{32})$/i)?.[1];
  if (code) return code;
  throw "请粘贴终端显示的 32 位配对码或本机配对链接。";
}

function readSession() {
  try { return sessionStorage.getItem(sessionKey); }
  catch { return null; }
}

export function createWebApi(onExpired: () => void) {
  let token = readSession();

  function remember(value: string | null) {
    token = value;
    try {
      if (value) sessionStorage.setItem(sessionKey, value);
      else sessionStorage.removeItem(sessionKey);
    } catch { /* Browsers with storage disabled keep this session in memory only. */ }
  }

  async function post<T>(path: string, body: unknown, credential: string | null, keepalive = false): Promise<T> {
    const abort = new AbortController();
    const timeout = window.setTimeout(() => abort.abort(), 10000);
    try {
      const response = await fetch(path, {
        method: "POST", mode: "same-origin", redirect: "error", credentials: "omit",
        referrerPolicy: "same-origin", cache: "no-store", signal: abort.signal, keepalive,
        headers: {
          "Content-Type": "application/json",
          ...(credential && { Authorization: "Bearer " + credential }),
        },
        body: JSON.stringify(body),
      });
      if (response.status === 401 && credential) {
        if (credential === token) {
          remember(null);
          onExpired();
        }
        throw "本机会话已失效，请使用终端中的新配对码。";
      }
      if (!response.ok) {
        const data = await response.json().catch(() => null);
        throw typeof data?.error === "string" ? data.error : "本机服务未完成该操作，请重试。";
      }
      if (response.status === 204) return undefined as T;
      return await response.json();
    } catch (reason) {
      if (typeof reason === "string") throw reason;
      throw "无法确认操作结果，请检查灵控本机服务是否正在运行。";
    } finally {
      clearTimeout(timeout);
    }
  }

  function api<T>(path: string, body: unknown, keepalive = false): Promise<T> {
    if (!token || !path.startsWith("/api/web/")) return Promise.reject("请先与本机配对。");
    return post<T>(path, body, token, keepalive);
  }

  return {
    api,
    hasSession: () => !!token,
    async pair(input: string) {
      const { token: session, ...info } = await post<WebInfo & { token: string }>(
        "/api/web/pair", { code: pairingCode(input) }, null,
      );
      if (!session) throw "配对未完成，请重试。";
      remember(session);
      return info;
    },
    async logout() {
      await api("/api/web/logout", {});
      remember(null);
    },
  };
}
