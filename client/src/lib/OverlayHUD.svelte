<script lang="ts">
  import { onMount } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { api } from "./api";
  import type { HudEvent, SessionSnapshot, TakeoverMode } from "./types";

  let active = $state(false);
  let mode = $state<TakeoverMode>("idle");
  let statusText = $state("待命");
  let actionCount = $state(0);
  let glowIntensity = $state(0.88);
  const motion = window.matchMedia("(prefers-reduced-motion: reduce)");
  let reduced = $state(motion.matches);
  let full = $state(false);
  let showKeys = $state(false);
  const detailed = $derived(active && mode !== "idle" && full && !reduced);
  const edges = { controlling: "var(--theme-primary)", thinking: "var(--theme-info)",
    yielded: "var(--theme-warning)", blocked: "var(--theme-danger)", idle: "transparent" };
  let keystrokeLabel = $state<string | null>(null);
  let blockedAutoHideTimer: ReturnType<typeof setTimeout> | null = null;

  let canvasEl: HTMLCanvasElement | undefined = $state();
  let monOriginX = 0;
  let monOriginY = 0;

  interface TrailPoint { x: number; y: number; ts: number; }
  interface RippleItem { x: number; y: number; kind: string; born: number; }

  let cursorPhysX = 960;
  let cursorPhysY = 540;
  const trail: TrailPoint[] = [];
  const ripples: RippleItem[] = [];
  let tether = { active: false, sx: 0, sy: 0, cx: 0, cy: 0 };
  let keystrokeTimer: ReturnType<typeof setTimeout> | null = null;

  let rafId = 0;

  function scheduleRender() {
    if (detailed && rafId === 0) {
      rafId = requestAnimationFrame(renderFrame);
    }
  }

  function applySnapshot(snap: SessionSnapshot) {
    full = snap.hud_full === true;
    showKeys = full && snap.hud_keys === true;
    if (!showKeys || !snap.active) keystrokeLabel = null;
    active = snap.active;
    mode = snap.mode;
    statusText = snap.status_text;
    actionCount = snap.action_count;
    glowIntensity = snap.glow_intensity ?? 0.88;
    cursorPhysX = snap.cursor_x;
    cursorPhysY = snap.cursor_y;

    if (blockedAutoHideTimer) {
      clearTimeout(blockedAutoHideTimer);
      blockedAutoHideTimer = null;
    }
    if (snap.mode === "blocked") {
      blockedAutoHideTimer = setTimeout(() => {
        active = false;
        mode = "idle";
        scheduleRender();
      }, 3400);
    }
    scheduleRender();
  }

  function renderFrame(now: number) {
    rafId = 0;
    if (!detailed || !canvasEl) return;
    const ctx = canvasEl.getContext("2d");
    if (!ctx) return;

    ctx.clearRect(0, 0, canvasEl.width, canvasEl.height);

    // Prune expired trail points (> 300ms)
    while (trail.length > 0 && now - trail[0].ts > 300) {
      trail.shift();
    }

    const isVisualActive = active && mode !== "idle";
    if (!isVisualActive && trail.length === 0 && ripples.length === 0 && !tether.active) {
      // Stop loop completely while idle -> 0% GPU load
      return;
    }

    // 1. Comet trail
    if (trail.length > 1) {
      for (let i = 1; i < trail.length; i++) {
        const p0 = trail[i - 1];
        const p1 = trail[i];
        const age = 1 - (now - p1.ts) / 300;
        if (age <= 0) continue;
        ctx.beginPath();
        ctx.moveTo(p0.x - monOriginX, p0.y - monOriginY);
        ctx.lineTo(p1.x - monOriginX, p1.y - monOriginY);
        ctx.strokeStyle = `rgba(255, 122, 34, ${(age * 0.72).toFixed(3)})`;
        ctx.lineWidth = Math.max(1.5, age * 6.5);
        ctx.lineCap = "round";
        ctx.stroke();
      }
    }

    // 2. Drag tether
    if (tether.active) {
      const sx = tether.sx - monOriginX;
      const sy = tether.sy - monOriginY;
      const cx = tether.cx - monOriginX;
      const cy = tether.cy - monOriginY;
      ctx.save();
      ctx.setLineDash([8, 6]);
      ctx.lineDashOffset = -(now * 0.04);
      ctx.beginPath();
      ctx.moveTo(sx, sy);
      ctx.lineTo(cx, cy);
      ctx.strokeStyle = "rgba(255, 158, 68, 0.9)";
      ctx.lineWidth = 2.5;
      ctx.stroke();
      ctx.restore();

      ctx.beginPath();
      ctx.arc(sx, sy, 6, 0, Math.PI * 2);
      ctx.fillStyle = "rgba(255, 106, 26, 0.95)";
      ctx.fill();
    }

    // 3. Click shockwave ripples
    for (let i = ripples.length - 1; i >= 0; i--) {
      const rp = ripples[i];
      const elapsed = now - rp.born;
      const dur = rp.kind === "double" ? 680 : 520;
      if (elapsed > dur) {
        ripples.splice(i, 1);
        continue;
      }
      const t = elapsed / dur;
      const ease = 1 - Math.pow(1 - t, 3);
      const rx = rp.x - monOriginX;
      const ry = rp.y - monOriginY;

      const colorRgb =
        rp.kind === "right"
          ? "34, 211, 238"
          : rp.kind.startsWith("scroll")
            ? "168, 85, 247"
            : "255, 115, 22";

      ctx.beginPath();
      ctx.arc(rx, ry, 10 + ease * 44, 0, Math.PI * 2);
      ctx.strokeStyle = `rgba(${colorRgb}, ${(1 - t) * 0.92})`;
      ctx.lineWidth = 3 * (1 - t * 0.6);
      ctx.stroke();

      if (rp.kind === "double" && elapsed > 90) {
        const t2 = Math.min(1, (elapsed - 90) / (dur - 90));
        ctx.beginPath();
        ctx.arc(rx, ry, 8 + t2 * 32, 0, Math.PI * 2);
        ctx.strokeStyle = `rgba(255, 215, 150, ${(1 - t2) * 0.88})`;
        ctx.lineWidth = 2.2;
        ctx.stroke();
      }
    }

    // 4. Live AI Tactical Cursor Halo
    if (isVisualActive && (mode === "controlling" || mode === "thinking")) {
      const hx = cursorPhysX - monOriginX;
      const hy = cursorPhysY - monOriginY;
      const rot = now * 0.0022;
      const mainColor =
        mode === "controlling" ? "rgba(255, 115, 22, 0.92)" : "rgba(34, 211, 238, 0.85)";
      const glowColor =
        mode === "controlling" ? "rgba(255, 106, 26, 0.22)" : "rgba(34, 211, 238, 0.18)";

      ctx.beginPath();
      ctx.arc(hx, hy, 22, 0, Math.PI * 2);
      ctx.fillStyle = glowColor;
      ctx.fill();

      for (let seg = 0; seg < 3; seg++) {
        const a0 = rot + (seg * Math.PI * 2) / 3;
        ctx.beginPath();
        ctx.arc(hx, hy, 22, a0, a0 + 1.35);
        ctx.strokeStyle = mainColor;
        ctx.lineWidth = 2.4;
        ctx.stroke();
      }

      ctx.fillStyle = "rgba(15, 19, 28, 0.86)";
      ctx.beginPath();
      ctx.roundRect(hx + 18, hy + 18, 34, 18, 5);
      ctx.fill();
      ctx.strokeStyle = mainColor;
      ctx.lineWidth = 1.2;
      ctx.stroke();
      ctx.fillStyle = "#FFF5EB";
      ctx.font = "600 11px 'Segoe UI', sans-serif";
      ctx.fillText("AI", hx + 28, hy + 31);
    }

    // Continue animating only while active or effects remain
    if (mode === "thinking" || mode === "controlling" || trail.length > 0 || ripples.length > 0 || tether.active) {
      rafId = requestAnimationFrame(renderFrame);
    }
  }

  const borderStyle = $derived.by(() => {
    if (!active || mode === "idle") return "";
    const g = Math.max(0.2, Math.min(1.0, glowIntensity));
    if (mode === "controlling") {
      return `box-shadow:
        inset 0 0 ${Math.round(28 * g)}px rgba(255, 106, 26, ${(0.88 * g).toFixed(2)}),
        inset 0 0 ${Math.round(85 * g)}px rgba(255, 118, 32, ${(0.46 * g).toFixed(2)}),
        inset 0 0 ${Math.round(165 * g)}px rgba(255, 94, 14, ${(0.20 * g).toFixed(2)});
        border: 3px solid rgba(255, 142, 56, ${(0.92 * g).toFixed(2)});`;
    }
    if (mode === "thinking") {
      return `box-shadow:
        inset 0 0 ${Math.round(26 * g)}px rgba(34, 211, 238, ${(0.78 * g).toFixed(2)}),
        inset 0 0 ${Math.round(78 * g)}px rgba(56, 189, 248, ${(0.36 * g).toFixed(2)});
        border: 2.5px solid rgba(103, 232, 249, ${(0.85 * g).toFixed(2)});`;
    }
    if (mode === "yielded") {
      return `box-shadow:
        inset 0 0 ${Math.round(28 * g)}px rgba(245, 158, 11, ${(0.82 * g).toFixed(2)}),
        inset 0 0 ${Math.round(76 * g)}px rgba(251, 191, 36, ${(0.35 * g).toFixed(2)});
        border: 3px solid rgba(252, 211, 77, ${(0.88 * g).toFixed(2)});`;
    }
    return `box-shadow:
      inset 0 0 42px rgba(239, 68, 68, 0.92),
      inset 0 0 110px rgba(220, 38, 38, 0.48);
      border: 3.5px solid rgba(252, 165, 165, 0.95);`;
  });

  const animClass = $derived.by(() => {
    if (!active || mode === "idle") return "";
    if (mode === "controlling") return "animate-aura-orange";
    if (mode === "thinking") return "animate-aura-cyan";
    if (mode === "yielded") return "animate-aura-amber";
    return "animate-aura-red";
  });

  const badgeMeta = $derived.by(() => {
    switch (mode) {
      case "controlling":
        return { dot: "bg-[#FF6A1A]", ring: "ring-[#FF6A1A]/40", tag: "灵控接管中" };
      case "thinking":
        return { dot: "bg-[#22D3EE]", ring: "ring-[#22D3EE]/40", tag: "灵控观察中" };
      case "yielded":
        return { dot: "bg-[#F59E0B]", ring: "ring-[#F59E0B]/40", tag: "人工礼让暂停" };
      case "blocked":
        return { dot: "bg-[#EF4444]", ring: "ring-[#EF4444]/40", tag: "安全熔断已触发" };
      default:
        return { dot: "bg-slate-400", ring: "ring-slate-400/30", tag: "待命" };
    }
  });

  $effect(() => {
    if (!detailed || !canvasEl) return;
    const canvas = canvasEl;
    function resize() {
      const dpr = window.devicePixelRatio || 1;
      canvas.width = Math.round(window.innerWidth * dpr);
      canvas.height = Math.round(window.innerHeight * dpr);
      scheduleRender();
    }
    resize();
    window.addEventListener("resize", resize);
    return () => {
      window.removeEventListener("resize", resize);
      cancelAnimationFrame(rafId);
      rafId = 0;
      trail.length = ripples.length = 0;
      tether.active = false;
    };
  });

  onMount(() => {
    let unlistenFn: (() => void) | null = null;
    const updateMotion = () => { reduced = motion.matches; };
    motion.addEventListener("change", updateMotion);
    let receivedSnapshot = false;
    api.monitors()
      .then((d) => {
        if (d.monitors && d.monitors.length > 0) {
          monOriginX = d.monitors[0].x || 0;
          monOriginY = d.monitors[0].y || 0;
        }
      })
      .catch(() => {});

    api.health()
      .then((d) => {
        if (d.snapshot && !receivedSnapshot) applySnapshot(d.snapshot);
      })
      .catch(() => {});

    listen<HudEvent>("hud-event", (ev) => {
      const payload = ev.payload;
      const now = performance.now();
      if (payload.event === "session_changed") {
        receivedSnapshot = true;
        applySnapshot(payload.snapshot);
      } else if (payload.event === "monitor_changed") {
        monOriginX = payload.origin_x;
        monOriginY = payload.origin_y;
        scheduleRender();
      } else if (payload.event === "cursor_moved") {
        cursorPhysX = payload.x;
        cursorPhysY = payload.y;
        if (detailed && (payload.smooth || mode === "controlling")) {
          trail.push({ x: payload.x, y: payload.y, ts: now });
          if (trail.length > 36) trail.shift();
        }
        scheduleRender();
      } else if (payload.event === "mouse_ripple" && detailed) {
        cursorPhysX = payload.x;
        cursorPhysY = payload.y;
        ripples.push({ x: payload.x, y: payload.y, kind: payload.kind, born: now });
        scheduleRender();
      } else if (payload.event === "drag_tether" && detailed) {
        tether = {
          active: payload.active,
          sx: payload.start_x,
          sy: payload.start_y,
          cx: payload.cur_x,
          cy: payload.cur_y,
        };
        scheduleRender();
      } else if (payload.event === "keystroke_toast" && showKeys && active) {
        keystrokeLabel = payload.label;
        if (keystrokeTimer) clearTimeout(keystrokeTimer);
        keystrokeTimer = setTimeout(() => {
          keystrokeLabel = null;
        }, 2100);
      } else if (payload.event === "action_caption") {
        statusText = payload.caption;
        actionCount = payload.action_count;
      } else if (payload.event === "guard_triggered") {
        statusText = payload.reason;
        mode = payload.mode;
        active = true;
        scheduleRender();
      }
    }).then((fn) => {
      unlistenFn = fn;
    });

    return () => {
      motion.removeEventListener("change", updateMotion);
      if (keystrokeTimer) clearTimeout(keystrokeTimer);
      if (blockedAutoHideTimer) clearTimeout(blockedAutoHideTimer);
      if (unlistenFn) unlistenFn();
    };
  });
</script>

<div class="fixed inset-0 pointer-events-none overflow-hidden bg-transparent">
  {#if detailed}
    <div class="fixed inset-0 pointer-events-none {animClass}" style={borderStyle}></div>
    <canvas bind:this={canvasEl} class="fixed inset-0 w-full h-full pointer-events-none"></canvas>
  {:else if active && mode !== "idle"}
    <div class="fixed inset-0 pointer-events-none" style:border={"2px solid " + edges[mode]}></div>
  {/if}

  {#if active && mode !== "idle"}
    <div class="fixed bottom-14 left-1/2 -translate-x-1/2 flex flex-col items-center gap-2.5 pointer-events-none">
      {#if keystrokeLabel}
        <div class="px-3.5 py-1.5 rounded-lg bg-[#141923]/92 border border-[#FF8533]/55 text-[#FFF3E6] text-sm font-medium shadow-lg tracking-wide">
          {keystrokeLabel}
        </div>
      {/if}

      <div class="flex items-center gap-3 px-4 py-2 rounded-full bg-[#10141D]/90 border border-white/14 shadow-2xl text-[#EEF2F6] text-xs">
        <span class="w-2.5 h-2.5 rounded-full ring-4 {badgeMeta.dot} {badgeMeta.ring}"></span>
        <span class="font-semibold text-white/95">{badgeMeta.tag}</span>
        <span class="w-px h-3.5 bg-white/15"></span>
        <span class="max-w-[420px] truncate text-[#CBD5E1]">{statusText}</span>
        {#if actionCount > 0}
          <span class="px-1.5 py-0.5 rounded bg-white/8 text-[11px] text-[#94A3B8] tabular-nums">
            #{actionCount}
          </span>
        {/if}
        <span class="w-px h-3.5 bg-white/15"></span>
        <span class="text-[11px] text-[#94A3B8]">连按两次 Esc 中断</span>
      </div>
    </div>
  {/if}
</div>
