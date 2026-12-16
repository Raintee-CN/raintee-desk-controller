<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import type { Phase } from "../sharing";

  type Decision = "allow" | "observe" | "decline" | "pause" | "resume" | "stop";
  type Notice = {
    phase: Exclude<Phase, "connecting" | "offline" | "ended">;
    decision: string;
    code: string;
    name: string;
    readOnly: boolean;
    localPause: boolean;
    activity: string;
  };

  let notice = $state.raw<Notice | null>(null);
  let pending = $state(false);
  let problem = $state("");
  let unavailable = $state(false);
  let polling = false;
  let version = 0;

  const peer = $derived(
    notice?.name.replace(/[\p{Cc}\p{Cf}]/gu, "").trim() || "未知设备",
  );
  const title = $derived(
    !notice ? "正在核实共享状态" :
    notice.phase === "pending" ? "收到桌面共享申请" :
    notice.phase === "requesting" ? "对方申请手动接管" :
    notice.phase === "manual" ? "对方正在手动控制" :
    notice.phase === "paused" ? "正在共享 · 操作已暂停" :
    notice.readOnly ? "正在共享 · 仅观屏" : "正在共享 · AI 可操作",
  );
  const detail = $derived(
    unavailable ? "状态暂时不可用。关闭窗口可停止共享。" :
    problem ? problem :
    !notice ? "尚未取得当前共享信息。" :
    notice.phase === "pending" ? "请与对方核对上方代码。仅向可信设备共享桌面。" :
    notice.phase === "requesting" ? "AI 已暂停。允许后，对方可直接操作你的键盘和鼠标。" :
    notice.localPause ? "对方仍能看到桌面。恢复后 AI 可以继续操作。" :
    notice.phase === "paused" ? "对方仍能看到桌面，等待主控端恢复。" :
    notice.readOnly ? "对方可查看桌面和窗口列表，不能操作键鼠。" :
    notice.activity || "共享期间可随时暂停控制或停止共享。",
  );

  async function refresh() {
    if (pending || polling || document.hidden) return;
    polling = true;
    const before = version;
    try {
      const next = await invoke<Notice | null>("share_notice");
      if (before !== version || document.hidden) return;
      if (next?.decision !== notice?.decision) problem = "";
      notice = next;
      unavailable = false;
    } catch {
      if (before === version) unavailable = true;
    } finally {
      polling = false;
    }
  }

  async function decide(action: Decision, event: Event) {
    const current = notice;
    if (!event.isTrusted || !current || pending || document.hidden) return;
    if (action === "allow" || action === "observe" || action === "resume") {
      if (!document.hasFocus() || unavailable || !/^[0-9A-F]{6}$/i.test(current.code)) return;
    }
    pending = true;
    version++;
    try {
      await invoke("share_decide", { decision: current.decision, action });
      notice = null;
      problem = "";
    } catch {
      problem = "未能完成操作，请确认当前共享状态。";
    } finally {
      pending = false;
      void refresh();
    }
  }

  onMount(() => {
    const visibility = () => {
      if (document.hidden) {
        version++;
        notice = null;
      } else void refresh();
    };
    const escape = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.repeat) return;
      e.preventDefault();
      void decide(notice?.phase === "requesting" ? "decline" : "stop", e);
    };
    void refresh();
    const timer = window.setInterval(refresh, 350);
    document.addEventListener("visibilitychange", visibility);
    window.addEventListener("focus", refresh);
    window.addEventListener("keydown", escape);
    return () => {
      version++;
      clearInterval(timer);
      document.removeEventListener("visibilitychange", visibility);
      window.removeEventListener("focus", refresh);
      window.removeEventListener("keydown", escape);
    };
  });
</script>

<main aria-label="本机桌面共享授权" aria-busy={pending}>
  <div class="heading">
    <h1 aria-live="polite"><span class="dot"></span>{title}</h1>
    {#if notice}<span class="check">核对码 <b>{notice.code}</b></span>{/if}
  </div>
  {#if notice}
    <p class="peer">对方自报名称 <bdi dir="auto">{peer}</bdi></p>
  {/if}
  <p class="description" class:warning={unavailable || Boolean(problem)}>{detail}</p>
  {#if notice}
    {#key notice.decision}
      <div class="actions">
        {#if notice.phase === "pending"}
          <button type="button" disabled={pending} class="stop" onclick={(e) => decide("stop", e)}>拒绝</button>
          <button type="button" disabled={pending || unavailable} onclick={(e) => decide("observe", e)}>
            仅允许观屏
          </button>
          {#if !notice.readOnly}
            <button type="button" disabled={pending || unavailable} class="confirm" onclick={(e) => decide("allow", e)}>
              允许 AI 控制
            </button>
          {/if}
        {:else}
          <button type="button" disabled={pending} class="stop" onclick={(e) => decide("stop", e)}>停止共享</button>
          {#if notice.phase === "requesting"}
            <button type="button" disabled={pending} onclick={(e) => decide("decline", e)}>拒绝接管</button>
            {#if !notice.readOnly}
              <button type="button" disabled={pending || unavailable} class="confirm" onclick={(e) => decide("allow", e)}>
                允许手动接管
              </button>
            {/if}
          {:else if !notice.readOnly && notice.localPause}
            <button type="button" disabled={pending || unavailable} onclick={(e) => decide("resume", e)}>恢复 AI</button>
          {:else if !notice.readOnly && notice.phase !== "paused"}
            <button type="button" disabled={pending} onclick={(e) => decide("pause", e)}>暂停控制</button>
          {/if}
        {/if}
      </div>
    {/key}
  {/if}
</main>

<style>
  main {
    --canvas: var(--surface-card, #171f2d);
    --elevated: var(--surface-elevated, #263144);
    --line: var(--theme-line, #ffffff20);
    --ink: var(--text-main, #f3f5fa);
    --muted: var(--text-muted, #b4c1d6);
    --accent: var(--theme-primary, #ff8849);
    --on-accent: #22140b;
    --focus: #8ed4ff;
    --danger: #ffa5ad;
    --danger-tint: #ff63701a;
    display: flex;
    flex-direction: column;
    gap: 5px;
    min-height: 100vh;
    background: var(--canvas);
    color: var(--ink);
    padding: 11px 14px 12px;
    font-size: 12px;
    line-height: 18px;
    border-top: 3px solid var(--accent);
  }
  .heading, h1, .peer, .check, .actions { display: flex; align-items: center; gap: 8px; }
  .heading { justify-content: space-between; flex-wrap: wrap; }
  h1 { font-size: 15px; font-weight: 650; }
  .dot { width: 8px; height: 8px; border-radius: 50%; background: var(--accent); }
  .check { padding: 3px 9px; background: var(--elevated); border-radius: 6px; color: var(--muted); }
  .check b { font: 700 15px var(--mono-font, Consolas, monospace); letter-spacing: .07em; color: var(--ink); }
  .peer, .description { color: var(--muted); }
  .peer { white-space: nowrap; }
  bdi { min-width: 0; overflow: hidden; text-overflow: ellipsis; color: var(--ink); }
  .warning { color: var(--danger); }
  .actions { margin-top: auto; flex-wrap: wrap; padding-top: 3px; }
  button {
    font-size: 12px;
    height: 32px;
    padding: 0 12px;
    background: var(--elevated);
    border-radius: 8px;
    border: 1px solid var(--line);
    cursor: pointer;
    font-weight: 600;
  }
  button:focus-visible { outline: 2px solid var(--focus); outline-offset: 2px; }
  button:disabled { opacity: .5; cursor: default; }
  button:enabled:hover { filter: brightness(1.15); }
  .stop { color: var(--danger); background: var(--danger-tint); margin-right: auto; }
  .confirm { color: var(--on-accent); background: var(--accent); }
  @media (prefers-reduced-motion: no-preference) {
    button { transition: filter 150ms ease; }
  }
</style>
