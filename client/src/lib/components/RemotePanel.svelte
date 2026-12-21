<script lang="ts">
  import { onMount, tick } from "svelte";
  import type { ViewState, ShareAction, ManualInput } from "../sharing";
  import { imagePoint, previewKey, type Point } from "./remoteInput";

  let { view, onAction, onInput, onMonitor, onFollow }: {
    view: ViewState;
    onAction: (action: ShareAction) => void;
    onInput: (input: ManualInput, frame: number) => void;
    onMonitor: (index: number) => void;
    onFollow: (enabled: boolean) => void;
  } = $props();

  const stateLabels = {
    connecting: "正在连接", pending: "等待对方同意观屏", watching: "正在观屏",
    requesting: "等待对方同意接管", manual: "你正在控制", paused: "AI 已暂停",
    offline: "连接已断开", ended: "共享已结束",
  };
  const shortcuts = ["Tab", "Shift+Tab", "Ctrl+A", "Ctrl+C", "Ctrl+V", "Ctrl+X", "Ctrl+Z", "Ctrl+Y", "Ctrl+F", "Ctrl+S"];
  const staleMs = 1800;

  let panel: HTMLElement;
  let surface: HTMLButtonElement;
  let expandButton: HTMLButtonElement;
  let expanded = $state(false);
  let draft = $state("");
  let now = $state(Date.now());
  let releasing = $state(false);
  let decodeFailed = $state(false);
  let display = $state.raw<{ image: string; time: number; frame: number; shape: string; aspect: number; target: string } | null>(null);

  const target = $derived(JSON.stringify([view.device, view.monitor]));
  const disconnected = $derived(view.phase === "offline" || view.phase === "ended");
  const manual = $derived(view.phase === "manual");
  const locked = $derived(manual || view.phase === "requesting");
  const hasImage = $derived(Boolean(view.image) && !disconnected && view.phase !== "pending" && view.phase !== "connecting");
  // A static desktop can produce identical frames. The browser won't fire another load event.
  const shownAt = $derived(hasImage && display?.target === target
    ? display.image === view.image ? view.received : display.time : 0);
  const shownFrame = $derived(hasImage && display?.target === target
    ? display.image === view.image ? view.frame : display.frame : 0);
  const stale = $derived(hasImage && (decodeFailed || now - (shownAt || view.received) > staleMs || !view.received));
  const fresh = $derived(shownFrame > 0 && Boolean(shownAt) && !stale);
  const enabled = $derived(manual && fresh && !view.readOnly && !view.busy && !releasing);
  const status = $derived(decodeFailed && hasImage ? "画面解码失败" : stale ? "画面已过期" : releasing ? "正在释放控制"
    : view.phase === "watching" && view.readOnly ? "仅观屏" : stateLabels[view.phase]);

  const region = $derived.by(() => {
    const rect = view.region;
    if (!rect || !fresh || view.phase !== "watching") return null;
    const x = Math.max(0, rect.x);
    const y = Math.max(0, rect.y);
    const width = Math.min(1, rect.x + rect.width) - x;
    const height = Math.min(1, rect.y + rect.height) - y;
    return width > 0 && height > 0 ? { x, y, width, height } : null;
  });

  type PointerStart = { id: number; point: Point; button: "left" | "right" | "middle";
    cx: number; cy: number; shape: string; target: string; received: number; frame: number };
  let down: PointerStart | null = null;
  let single: { start: PointerStart; timer: number } | null = null;
  let lastMove = 0;
  let lastScroll = 0;

  function rememberImage(el: HTMLImageElement) {
    if (!el.naturalWidth || !hasImage || el.currentSrc !== view.image) return;
    decodeFailed = false;
    display = {
      image: view.image, time: view.received, frame: view.frame, target,
      shape: el.naturalWidth + " × " + el.naturalHeight, aspect: el.naturalWidth / el.naturalHeight,
    };
  }

  function cancelGesture() {
    if (single) clearTimeout(single.timer);
    single = null;
    if (down && surface?.hasPointerCapture(down.id)) surface.releasePointerCapture(down.id);
    down = null;
  }

  function release() {
    cancelGesture();
    draft = "";
    if (locked && !releasing) {
      releasing = true;
      onAction("release");
    }
  }

  function act(action: ShareAction) {
    cancelGesture();
    draft = "";
    onAction(action);
  }

  function canSend() {
    return enabled && !document.hidden && document.hasFocus() && Date.now() - shownAt < staleMs;
  }

  function pointFor(event: MouseEvent): Point | null {
    const el = surface.querySelector("img");
    if (!el || !canSend()) return null;
    return imagePoint(el.getBoundingClientRect(), el.naturalWidth, el.naturalHeight, event.clientX, event.clientY);
  }

  function valid(start: PointerStart) {
    return canSend() && start.shape === display?.shape && start.target === target && Date.now() - start.received < staleMs;
  }

  function flushClick() {
    if (!single) return;
    const { start, timer } = single;
    clearTimeout(timer);
    single = null;
    if (valid(start) && document.activeElement === surface) {
      onInput({ kind: "click", button: "left", ...start.point }, start.frame);
    }
  }

  function pointerDown(event: PointerEvent) {
    if (!event.isPrimary || down || event.button < 0 || event.button > 2) return;
    const point = pointFor(event);
    event.preventDefault();
    if (!point || !display) return;
    surface.focus({ preventScroll: true });
    surface.setPointerCapture(event.pointerId);
    down = {
      id: event.pointerId, point, target, shape: display.shape, received: shownAt, frame: shownFrame,
      button: event.button === 2 ? "right" : event.button === 1 ? "middle" : "left",
      cx: event.clientX, cy: event.clientY,
    };
  }

  // Only completed gestures are sent. No remote button is held while the user drags.
  function pointerUp(event: PointerEvent) {
    const start = down;
    if (!start || event.pointerId !== start.id) return;
    down = null;
    const end = pointFor(event);
    if (!end || !valid(start) || document.activeElement !== surface) return;
    const distance = Math.hypot(event.clientX - start.cx, event.clientY - start.cy);
    if (distance >= 5) {
      flushClick();
      if (start.button === "left") onInput({ kind: "drag", ...start.point, end_x: end.x, end_y: end.y }, start.frame);
    } else if (start.button !== "left") {
      flushClick();
      onInput({ kind: "click", button: start.button, ...start.point }, start.frame);
    } else if (view.transport === "lan" || view.transport === "relay") {
      // Let Windows classify successive clicks with the user's double-click settings.
      onInput({ kind: "click", button: "left", ...start.point }, start.frame);
    } else if (single && valid(single.start) &&
        Math.hypot(single.start.cx - start.cx, single.start.cy - start.cy) < 5) {
      cancelGesture();
      onInput({ kind: "double_click", button: "left", ...start.point }, start.frame);
    } else {
      flushClick();
      single = { start, timer: window.setTimeout(flushClick, 245) };
    }
  }

  function pointerMove(event: PointerEvent) {
    if (down || single || event.buttons || document.activeElement !== surface || performance.now() - lastMove < (view.transport === "v2" ? 150 : 25)) return;
    const point = pointFor(event);
    if (!point) return;
    lastMove = performance.now();
    onInput({ kind: "move", ...point }, shownFrame);
  }

  function wheel(event: WheelEvent) {
    if (event.ctrlKey || event.altKey || event.metaKey || event.deltaY === 0 ||
        down || document.activeElement !== surface) return;
    const point = pointFor(event);
    if (!point) return;
    event.preventDefault();
    if (performance.now() - lastScroll < 80) return;
    lastScroll = performance.now();
    flushClick();
    onInput({ kind: "scroll", delta: event.deltaY > 0 ? -120 : 120, ...point }, shownFrame);
  }

  function keyDown(event: KeyboardEvent) {
    if (!canSend() || document.activeElement !== surface || down) return;
    const input = previewKey(event);
    if (!input) return;
    event.preventDefault();
    flushClick();
    onInput(input, shownFrame);
  }

  function sendText() {
    if (!canSend() || !draft || draft.length > 256) return;
    onInput({ kind: "text", text: draft }, shownFrame);
    draft = "";
    surface.focus();
  }

  function sendShortcut(select: HTMLSelectElement) {
    const shortcut = select.value;
    select.value = "";
    if (!canSend() || !shortcuts.includes(shortcut)) return;
    onInput({ kind: "key", keys: shortcut.toLowerCase().split("+") }, shownFrame);
    surface.focus();
  }

  function toggleExpand() {
    cancelGesture();
    expanded = !expanded;
    if (enabled) surface.focus({ preventScroll: true });
    else expandButton.focus({ preventScroll: true });
  }

  function escape(event: KeyboardEvent) {
    if (event.key !== "Escape" || event.isComposing || event.repeat) return;
    if (locked) {
      // Focus must survive the removal or disabling of the manual controls.
      if (expanded) expandButton.focus({ preventScroll: true });
      release();
    } else if (expanded) toggleExpand();
    else return;
    event.preventDefault();
    event.stopPropagation();
  }

  $effect(() => {
    if (!hasImage || display?.target !== target) {
      display = null;
    } else if (display && display.image === view.image && (display.time !== view.received || display.frame !== view.frame)) {
      // Keep the last decoded timestamp current across long runs of identical frames.
      display = { ...display, time: view.received, frame: view.frame };
    }
    if (!hasImage) decodeFailed = false;
    if (!locked) releasing = false;
    if (!enabled) {
      draft = "";
      cancelGesture();
    }
    if (locked && (view.readOnly || stale)) release();
  });

  $effect(() => {
    if (enabled) {
      void tick().then(() => {
        if (surface && canSend() && (document.activeElement === document.body || panel.contains(document.activeElement))) {
          surface.focus({ preventScroll: true });
        }
      });
    } else if (expanded) {
      // Keep keyboard navigation inside the expanded panel when controls become disabled.
      void tick().then(() => {
        if (expanded && (document.activeElement === document.body || document.activeElement?.matches(":disabled"))) {
          expandButton?.focus({ preventScroll: true });
        }
      });
    }
  });

  onMount(() => {
    const clock = window.setInterval(() => { now = Date.now(); }, 150);
    const visibility = () => { if (document.hidden) release(); };
    const exitIfOutside = (event: FocusEvent) => {
      if (expanded && event.relatedTarget instanceof Node && !panel.contains(event.relatedTarget)) expanded = false;
    };
    panel.addEventListener("keydown", escape);
    panel.addEventListener("focusout", exitIfOutside);
    surface.addEventListener("wheel", wheel, { passive: false });
    window.addEventListener("blur", release);
    window.addEventListener("resize", cancelGesture);
    document.addEventListener("visibilitychange", visibility);
    return () => {
      clearInterval(clock);
      cancelGesture();
      panel.removeEventListener("keydown", escape);
      panel.removeEventListener("focusout", exitIfOutside);
      surface.removeEventListener("wheel", wheel);
      window.removeEventListener("blur", release);
      window.removeEventListener("resize", cancelGesture);
      document.removeEventListener("visibilitychange", visibility);
    };
  });
</script>

<section class="remote" class:expanded bind:this={panel} aria-label="远程桌面">
  <div class="shell">
    <div class="toolbar">
      <div class="name">
        <svg viewBox="0 0 24 24" aria-hidden="true"><rect x="2" y="4" width="20" height="14" rx="2"/><path d="M8 21h8m-4-3v3"/></svg>
        <h2 title={view.device}>{view.device || "远程桌面"}</h2>
      </div>
      {#if view.monitors > 1}
        <select aria-label="切换显示器" value={view.monitor} disabled={!fresh || locked || view.busy}
            onchange={(e) => onMonitor(Number(e.currentTarget.value))}>
          {#each Array(view.monitors) as _, i}
            <option value={i}>显示器 {i + 1}</option>
          {/each}
        </select>
      {:else if fresh}
        <span class="monitor">显示器 {view.monitor + 1}</span>
      {/if}
      <div class="actions">
        <button class="follow" type="button" role="switch" aria-checked={view.follow && !locked}
            disabled={locked || view.busy} onclick={() => onFollow(!view.follow)}
            title={locked ? "接管期间已锁定当前设备" : "跟随 AI 实际操作的设备"}>
          跟随 AI<span class="track"></span>
        </button>
        <button class="icon" type="button" bind:this={expandButton} onclick={toggleExpand}
            title={expanded ? "退出全屏" : "全屏查看"} aria-label={expanded ? "退出全屏" : "全屏查看"}>
          <svg viewBox="0 0 24 24" aria-hidden="true">
            <path d={expanded ? "M9 3v6H3m12-6v6h6M3 15h6v6m6 0v-6h6" : "M3 9V3h6m6 0h6v6M3 15v6h6m6 0h6v-6"}/>
          </svg>
        </button>
        <button class="weak" type="button" disabled={locked || view.busy} onclick={() => act("local")}>本机预览</button>
      </div>
    </div>

    {#if fresh && view.phase === "watching" && view.offerLan && view.transport === "relay"}
      <section class="route-offer" aria-label="切换连接线路">
        <div role="status"><strong>可通过局域网直连</strong>
          <span>已验证当前设备 · {view.lanMs} ms · 仅本次共享</span></div>
        <div class="actions">
          <button type="button" class="weak" disabled={view.busy} onclick={() => act("relay")}>继续中继</button>
          <button type="button" class="primary" disabled={view.busy} onclick={() => act("lan")}>切换直连</button>
        </div>
      </section>
    {/if}
    <div class="stage" class:active={enabled}>
      <button type="button" class="surface" aria-label="远程桌面画面" aria-describedby="control-hint"
          disabled={!enabled} bind:this={surface} onpointerdown={pointerDown} onpointerup={pointerUp}
          onpointercancel={cancelGesture} onpointermove={pointerMove} onblur={cancelGesture}
          onlostpointercapture={(e) => { if (down?.id === e.pointerId) cancelGesture(); }}
          oncontextmenu={(e) => e.preventDefault()} onkeydown={keyDown}>
        {#if hasImage}
          {#key target}
            <img src={view.image} draggable="false" alt={view.device + " 的实时画面"}
                onload={(e) => { if (e.currentTarget instanceof HTMLImageElement) rememberImage(e.currentTarget); }} onerror={() => { decodeFailed = true; }} />
          {/key}
        {/if}
      </button>
      {#if region && display}
        <div class="capture" style:--aspect={display.aspect} style:--x={region.x * 100 + "%"}
            style:--y={region.y * 100 + "%"}>
          <span class="bounds" style:width={region.width * 100 + "%"} style:height={region.height * 100 + "%"}></span>
          <span class="label">AI 最近截图区域</span>
        </div>
      {/if}
      {#if !fresh}
        <div class="empty">
          <div class="placeholder">
            <span class="symbol">
              <svg viewBox="0 0 24 24" aria-hidden="true">
                <rect x="2" y="4" width="20" height="14" rx="2"/><path d="M8 21h8m-4-3v3"/>
                {#if disconnected || stale}
                  <path d="m10 9 4 4m0-4-4 4"/>
                {:else}
                  <path d="M7 11h.5m4.25 0h.5m4.25 0h.5"/>
                {/if}
              </svg>
            </span>
            <h3>{disconnected || stale || view.phase === "pending" ? status : "正在获取画面"}</h3>
            <p>{view.message || (disconnected || stale ? "远程输入已关闭，请重新连接。"
              : view.phase === "pending" ? "对方允许共享后，画面将在这里显示。"
              : "等待来自当前设备的首帧画面。")}</p>
            {#if disconnected || stale}
              <button type="button" class="primary" disabled={view.busy || locked}
                  onclick={() => act("retry")}>重新连接</button>
            {/if}
          </div>
        </div>
      {/if}
    </div>

    {#if fresh}
      <div class="stats">
        <span class="activity" title={view.activity}>{view.activity || (manual ? "人工控制" : "实时画面")}</span>
        {#if view.transport}
          <span class="route" title={view.routeNote || "当前共享线路"}>{view.transport === "lan" ? "局域网直连 · v3" : view.transport === "relay" ? "中继 · v3" : "兼容 · v2"}</span>
          {#if view.transport === "lan" && view.cloudPair && view.phase === "watching"}
            <button class="weak route-switch" type="button" disabled={view.busy} onclick={() => act("relay")}>切回中继</button>
          {/if}
        {/if}
        <span class="dimensions">{display?.shape}</span>
        <span>{Math.round(view.fps)} FPS</span>
        <span>{Math.round(view.latency)} ms</span>
        <time title="最近一帧">{new Date(shownAt).toLocaleTimeString("zh-CN", { hour12: false })}</time>
      </div>
    {/if}
  </div>

  <div class="control">
    <div class="row">
      <div class="status" class:granted={enabled} class:warning={!fresh || view.phase === "paused"} role="status">
        <span class="dot"></span>{status}
      </div>
      <div class="actions">
        {#if !disconnected}
          {#if locked}
            {#if manual}
              <button type="button" class="weak" disabled={!enabled} onclick={() => act("resume")}>交还 AI</button>
            {/if}
            <button type="button" class="primary" disabled={releasing} onclick={release}>
              {manual ? "释放控制" : "取消申请"}
            </button>
          {:else if !view.readOnly && (view.phase === "watching" || view.phase === "paused")}
            <button type="button" class="weak" disabled={view.busy || !fresh}
                onclick={() => act(view.phase === "paused" ? "resume" : "pause")}>
              {view.phase === "paused" ? "恢复 AI" : "暂停 AI"}
            </button>
            <button type="button" class="primary" disabled={view.busy || !fresh}
                onclick={() => act("take")}>{view.trusted ? "直接接管" : "申请接管"}</button>
          {/if}
          <button type="button" class="danger" onclick={() => act("stop")}>
            {view.phase === "pending" || view.phase === "connecting" ? "取消连接" : "停止共享"}
          </button>
        {/if}
      </div>
    </div>

    {#if manual && fresh}
      <div class="typing">
        <select aria-label="发送远程按键" disabled={!enabled} onchange={(e) => sendShortcut(e.currentTarget)}>
          <option value="">发送按键</option>
          {#each shortcuts as shortcut}
            <option value={shortcut}>{shortcut}</option>
          {/each}
        </select>
        <input type="text" aria-label="远程文本" bind:value={draft} disabled={!enabled} placeholder="输入中文或文字，按 Enter 发送"
            autocomplete="off" maxlength="256" spellcheck="false" onkeydown={(e) => {
              if (e.key === "Enter" && !e.isComposing && e.keyCode !== 229) {
                e.preventDefault();
                sendText();
              }
            }} />
        <button type="button" class="weak" disabled={!enabled || !draft} onclick={sendText}>发送</button>
      </div>
    {/if}

    <p id="control-hint">
      {#if manual}
        {view.message || "AI 已暂停。聚焦画面后可操作键鼠。"} 按 Esc 释放控制。
      {:else if view.message && fresh}
        {view.message}
      {:else if view.phase === "requesting"}
        等待被控端授权，当前无法输入。
      {:else if view.phase === "paused"}
        释放后 AI 保持暂停，恢复前请确认当前目标。
      {:else if disconnected}
        {view.phase === "ended" ? "共享已停止，当前没有远程输入权限。" : "连接中断后不会重放先前的操作。"}
      {:else if view.readOnly}
        对方仅允许查看画面，已停用远程键鼠。
      {:else if fresh}
        {view.follow ? "正在跟随 AI 的操作目标" : "预览已固定在当前设备"}，接管前仅可查看。
      {:else}
        画面就绪前不会发送任何键鼠操作。
      {/if}
    </p>
  </div>
</section>

<style>
  .remote {
    --panel: var(--surface-card, #181e2a);
    --video: var(--surface-video, #0b1019);
    --field: var(--surface-soft, #101722);
    --hover: var(--surface-hover, #273347);
    --border: var(--theme-line, #ffffff17);
    --ink: var(--text-main, #eef2f6);
    --muted: var(--text-muted, #a7b6ce);
    --accent: var(--theme-primary, #ff8849);
    --on-accent: #211408;
    --highlight: #8ed4ff;
    --warning: #ffca80;
    --danger: #ffa5ad;
    --danger-tint: #ff637012;
    --danger-hover: #ff63702b;
    --tint: #ff844612;
    --success: #63e1b6;
    flex: 1 1 0;
    container-type: inline-size;
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
    padding: clamp(10px, 1.45vw, 20px);
    gap: 12px;
    border-right: 1px solid var(--border);
    color: var(--ink);
    font-size: 12px;
    color-scheme: dark;
    background: var(--page-bg, #12161f);
  }
  .remote.expanded { position: fixed; inset: 0; width: 100%; padding: 0; z-index: 30; gap: 0; border: 0; }
  .shell, .control { background: var(--panel); border: 1px solid var(--border); border-radius: 10px; }
  .expanded .shell, .expanded .control { border: 0; border-radius: 0; }
  .shell { flex: 1; display: flex; flex-direction: column; overflow: hidden; min-height: 0; }
  .toolbar, .name, .actions, .stats, .row, .typing, .status { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .toolbar, .stats { padding: 10px 13px; }
  .toolbar > select, .monitor { flex-shrink: 0; }
  .toolbar .actions, .row .actions { margin-left: auto; flex-shrink: 0; }
  .name { gap: 9px; }
  svg { width: 17px; height: 17px; stroke: currentColor; stroke-width: 1.8; fill: none; stroke-linecap: round; stroke-linejoin: round; flex: none; }
  .name svg, .monitor { color: var(--muted); }
  h2, h3 { font-size: 14px; font-weight: 650; }
  h2, .activity { overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
  .monitor { white-space: nowrap; margin-left: 4px; }
  .control { display: grid; gap: 9px; padding: 12px 14px; }
  .control p, .placeholder p { line-height: 1.55; color: var(--muted); overflow-wrap: anywhere; }
  .control p { max-height: 3.1em; overflow: auto; }
  .status { font-size: 13px; color: var(--success); font-weight: 600; }
  .status.granted { color: var(--highlight); }
  .status.warning { color: var(--warning); }
  .dot { width: 7px; height: 7px; border-radius: 50%; background: currentColor; flex-shrink: 0; }
  button, select, input { height: 32px; border-radius: 8px; border: 1px solid var(--border); padding: 0 11px; min-width: 0; }
  input, select { background: var(--field); }
  input { flex: 1; }
  input::placeholder { color: var(--muted); }
  select { padding: 0 7px; }
  select, button { white-space: nowrap; cursor: pointer; }
  button { display: inline-flex; align-items: center; justify-content: center; gap: 6px; font-weight: 550; }
  :is(button, input, select):disabled { cursor: default; }
  :is(button:not(.surface), input, select):disabled { opacity: .52; }
  :is(button, input, select):focus-visible { outline: 2px solid var(--highlight); outline-offset: 2px; }
  .icon, .follow { color: var(--muted); background: transparent; border: 0; }
  .icon { width: 32px; padding: 0; }
  .follow { padding: 0 7px; }
  .track { display: block; width: 28px; height: 16px; padding: 3px; border-radius: 12px; background: var(--hover); }
  .track::after { display: block; content: ""; width: 10px; height: 10px; border-radius: 50%; background: var(--ink); }
  .follow[aria-checked=true] .track { background: var(--accent); }
  .follow[aria-checked=true] .track::after { transform: translateX(12px); background: var(--on-accent); }
  .weak { background: var(--field); }
  .primary { color: var(--on-accent); background: var(--accent); font-weight: 650; }
  :is(.primary,.danger) { border-color: transparent; }
  .danger { color: var(--danger); background: var(--danger-tint); }
  :is(.weak, .icon, .follow, select):not(:disabled):hover { background: var(--hover); color: var(--ink); }
  .danger:not(:disabled):hover { background: var(--danger-hover); }
  .primary:not(:disabled):hover { filter: brightness(1.1); }
  .stats { justify-content: flex-end; gap: 14px; color: var(--muted); font: 11px var(--mono-font, Consolas, monospace); font-variant-numeric: tabular-nums; }
  .stats span:not(.activity), .stats time { white-space: nowrap; }
  .activity { flex: 1; font-family: "Segoe UI Variable", "Microsoft YaHei UI", system-ui, sans-serif; font-size: 12px; color: var(--ink); }
  .route-offer {
    display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between;
    border-block: 1px solid var(--border); background: var(--field); gap: 8px; padding: 10px 13px;
  }
  .route-offer strong { font-size: 13px; color: var(--ink); }
  .route-offer span { display: block; margin-top: 3px; color: var(--muted); font-size: 12px; font-variant-numeric: tabular-nums; }
  .route-offer button { min-height: 32px; }
  .route { color: var(--success); font-family: inherit; }
  .stats .route-switch { font-size: 12px; min-height: 26px; padding: 2px 7px; }
  .route-offer button:focus-visible, .stats button:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  @container (max-width: 640px) {
    .stats { flex-wrap: wrap; }
    .stats .dimensions, .stats time { display: none; }
  }
  .stage { container-type: size; position: relative; flex: 1; min-height: 0; overflow: hidden; background: var(--video); }
  .surface { position: absolute; inset: 0; width: 100%; height: 100%; padding: 0; border: 0; border-radius: 0; user-select: none; }
  .surface:focus { outline: 2px solid var(--highlight); outline-offset: -2px; }
  .active .surface { touch-action: none; cursor: crosshair; }
  .surface img { object-fit: contain; width: 100%; height: 100%; pointer-events: none; }
  /* Same centered contain rectangle as the image, including portrait and fullscreen layouts. */
  .capture {
    position: absolute;
    inset: 0;
    margin: auto;
    width: min(100%, 100cqh * var(--aspect));
    height: min(100%, 100cqw / var(--aspect));
    pointer-events: none;
    user-select: none;
  }
  .bounds {
    position: absolute;
    left: var(--x);
    top: var(--y);
    border: 1px solid var(--accent);
    box-shadow: 0 0 0 1px #0007, inset 0 0 0 1px #0004;
  }
  .capture .label {
    position: absolute;
    left: clamp(0px, var(--x), 100% - 104px);
    top: max(0px, var(--y) - 19px);
    color: var(--on-accent);
    background: var(--accent);
    font-size: 11px;
    font-weight: 650;
    white-space: nowrap;
    line-height: 19px;
    padding-inline: 6px;
    border-radius: 3px 3px 3px 0;
  }
  .empty { position: absolute; inset: 0; background: var(--video); display: flex; overflow: auto; padding: 14px; }
  .placeholder { width: min(320px,100%); margin: auto; padding: 20px; display: grid; justify-items: center; gap: 10px; text-align: center; border: 1px dashed var(--border); border-radius: 10px; }
  .symbol { width: 40px; height: 40px; display: grid; place-items: center; background: var(--tint); color: var(--accent); border-radius: 10px; }
  .symbol svg { width: 21px; height: 21px; }
  .expanded .stats { padding-block: 5px; }
  .expanded .control { border-top: 1px solid var(--border); }
  @media (prefers-reduced-motion: no-preference) {
    .track::after { transition: transform 150ms ease; }
    button:not(.surface) { transition: color 150ms ease, background 150ms ease; }
  }
  @container (max-width: 580px) {
    .control, .toolbar, .stats { padding: 9px 10px; }
    .actions { gap: 5px; }
    .stats { gap: 9px; }
    .weak, .primary, .danger { padding-inline: 8px; }
  }
  @container (max-width: 480px) {
    .toolbar, .row { flex-wrap: wrap; }
    .toolbar .actions, .row .actions { width: 100%; justify-content: flex-end; }
    .follow { margin-right: auto; }
    .dimensions { display: none; }
    .typing { flex-wrap: wrap; }
    .typing input { min-width: 100px; }
    .name { flex: 1; }
  }
</style>
