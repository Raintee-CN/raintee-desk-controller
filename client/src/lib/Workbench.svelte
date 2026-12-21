<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { api } from "./api";
  import { SshDesk } from "./ssh.svelte";
  import SshWorkbench from "./components/SshWorkbench.svelte";
  import { DesktopView } from "./remote.svelte";
  import type { ShareAction } from "./sharing";
  import RemotePanel from "./components/RemotePanel.svelte";
  import UpdatePanel from "./components/UpdatePanel.svelte";
  import ViewportPanel from "./components/ViewportPanel.svelte";
  import Settings from "./components/Settings.svelte";
  import Brand from "./components/Brand.svelte";
  import DeskIcon from "./components/DeskIcon.svelte";
  import "./desk.css";
  import DevicesTab from "./components/DevicesTab.svelte";
  import FlightsTab from "./components/FlightsTab.svelte";
  import type { HudEvent, SessionSnapshot } from "./types";
  const pages = [
    ["screen", "桌面远控"], ["ssh", "SSH 运维"], ["history", "操作记录"], ["settings", "系统设置"]
  ] as const;
  type Page = typeof pages[number][0];
  let page = $state<Page>("screen");
  let updates: UpdatePanel;
  let devices = $state<DevicesTab>();
  let focusRelay = $state(false);
  let feedback = $state("");
  let available = $state(false);
  let hostSharing = $state(false);
  let busy = $state(false);
  function navigate(next: Page, relay = false) {
    if (next !== "screen" && remote.locked) return;
    feedback = "";
    focusRelay = relay;
    page = next;
  }

  const remote = new DesktopView();
  const ssh = new SshDesk(request => invoke("ssh_control", { request }));
  const showSsh = $derived(page === "ssh");
  let handback: HTMLDialogElement;
  let confirmTarget = $state.raw<{ view: typeof remote.view; phase: string; frame: number } | null>(null);

  function action(request: ShareAction) {
    if (request === "resume") {
      confirmTarget = { view: remote.view, phase: remote.view.phase, frame: remote.view.frame };
      handback.showModal();
    } else void remote.action(request);
  }

  const sameSession = $derived(confirmTarget?.view === remote.view &&
    confirmTarget.phase === remote.view.phase && !remote.view.readOnly &&
    remote.view.frame >= confirmTarget.frame && !!remote.view.image);
  $effect(() => {
    if (!sameSession && handback?.open) handback.close();
  });

  function confirmResume() {
    if (sameSession) void remote.action("resume");
    handback.close();
  }

  function releaseOutsidePanel(event: KeyboardEvent) {
    if (event.key !== "Escape" || event.isComposing || event.defaultPrevented || handback?.open) return;
    if (remote.view.phase === "manual" || remote.view.phase === "requesting") {
      event.preventDefault();
      void remote.action("release");
    }
  }

  let snapshot = $state<SessionSnapshot>({
    active: false,
    mode: "idle",
    session_id: "-",
    status_text: "正在连接灵控本地守护进程…",
    cursor_x: 0,
    cursor_y: 0,
    active_monitor: 0,
    action_count: 0,
    glow_intensity: 0.88,
    hud_full: false, hud_keys: false, exclude_hud_from_capture: true,
    human_yield_enabled: true,
    privacy_shield_enabled: true,
    flight_recorder_enabled: true,
    remote_access_enabled: false,
    remote_read_only: false,
    device_name: "本机",
    device_id: "LK-000-000",
    temp_pin: "------",
    relay_enabled: false,
    relay_connected: false,
    updated_at: "",
  });

  let overlayMode = $state<"none" | "grid" | "som">("none");
  let drawCursor = $state(true);
  let mcpExePath = $state("lingkong-mcp.exe");
  const watching = $derived(!!remote.device && !["offline", "ended"].includes(remote.view.phase));
  const sessionActive = $derived(ssh.active || showSsh || snapshot.active || hostSharing || watching);
  const modes = { idle: "本机待命", controlling: "本机操作中", thinking: "本机观察中", yielded: "本机已暂停", blocked: "紧急停止" };

  const mcpConfigJson = $derived(
    JSON.stringify(
      {
        mcpServers: {
          lingkong: {
            command: mcpExePath,
            args: [],
          },
        },
      },
      null,
      2
    )
  );

  async function refreshHealth() {
    try {
      const d = await api.health();
      available = !!d.snapshot;
      hostSharing = d.host_sharing === true;
      if (d.snapshot) snapshot = d.snapshot;
      if (d.mcp_exe_path) mcpExePath = d.mcp_exe_path;
    } catch {
      available = false;
    }
  }

  async function control(action: "pause" | "resume" | "stop") {
    if (busy) return;
    busy = true;
    feedback = "";
    try {
      const result = await api.callTool("cua_session_control", { action });
      if (!result.ok) feedback = result.text || "无法更改控制状态。";
      await refreshHealth();
    } catch {
      feedback = "本机服务无响应，请检查连接。";
    } finally {
      busy = false;
    }
  }

  async function patchConfig(patch: Record<string, unknown>) {
    feedback = "";
    try {
      const d = await api.patchConfig(patch);
      if (!d.ok || !d.snapshot) {
        feedback = d.error || "设置更新失败。";
        return false;
      }
      snapshot = d.snapshot;
      return true;
    } catch {
      feedback = "无法保存设置，请检查本机服务。";
      return false;
    }
  }

  onMount(() => {
    refreshHealth();
    const unmount = remote.mount();

    let unlisten: (() => void) | null = null;
    listen<HudEvent>("hud-event", (ev) => {
      const p = ev.payload;
      if (p.event === "session_changed") {
        const changed = p.snapshot.active !== snapshot.active;
        snapshot = p.snapshot;
        if (changed) void refreshHealth();
      }
      else if (p.event === "cursor_moved") {
        snapshot.cursor_x = p.x;
        snapshot.cursor_y = p.y;
      } else if (p.event === "action_caption") {
        snapshot.status_text = p.caption;
        snapshot.action_count = p.action_count;
      } else if (p.event === "guard_triggered") {
        snapshot.status_text = p.reason;
        snapshot.mode = p.mode;
      }
    }).then((fn) => (unlisten = fn));

    const poll = setInterval(refreshHealth, 3000);
    return () => {
      unmount();
      clearInterval(poll);
      if (unlisten) unlisten();
    };
  });
</script>

<svelte:window onkeydown={releaseOutsidePanel} />

<div class="shell">
  <header class="desk bar">
    <h1><Brand /></h1>
    <nav class="segments" aria-label="工作区">
      {#each pages as [key, label]}
        <button aria-pressed={page === key} disabled={remote.locked && key !== "screen"}
          title={remote.locked && key !== "screen" ? "请先释放桌面控制权" : label}
          onclick={() => navigate(key)}><DeskIcon name={key} />{label}</button>
      {/each}
    </nav>
    <div class="line end">
      {#if page !== "screen" && watching}
        <button class="btn compact" onclick={() => navigate("screen")}>返回观屏</button>
      {/if}
      {#if snapshot.active}
        {#if !hostSharing && snapshot.mode !== "blocked"}
          <button class="btn compact" disabled={busy}
            onclick={() => control(snapshot.mode === "yielded" ? "resume" : "pause")}>
            {snapshot.mode === "yielded" ? "恢复本机" : "暂停本机"}
          </button>
        {/if}
        <button class="btn danger compact" disabled={busy} onclick={() => control("stop")}>{hostSharing ? "停止本机共享" : "停止本机接管"}</button>
      {:else if !showSsh && !watching}
        <span class="pill" class:good={available}>{available ? modes[snapshot.mode] : "等待本机服务"}</span>
      {/if}
      <UpdatePanel bind:this={updates} locked={remote.locked} {sessionActive} />
    </div>
  </header>

  <SshWorkbench {ssh} visible={showSsh} onShow={() => navigate("ssh")} onLeave={() => navigate("screen")}
    listenClosed={reset => listen("ssh-closed", reset)} />
  {#if feedback}
    <div class="desk line feedback" role="alert">{feedback}
      <button class="btn compact flat" onclick={() => feedback = ""}>关闭</button>
    </div>
  {/if}
  {#if page === "screen"}
    <main class="desk desktop">
      <div class="view">
        {#if remote.sources.length > 1 || remote.code || remote.pinNote}
          <div class="line tools">
            {#if remote.sources.length > 1}
              <select aria-label="选择跟随的 AI 会话" disabled={remote.locked} class="field"
                value={remote.source} onchange={(e) => remote.select(e.currentTarget.value)}>
                {#each remote.sources as item}
                  <option value={item.source}>{item.source} · {item.device === "local" ? "本机" : item.device}</option>
                {/each}
              </select>
            {/if}
            <span class="note clip">{remote.pinNote}</span>
            {#if remote.code}<span class="code">核对码 <strong class="mono">{remote.code}</strong></span>{/if}
          </div>
        {/if}
        {#if remote.device}
          <RemotePanel view={remote.view} onAction={action}
            onInput={(input, frame) => remote.input(input, frame)}
            onMonitor={(index) => remote.monitor(index)}
            onFollow={(value) => remote.follow(value)} />
        {:else}
          <ViewportPanel {snapshot} {available} {overlayMode} {drawCursor}
            follow={remote.view.follow} onFollow={() => remote.follow(!remote.view.follow)}
            onConnect={() => devices?.focusCode()} />
        {/if}
      </div>
      <aside aria-label="设备连接与配对">
        <DevicesTab bind:this={devices} {sessionActive} onPatchConfig={patchConfig} current={remote.device} locked={remote.locked}
          onSettings={() => navigate("settings", true)}
          onPreview={(id, follow) => remote.open(id, follow)}
          onRemove={(id) => { if (remote.device === id) remote.local(); }} />
      </aside>
    </main>
  {:else if page === "history"}
    <main class="desk body"><FlightsTab /></main>
  {:else if page === "settings"}
    <main class="desk body">
      <Settings {snapshot} {available} {sessionActive} {focusRelay} {mcpConfigJson} bind:overlayMode bind:drawCursor
        onPatchConfig={patchConfig} onUpdate={() => updates.show()} />
    </main>
  {/if}
  <div class="desk">
    <dialog bind:this={handback} onclose={() => confirmTarget = null} aria-labelledby="handoff-title" class="modal">
      <div class="stack">
        <h2 id="handoff-title" class="title">将控制权交还 AI？</h2>
        <p class="note">AI 将能再次操作「{remote.view.device}」。继续前需要重新截图，之前的点击和输入不会重放。</p>
        <div class="line end">
          <button class="btn" onclick={() => handback.close()}>取消</button>
          <button class="btn primary" onclick={confirmResume}>确认交还</button>
        </div>
      </div>
    </dialog>
  </div>
</div>

<style>
  .shell { display: flex; flex-direction: column; height: 100dvh; background: var(--page-bg); color: var(--text-main); overflow: hidden; }
  .bar { display: flex; align-items: center; padding: 12px 18px; flex-wrap: wrap; gap: 14px; background: var(--surface-card); border-bottom: 1px solid var(--theme-line); }
  h1 { display: flex; align-items: center; gap: 8px; font-size: 16px; font-weight: 650; }
  .end { margin-left: auto; }
  .feedback { padding: 6px 18px; color: var(--theme-danger); justify-content: center; }
  main, .view { display: flex; flex: 1; min-height: 0; min-width: 0; }
  .body { overflow: auto; }
  .view { flex-direction: column; }
  aside { width: clamp(332px, 30vw, 388px); flex: none; min-height: 0; padding: 16px; overflow-y: auto; background: var(--surface-subtle); }
  .tools { margin: 12px 16px 0; }
  .tools select { width: auto; max-width: 55%; }
  .code { flex: none; margin-left: auto; }
  .code strong { color: var(--theme-primary); letter-spacing: .12em; }
  .modal { width: min(390px, 95vw); }
  @media (max-width: 1120px) {
    .bar { padding: 10px 12px; gap: 10px; }
    .bar nav button { padding-inline: 9px; }
    aside { padding: 12px; }
  }
  @media (max-width: 880px) {
    nav { order: 1; width: 100%; overflow-x: auto; }
    nav button { flex: 1; }
  }
  @media (max-width: 720px) {
    .desktop { display: block; overflow: auto; }
    .view { min-height: 420px; height: 62dvh; }
    aside { width: 100%; overflow: visible; }
    .bar nav button { padding-inline: 6px; font-size: 12px; }
    nav :global(svg) { display: none; }
  }
</style>
