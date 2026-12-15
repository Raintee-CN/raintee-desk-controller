<script lang="ts">
  import type { SomElement } from "../types";

  let {
    overlayMode = $bindable<"none" | "grid" | "som">("none"),
    drawCursor = $bindable(true),
    previewSrc,
    previewMeta,
    somElements,
    isCapturing,
    isRunningDemo,
    onCapture,
    onStartDemo,
    onSessionAction,
    onClickSom,
  }: {
    overlayMode: "none" | "grid" | "som";
    drawCursor: boolean;
    previewSrc: string | null;
    previewMeta: string;
    somElements: SomElement[];
    isCapturing: boolean;
    isRunningDemo: boolean;
    onCapture: () => void;
    onStartDemo: () => void;
    onSessionAction: (action: string, text?: string) => void;
    onClickSom: (tagId: number) => void;
  } = $props();
</script>

<section class="w-[62%] border-r border-white/8 p-5 flex flex-col gap-4 min-h-0">
  <div class="flex flex-wrap items-center justify-between gap-2 bg-[#181E2A] p-3 rounded-lg border border-white/8">
    <div class="flex items-center gap-2">
      <button
        onclick={onStartDemo}
        disabled={isRunningDemo}
        class="px-3.5 py-2 rounded-md bg-[#FF6A1A] hover:bg-[#FF7D33] disabled:opacity-50 text-white text-xs font-semibold shadow-sm transition cursor-pointer"
      >
        {isRunningDemo ? "正在执行全屏演练…" : "开始全流程光效演练"}
      </button>
      <button
        onclick={() => onSessionAction("start", "🟠 灵控已接管鼠标 · 屏幕边缘泛起呼吸橙光")}
        class="px-3 py-2 rounded-md bg-[#222A3A] hover:bg-[#2B3548] text-xs text-white/90 transition cursor-pointer"
      >
        开启橙光接管
      </button>
      <button
        onclick={() => onSessionAction("thinking", "🔍 灵控正在观察屏幕并规划路径")}
        class="px-3 py-2 rounded-md bg-[#222A3A] hover:bg-[#2B3548] text-xs text-[#67E8F9] transition cursor-pointer"
      >
        切换思考蓝光
      </button>
      <button
        onclick={() => onSessionAction("pause", "⏸ 人工暂停接管 · 琥珀光效待命")}
        class="px-3 py-2 rounded-md bg-[#222A3A] hover:bg-[#2B3548] text-xs text-[#FCD34D] transition cursor-pointer"
      >
        模拟暂停礼让
      </button>
      <button
        onclick={() => onSessionAction("stop")}
        class="px-3 py-2 rounded-md bg-[#222A3A] hover:bg-[#2B3548] text-xs text-slate-300 transition cursor-pointer"
      >
        释放控制权
      </button>
    </div>
  </div>

  <div class="flex-1 bg-[#0D1017] rounded-lg border border-white/10 flex flex-col min-h-0 overflow-hidden">
    <div class="px-3.5 py-2.5 border-b border-white/8 bg-[#151A24] flex items-center justify-between gap-2">
      <div class="flex items-center gap-2 text-xs">
        <span class="font-medium text-white/90">大模型视觉截图监视器</span>
        <div class="flex rounded-md bg-[#0D1017] p-0.5 border border-white/8">
          <button
            onclick={() => { overlayMode = "none"; onCapture(); }}
            class="px-2.5 py-1 rounded text-xs transition cursor-pointer {overlayMode === 'none' ? 'bg-[#263042] text-white font-medium' : 'text-[#8C97A8] hover:text-white'}"
          >
            纯净 + AI准星
          </button>
          <button
            onclick={() => { overlayMode = "grid"; onCapture(); }}
            class="px-2.5 py-1 rounded text-xs transition cursor-pointer {overlayMode === 'grid' ? 'bg-[#263042] text-[#67E8F9] font-medium' : 'text-[#8C97A8] hover:text-white'}"
          >
            坐标网格 Grid
          </button>
          <button
            onclick={() => { overlayMode = "som"; onCapture(); }}
            class="px-2.5 py-1 rounded text-xs transition cursor-pointer {overlayMode === 'som' ? 'bg-[#263042] text-[#FF8C42] font-medium' : 'text-[#8C97A8] hover:text-white'}"
          >
            智能元素编号 SoM
          </button>
        </div>
        <label class="flex items-center gap-1.5 ml-2 text-[#94A3B8] cursor-pointer">
          <input type="checkbox" bind:checked={drawCursor} onchange={onCapture} class="accent-[#FF6A1A]" />
          绘制特殊光标
        </label>
      </div>

      <button
        onclick={onCapture}
        disabled={isCapturing}
        class="px-3 py-1 rounded bg-white/10 hover:bg-white/16 text-xs text-white font-medium transition cursor-pointer"
      >
        {isCapturing ? "采集中…" : "抓取显示器截图"}
      </button>
    </div>

    <div class="flex-1 relative flex items-center justify-center p-3 overflow-auto bg-[#0A0D13]">
      {#if previewSrc}
        <img
          src={previewSrc}
          alt="Annotated LingKong Screenshot"
          class="max-w-full max-h-full object-contain rounded border border-white/10 shadow-lg"
        />
      {:else}
        <div class="text-xs text-[#64748B]">尚未采集画面，点击右上角「抓取显示器截图」即可预览</div>
      {/if}
    </div>

    <div class="px-3.5 py-2 border-t border-white/8 bg-[#141923] text-[11px] text-[#94A3B8] truncate">
      {previewMeta}
    </div>
  </div>

  {#if overlayMode === "som" && somElements.length > 0}
    <div class="max-h-24 overflow-y-auto bg-[#161B26] rounded-lg border border-white/8 p-2.5">
      <div class="text-[11px] text-[#8C97A8] mb-1.5">
        点击下方 UIAutomation 服务端直筛控件可直接测试 `cua_click_element(tag_id)`：
      </div>
      <div class="flex flex-wrap gap-1.5">
        {#each somElements as el}
          <button
            onclick={() => onClickSom(el.tag_id)}
            class="px-2 py-0.5 rounded bg-[#202737] hover:bg-[#FF6A1A]/25 border border-white/10 text-[11px] text-[#E2E8F0] transition cursor-pointer tabular-nums"
          >
            [{el.tag_id}] {el.role} {el.name || "(无标题)"}
          </button>
        {/each}
      </div>
    </div>
  {/if}
</section>
