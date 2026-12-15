<script lang="ts">
  import type { PrivacyRule, WindowEntry } from "../types";

  let {
    enabled,
    rules,
    windows,
    onToggleEnabled,
    onAddRule,
    onRemoveRule,
    onRefresh,
  }: {
    enabled: boolean;
    rules: PrivacyRule[];
    windows: WindowEntry[];
    onToggleEnabled: (en: boolean) => void;
    onAddRule: (pattern: string) => void;
    onRemoveRule: (pattern: string) => void;
    onRefresh: () => void;
  } = $props();

  let newRulePattern = $state("");

  function submitRule() {
    const p = newRulePattern.trim();
    if (!p) return;
    onAddRule(p);
    newRulePattern = "";
  }
</script>

<div class="p-3.5 rounded-lg bg-[#1B2230] border border-white/8 space-y-3">
  <label class="flex items-center justify-between cursor-pointer">
    <span class="font-medium text-white">启用敏感窗口自动马赛克与禁点护盾</span>
    <input
      type="checkbox"
      checked={enabled}
      onchange={(e) => onToggleEnabled((e.target as HTMLInputElement).checked)}
      class="accent-[#FF6A1A]"
    />
  </label>

  <div class="flex gap-2">
    <input
      type="text"
      bind:value={newRulePattern}
      placeholder="输入窗口标题或进程关键词，如 记事本 / Bitwarden"
      onkeydown={(e) => e.key === "Enter" && submitRule()}
      class="flex-1 px-2.5 py-1.5 rounded bg-[#0E121B] border border-white/12 text-white placeholder:text-slate-500 focus:outline-none focus:border-[#FF6A1A]"
    />
    <button
      onclick={submitRule}
      class="px-3 py-1.5 rounded bg-[#FF6A1A] hover:bg-[#FF7D33] text-white font-medium cursor-pointer"
    >
      添加规则
    </button>
  </div>

  <div class="flex flex-wrap gap-1.5 pt-1">
    {#each rules as rule}
      <span class="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full bg-[#10141D] border border-white/10 text-[#E2E8F0]">
        {rule.pattern}
        <button
          onclick={() => onRemoveRule(rule.pattern)}
          class="text-slate-400 hover:text-red-400 cursor-pointer"
          title="移除规则"
        >
          ×
        </button>
      </span>
    {/each}
  </div>
</div>

<div class="p-3.5 rounded-lg bg-[#1B2230] border border-white/8 space-y-2">
  <div class="flex items-center justify-between">
    <span class="font-medium text-white">当前可见桌面窗口状态</span>
    <button onclick={onRefresh} class="text-[#8C97A8] hover:text-white cursor-pointer">
      刷新列表
    </button>
  </div>
  <div class="space-y-1.5 max-h-64 overflow-y-auto">
    {#each windows as w}
      <div class="flex items-center justify-between gap-2 p-2 rounded bg-[#11151E] border border-white/6">
        <div class="min-w-0">
          <div class="truncate text-white/90">{w.title}</div>
          <div class="text-[10px] text-[#64748B] truncate">{w.process_name} · PID {w.pid}</div>
        </div>
        {#if w.is_privacy_protected}
          <span class="shrink-0 px-2 py-0.5 rounded bg-[#FF6A1A]/20 text-[#FF9852] text-[10px] font-medium">
            已打码保护
          </span>
        {:else}
          <button
            onclick={() => onAddRule(w.title.slice(0, 12))}
            class="shrink-0 px-2 py-0.5 rounded bg-white/6 hover:bg-white/14 text-[#94A3B8] text-[10px] cursor-pointer"
          >
            设为隐私
          </button>
        {/if}
      </div>
    {/each}
  </div>
</div>
