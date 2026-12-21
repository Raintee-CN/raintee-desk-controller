<script lang="ts">
  import { version } from "../../../package.json";
  import type { SessionSnapshot } from "../types";
  import ConnectionSettings from "./ConnectionSettings.svelte";
  import DeskIcon from "./DeskIcon.svelte";
  import PrivacyTab from "./PrivacyTab.svelte";

  let { snapshot, available, focusRelay, sessionActive, mcpConfigJson, overlayMode = $bindable("none"),
    drawCursor = $bindable(true), onPatchConfig, onUpdate }: {
    snapshot: SessionSnapshot; available: boolean; focusRelay: boolean; sessionActive: boolean;
    mcpConfigJson: string; overlayMode: "none" | "grid" | "som"; drawCursor: boolean;
    onPatchConfig: (patch: Record<string, unknown>) => Promise<boolean>;
    onUpdate: () => void;
  } = $props();
  const sections = [
    ["link","中继与连接"], ["code","AI 接入"], ["shield","安全与隐私"], ["screen","显示与预览"], ["refresh","应用更新"],
  ] as const;
  let selected = $state<typeof sections[number][0]>("link");
  let copied = $state("");
  async function toggle(input: HTMLInputElement, key: "human_yield_enabled" | "flight_recorder_enabled" |
      "exclude_hud_from_capture" | "hud_keys") {
    const value = input.checked;
    input.disabled = true;
    try {
      if (!await onPatchConfig({ [key]: value })) input.checked = snapshot[key];
    } finally { input.disabled = false; }
  }
  async function copy() {
    try { await navigator.clipboard.writeText(mcpConfigJson); copied = "已复制"; }
    catch { copied = "复制失败，请手动选择"; }
    setTimeout(() => copied = "", 2500);
  }
</script>
<div class="layout">
  <aside class="stack">
    <h2>系统设置</h2>
    <nav aria-label="设置分类">
      {#each sections as [key,label]}
        <button aria-pressed={selected === key} onclick={() => selected = key}>
          <DeskIcon name={key} />{label}
        </button>
      {/each}
    </nav>
  </aside>
  <div class="stack content">
    {#if selected === "link"}
      <ConnectionSettings {onPatchConfig} {sessionActive} focusRelay={focusRelay} />
    {:else if selected === "code"}
      <section class="card stack">
        <div class="line between wrap">
          <h3 class="title">MCP 客户端配置</h3>
          <button class="btn primary" onclick={copy}><DeskIcon name="copy" />{copied || "复制 JSON"}</button>
        </div>
        <p class="note">将下方内容合并到 AI 助手的 MCP 配置中，然后重新加载工具。使用标准输入输出连接本机灵控。</p>
        <pre class="inset mono">{mcpConfigJson}</pre>
        <details class="divider">
          <summary>本机 HTTP 接口</summary>
          <p class="note">支持需要身份验证的 Streamable HTTP 连接。</p>
          <code class="mono">http://127.0.0.1:19828/mcp</code>
        </details>
      </section>
    {:else if selected === "refresh"}
      <section class="card stack">
        <div class="line between"><h3 class="title">灵控 Desktop</h3><span class="mono">v{version}</span></div>
        <p class="note">安装版会自动检查更新。经确认后，Desktop、MCP、CLI 和 SSH 辅助程序一起升级，并保留当前设置。</p>
        <div><button class="btn primary" onclick={onUpdate}><DeskIcon name="refresh" />查看更新</button></div>
      </section>
    {:else if !available}
      <p class="note" role="status">等待本机服务就绪…</p>
    {:else if selected === "shield"}
      <section class="card stack">
        <h3 class="title">本机控制保护</h3>
        <label class="choice">
          <input type="checkbox" checked={snapshot.human_yield_enabled}
            onchange={(e) => toggle(e.currentTarget, "human_yield_enabled")} />
          大幅移动鼠标时自动暂停 AI（仅本机接管生效，远程被控时不生效）
        </label>
        <p class="note inset">紧急停止可按 <kbd>Ctrl + Alt + Esc</kbd>，或在接管与远程被控中连按两次 <kbd>Esc</kbd>。托盘菜单也可以立即停止接管。</p>
        <label class="choice">
          <input type="checkbox" checked={snapshot.flight_recorder_enabled}
            onchange={(e) => toggle(e.currentTarget, "flight_recorder_enabled")} />
          在本机保存操作记录和截图
        </label>
        <p class="note">关闭后停止保存新的本机记录，已有记录会保留。桌面共享期间的远程截图不会写入这里。</p>
      </section>
      <PrivacyTab enabled={snapshot.privacy_shield_enabled}
        onToggleEnabled={(value) => onPatchConfig({privacy_shield_enabled: value})} />
    {:else}
      <section class="card stack">
        <div class="line between wrap">
          <h3 class="title">接管提示</h3>
          <div class="segments" role="group" aria-label="显示模式">
            <button aria-pressed={!snapshot.hud_full} onclick={() => onPatchConfig({hud_full:false})}>简洁模式</button>
            <button aria-pressed={snapshot.hud_full} onclick={() => onPatchConfig({hud_full:true})}>完整模式</button>
          </div>
        </div>
        {#if snapshot.hud_full}
          <p class="note">显示动态边框、光标轨迹、点击波纹和拖拽连线。系统开启减少动态效果时使用静态提示。</p>
          <label class="line">
            边缘光强度
            <input type="range" min="0.2" max="1" step="0.01" value={snapshot.glow_intensity}
              onchange={async (e) => {
                const slider = e.currentTarget;
                if (!await onPatchConfig({glow_intensity: slider.valueAsNumber})) slider.valueAsNumber = snapshot.glow_intensity;
              }} />
            <span class="mono">{Math.round(snapshot.glow_intensity * 100)}%</span>
          </label>
          <label class="choice">
            <input type="checkbox" checked={snapshot.hud_keys} onchange={(e) => toggle(e.currentTarget, "hud_keys")} />
            显示组合键数量和输入字符数
          </label>
        {:else}
          <p class="note">接管期间显示静态细边框、操作状态和紧急停止提示。</p>
        {/if}
        <label class="choice divider">
          <input type="checkbox" checked={snapshot.exclude_hud_from_capture}
            onchange={(e) => toggle(e.currentTarget, "exclude_hud_from_capture")} />截图时隐藏屏幕提示层
        </label>
      </section>
      <details class="card">
        <summary class="title">高级调试 · 本机截图</summary>
        <div class="stack">
          <p class="note">仅作用于当前工作台的手动截图，AI 工具仍可自行指定标注方式。</p>
          <label class="line between">截图标注
            <select class="field" bind:value={overlayMode}>
              <option value="none">无标注</option><option value="grid">坐标网格</option><option value="som">控件编号（SoM）</option>
            </select>
          </label>
          <label class="choice"><input type="checkbox" bind:checked={drawCursor} />绘制光标准星</label>
        </div>
      </details>
    {/if}
  </div>
</div>
<style>
  .layout { width: min(900px,100%); margin-inline: auto; padding: 28px 24px; display: grid; grid-template-columns: 190px minmax(0,1fr); gap: 28px; height: fit-content; }
  h2 { font-size: 18px; font-weight: 650; padding: 4px 12px; }
  nav { display: grid; gap: 4px; }
  nav button { display: flex; align-items: center; gap: 10px; border-radius: 8px; height: 38px; padding-inline: 12px; color: var(--text-muted); }
  nav button:hover { background: var(--surface-hover); }
  nav button[aria-pressed="true"] { background: var(--surface-elevated); color: var(--theme-primary); font-weight: 600; }
  .content :global(.card) { padding: 20px; }
  details > div, details .note { margin-top: 14px; }
  pre { overflow: auto; white-space: pre-wrap; user-select: all; }
  kbd { color: var(--text-main); }
  input[type="range"] { min-width: 40px; flex: 1; }
  .field { width: auto; }
  @media(max-width:720px) {
    .layout { grid-template-columns: 1fr; padding: 14px; gap: 12px; }
    nav { display: flex; overflow: auto; padding: 4px; }
    nav button { white-space: nowrap; }
  }
</style>
