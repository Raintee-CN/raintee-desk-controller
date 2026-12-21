<script lang="ts">
  import { onMount } from "svelte";
  import Brand from "./components/Brand.svelte";
  import LinuxDesktop from "./components/LinuxDesktop.svelte";
  import SshWorkbench from "./components/SshWorkbench.svelte";
  import { SshDesk } from "./ssh.svelte";
  import { createWebApi, type WebInfo } from "./webApi";

  let { consumeCode }: { consumeCode: () => string | null } = $props();
  const platform = { linux: "Linux", android: "Termux", windows: "Windows" };
  const service = createWebApi(() => reset("会话已失效，请使用终端中的新配对码。"));
  const { api } = service;
  // Let release (which also pauses AI) finish during a reload or tab close.
  const ssh = new SshDesk(request => api("/api/web/control", request, request.op === "release"));
  let info = $state.raw<WebInfo | null>(null);
  let pending = $state(true);
  let message = $state("");
  let desktop = $state(false);
  let code = $state<HTMLInputElement>();
  let confirmLogout = $state<HTMLDialogElement>();
  const locked = $derived(ssh.active || ssh.busy || pending);

  function reset(reason = "") {
    ssh.clear();
    info = null;
    desktop = false;
    message = reason;
  }

  async function login(input: string | null) {
    pending = true;
    message = "";
    try {
      if (input !== null) info = await service.pair(input);
      else if (service.hasSession()) info = await api<WebInfo>("/api/web/info", {});
    } catch (error) {
      message = String(error);
    } finally {
      pending = false;
    }
  }
  function submit(event: SubmitEvent) {
    event.preventDefault();
    if (!event.isTrusted || !document.hasFocus() || pending || !code) return;
    const input = code.value;
    code.value = "";
    void login(input);
  }

  async function logout() {
    confirmLogout?.close();
    if (pending) return;
    pending = true;
    try {
      await service.logout();
      reset();
    } catch (error) {
      message = String(error);
    } finally {
      pending = false;
    }
  }
  onMount(() => {
    void login(consumeCode());
    // A second link opened in the same tab may only change the fragment.
    function onFragment() {
      const input = consumeCode();
      if (input && !pending && !info) void login(input);
    }
    window.addEventListener("hashchange", onFragment);
    const heartbeat = window.setInterval(() => {
      if (info && !desktop && !pending && !document.hidden) ssh.refresh();
    }, 10000);
    return () => {
      clearInterval(heartbeat);
      window.removeEventListener("hashchange", onFragment);
    };
  });
</script>

{#if info}
  <div class="console">
    <header class="topbar" class:manual={ssh.snapshot.phase === "manual"}>
      <h1><Brand web /></h1>
      {#if info.capabilities.desktop}
        <div class="segments" role="group" aria-label="工作区">
          <button aria-pressed={!desktop} onclick={() => desktop = false}>SSH 运维</button>
          <button aria-pressed={desktop} disabled={locked} title={ssh.active ? "请先断开 SSH 会话" : "查看本机桌面"}
            onclick={() => { if (!locked) desktop = true; }}>本机桌面</button>
        </div>
      {/if}
      <div class="meta">
        <span class="platform" class:offline={ssh.offline}><i></i>{platform[info.platform]}</span>
        <code>v{info.version}</code>
      </div>
      <button class="exit" disabled={pending} onclick={() => confirmLogout?.showModal()}>退出</button>
    </header>
    {#if message}<p class="banner" role="alert">{message}</p>{/if}
    {#if desktop}
      <LinuxDesktop {api} vnc={!!info.capabilities.vnc} />
    {:else}
      <SshWorkbench {ssh} visible web onLeave={info.capabilities.desktop ? () => desktop = true : undefined} />
    {/if}
    <dialog bind:this={confirmLogout} aria-labelledby="logout-label">
      <h2 id="logout-label">退出本机控制台？</h2>
      <p>退出会断开 SSH 会话。再次进入时，请使用启动终端里显示的新配对码。</p>
      <div class="actions"><button onclick={() => confirmLogout?.close()}>取消</button>
        <button class="exit" onclick={logout}>确认退出</button></div>
    </dialog>
  </div>
{:else}
  <main>
    <form onsubmit={submit} autocomplete="off" aria-labelledby="pair-title">
      <h1><Brand web /></h1>
      <h2 id="pair-title" role="status">{pending ? "正在连接本机…" : "与本机配对"}</h2>
      <p id="pair-hint">从启动灵控的终端复制一次性配对码，也可以粘贴完整的本机配对链接。</p>
      <label>配对码
        <input bind:this={code} type="password" required autocomplete="off" spellcheck="false"
          aria-describedby="pair-hint" disabled={pending} maxlength="512" placeholder="粘贴配对码或链接" />
      </label>
      {#if message}<p role="alert">{message}</p>{/if}
      <button type="submit" class="primary" disabled={pending}>进入控制台</button>
      {#if message && service.hasSession()}
        <button type="button" disabled={pending} onclick={() => login(null)}>重试恢复会话</button>
      {/if}
      <small>
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m12 2 8 3v6c0 5-4 9-8 11-4-2-8-6-8-11V5l8-3ZM8.5 12l2.5 2.5 5-5"/></svg>
        仅连接本机服务，请勿分享配对码或链接。
      </small>
    </form>
  </main>
{/if}

<style>
  :global(body) { background: var(--page-bg); color: var(--text-main); }
  main { display: grid; place-items: center; padding: 16px; min-height: 100dvh; }
  form, dialog {
    padding: clamp(22px, 5vw, 32px); width: min(406px, 100%); min-width: 0; border-radius: 14px;
    border: 1px solid var(--theme-border); color: var(--text-main); background: var(--surface-card);
    box-shadow: 0 18px 56px rgb(0 0 0 / 22%);
  }
  form { display: grid; grid-template-columns: minmax(0, 1fr); gap: 12px; }
  form h1 { margin-bottom: 13px; }
  form { --brand-size: 36px; }
  form label { font-size: 13px; font-weight: 600; margin-top: 6px; }
  form button, input { width: 100%; min-width: 0; height: 42px; font-size: 14px; }
  input {
    display: block; background: var(--surface-subtle); border-radius: 8px; border: 1px solid var(--theme-border);
    margin-top: 6px; padding-inline: 12px; font: 16px var(--mono-font);
  }
  input::placeholder { font-size: 13px; color: var(--text-soft); }
  :is(button, input):focus-visible { outline: 2px solid var(--theme-info); outline-offset: 2px; }
  small { color: var(--text-soft); display: flex; align-items: center; gap: 6px; margin-top: 8px; font-size: 12px; }
  small svg { stroke: var(--text-soft); stroke-width: 1.8; fill: none; width: 16px; flex: none; }
  .console { display: flex; flex-direction: column; height: 100dvh; min-width: 0; }
  .topbar, h1, .meta, .platform, .actions, .segments { display: flex; align-items: center; }
  .topbar { padding: 10px 18px; flex-wrap: wrap; gap: 12px; border-bottom: 1px solid var(--theme-line); background: var(--surface-card); }
  h1 { gap: 8px; font-weight: 650; font-size: 16px; }
  .meta { font-weight: 500; font-size: 12px; color: var(--text-muted); }
  h2 { font-size: 17px; font-weight: 650; }
  .meta { margin-left: auto; gap: 10px; }
  code { font: 12px var(--mono-font); font-variant-numeric: tabular-nums; color: var(--text-soft); }
  .platform { gap: 6px; }
  i { border-radius: 50%; background: var(--theme-good); width: 7px; height: 7px; }
  .offline i { background: var(--theme-danger); }
  .segments { gap: 2px; border-radius: 9px; padding: 3px; background: var(--surface-subtle); margin-left: 8px; }
  button {
    background: var(--surface-elevated); border: 1px solid var(--theme-border); height: 32px;
    border-radius: 8px; font-size: 12px; padding-inline: 12px; font-weight: 550; cursor: pointer;
  }
  .segments button { height: 28px; background: transparent; color: var(--text-muted); border-radius: 6px; border: none; }
  .segments button[aria-pressed="true"] { background: var(--surface-elevated); color: var(--theme-primary); box-shadow: 0 1px 3px rgb(0 0 0 / 28%); }
  button:enabled:hover { background: var(--surface-hover); }
  .primary { color: var(--theme-inverse); background: var(--theme-primary); border: none; font-weight: 650; }
  .primary:enabled:hover { background: color-mix(in srgb, var(--theme-primary), var(--text-main) 15%); }
  .exit, p[role="alert"] { color: var(--theme-danger); }
  p { color: var(--text-muted); font-size: 13px; line-height: 1.7; text-wrap: pretty; overflow-wrap: anywhere; }
  .banner { padding: 8px 16px; }
  dialog { margin: auto; width: min(388px, 100vw - 32px); padding: 22px; }
  dialog::backdrop { background: rgb(5 10 18 / 68%); }
  dialog p { margin-block: 12px 22px; }
  .actions { justify-content: flex-end; gap: 8px; }
  @media (max-width: 620px) {
    .topbar { padding: 8px 12px; gap: 8px; }
    .topbar button, .actions button { height: 36px; }
    .segments { order: 1; width: 100%; margin: 0; }
    .segments button { flex: 1; }
  }
  @media (max-height: 440px) {
    .topbar.manual { display: none; }
  }
  @media (prefers-reduced-motion: no-preference) {
    button { transition: background-color 140ms ease; }
  }
</style>
