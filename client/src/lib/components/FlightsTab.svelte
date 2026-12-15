<script lang="ts">
  import type { FlightEventEntry, FlightSessionSummary } from "../types";

  let {
    sessions,
    selectedSessionId,
    events,
    onSelectSession,
    onPreviewFrame,
    onRefresh,
  }: {
    sessions: FlightSessionSummary[];
    selectedSessionId: string;
    events: FlightEventEntry[];
    onSelectSession: (sid: string) => void;
    onPreviewFrame: (framePath: string) => void;
    onRefresh: () => void;
  } = $props();
</script>

<div class="p-3.5 rounded-lg bg-[#1B2230] border border-white/8 space-y-2.5">
  <div class="flex items-center justify-between">
    <span class="font-medium text-white">历史接管会话归档（自动保留最近 50 次）</span>
    <button onclick={onRefresh} class="text-[#8C97A8] hover:text-white cursor-pointer">
      刷新
    </button>
  </div>
  {#if sessions.length === 0}
    <div class="text-[#64748B] py-3">暂无会话归档，点击左侧「开始全流程光效演练」即可生成记录</div>
  {:else}
    <div class="space-y-1.5 max-h-40 overflow-y-auto">
      {#each sessions as s}
        <button
          onclick={() => onSelectSession(s.session_id)}
          class="w-full text-left p-2 rounded border transition cursor-pointer {selectedSessionId === s.session_id ? 'bg-[#252E42] border-[#FF6A1A]/50' : 'bg-[#11151E] border-white/6 hover:bg-[#19202E]'}"
        >
          <div class="flex justify-between text-[11px] text-white/90 font-medium tabular-nums">
            <span class="truncate max-w-[180px]">{s.session_id}</span>
            <span class="text-[#8C97A8]">{s.event_count} 事件 · {s.frame_count} 帧</span>
          </div>
          <div class="text-[10px] text-[#64748B] mt-0.5">{s.updated_at}</div>
        </button>
      {/each}
    </div>
  {/if}
</div>

{#if events.length > 0}
  <div class="p-3.5 rounded-lg bg-[#1B2230] border border-white/8 space-y-2">
    <div class="font-medium text-white">审计事件时间线 ({events.length})</div>
    <div class="space-y-1.5 max-h-72 overflow-y-auto">
      {#each events as ev}
        <div class="p-2 rounded bg-[#11151E] border border-white/6 space-y-1">
          <div class="flex items-center justify-between text-[11px]">
            <span class="font-medium text-[#FF9852]">#{ev.seq} {ev.kind}</span>
            {#if ev.frame_path}
              <button
                onclick={() => onPreviewFrame(ev.frame_path!)}
                class="px-2 py-0.5 rounded bg-[#22D3EE]/15 text-[#67E8F9] text-[10px] cursor-pointer"
              >
                查看截图帧
              </button>
            {/if}
          </div>
          <pre class="text-[10px] text-[#94A3B8] overflow-x-auto">{JSON.stringify(ev.payload)}</pre>
        </div>
      {/each}
    </div>
  </div>
{/if}
