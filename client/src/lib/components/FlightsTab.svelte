<script lang="ts">
  import { onMount } from "svelte";
  import { api } from "../api";
  import type { FlightEventEntry, FlightSessionSummary } from "../types";
  import DeskIcon from "./DeskIcon.svelte";

  let sessions = $state.raw<FlightSessionSummary[]>([]);
  let events = $state.raw<FlightEventEntry[]>([]);
  let selected = $state("");
  let busy = $state(false);
  let error = $state("");
  let frame = $state("");
  let viewer: HTMLDialogElement;
  let ticket = 0;
  const labels: Record<string,string> = {
    start: "开始接管", stop: "停止接管", pause: "暂停操作", resume: "继续操作",
    thinking: "观察桌面", controlling: "操作桌面", click: "单击", double_click: "双击",
    move: "移动鼠标", drag: "拖拽", scroll: "滚动", right_click: "右键单击",
  };
  function summary(ev: FlightEventEntry) {
    const p = ev.payload;
    switch (ev.kind) {
      case "session_control": return labels[String(p.action)] || "会话状态变更";
      case "mouse_action": return (labels[String(p.action)] || "鼠标操作") +
        (Array.isArray(p.cursor) ? " · " + p.cursor.join(", ") : "");
      case "keyboard_type": return "键盘输入 · " + p.char_len + " 个字符";
      case "keyboard_hotkey": return "组合键 · " + p.key_count + " 键";
      case "screenshot": return "桌面截图" + (Array.isArray(p.image_size) ? " · " + p.image_size.join(" × ") : "");
      case "guard_triggered": return "安全保护已触发";
      case "click_som_element": return "点击控件 · 编号 " + p.tag_id;
      default: return ev.kind;
    }
  }

  async function load(id?: string) {
    const current = ++ticket;
    error = "";
    busy = true;
    events = [];
    try {
      if (!id) {
        const result = await api.callTool("cua_flight_log", { action: "list_sessions", limit: 50 });
        if (current !== ticket) return;
        if (!result.data?.sessions) { error = result.text || "无法读取记录。"; return; }
        sessions = result.data.sessions;
        id = sessions.find(s => s.session_id === selected)?.session_id ?? sessions[0]?.session_id;
      }
      selected = id || "";
      if (!id) return;
      const result = await api.callTool("cua_flight_log", { action: "get_events", session_id: id, limit: 250 });
      if (current !== ticket) return;
      if (!result.data?.events) { error = result.text || "无法读取会话事件。"; return; }
      events = result.data.events;
    } catch {
      if (current === ticket) error = "无法访问本机操作记录。";
    } finally { if (current === ticket) busy = false; }
  }
  async function preview(path: string) {
    const current = ticket;
    error = "";
    try {
      const result = await api.readFrame(path);
      if (current !== ticket || !viewer.isConnected) return;
      if (!result.ok || !result.base64_data) throw new Error();
      frame = "data:" + result.mime_type + ";base64," + result.base64_data;
      if (!viewer.open) viewer.showModal();
    } catch { if (current === ticket) error = "无法读取此截图，文件可能已移除。"; }
  }
  onMount(() => { void load(); return () => { ticket++; }; });
</script>

<section class="stack records">
  <header class="line between">
    <h2>操作记录</h2>
    <button class="btn" disabled={busy} onclick={() => load()}><DeskIcon name="refresh" />刷新记录</button>
  </header>
  {#if error}<p role="alert" class="alert">{error}</p>{/if}
  {#if sessions.length}
    <div class="grid-panels">
      <aside class="card" aria-label="近期本机会话">
        <h3 class="title">本机会话 · {sessions.length}</h3>
        {#each sessions as item (item.session_id)}
          <button aria-pressed={selected === item.session_id} onclick={() => load(item.session_id)}>
            <strong>{item.updated_at}</strong>
            <span class="soft">{item.event_count} 次操作 · {item.frame_count} 张截图</span>
          </button>
        {/each}
      </aside>
      <div class="card timeline">
        <header class="line between wrap">
          <h3 class="title">操作时间线</h3>
          <span class="soft">最近 {events.length} 条</span>
        </header>
        {#each events as ev}
          <article class="line divider">
            <time datetime={ev.timestamp} class="mono">{ev.timestamp.match(/\d{2}:\d{2}:\d{2}/)?.[0] || ev.timestamp}</time>
            <div class="event">
              <h4>{summary(ev)}</h4>
              <details>
                <summary class="soft">事件详情</summary>
                <pre class="mono inset">{JSON.stringify(ev.payload, null, 2)}</pre>
              </details>
            </div>
            {#if ev.frame_path}
              <button class="btn compact" onclick={() => preview(ev.frame_path!)}>查看截图</button>
            {/if}
          </article>
        {:else}
          <p class="note" role="status">{busy ? "读取中…" : "此会话暂无记录。"}</p>
        {/each}
      </div>
    </div>
  {:else if !error}
    <div class="blank">
      <span class="tile"><DeskIcon name="history" size={22}/></span>
      <h3 class="title">{busy ? "正在读取记录…" : "暂无本机操作记录"}</h3>
      <p class="note">可以在「系统设置 → 安全与隐私」管理本机记录和截图的保存。</p>
    </div>
  {/if}
</section>
<dialog bind:this={viewer} class="modal" aria-label="历史截图" onclose={() => frame = ""}>
  <div class="line between"><h3 class="title">历史截图</h3><button class="btn" onclick={() => viewer.close()}>关闭</button></div>
  {#if frame}<img src={frame} alt="该次操作的归档截图" />{/if}
</dialog>

<style>
  .records { width: min(1100px,100%); margin-inline: auto; padding: 24px; }
  h2 { font-size: 18px; font-weight: 650; }
  .grid-panels { display: grid; flex: 1; min-height: 0; grid-template-columns: 248px minmax(0,1fr); gap: 16px; }
  .card { overflow: auto; }
  aside button { display: grid; width: 100%; text-align: left; padding: 10px 12px; gap: 4px; border-radius: 8px; }
  aside button:hover { background: var(--surface-hover); }
  aside button[aria-pressed="true"] { background: var(--surface-elevated); color: var(--theme-primary); }
  aside h3, .timeline header { margin-bottom: 12px; }
  article.line { align-items: start; padding-block: 14px; gap: 18px; }
  .event { flex: 1; min-width: 0; }
  time { color: var(--text-soft); }
  details { margin-top: 5px; }
  pre { margin-top: 8px; white-space: pre-wrap; }
  img { margin-top: 14px; max-width: 86vw; max-height: 76dvh; object-fit: contain; }
  .blank { margin-top: 10vh; align-self: center; }
  @media(max-width: 720px) {
    .records { padding: 12px; }
    .grid-panels { grid-template-columns: minmax(0,1fr); grid-template-rows: minmax(90px,28%) 1fr; }
    article.line { flex-wrap: wrap; gap: 8px; }
  }
</style>
