<script lang="ts">
  import { onMount, tick } from "svelte";
  import { api } from "../api";
  import type { RemoteHostInfo } from "../types";

  let { focusRelay, sessionActive, onPatchConfig }: {
    focusRelay: boolean; sessionActive: boolean;
    onPatchConfig: (patch: Record<string, unknown>) => Promise<boolean>;
  } = $props();
  let info = $state<RemoteHostInfo>();
  let address = $state<HTMLInputElement>();
  let draft = $state("");
  let enabled = $state(false);
  let consent = $state(false);
  let pending = $state(false);
  let error = $state("");
  let message = $state("");
  let copied = $state(false);
  const base = $derived(draft.trim().replace(/\/+$/, ""));
  const changed = $derived(info && (info.relay_url !== base || info.relay_enabled !== enabled));
  const http = $derived(/^http:\/\//i.test(base));
  let request = 0;

  async function refresh(reset = false) {
    const id = ++request;
    try {
      const data = await api.remoteInfo();
      if (id !== request) return;
      if (!data.ok) throw new Error();
      if (!info || reset) {
        draft = data.relay_url;
        enabled = data.relay_enabled;
        consent = false;
      }
      const first = !info;
      info = data;
      error = "";
      if (first && focusRelay) {
        await tick();
        address?.focus();
      }
    } catch { if (id === request) error = "无法读取中继设置，正在重试。"; }
  }
  onMount(() => {
    void refresh();
    const timer = setInterval(() => { if (!document.hidden && !pending) void refresh(); }, 3500);
    return () => clearInterval(timer);
  });

  async function save() {
    if (pending || !changed || (http && enabled && !consent)) return;
    message = "";
    try {
      if (base) {
        const url = new URL(base);
        if (!/^https?:\/\/[^/]/i.test(base) || !url.hostname || url.username || url.password ||
            /[\s\\?#]/.test(base) || url.port === "0") throw new Error();
      } else if (enabled) throw new Error();
    } catch {
      message = "请填写完整的 HTTP 或 HTTPS 地址，去掉账号、密码和查询参数。";
      return;
    }
    pending = true;
    try {
      const normalized = base ? new URL(base).href.replace(/\/+$/, "") : "";
      if (await onPatchConfig({ relay_url: normalized, relay_enabled: enabled })) {
        message = "中继设置已保存。";
        await refresh(true);
      }
    } finally { pending = false; }
  }
  async function lan(input: HTMLInputElement) {
    pending = true;
    try {
      if (!await onPatchConfig({remote_access_enabled: input.checked})) input.checked = !!info?.remote_access_enabled;
      await refresh();
    } finally { pending = false; }
  }
  async function copyPair() {
    if (!info?.remote_access_enabled) return;
    try {
      await navigator.clipboard.writeText(info.pair_string);
      copied = true;
      setTimeout(() => copied = false, 2000);
    } catch { error = "未能复制，请检查剪贴板权限。"; }
  }
</script>

{#if error}<p class="alert" role="alert">{error}</p>{/if}
{#if info}
  <form class="card stack" onsubmit={(event) => { event.preventDefault(); void save(); }} novalidate>
    <div class="line between">
      <h3 class="title">桌面中继</h3>
      <span class="pill" class:good={info.relay_enabled && info.relay_connected}>
        {info.relay_enabled ? info.relay_connected ? "中继在线" : "等待连接" : "中继未开启"}
      </span>
    </div>
    <label for="base" class="note">中继地址</label>
    <input id="base" bind:this={address} type="url" class="field mono" bind:value={draft} disabled={pending}
      oninput={() => { consent = false; message = ""; }} autocomplete="off" spellcheck="false"
      maxlength="2048" placeholder="填写可信中继地址" />
    <p class="note">跨网络远控时，两台设备需要填写相同的可信地址。中继可读取转发内容，建议使用 HTTPS。</p>
    <label class="choice"><input type="checkbox" bind:checked={enabled} disabled={pending || (!base && !enabled)}
      onchange={() => { message = ""; consent = false; }} />启动时连接中继</label>
    {#if http && enabled && changed}
      <label class="choice"><input type="checkbox" bind:checked={consent} />我了解 HTTP 会明文传输数据，仍要使用此地址</label>
    {/if}
    {#if sessionActive}<p class="note">更改中继会结束当前桌面共享。</p>{/if}
    <div class="line wrap">
      <button class="btn primary" disabled={pending || !changed || (http && enabled && !consent)}>{pending ? "保存中…" : "保存中继设置"}</button>
      <span class="notice-text" role="status">{message}</span>
    </div>
  </form>
  <section class="card stack">
    <h3 class="title">局域网直连</h3>
    <label class="choice"><input type="checkbox" checked={info.remote_access_enabled} disabled={pending}
      onchange={(e) => lan(e.currentTarget)} />允许局域网内的设备申请共享</label>
    <p class="note">直连使用 HTTP，仅适用于可信的隔离网络。关闭直连会终止当前桌面共享。</p>
    {#if info.remote_access_enabled}
      <details class="divider">
        <summary>局域网配对串</summary>
        <p class="note">配对串含长期凭据，请仅通过安全渠道发送给可信设备。</p>
        <button class="btn" onclick={copyPair}>{copied ? "已复制" : "复制本机配对串"}</button>
      </details>
    {/if}
  </section>
{:else if !error}
  <p class="note" role="status">正在读取连接设置…</p>
{/if}
<style>
  details p { margin-block: 10px; }
</style>
