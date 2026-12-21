<script lang="ts">
  import { onMount, tick, untrack } from "svelte";
  import { modes, type Profile, type SshDesk } from "../ssh.svelte";
  import SshDialog from "./SshDialog.svelte";


  let { ssh, visible, web = false, onShow, onLeave, listenClosed }: {
    ssh: SshDesk; visible: boolean; web?: boolean; onShow?: () => void; onLeave?: () => void;
    listenClosed?: (reset: () => void) => Promise<() => void>;
  } = $props();

  const blank: Profile = { id: "", name: "", host: "", user: "", port: 22, keyPath: "", fingerprint: "" };
  const snapshot = $derived(ssh.snapshot);
  const mode = $derived(modes[snapshot.phase]);
  const unavailable = $derived(ssh.busy || ssh.offline);
  const jobs: Record<string, string> = { uptime: "运行时间", disk: "根分区", memory: "内存", load: "系统负载" };
  let selection = $state("");
  const current = $derived(snapshot.profiles.find(p => p.id === (snapshot.active || selection)) ?? snapshot.profiles[0]);
  const manual = $derived(snapshot.phase === "manual");
  const terminal = $derived(manual ? import("./SshTerminal.svelte") : null);
  const ai = $derived(snapshot.phase === "ai");
  const error = $derived(ssh.offline ? "SSH 服务暂时无响应，正在重试。" : ssh.message || snapshot.error);
  let guard = $state<"off" | "waiting" | "ready" | "blocked">("off");
  let generation = 0;
  let log = $state<HTMLDivElement>();
  let returnButton = $state<HTMLButtonElement>();
  let stick = $state(true);

  type Kind = "edit" | "connect" | "delete" | "grant";
  let dialog = $state.raw<{ kind: Kind; profile: Profile } | undefined>();
  function open(kind: Kind, profile: Profile) {
    if (guard !== "ready" || dialog || unavailable) return;
    ssh.message = "";
    dialog = { kind, profile };
  }
  function close(id?: string) {
    if (id) selection = id;
    dialog = undefined;
    ssh.message = "";
  }

  async function protect() {
    const attempt = ++generation;
    guard = "waiting";
    ssh.message = "";
    const ok = await ssh.protection(true);
    if (attempt === generation) guard = ok ? "ready" : "blocked";
  }
  function leave(keepDraft = false) {
    generation++;
    if (!(keepDraft && dialog?.kind === "edit")) close();
    if (guard === "ready" || guard === "waiting") void ssh.protection(false);
    guard = "off";
  }
  $effect(() => {
    if (visible && (!web || !document.hidden)) untrack(protect);
    else untrack(leave);
  });

  $effect(() => {
    if ((!visible && !ssh.active) || (web && !ssh.active)) return;
    const interval = manual ? 65 : ssh.active ? 180 : 1000;
    const timer = window.setInterval(() => {
      if (!document.hidden && (ssh.active || guard === "ready")) ssh.refresh();
    }, interval);
    return () => clearInterval(timer);
  });

  onMount(() => {
    const reset = () => {
      generation++;
      guard = "off";
      close();
      ssh.clear();
      onLeave?.();
    };
    const unlisten = listenClosed?.(reset).catch(() => undefined);
    const visibility = () => {
      if (!visible) return;
      if (document.hidden) leave(web);
      else void protect();
    };
    document.addEventListener("visibilitychange", visibility);
    return () => {
      void unlisten?.then(fn => fn?.());
      document.removeEventListener("visibilitychange", visibility);
      leave();
    };
  });

  function scrollEnd() {
    if (log) log.scrollTop = log.scrollHeight;
  }
  $effect(() => {
    if (visible && !manual && ssh.transcript.length && stick) {
      void tick().then(scrollEnd);
    }
  });
  $effect(() => {
    if (!snapshot.session) stick = true;
  });

  function take(event: MouseEvent) {
    if (!event.isTrusted || !document.hasFocus()) return;
    void ssh.act({ op: "take", cols: 90, rows: 24 });
  }
</script>

{#snippet icon(kind: "terminal" | "host" | "plus" | "shield")}
  <svg viewBox="0 0 24 24" aria-hidden="true">
    {#if kind === "terminal"}
      <rect x="2" y="4" width="20" height="16" rx="3"/><path d="m7 9 3 3-3 3m6 0h4"/>
    {:else if kind === "host"}
      <rect x="3" y="4" width="18" height="6" rx="2"/><rect x="3" y="14" width="18" height="6" rx="2"/>
      <path d="M6.5 7h.5m-.5 10h.5"/>
    {:else if kind === "plus"}
      <path d="M12 5v14M5 12h14"/>
    {:else}
      <path d="m12 2 8 3v6c0 5-4 9-8 11-4-2-8-6-8-11V5l8-3ZM8.5 12l2.5 2.5 5-5"/>
    {/if}
  </svg>
{/snippet}

{#snippet status()}
  <span class="badge" class:ai class:manual class:live={ssh.active} role="status">
    <i></i>{mode}{snapshot.job ? " · " + (jobs[snapshot.job] ?? "查询中") : ""}
  </span>
{/snippet}

{#snippet controls()}
  {#if ai}
    {#if snapshot.job}<button class="danger" disabled={ssh.busy} onclick={() => ssh.act({ op: "stop" })}>停止查询</button>{/if}
    <button disabled={ssh.busy} onclick={() => ssh.act({ op: "pause" })}>暂停 AI</button>
  {/if}
  <button class="danger" disabled={ssh.busy} onclick={() => ssh.act({ op: "disconnect" })}>{snapshot.phase === "connecting" ? "取消连接" : "断开"}</button>
{/snippet}

{#if ssh.active && !visible}
  <div class="ssh strip">
    {@render icon("terminal")}
    <strong class="clip">SSH · <bdi>{current?.name}</bdi></strong>
    {@render status()}
    <span class="muted clip">{ssh.offline ? "SSH 暂时无响应" : "SSH 连接已保留，切回终端可继续操作"}</span>
    <div class="actions">{@render controls()}<button class="primary" onclick={onShow}>查看终端</button></div>
  </div>
{/if}

{#if visible && guard !== "ready"}
  <section class="ssh center">
    <div class="empty">
      <span class="tile">{@render icon("shield")}</span>
      {#if guard === "blocked"}
        <h2>暂时无法进入 SSH 工作区</h2>
        <p role="alert">{ssh.message || "请先停止桌面操作和共享，再重试。"}</p>
        <div class="actions">{#if onLeave && !ssh.active}<button onclick={onLeave}>返回桌面</button>{/if}<button class="primary" onclick={protect}>重试</button></div>
      {:else}
        <h2 role="status">正在检查工作区…</h2>
      {/if}
    </div>
  </section>
{/if}
{#if guard === "ready" || ssh.active}
  <section class="ssh workspace" class:connected={ssh.active} class:concealed={!visible || guard !== "ready"} aria-label="SSH 运维">
    <aside>
      <header>
        <h2>SSH 主机<span class="count">{snapshot.profiles.length}</span></h2>
        {#if snapshot.profiles.length}
          <button class="compact" disabled={ssh.active || unavailable} onclick={() => open("edit", blank)}>
            {@render icon("plus")}添加
          </button>
        {/if}
      </header>
      <div class="list">
        {#each snapshot.profiles as profile (profile.id)}
          <button class="host" aria-pressed={current?.id === profile.id} disabled={ssh.active || unavailable}
            onclick={() => { selection = profile.id; ssh.message = ""; }}>
            {@render icon("host")}
            <span><strong class="clip"><bdi>{profile.name}</bdi></strong>
              <code class="clip"><bdi>{profile.user}@{profile.host}</bdi></code>
            </span>
            {#if profile.relay}<small>中继</small>{/if}
          </button>
        {:else}
          <p class="placeholder">还没有主机。添加后可从这里切换连接。</p>
        {/each}
      </div>
      {#if current}
        <div class="summary">
          <select aria-label="选择 SSH 主机" value={current.id} disabled={ssh.active || unavailable}
            onchange={event => { selection = event.currentTarget.value; ssh.message = ""; }}>
            {#each snapshot.profiles as item (item.id)}
              <option value={item.id}>{item.name} · {item.user}@{item.host}</option>
            {/each}
          </select>
          <div class="row"><strong>连接详情</strong>
            <span>{current.relay ? "SSH 中继" : "直接连接"}</span>
          </div>
          <code><bdi>{current.user}@{current.host}</bdi> · {current.port}</code>
          {#if current.relay}
            <small>中继节点</small>
            <code><bdi>{current.relay.agent}</bdi></code>
          {/if}
          <small>主机指纹</small>
          <code>{current.fingerprint}</code>
          {#if !ssh.active}
            <div class="actions">
              <button class="compact" disabled={unavailable} onclick={() => open("edit", current)}>编辑</button>
              <button class="compact danger" disabled={unavailable} onclick={() => open("delete", current)}>移除</button>
            </div>
          {/if}
        </div>
      {/if}
    </aside>

    <div class="pane">
      <header>
        {@render icon("terminal")}
        <h2 class="clip"><bdi>{current?.name || "SSH 终端"}</bdi></h2>
        {@render status()}
        {#if current && ssh.active}
          <div class="actions">
            {@render controls()}
            {#if manual}
              <button class="primary" disabled={unavailable} bind:this={returnButton}
                onclick={() => open("grant", current)}>交还 AI</button>
            {:else if ai || snapshot.phase === "paused"}
              {#if !ai}<button class="primary" disabled={unavailable} onclick={() => open("grant", current)}>授权 AI 只读</button>{/if}
              <button class:primary={ai} title="停止当前 AI 查询并打开独占终端" disabled={unavailable}
                onclick={take}>人工接管</button>
            {/if}
          </div>
        {/if}
      </header>
      {#if error && !dialog}
        <div class="error" role="alert">{error}</div>
      {/if}
      <div class="screen">
        {#if !ssh.active}
          <div class="center">
            <div class="empty">
              <span class="tile">{@render icon("terminal")}</span>
              <h2>{current ? "准备连接" : "添加第一台 SSH 主机"}</h2>
              <p>{current ? "连接后可手动使用终端，或单独授权 AI 执行只读查询。"
                : "直接连接服务器，或经过已授权的 SSH 中继节点。私钥始终保留在主控机。"}</p>
              <button class="primary" disabled={unavailable} onclick={() => current ? open("connect", current) : open("edit", blank)}>
                {#if !current}{@render icon("plus")}添加主机{:else}连接 SSH{/if}
              </button>
            </div>
          </div>
        {:else if manual && terminal}
          {#key snapshot.session}
            {#await terminal}
              <p role="status">正在打开终端…</p>
            {:then component}
              <component.default {ssh} {web} onLeave={() => returnButton?.focus()} />
            {:catch}
              <p role="alert">无法加载终端。请断开连接后重试。</p>
            {/await}
          {/key}
        {:else}
          <!-- svelte-ignore a11y_no_noninteractive_tabindex (Keyboard users need a scrollable terminal transcript.) -->
          <div class="log" bind:this={log} role="log" aria-label="AI 查询与输出" tabindex="0" aria-live="polite"
            onscroll={event => { const el = event.currentTarget; stick = el.scrollHeight - el.scrollTop - el.clientHeight < 24; }}>
            {#each ssh.transcript as entry (entry.seq)}
              {#if entry.kind === "notice"}
                <p>{entry.text}</p>
              {:else}<span>{entry.text}</span>{/if}
            {/each}
            {#if snapshot.phase === "paused"}
              <p class="hint">选择「授权 AI 只读」允许查询，或「人工接管」打开独占终端。</p>
            {:else if ai && !snapshot.job}
              <p class="hint">等待 Codex 或其他已接入灵控的 MCP 客户端查询…</p>
            {:else if !ai}
              <p class="hint">{mode}…</p>
            {/if}
          </div>
          {#if !stick}<button class="compact scroll" onclick={() => { stick = true; scrollEnd(); }}>回到最新输出 ↓</button>{/if}
        {/if}
      </div>
      <footer class:manual-footer={manual}>
        {@render icon("shield")}
        {#if manual}
          <span>人工终端内容不会交给 AI。按 <kbd>Shift + Esc</kbd> 返回工具栏。</span>
        {:else if ai}
          <span>仅允许运行时间、内存、根分区和系统负载查询。10 分钟无操作自动暂停。</span>
        {:else if ssh.active}
          <span>接管或断开会关闭当前通道，已启动的远端任务可能继续运行。</span>
        {:else if web}
          <span>私钥留在本机。切到后台会暂停 AI，离开超过 2 分钟会断开 SSH。</span>
        {:else}
          <span>SSH 与桌面分别授权。返回桌面后即可使用桌面控制和安装更新。</span>
        {/if}
      </footer>
    </div>
  </section>
{/if}
{#if dialog && visible}
  <SshDialog {ssh} kind={dialog.kind} profile={dialog.profile} ready={guard === "ready"} onClose={close} />
{/if}

<style>
  .ssh { color: var(--text-main); font-size: 12px; min-width: 0; }
  .workspace {
    flex: 1; min-height: 0; background: var(--page-bg); display: grid;
    grid-template-columns: clamp(234px, 24vw, 304px) minmax(0, 1fr); gap: 14px; padding: 16px;
  }
  .concealed { display: none; }
  aside, .pane {
    min-height: 0; display: flex; flex-direction: column; overflow: hidden; border-radius: 10px;
    background: var(--surface-card); border: 1px solid var(--theme-line);
  }
  .pane { background: var(--terminal-bg); }
  .strip, header, footer, button, .actions, .row, .badge, .tile { display: flex; align-items: center; gap: 8px; }
  .actions { margin-left: auto; flex-shrink: 0; }
  .row, aside header { justify-content: space-between; }
  .strip { flex: none; padding: 7px 18px; background: var(--surface-elevated); border-bottom: 1px solid var(--theme-line); }
  .strip strong { max-width: 28%; }
  header { padding: 11px 14px; height: 56px; border-bottom: 1px solid var(--theme-line); flex-shrink: 0; background: var(--surface-card); }
  h2 { font-size: 14px; font-weight: 650; }
  .count { color: var(--text-soft); font-size: 11px; margin-left: 8px; }
  code, .log, kbd, .count { font-family: var(--mono-font); font-variant-numeric: tabular-nums; }
  svg { width: 17px; height: 17px; flex-shrink: 0; stroke: currentColor; stroke-linejoin: round; stroke-width: 1.8; stroke-linecap: round; fill: none; }
  .pane header svg, .strip svg { color: var(--theme-primary); }
  .clip { display: block; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  button {
    cursor: pointer; justify-content: center; gap: 5px; flex: none; border-radius: 8px; height: 32px; padding-inline: 12px;
    background: var(--surface-elevated); border: 1px solid var(--theme-border); font-weight: 550;
  }
  button:enabled:hover { background: var(--surface-hover); }
  :is(button, .log):focus-visible { outline: 2px solid var(--theme-info); outline-offset: 2px; }
  .primary { color: var(--theme-inverse); background: var(--theme-primary); border: none; font-weight: 650; }
  .primary:enabled:hover { background: color-mix(in srgb, var(--theme-primary), var(--text-main) 15%); }
  .danger { color: var(--theme-danger); }
  .compact, .strip button { height: 26px; padding-inline: 9px; border-radius: 7px; }
  .compact svg { width: 14px; }
  .badge { color: var(--text-muted); padding: 3px 9px; gap: 6px; border-radius: 999px; background: color-mix(in srgb, currentColor 9%, transparent); flex: none; font-size: 11px; }
  .badge i { width: 6px; height: 6px; border-radius: 50%; background: currentColor; }
  .live { color: var(--theme-info); }
  .ai { color: var(--theme-good); }
  .manual { color: var(--theme-primary); }
  .muted, .empty p, .row span, .host code { color: var(--text-muted); }
  .list { min-height: 0; overflow: auto; padding: 10px; flex: 1; }
  .host { height: auto; max-width: 100%; width: 100%; padding: 10px; gap: 10px; text-align: start; justify-content: start; background: transparent; border-color: transparent; }
  .host + .host { margin-top: 4px; }
  .host[aria-pressed="true"] { background: var(--surface-elevated); border-color: var(--theme-border); opacity: 1; }
  .host[aria-pressed="true"] svg { color: var(--theme-primary); }
  .host span { flex: 1; min-width: 0; }
  .host strong { font-size: 13px; }
  .host code { margin-top: 2px; font-weight: 400; }
  .placeholder { margin: 4px; padding: 16px; text-align: center; border: 1px dashed var(--theme-border); border-radius: 8px; color: var(--text-soft); line-height: 1.85; }
  .summary { margin: 10px; padding: 12px; display: grid; grid-template-columns: minmax(0, 1fr); gap: 5px; background: var(--surface-subtle); border: 1px solid var(--theme-line); border-radius: 10px; max-height: 52%; overflow: auto; }
  .summary select { display: none; }
  small { color: var(--text-soft); font-size: 11px; }
  .summary small { margin-top: 5px; }
  .summary code { overflow-wrap: anywhere; color: var(--text-muted); }
  .summary .actions { margin-top: 8px; }
  .screen { display: flex; min-height: 0; position: relative; flex: 1; padding: 14px; }
  .center { display: grid; place-items: center; flex: 1; overflow: auto; }
  .empty { max-width: 335px; display: flex; padding: 20px; flex-direction: column; align-items: center; gap: 10px; text-align: center; text-wrap: pretty; line-height: 1.8; }
  .empty h2 { font-size: 16px; }
  .empty .primary { margin-top: 6px; }
  .tile { height: 42px; width: 42px; border-radius: 10px; background: color-mix(in srgb, var(--theme-primary) 12%, transparent); color: var(--theme-primary); justify-content: center; }
  .tile svg { width: 25px; height: 25px; }
  .log { color: var(--terminal-text); font-size: 14px; line-height: 1.65; overflow: auto; flex: 1; min-width: 0; overflow-wrap: anywhere; white-space: pre-wrap; }
  .log p { color: var(--theme-info); font-size: 12px; line-height: 2.2; }
  .log .hint { font-family: inherit; margin-top: 8px; color: var(--text-muted); }
  .scroll { position: absolute; bottom: 16px; right: 28px; }
  .error { color: var(--theme-danger); background: color-mix(in srgb, currentColor 8%, transparent); padding: 10px 16px; overflow-wrap: anywhere; }
  footer { padding: 9px 14px; background: var(--surface-card); color: var(--text-muted); line-height: 1.7; border-top: 1px solid var(--theme-line); }
  footer svg { width: 15px; color: var(--text-soft); }
  @media (max-width: 1024px) {
    header { padding-inline: 10px; }
    .workspace { gap: 10px; padding: 12px; }
    .actions { gap: 6px; }
    button { padding-inline: 10px; }
  }
  @media (max-width: 960px) {
    .pane header { height: auto; flex-wrap: wrap; padding-block: 9px; }
    .pane header h2 { flex: 1; }
    .pane header .actions { flex-wrap: wrap; max-width: 100%; }
    .connected .pane header .actions { width: 100%; justify-content: flex-end; }
  }
  @media (max-width: 760px) {
    .workspace { grid-template-columns: minmax(0, 1fr); grid-template-rows: auto minmax(0, 1fr); padding: 8px; gap: 8px; }
    .connected { grid-template-rows: minmax(0, 1fr); }
    .connected aside, aside:not(:has(.summary)), .list, .summary :is(.row, code, small) { display: none; }
    aside:not(:has(.summary)) + .pane { grid-row: 1 / -1; }
    aside header { padding: 8px 10px 0; height: auto; border: none; }
    .summary { display: flex; padding: 0; margin: 8px 10px 10px; gap: 8px; max-height: none; background: transparent; border: none; border-radius: 0; overflow: visible; }
    .summary .actions { margin-top: 0; }
    .summary select { display: block; width: 100%; min-width: 0; padding: 0 8px; border-radius: 8px; color: var(--text-main); background: var(--surface-subtle); border: 1px solid var(--theme-border); font: 12px var(--mono-font); font-variant-numeric: tabular-nums; }
    button, .compact { height: 38px; }
    .pane header button { flex: 1 0 auto; padding-inline: 6px; }
    .screen { padding: 10px; }
    .empty { padding: 14px; }
    .empty .primary { padding-inline: 20px; }
    footer { padding: 8px 10px; }
    footer.manual-footer { display: none; }
    .log { font-size: 13px; }
  }
  @media (max-height: 540px) {
    .connected .pane header .actions { width: auto; }
    .connected footer { display: none; }
  }
  @media (max-height: 460px) and (max-width: 760px) {
    .workspace:not(.connected) { overflow: auto; grid-template-rows: auto minmax(168px, 1fr); }
    .pane footer, .pane .tile { display: none; }
    .pane .empty { padding: 0; gap: 4px; line-height: 1.4; }
  }
  @media (prefers-reduced-motion: no-preference) {
    button { transition: background-color 140ms ease, border-color 140ms ease; }
  }
</style>
