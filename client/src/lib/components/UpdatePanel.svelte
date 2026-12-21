<script lang="ts">
  import { onMount, tick } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { version as bundledVersion } from "../../../package.json";

  const titles = {
    idle: "尚未检查更新", checking: "正在检查更新", current: "已是最新版本",
    available: "发现新版本", downloading: "正在下载更新", ready: "更新已就绪",
    installing: "正在启动安装程序", error: "更新失败",
  };
  type UpdateStatus = {
    phase: keyof typeof titles;
    currentVersion: string;
    version: string | null;
    notes: string;
    publishedAt: string | null;
    downloaded: number;
    total: number | null;
    speed: number;
    busy: boolean;
    error: string | null;
    checkedAt: string | null;
    managed: boolean;
  };
  type Command = "update_check" | "update_download" | "update_cancel" | "update_install";
  const releasePage = "https://github.com/Raintee-CN/raintee-desk-controller/releases/latest";
  let { locked, sessionActive }: { locked: boolean; sessionActive: boolean } = $props();

  let dialog: HTMLDialogElement;
  let closeButton: HTMLButtonElement;
  let cancelButton = $state<HTMLButtonElement>();
  let status = $state.raw<UpdateStatus | null>(null);
  let pending = $state<Command | null>(null);
  let confirmVersion = $state<string | null>(null);
  let error = $state("");
  let offline = $state(false);
  let copied = $state(false);
  let open = $state(false);
  let epoch = 0;
  let polling = false;

  const phase = $derived(status?.phase ?? "idle");
  const current = $derived(status?.currentVersion || bundledVersion);
  const version = $derived(status?.version);
  const managed = $derived(status?.managed === true);
  const busy = $derived(sessionActive || status?.busy);
  const problem = $derived(offline ? "暂时无法读取更新状态，请重新检查。" : error || status?.error);
  const ready = $derived(phase === "ready" && managed && !!version);
  const canInstall = $derived(ready && !busy && !offline && !pending);
  const downloading = $derived(phase === "downloading");
  const progress = $derived(status?.total ? Math.min(100, Math.floor(100 * status.downloaded / status.total)) : null);
  const badge = $derived(offline ? "" : ready ? "待安装" : phase === "available" ? "有更新"
    : downloading ? (progress === null ? "下载中" : progress + "%") : "");

  function size(bytes: number) {
    if (bytes < 1024) return bytes + " B";
    if (bytes < 1024 ** 2) return (bytes / 1024).toFixed(1) + " KB";
    return (bytes / 1024 ** 2).toFixed(1) + " MB";
  }

  function date(iso?: string | null) {
    if (!iso || !Number.isFinite(Date.parse(iso))) return "";
    return new Date(iso).toLocaleString("zh-CN", {
      month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit", hour12: false,
    });
  }

  async function refresh() {
    if (polling || pending || document.hidden) return;
    const id = epoch;
    polling = true;
    try {
      const next = await invoke<UpdateStatus>("update_status");
      if (id === epoch) {
        status = next;
        offline = false;
      }
    } catch {
      if (id === epoch) offline = true;
    } finally {
      polling = false;
    }
  }

  async function run(command: Command, event: Event) {
    if (!event.isTrusted || document.hidden || pending || !dialog.open) return;
    const install = command === "update_install";
    if (install && (!document.hasFocus() || !canInstall || !confirmVersion || confirmVersion !== version)) return;
    const args = install ? { version: confirmVersion } : undefined;
    confirmVersion = null;
    pending = command;
    error = "";
    epoch++;
    try {
      status = await invoke<UpdateStatus>(command, args);
      offline = false;
    } catch (message) {
      error = typeof message === "string" ? message : "操作未完成，请重试。";
    } finally {
      pending = null;
      await tick();
      if (dialog.open && !dialog.contains(document.activeElement)) closeButton.focus();
    }
  }

  export function show() {
    if (locked || dialog.open) return;
    error = "";
    copied = false;
    open = true;
    dialog.showModal();
    void refresh();
  }

  async function confirm() {
    if (!canInstall || !version) return;
    confirmVersion = version;
    await tick();
    cancelButton?.focus();
  }

  async function copyAddress() {
    try {
      await navigator.clipboard.writeText(releasePage);
      copied = true;
    } catch {
      error = "复制失败，请选中上方地址手动复制。";
    }
  }

  $effect(() => {
    if (open && locked) dialog.close();
    if (confirmVersion && (!canInstall || confirmVersion !== version)) confirmVersion = null;
  });

  $effect(() => {
    const delay = downloading || phase === "checking" ? 500 : open ? 1200 : 5000;
    const timer = window.setInterval(refresh, delay);
    return () => clearInterval(timer);
  });

  onMount(() => {
    void refresh();
    document.addEventListener("visibilitychange", refresh);
    return () => document.removeEventListener("visibilitychange", refresh);
  });
</script>

<div class="updates">
  <button type="button" class="trigger" class:notify={!!badge} disabled={locked}
    aria-haspopup="dialog" aria-expanded={open} aria-label={"应用更新，当前版本 v" + current + " " + badge}
    title={locked ? "释放人工控制后可查看更新" : "查看应用更新"} onclick={show}>
    <span class="number">v{current}</span>
    {#if badge}
      <strong>{badge}</strong>
    {:else}
      <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 10a8 8 0 0 1 14-4l2 2m0-5v5h-5M20 14a8 8 0 0 1-14 4l-2-2m0 5v-5h5"/></svg>
    {/if}
  </button>

  <dialog bind:this={dialog} aria-labelledby="updates-title" aria-describedby="updates-info"
    onclose={() => { open = false; confirmVersion = null; }}
    oncancel={(event) => { if (confirmVersion) { event.preventDefault(); confirmVersion = null; } }}>
    <header>
      <h2 id="updates-title">{confirmVersion ? "确认安装更新" : "应用更新"}</h2>
      <button class="close" bind:this={closeButton} type="button" aria-label="关闭更新窗口" onclick={() => dialog.close()}>
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6l12 12M18 6L6 18"/></svg>
      </button>
    </header>
    <div class="body">
      <div class="summary">
        <span class="icon" class:success={ready || phase === "current"}>
          <svg viewBox="0 0 24 24" aria-hidden="true">
            {#if ready || phase === "current"}
              <path d="M12 2l8 3v6c0 5-3 8-8 11-5-3-8-6-8-11V5l8-3ZM8.5 12l2.5 2.5 5-5"/>
            {:else}
              <path d="M12 3v12m-5-5 5 5 5-5M4 16v3a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-3"/>
            {/if}
          </svg>
        </span>
        <div>
          <h3 role="status">{confirmVersion ? "安装时将重启桌面端" : offline ? "更新服务不可用" : titles[phase]}</h3>
          <p class="versions">LingKong <span class="number">v{current}</span>
            {#if version && current !== version}<span class="arrow" aria-hidden="true">→</span><b class="number">v{version}</b>{/if}
          </p>
        </div>
        {#if ready}<span class="verified">签名已验证</span>{/if}
      </div>

      <p id="updates-info">Desktop、MCP 和 CLI 一起更新。原有设置和已配对设备会保留。</p>
      {#if confirmVersion}
        <div class="detail">
          <h4>安装前请保存工作</h4>
          <p>安装会断开 MCP 连接。请先结束 CLI 任务并保存工作。更新完成后，请重新启动 AI 助手。</p>
        </div>
      {:else}
        {#if downloading && status}
          <div class="progress">
            <div class="split number">
              <strong>{progress !== null ? progress + "%" : "下载中"}</strong>
              <span>{size(status.downloaded)}{status.total ? " / " + size(status.total) : ""} · {size(status.speed)}/s</span>
            </div>
            {#if progress === null}
              <progress aria-label="更新下载进度"></progress>
            {:else}
              <progress aria-label="更新下载进度" max="100" value={progress}></progress>
            {/if}
          </div>
        {/if}
        {#if version && status?.notes}
          <div class="detail">
            <div class="split">
              <h4>更新说明</h4>
              {#if status.publishedAt}<time datetime={status.publishedAt}>{date(status.publishedAt)}</time>{/if}
            </div>
            <!-- svelte-ignore a11y_no_noninteractive_tabindex (Keyboard users need to scroll long release notes.) -->
            <div class="notes" tabindex="0" role="region" aria-label="更新说明正文">{status.notes}</div>
          </div>
        {/if}
        {#if status && !managed}
          <div class="detail">
            <h4>当前为便携版</h4>
            <p>请从 GitHub Releases 下载并运行安装包。安装版可在收到更新后直接升级。</p>
            <p class="address number">{releasePage}</p>
          </div>
        {/if}
        {#if busy && managed}
          <p class="warning" role="status">远控会话或操作仍在进行。结束后可手动安装更新。</p>
        {/if}
        {#if problem}<p class="error" role="alert">{problem}</p>{/if}
        <p class="meta">
          {#if downloading}关闭窗口后会继续下载。
          {:else if managed && !ready}启动时自动检查并在后台下载，安装前会请你确认。
          {:else if ready}更新包已准备好。选择「立即安装」后还需确认。
          {:else}更新来源为 GitHub Releases。{/if}
          {#if status?.checkedAt}<span>上次检查 {date(status.checkedAt)}</span>{/if}
        </p>
      {/if}
    </div>
    <footer>
      {#if confirmVersion}
        <button type="button" bind:this={cancelButton} onclick={() => confirmVersion = null}>取消</button>
        <button type="button" class="primary" onclick={(e) => run("update_install", e)}>确认并安装</button>
      {:else if downloading}
        <button type="button" disabled={!!pending} onclick={(e) => run("update_cancel", e)}>取消下载</button>
        <button type="button" class="primary" onclick={() => dialog.close()}>后台下载</button>
      {:else if phase === "installing"}
        <button type="button" disabled>启动安装程序中…</button>
      {:else if ready}
        <button type="button" onclick={() => dialog.close()}>稍后安装</button>
        <button type="button" class="primary" disabled={!canInstall} onclick={confirm}>立即安装</button>
      {:else}
        {#if status && !managed}
          <button type="button" onclick={copyAddress}>{copied ? "已复制" : "复制下载地址"}</button>
        {/if}
        {#if managed && phase === "available"}
          <button type="button" onclick={() => dialog.close()}>稍后下载</button>
          <button type="button" class="primary" disabled={!!pending} onclick={(e) => run("update_download", e)}>下载更新</button>
        {:else}
          <button type="button" class="primary" disabled={!!pending || phase === "checking"} onclick={(e) => run("update_check", e)}>
            {phase === "checking" ? "检查中…" : "检查更新"}
          </button>
        {/if}
      {/if}
    </footer>
  </dialog>
</div>

<style>
  .updates {
    --main: var(--text-main, #eef2f6);
    --muted: var(--text-muted, #b6c3d5);
    --dim: var(--text-soft, #9baac1);
    --raised: var(--surface-elevated, #1b2230);
    --inset: var(--surface-soft, #121923);
    --hover: var(--surface-hover, #2d384c);
    --line: var(--theme-line, #ffffff17);
    --border: var(--theme-border, #ffffff24);
    --brand: var(--theme-primary, #ff9854);
    --brand-text: #22150a;
    --good: #72e6bd;
    --danger: #ffacb3;
    --alert: #ffcf92;
    --focus: #83e4ff;
    flex: none;
    font-size: 12px;
  }
  .number, time { font-family: var(--mono-font, Consolas, monospace); font-variant-numeric: tabular-nums; }
  button, .icon, .verified { display: inline-flex; align-items: center; justify-content: center; flex-shrink: 0; }
  button {
    border-radius: 8px;
    padding-inline: 13px;
    height: 32px;
    font-weight: 550;
    background: var(--raised);
    color: var(--main);
    border: 1px solid var(--border);
    cursor: pointer;
  }
  button:enabled:hover { background: var(--hover); }
  :is(button, .notes):focus-visible { outline: 2px solid var(--focus); outline-offset: 2px; }
  .trigger { gap: 6px; height: 26px; padding-inline: 7px; background: transparent; border-color: var(--line); color: var(--muted); font-size: 11px; }
  .trigger.notify { color: var(--brand); background: color-mix(in srgb, var(--brand) 8%, transparent); }
  .trigger svg { width: 13px; height: 13px; }
  svg { width: 18px; height: 18px; stroke: currentColor; stroke-width: 1.75; stroke-linecap: round; stroke-linejoin: round; fill: none; }
  dialog {
    position: fixed;
    margin: auto;
    padding: 0;
    width: min(456px, 100vw - 28px);
    max-height: calc(100dvh - 28px);
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: 14px;
    background: var(--raised);
    color: var(--muted);
    box-shadow: var(--shadow-popover, 0 20px 64px rgb(0 0 0 / 52%));
    line-height: 1.7;
    text-wrap: pretty;
    overflow-wrap: anywhere;
  }
  dialog::backdrop { background: rgb(6 11 20 / 64%); }
  header, footer, .split, .summary, .meta { display: flex; gap: 10px; align-items: center; }
  header, .split, .meta { justify-content: space-between; }
  header { padding: 10px 14px 10px 20px; border-bottom: 1px solid var(--line); }
  footer { justify-content: flex-end; padding: 14px 20px; border-top: 1px solid var(--line); }
  .split, footer, .meta { flex-wrap: wrap; row-gap: 2px; }
  h2, h3, h4 { color: var(--main); font-weight: 650; }
  h2 { font-size: 14px; }
  h3 { font-size: 16px; }
  .close { width: 30px; height: 30px; padding: 0; border: none; color: var(--muted); }
  .primary { background: var(--brand); color: var(--brand-text); border: 0; font-weight: 650; }
  .primary:enabled:hover { background: color-mix(in srgb, var(--brand), var(--main) 17%); }
  .body { display: grid; gap: 14px; padding: 18px 20px; }
  .summary { gap: 12px; }
  .icon { width: 40px; height: 40px; border-radius: 10px; color: var(--brand); }
  .icon, .verified { background: color-mix(in srgb, currentColor 10%, transparent); }
  .icon svg { width: 23px; height: 23px; }
  .success, .verified { color: var(--good); }
  .verified { margin-left: auto; padding: 2px 9px; border-radius: 999px; font-size: 11px; }
  .arrow { margin-inline: 4px; }
  .versions b, .progress strong { color: var(--main); }
  .detail { min-width: 0; padding: 12px 14px; border-radius: 10px; border: 1px solid var(--line); background: var(--inset); }
  .detail p, .notes { margin-top: 6px; }
  .notes { overflow: auto; max-height: clamp(64px, 23dvh, 156px); white-space: pre-wrap; }
  .meta, time { color: var(--dim); font-size: 11px; }
  .address { user-select: all; color: var(--focus); }
  .warning { color: var(--alert); }
  .error { color: var(--danger); }
  progress { display: block; width: 100%; height: 6px; margin-top: 6px; border-radius: 6px; overflow: hidden; appearance: none; }
  progress::-webkit-progress-bar { background: var(--inset); }
  progress::-webkit-progress-value { background: var(--brand); }
  progress:indeterminate::-webkit-progress-bar { background: repeating-linear-gradient(125deg, var(--inset) 0 8px, var(--brand) 8px 12px); }
  @media (prefers-reduced-motion: no-preference) {
    button { transition: background-color 150ms ease; }
  }
  @media (max-height: 490px) {
    .body { gap: 8px; padding-block: 12px; }
    header, footer { padding-block: 8px; }
  }
</style>
