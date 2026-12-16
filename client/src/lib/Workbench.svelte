<script lang="ts">
  import { onMount } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { api } from "./api";
  import { DesktopView } from "./remote.svelte";
  import type { ShareAction } from "./sharing";
  import RemotePanel from "./components/RemotePanel.svelte";
  import UpdatePanel from "./components/UpdatePanel.svelte";
  import ViewportPanel from "./components/ViewportPanel.svelte";
  import GuardTab from "./components/GuardTab.svelte";
  import DevicesTab from "./components/DevicesTab.svelte";
  import PrivacyTab from "./components/PrivacyTab.svelte";
  import FlightsTab from "./components/FlightsTab.svelte";
  import type {
    FlightEventEntry,
    FlightSessionSummary,
    HudEvent,
    PrivacyRule,
    SessionSnapshot,
    SomElement,
    WindowEntry,
  } from "./types";

  const remote = new DesktopView();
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

  let activeTab = $state<"guard" | "devices" | "privacy" | "flights">("devices");
  let overlayMode = $state<"none" | "grid" | "som">("none");
  let drawCursor = $state(true);
  let excludeHudCapture = $state(true);

  let previewSrc = $state<string | null>(null);
  let previewMeta = $state<string>("点击「抓取显示器截图」预览大模型实际看到的画面与 AI 特殊准星光标");
  let somElements = $state<SomElement[]>([]);
  let isCapturing = $state(false);
  let isRunningDemo = $state(false);

  let privacyRules = $state<PrivacyRule[]>([]);
  let desktopWindows = $state<WindowEntry[]>([]);
  let flightSessions = $state<FlightSessionSummary[]>([]);
  let selectedSessionId = $state<string>("");
  let flightEvents = $state<FlightEventEntry[]>([]);
  let mcpExePath = $state<string>("lingkong-mcp.exe");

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
      if (d.snapshot) snapshot = d.snapshot;
      if (d.mcp_exe_path) mcpExePath = d.mcp_exe_path;
    } catch {
      // ignore transient startup
    }
  }

  async function refreshPrivacyAndWindows() {
    const [pRes, wRes] = await Promise.all([
      api.callTool("cua_privacy_shield", { action: "list" }),
      api.callTool("cua_window_manage", { action: "list" }),
    ]);
    if (pRes.data?.rules) privacyRules = pRes.data.rules;
    if (wRes.data?.windows) desktopWindows = wRes.data.windows;
  }

  async function refreshFlights() {
    const res = await api.callTool("cua_flight_log", { action: "list_sessions", limit: 25 });
    if (res.data?.sessions) {
      flightSessions = res.data.sessions;
      if (!selectedSessionId && flightSessions.length > 0) {
        await loadSessionEvents(flightSessions[0].session_id);
      }
    }
  }

  async function loadSessionEvents(sid: string) {
    selectedSessionId = sid;
    const res = await api.callTool("cua_flight_log", {
      action: "get_events",
      session_id: sid,
      limit: 40,
    });
    if (res.data?.events) flightEvents = res.data.events;
  }

  async function previewArchivedFrame(framePath: string) {
    const d = await api.readFrame(framePath);
    if (d.ok && d.base64_data) {
      previewSrc = `data:${d.mime_type};base64,${d.base64_data}`;
      previewMeta = `归档关键帧回放：${framePath}`;
    }
  }

  async function triggerScreenshot() {
    isCapturing = true;
    try {
      const res = await api.callTool("cua_screenshot", {
        monitor: 0,
        format: "webp",
        max_width: 1440,
        draw_cursor: drawCursor,
        overlay: overlayMode,
      });
      if (res.image_base64) {
        previewSrc = `data:${res.image_mime || "image/webp"};base64,${res.image_base64}`;
        somElements = res.data?.som_elements || [];
        previewMeta = res.text;
      } else {
        previewMeta = `截图返回异常: ${res.text}`;
      }
    } finally {
      isCapturing = false;
    }
  }

  async function triggerSessionAction(action: string, status_text?: string) {
    await api.callTool("cua_session_control", { action, status_text });
    await refreshHealth();
  }

  async function startLiveDemo() {
    isRunningDemo = true;
    try {
      await api.runDemo();
      setTimeout(() => {
        isRunningDemo = false;
        refreshFlights();
      }, 6500);
    } catch {
      isRunningDemo = false;
    }
  }

  async function patchConfig(patch: Record<string, unknown>) {
    const d = await api.patchConfig(patch);
    if (d.snapshot) snapshot = d.snapshot;
  }

  async function addPrivacyRule(pattern: string) {
    await api.callTool("cua_privacy_shield", { action: "add", pattern });
    await refreshPrivacyAndWindows();
  }

  async function removePrivacyRule(pattern: string) {
    await api.callTool("cua_privacy_shield", { action: "remove", pattern });
    await refreshPrivacyAndWindows();
  }

  async function testClickSom(tagId: number) {
    await api.callTool("cua_click_element", { tag_id: tagId, button: "left" });
  }

  const modeBadge = $derived.by(() => {
    switch (snapshot.mode) {
      case "controlling":
        return { label: "橙光接管中", cls: "bg-[#FF6A1A]/18 text-[#FF8C42] border-[#FF6A1A]/40" };
      case "thinking":
        return { label: "观察推理中", cls: "bg-[#22D3EE]/16 text-[#67E8F9] border-[#22D3EE]/40" };
      case "yielded":
        return { label: "人工礼让暂停", cls: "bg-[#F59E0B]/18 text-[#FCD34D] border-[#F59E0B]/40" };
      case "blocked":
        return { label: "安全熔断拦截", cls: "bg-[#EF4444]/18 text-[#FCA5A5] border-[#EF4444]/40" };
      default:
        return { label: "空闲待命", cls: "bg-slate-800 text-slate-300 border-slate-700" };
    }
  });

  onMount(() => {
    refreshHealth();
    refreshPrivacyAndWindows();
    refreshFlights();
    const unmount = remote.mount();

    let unlisten: (() => void) | null = null;
    listen<HudEvent>("hud-event", (ev) => {
      const p = ev.payload;
      if (p.event === "session_changed") snapshot = p.snapshot;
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

<div class="h-screen w-screen bg-[#12161F] text-[#EEF2F6] flex flex-col select-text overflow-hidden">
  <header class="h-14 px-5 border-b border-white/8 bg-[#161B26] flex items-center justify-between shrink-0">
    <div class="min-w-0 flex items-center gap-3.5">
      <div class="w-3.5 h-3.5 rounded-full bg-[#FF6A1A] shadow-[0_0_12px_#FF6A1A]"></div>
      <h1 class="shrink-0 text-base font-semibold tracking-tight text-white">LingKong 灵控中枢</h1>
      <UpdatePanel locked={remote.locked}
        sessionActive={snapshot.active || isRunningDemo || (!!remote.device && !["offline", "ended"].includes(remote.view.phase))} />
      {#if remote.device}
        <span class="text-xs text-[#67E8F9] truncate max-w-48">{remote.pinNote || "远程桌面"}</span>
      {:else}
      <span class="px-2.5 py-0.5 text-xs font-medium rounded-full border {modeBadge.cls}">
        {modeBadge.label}
      </span>
      <span class="text-xs text-[#8C97A8] truncate max-w-[230px]">{snapshot.status_text}</span>
      {/if}
    </div>

    <div class="shrink-0 flex items-center gap-3 text-xs">
      {#if remote.sources.length > 1}
        <select class="max-w-40 py-1 px-2 rounded border border-white/12 bg-[#10141D]" aria-label="选择跟随的 AI 会话"
          disabled={remote.locked} value={remote.source} onchange={(e) => remote.select(e.currentTarget.value)}>
          {#each remote.sources as item}
            <option value={item.source}>{item.source} · {item.device === "local" ? "本机" : item.device}</option>
          {/each}
        </select>
      {/if}
      {#if remote.code}
        <span class="text-slate-300">核对码 <strong class="font-mono text-[#FF9852] tracking-widest">{remote.code}</strong></span>
      {:else if !remote.device}
        <button class="rounded px-2.5 py-1 bg-white/5 border border-white/10 text-slate-200"
          role="switch" aria-checked={remote.view.follow} onclick={() => remote.follow(!remote.view.follow)}>
          跟随 AI · {remote.view.follow ? "开" : "关"}
        </button>
      {/if}
      {#if snapshot.active}
        <button
          onclick={() => triggerSessionAction("stop", "已手动释放桌面控制权")}
          class="px-3 py-1.5 rounded-md bg-[#EF4444] hover:bg-[#DC2626] text-white font-medium transition cursor-pointer"
        >
          停止本机接管
        </button>
      {/if}
    </div>
  </header>

  <div class="flex-1 flex min-h-0">
    {#if remote.device}
      <RemotePanel view={remote.view} onAction={action}
        onInput={(input, frame) => remote.input(input, frame)}
        onMonitor={(index) => remote.monitor(index)}
        onFollow={(value) => remote.follow(value)} />
    {:else}
    <ViewportPanel
      bind:overlayMode
      bind:drawCursor
      {previewSrc}
      {previewMeta}
      {somElements}
      {isCapturing}
      {isRunningDemo}
      onCapture={triggerScreenshot}
      onStartDemo={startLiveDemo}
      onSessionAction={triggerSessionAction}
      onClickSom={testClickSom}
    />
    {/if}

    <aside class="w-[38%] flex flex-col min-h-0 bg-[#151A24]">
      <nav class="flex border-b border-white/8 px-4 pt-3 gap-1 shrink-0">
        <button
          onclick={() => (activeTab = "guard")}
          class="px-3 py-2 text-xs font-medium rounded-t-md border-b-2 transition cursor-pointer {activeTab === 'guard' ? 'border-[#FF6A1A] text-white bg-[#1B2230]' : 'border-transparent text-[#8C97A8] hover:text-white'}"
        >
          安全护栏
        </button>
        <button
          onclick={() => (activeTab = "devices")}
          class="px-3 py-2 text-xs font-medium rounded-t-md border-b-2 transition cursor-pointer {activeTab === 'devices' ? 'border-[#FF6A1A] text-white bg-[#1B2230]' : 'border-transparent text-[#8C97A8] hover:text-white'}"
        >
          设备互联
        </button>
        <button
          onclick={() => { activeTab = "privacy"; refreshPrivacyAndWindows(); }}
          class="px-3 py-2 text-xs font-medium rounded-t-md border-b-2 transition cursor-pointer {activeTab === 'privacy' ? 'border-[#FF6A1A] text-white bg-[#1B2230]' : 'border-transparent text-[#8C97A8] hover:text-white'}"
        >
          隐私打码
        </button>
        <button
          onclick={() => { activeTab = "flights"; refreshFlights(); }}
          class="px-3 py-2 text-xs font-medium rounded-t-md border-b-2 transition cursor-pointer {activeTab === 'flights' ? 'border-[#FF6A1A] text-white bg-[#1B2230]' : 'border-transparent text-[#8C97A8] hover:text-white'}"
        >
          飞行记录
        </button>
      </nav>

      <div class="flex-1 overflow-y-auto p-4 space-y-4 text-xs">
        {#if activeTab === "guard"}
          <GuardTab
            {snapshot}
            bind:excludeHudCapture
            {mcpConfigJson}
            onPatchConfig={patchConfig}
          />
        {:else if activeTab === "devices"}
          <DevicesTab onPatchConfig={patchConfig} current={remote.device} locked={remote.locked}
            onPreview={(id, follow) => remote.open(id, follow)}
            onRemove={(id) => { if (remote.device === id) remote.local(); }} />
        {:else if activeTab === "privacy"}
          <PrivacyTab
            enabled={snapshot.privacy_shield_enabled}
            rules={privacyRules}
            windows={desktopWindows}
            onToggleEnabled={(en) => patchConfig({ privacy_shield_enabled: en })}
            onAddRule={addPrivacyRule}
            onRemoveRule={removePrivacyRule}
            onRefresh={refreshPrivacyAndWindows}
          />
        {:else}
          <FlightsTab
            sessions={flightSessions}
            {selectedSessionId}
            events={flightEvents}
            onSelectSession={loadSessionEvents}
            onPreviewFrame={previewArchivedFrame}
            onRefresh={refreshFlights}
          />
        {/if}
      </div>
    </aside>
  </div>
</div>

<dialog bind:this={handback} onclose={() => confirmTarget = null} aria-labelledby="handoff-title"
  class="m-auto max-w-[390px] rounded-xl border border-white/12 bg-[#1B2230] p-6 text-slate-100 shadow-2xl backdrop:bg-black/60">
  <h2 id="handoff-title" class="text-base font-semibold">将控制权交还 AI？</h2>
  <p class="mt-3 text-sm text-slate-300 leading-relaxed">
    AI 将能再次操作「{remote.view.device}」。继续前需要重新截图，之前的点击和输入不会重放。
  </p>
  <div class="flex gap-3 justify-end mt-5 text-sm">
    <button class="px-3 py-2 rounded bg-white/10" onclick={() => handback.close()}>取消</button>
    <button class="px-3 py-2 rounded bg-[#FF8C42] text-slate-950 font-semibold"
      onclick={confirmResume}>确认交还</button>
  </div>
</dialog>
