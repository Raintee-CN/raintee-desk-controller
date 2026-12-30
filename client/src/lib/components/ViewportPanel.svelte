<script lang="ts">
  import { api } from "../api";
  import type { SessionSnapshot } from "../types";
  import DeskIcon from "./DeskIcon.svelte";

  let {snapshot, available, overlayMode, drawCursor, follow, onFollow, onConnect}: {
    snapshot: SessionSnapshot; available: boolean; overlayMode: "none" | "grid" | "som";
    drawCursor: boolean; follow: boolean; onFollow: () => void; onConnect: () => void;
  } = $props();
  let image = $state("");
  let captured = $state("");
  let error = $state("");
  let capturing = $state(false);
  async function capture() {
    if (capturing) return;
    error = "";
    capturing = true;
    try {
      const result = await api.callTool("cua_screenshot", {
        monitor: 0, format: "webp", max_width: 1440, draw_cursor: drawCursor, overlay: overlayMode,
      });
      if (!result.image_base64) {
        error = result.text || "截图失败，请稍后重试。";
        return;
      }
      image = "data:" + (result.image_mime || "image/webp") + ";base64," + result.image_base64;
      captured = new Date().toLocaleTimeString("zh-CN", { hour12: false });
    } catch {
      error = "无法访问本机截图服务。";
    } finally {
      capturing = false;
    }
  }
</script>
<section class="preview" aria-label="本机桌面预览">
  <header class="line between wrap">
    <div class="line">
      <DeskIcon name="screen" size={18} />
      <h2 class="title">本机桌面预览</h2>
      {#if image}<span class="soft">截图 · {captured}</span>{/if}
    </div>
    <div class="line">
      {#if image}<button class="btn compact flat" onclick={() => image = ""}>清除</button>{/if}
      <button class="btn" disabled={!available || capturing} onclick={capture}>
        <DeskIcon name="camera" />{capturing ? "截图中…" : image ? "重新截图" : "本机截图"}
      </button>
    </div>
  </header>
  <div class="stage" class:empty={!image}>
    {#if image}
      <img src={image} alt="本机最近一次手动截图" />
    {:else}
      <div class="blank">
        <span class="tile"><DeskIcon name="screen" size={23} /></span>
        <h3>连接远程设备</h3>
        <p class="note">输入对方的识别码和临时验证码，或从已配对设备中选择观屏。对方授权后，实时画面会显示在这里。</p>
        <button class="btn primary" onclick={onConnect}>输入识别码</button>
      </div>
    {/if}
  </div>
  <footer class="line between">
    <p class="note clip" role="status" class:alert={!!error}>
      {error || (snapshot.active ? snapshot.status_text : !available ? "正在连接本机服务…" :
        image ? "当前为静态截图，点击重新截图可刷新。" : follow ? "已开启跟随 AI，切换到远程设备时自动拉取实时画面。" : "默认关闭实时观屏以节省流量；需看屏时点击设备「观屏」或开启「跟随 AI」。")}
    </p>
    <button role="switch" aria-checked={follow} class="btn flat" onclick={onFollow}>跟随 AI <i></i></button>
  </footer>
</section>
<style>
  .preview { flex: 1; min-height: 0; margin: 16px; display: flex; flex-direction: column; overflow: hidden; border: 1px solid var(--theme-line); border-radius: 10px; background: var(--surface-card); }
  header, footer { padding: 12px 16px; }
  footer { padding-block: 9px; }
  .stage { min-height: 0; display: grid; grid-template: minmax(0, 1fr) / minmax(0, 1fr); place-items: center; flex: 1; background: var(--surface-video); overflow: auto; }
  .empty { padding: 16px; background-image: radial-gradient(var(--theme-line) .75px, transparent 1px); background-size: 20px 20px; }
  img { width: 100%; height: 100%; object-fit: contain; }
  .blank { width: min(342px,100%); background: var(--page-bg); }
  .blank h3 { font-size: 16px; font-weight: 650; }
  .blank button { margin-top: 5px; padding-inline: 18px; }
  i { display: block; width: 28px; height: 16px; border-radius: 12px; background: var(--surface-hover); padding: 3px; }
  i::after { content: ""; display: block; background: var(--text-main); width: 10px; height: 10px; border-radius: 50%; }
  [aria-checked="true"] i { background: var(--theme-primary); }
  [aria-checked="true"] i::after { margin-left: auto; background: var(--theme-inverse); }
  @media (max-width: 1120px) { .preview { margin: 12px; } }
  @media (max-width: 720px) { .blank { padding: 12px; gap: 5px; } .blank .tile { display: none; } }
</style>
