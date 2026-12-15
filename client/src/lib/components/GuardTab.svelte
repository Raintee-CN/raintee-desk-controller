<script lang="ts">
  import type { SessionSnapshot } from "../types";

  let {
    snapshot,
    excludeHudCapture = $bindable(true),
    mcpConfigJson,
    onPatchConfig,
  }: {
    snapshot: SessionSnapshot;
    excludeHudCapture: boolean;
    mcpConfigJson: string;
    onPatchConfig: (patch: Record<string, unknown>) => void;
  } = $props();

  let copyFeedback = $state(false);

  async function copyMcpConfig() {
    await navigator.clipboard.writeText(mcpConfigJson);
    copyFeedback = true;
    setTimeout(() => (copyFeedback = false), 1800);
  }
</script>

<div class="p-3.5 rounded-lg bg-[#1B2230] border border-white/8 space-y-2.5">
  <div class="flex justify-between items-center">
    <span class="font-medium text-white">屏幕四周边缘光芒强度</span>
    <span class="text-[#FF8C42] tabular-nums">{Math.round(snapshot.glow_intensity * 100)}%</span>
  </div>
  <input
    type="range"
    min="0.2"
    max="1.0"
    step="0.05"
    value={snapshot.glow_intensity}
    oninput={(e) => onPatchConfig({ glow_intensity: parseFloat((e.target as HTMLInputElement).value) })}
    class="w-full accent-[#FF6A1A] cursor-pointer"
  />
</div>

<div class="p-3.5 rounded-lg bg-[#1B2230] border border-white/8 space-y-3">
  <label class="flex items-start justify-between gap-3 cursor-pointer">
    <div>
      <div class="font-medium text-white">物理晃动鼠标自动礼让</div>
      <div class="text-[11px] text-[#8C97A8] mt-0.5">
        无锁原子快路径监听，待机零开销；人工大幅晃动鼠标自动暂停接管
      </div>
    </div>
    <input
      type="checkbox"
      checked={snapshot.human_yield_enabled}
      onchange={(e) => onPatchConfig({ human_yield_enabled: (e.target as HTMLInputElement).checked })}
      class="mt-1 accent-[#FF6A1A]"
    />
  </label>

  <div class="h-px bg-white/6"></div>

  <label class="flex items-start justify-between gap-3 cursor-pointer">
    <div>
      <div class="font-medium text-white">截图自动隐去 HUD 光效边框</div>
      <div class="text-[11px] text-[#8C97A8] mt-0.5">
        启用 Windows WDA_EXCLUDEFROMCAPTURE，人眼可见橙光而截图纯净无遮挡
      </div>
    </div>
    <input
      type="checkbox"
      bind:checked={excludeHudCapture}
      onchange={() => onPatchConfig({ exclude_hud_from_capture: excludeHudCapture })}
      class="mt-1 accent-[#FF6A1A]"
    />
  </label>

  <div class="h-px bg-white/6"></div>

  <div class="text-[11px] text-[#94A3B8] leading-relaxed">
    全局紧急熔断：<code class="px-1.5 py-0.5 rounded bg-black/30 text-white">Ctrl + Alt + Esc</code> 或接管中<strong>连按两次 Esc</strong>。本地接口已启用动态 Bearer Token 防跨站鉴权，配置自动持久化。
  </div>
</div>

<div class="p-3.5 rounded-lg bg-[#1B2230] border border-white/8 space-y-2.5">
  <div class="flex items-center justify-between">
    <span class="font-medium text-white">MCP 客户端一键接入配置 (stdio)</span>
    <button
      onclick={copyMcpConfig}
      class="px-2.5 py-1 rounded bg-[#FF6A1A]/20 hover:bg-[#FF6A1A]/30 text-[#FF9852] text-[11px] font-medium transition cursor-pointer"
    >
      {copyFeedback ? "已复制配置" : "复制 JSON"}
    </button>
  </div>
  <pre class="p-2.5 rounded bg-[#0E121B] border border-white/6 text-[11px] text-[#CBD5E1] overflow-x-auto select-all">{mcpConfigJson}</pre>
  <div class="text-[11px] text-[#8C97A8]">
    同时支持鉴权 Streamable HTTP 端点：<code class="text-[#67E8F9]">http://127.0.0.1:19828/mcp</code>
  </div>
</div>
