<script lang="ts">
  import { onMount } from "svelte";
  import { api } from "../api";
  import type { PrivacyRule, WindowEntry } from "../types";
  let { enabled, onToggleEnabled }: {
    enabled: boolean; onToggleEnabled: (enabled: boolean) => Promise<boolean>;
  } = $props();
  let rules = $state<PrivacyRule[]>([]);
  let windows = $state<WindowEntry[]>([]);
  let pattern = $state("");
  let expanded = $state(false);
  let busy = $state(false);
  let error = $state("");

  async function readWindows() {
    if (busy || !expanded) return;
    busy = true;
    error = "";
    try {
      const result = await api.callTool("cua_window_manage", { action: "list" });
      if (!result.data?.windows) error = result.text || "无法读取窗口列表。";
      else if (expanded) windows = result.data.windows;
    } catch { error = "无法读取窗口列表。"; }
    finally { busy = false; }
  }
  async function change(action: "add" | "remove" | "list", value?: string) {
    if (busy || (action === "add" && !value?.trim())) return;
    busy = true;
    error = "";
    try {
      const result = await api.callTool("cua_privacy_shield", { action, pattern: value?.trim() });
      if (!result.data?.rules) { error = result.text || "无法更新隐私规则。"; return; }
      rules = result.data.rules;
      if (action === "add") pattern = "";
    } catch { error = "无法访问隐私规则。"; }
    finally { busy = false; }
    if (expanded) await readWindows();
  }
  onMount(() => { void change("list"); });
</script>

<section class="card stack">
  <h3 class="title">隐私规则</h3>
  <label class="choice"><input type="checkbox" checked={enabled}
    onchange={async (e) => {
        const input = e.currentTarget;
        if (!await onToggleEnabled(input.checked)) input.checked = enabled;
      }} />自动打码并保护敏感窗口</label>
  <form class="line" onsubmit={(e) => { e.preventDefault(); void change("add", pattern); }}>
    <input class="field" bind:value={pattern} aria-label="隐私规则关键词" placeholder="窗口标题或进程关键词" />
    <button class="btn" disabled={busy || !pattern.trim()}>添加规则</button>
  </form>
  <div class="line wrap">
    {#each rules as rule (rule.id)}
      <button class="btn compact" disabled={busy} aria-label={"移除规则 " + rule.pattern}
        onclick={() => change("remove",rule.pattern)}><span class="clip">{rule.pattern}</span> ×</button>
    {/each}
  </div>
  {#if error}<p class="alert" role="alert">{error}</p>{/if}
  <details class="divider" ontoggle={(e) => {
    expanded = e.currentTarget.open;
    if (expanded) void readWindows(); else windows = [];
  }}>
    <summary>高级选项 · 从可见窗口添加</summary>
    <div class="stack inset">
      <div class="line between"><span class="soft">{windows.length} 个窗口</span>
        <button class="btn compact" disabled={busy} onclick={readWindows}>刷新列表</button></div>
      {#each windows as item}
        <div class="line between">
          <span class="clip">{item.title || item.process_name}<br/><span class="soft">{item.process_name} · PID {item.pid}</span></span>
          {#if item.is_privacy_protected}
            <span class="pill good">已保护</span>
          {:else}
            <button class="btn compact" disabled={busy} onclick={() => change("add", item.title.slice(0,12) || item.process_name)}>设为隐私</button>
          {/if}
        </div>
      {/each}
    </div>
  </details>
</section>
<style>
  details .inset { margin-top: 12px; }
  .btn { max-width: 100%; }
</style>
