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
    notice.phase === "manual" ? "手动控制中" :
    notice.phase === "paused" ? "共享已暂停操作" :
    notice.readOnly ? "仅观屏" : "AI 可操作",
  );
  const compact = $derived(Boolean(notice && notice.phase !== "pending" && notice.phase !== "requesting"));
  const detail = $derived(
    unavailable ? "状态暂时不可用。关闭窗口可停止共享。" :
    problem ? problem :
    !notice ? "尚未取得当前共享信息。" :
    notice.phase === "pending" ? "本次可转局域网直连" :
    notice.phase === "requesting" ? "允许后可操作键鼠" :
    notice.localPause ? "对方仍能看到桌面。恢复后 AI 可以继续操作。" :
    notice.phase === "paused" ? "对方仍能看到桌面，等待主控端恢复。" :
    notice.readOnly ? "对方可查看桌面和窗口列表，不能操作键鼠。" :
    notice.activity || "共享期间碰鼠标不会暂停，连按两次 Esc 可随时停止共享。",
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
      if (action === "stop") notice = null;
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

<main class:compact aria-label="本机桌面共享授权" aria-busy={pending}>
  <div class="heading">
    <h1 aria-live="polite" title={detail}>
      <span class="dot" class:paused={notice?.phase === "paused"}></span>
      {compact && (unavailable || problem) ? "共享状态异常" : title}
    </h1>
    {#if notice && !compact}
      <span class="check">核对码 <b>{notice.code}</b></span>
    {/if}
  </div>
  {#if notice}
    {#if !compact}
      <div class="info" class:warning={unavailable || Boolean(problem)}>
        {#if !unavailable && !problem}
          <bdi dir="auto" title={"对方自报名称 " + peer}>{peer}</bdi>
        {/if}
        <span>{detail}</span>
      </div>
    {/if}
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
  {:else}
    <p class="info">{detail}</p>
  {/if}
</main>

<style>
  main {
    min-height: 100vh;
    display: grid;
    gap: 5px;
    padding: 8px 10px;
    background: var(--surface-card);
    border-top: 2px solid var(--theme-primary);
    color: var(--text-main);
    align-content: center;
    font-size: 12px;
    line-height: 17px;
  }
  .heading, h1, .check, .info, .actions {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }
  .heading, .info { justify-content: space-between; }
  h1 { font-size: 13px; line-height: 20px; font-weight: 650; }
  .dot { width: 7px; height: 7px; border-radius: 50%; background: var(--theme-primary); }
  .dot.paused { background: var(--text-muted); }
  .check, .info { color: var(--text-muted); }
  .check b { font: 700 14px var(--mono-font); letter-spacing: .07em; color: var(--text-main); }
  bdi { min-width: 0; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
  .info span { flex-shrink: 0; }
  .warning { color: var(--theme-danger); }
  .compact { grid-template-columns: minmax(0,1fr) auto; align-items: center; }
  .actions { padding-block: 1px; }
  button {
    background: var(--surface-elevated);
    border: 1px solid var(--theme-border);
    color: var(--text-main);
    padding: 0 9px;
    height: 28px;
    border-radius: 6px;
    font-weight: 600;
    white-space: nowrap;
    cursor: pointer;
  }
  .stop { color: var(--theme-danger); background: #ff637014; margin-right: auto; }
  .confirm { color: var(--theme-inverse); background: var(--theme-primary); }
  button:focus-visible { outline: 2px solid var(--theme-info); outline-offset: 2px; }
  button:disabled { opacity: .55; cursor: default; }
  button:enabled:hover { filter: brightness(1.15); }
  @media (max-width: 300px) {
    button { padding-inline: 5px; }
    .actions { gap: 4px; }
    main { padding-inline: 7px; }
  }
  @media (prefers-reduced-motion: no-preference) {
    button { transition: filter 140ms ease; }
  }
</style>
