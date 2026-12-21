<script lang="ts">
  import { onMount, tick } from "svelte";
  import RFB from "@novnc/novnc";

  let { api, vnc }: { api: (path: string, body: unknown) => Promise<unknown>; vnc: boolean } = $props();
  let screen: HTMLDivElement;
  let video: HTMLVideoElement;
  let password: HTMLInputElement;
  let username: HTMLInputElement;
  let dialog: HTMLDialogElement;
  let needUser = $state(false);
  let phase = $state<"idle" | "connecting" | "local" | "vnc">("idle");
  let manual = $state(false);
  let warning = $state("");
  let stream: MediaStream | undefined;
  let viewer: RFB | undefined;
  let epoch = 0;
  let timer = 0;
  let priorClose: Promise<unknown> = Promise.resolve();
  const capture = Boolean(navigator.mediaDevices?.getDisplayMedia);
  const ready = $derived(phase === "local" || phase === "vnc");

  function release() {
    if (viewer && manual) {
      viewer.blur();
      viewer.viewOnly = true;
    }
    manual = false;
  }
  function stop(message = "") {
    epoch++;
    clearTimeout(timer);
    release();
    if (dialog?.open) dialog.close();
    if (password) password.value = "";
    if (username) username.value = "";
    const connection = viewer;
    viewer = undefined;
    if (connection) {
      connection.disconnect();
      priorClose = api("/api/web/desktop", { op: "close" }).catch(() => {});
    }
    stream?.getTracks().forEach(track => track.stop());
    stream = undefined;
    if (video) video.srcObject = null;
    screen?.replaceChildren();
    phase = "idle";
    warning = message;
  }

  function toggle(event: MouseEvent) {
    if (!viewer || phase !== "vnc" || !event.isTrusted || !document.hasFocus()) return;
    if (manual) return release();
    viewer.viewOnly = false;
    viewer.focus();
    manual = true;
  }

  async function preview() {
    if (phase !== "idle" || !capture) return;
    warning = "";
    phase = "connecting";
    const id = ++epoch;
    try {
      const selected = await navigator.mediaDevices.getDisplayMedia({ audio: false, video: true });
      if (id !== epoch || document.hidden) {
        selected.getTracks().forEach(track => track.stop());
        if (id === epoch) stop();
        return;
      }
      stream = selected;
      selected.getVideoTracks()[0].onended = () => { if (epoch === id) stop(); };
      video.srcObject = selected;
      phase = "local";
      await video.play();
    } catch {
      if (id === epoch) stop("未开始共享。请在浏览器中选择允许查看的窗口或屏幕。");
    }
  }

  async function connect() {
    if (!vnc || phase !== "idle") return;
    warning = "";
    phase = "connecting";
    const id = ++epoch;
    try {
      await priorClose;
      if (id !== epoch) return;
      const { ticket } = await api("/api/web/desktop", { op: "open" }) as { ticket: string };
      if (id !== epoch) return;
      const rfb = new RFB(screen, "ws://" + location.host + "/api/web/display",
        { shared: true, wsProtocols: [ticket] });
      viewer = rfb;
      rfb.viewOnly = true;
      rfb.scaleViewport = true;
      rfb.resizeSession = false;
      rfb.showDotCursor = true;
      rfb.background = "transparent";
      timer = window.setTimeout(() => { if (id === epoch) stop("连接超时，请检查本机 VNC 服务。"); }, 15000);
      rfb.addEventListener("connect", () => {
        if (epoch !== id) return;
        clearTimeout(timer);
        phase = "vnc";
        screen.querySelector("canvas")?.setAttribute("aria-label", "本机 VNC 桌面");
      });
      rfb.addEventListener("credentialsrequired", async event => {
        if (epoch !== id) return;
        clearTimeout(timer);
        const types: string[] = (event as CustomEvent).detail.types;
        if (!types.includes("password") || types.some(key => !["username", "password"].includes(key))) {
          stop("该 VNC 登录方式暂不支持。");
          return;
        }
        needUser = types.includes("username");
        await tick();
        if (epoch === id && !dialog.open) dialog.showModal();
      });
      rfb.addEventListener("securityfailure", () => { if (epoch === id) stop("本机 VNC 登录失败。请核对服务设置和凭据。"); });
      rfb.addEventListener("disconnect", () => {
        if (epoch === id) stop(phase === "connecting" ? "无法连接。请检查 127.0.0.1 的 5900 端口是否提供 VNC 服务。" : "本机桌面已断开。");
      });
    } catch (err) {
      if (epoch === id) stop(typeof err === "string" ? err : "无法打开本机桌面，请检查服务后重试。");
    }
  }
  function login(event: SubmitEvent) {
    event.preventDefault();
    if (!viewer || !event.isTrusted || !document.hasFocus()) return;
    viewer.sendCredentials({ password: password.value, ...(needUser && { username: username.value }) });
    password.value = "";
    username.value = "";
    dialog.close();
    timer = window.setTimeout(() => stop("本机 VNC 登录超时。"), 15000);
  }

  function snapshot() {
    const frame = document.createElement("canvas");
    const src = phase === "local" ? video : screen.querySelector("canvas");
    if (!ready || !src) return;
    frame.width = src instanceof HTMLVideoElement ? src.videoWidth : src.width;
    frame.height = src instanceof HTMLVideoElement ? src.videoHeight : src.height;
    if (!frame.width || !frame.height) return;
    frame.getContext("2d")?.drawImage(src, 0, 0);
    frame.toBlob(blob => {
      if (!blob) return;
      const link = document.createElement("a");
      link.href = URL.createObjectURL(blob);
      link.download = "LingKong-" + Date.now() + ".png";
      link.click();
      setTimeout(() => URL.revokeObjectURL(link.href), 3000);
    });
  }

  onMount(() => {
    const hide = () => { if (document.hidden) stop(); };
    const key = (e: KeyboardEvent) => {
      if (e.shiftKey && e.key === "Escape" && manual) {
        e.preventDefault();
        e.stopImmediatePropagation();
        release();
      }
    };
    window.addEventListener("blur", release);
    window.addEventListener("keydown", key, true);
    document.addEventListener("visibilitychange", hide);
    const pulse = window.setInterval(() => {
      if (!document.hidden) void api("/api/web/info", {}).catch(() => stop("本机服务已断开。"));
    }, 7000);
    return () => {
      window.removeEventListener("blur", release);
      window.removeEventListener("keydown", key, true);
      document.removeEventListener("visibilitychange", hide);
      clearInterval(pulse);
      stop();
    };
  });
</script>

<section aria-label="本机桌面">
  <header>
    <strong>本机桌面</strong>
    <span role="status" class:manual>{manual ? "键鼠已开启" : ready ? "仅查看" : phase === "connecting" ? "正在连接…" : "未共享"}</span>
    {#if phase !== "idle"}
      <div class="actions">
        {#if ready}<button onclick={snapshot}>保存截图</button>{/if}
        {#if phase === "vnc"}<button class="primary" onclick={toggle}>{manual ? "仅查看" : "允许键鼠"}</button>{/if}
        <button class="danger" onclick={() => stop()}>{ready ? "断开桌面" : "取消连接"}</button>
      </div>
    {/if}
  </header>
  <div class="stage">
    <div class="display" class:hidden={phase === "idle" || phase === "local"} bind:this={screen}></div>
    <video bind:this={video} class:hidden={phase !== "local"} muted playsinline aria-label="选定窗口预览"></video>
    {#if !ready}
      <div class="empty">
        <svg viewBox="0 0 48 48" fill="none" aria-hidden="true" stroke="currentColor" stroke-width="2">
          <rect x="4" y="6" width="40" height="28" rx="4"/><path d="M16 41h16m-8-7v7M14 16h8m-8 5h16"/>
        </svg>
        <h2>{phase === "connecting" ? "正在打开桌面" : "选择要查看的画面"}</h2>
        {#if phase === "idle"}
          <p>{vnc ? "可连接本机 5900 端口的 VNC 桌面。连接后默认仅查看，开启键鼠后才能操作。" : "从浏览器选择窗口或屏幕。预览仅在当前页面显示，AI 无法查看。"}</p>
          <div class="actions">
            {#if vnc}<button class="primary" onclick={connect}>连接本机桌面</button>{/if}
            {#if capture}<button class:primary={!vnc} onclick={preview}>选择窗口预览</button>{/if}
          </div>
          {#if !capture && !vnc}<p>当前浏览器不支持屏幕共享，请使用支持窗口捕获的桌面浏览器。</p>{/if}
          {#if !vnc}<p>需要键鼠控制时，请先准备仅本机可用的 VNC 服务，再以 <code>lingkongd --vnc</code> 启动。</p>{/if}
        {/if}
        {#if warning}<p role="alert">{warning}</p>{/if}
      </div>
    {/if}
  </div>
  <footer>{manual ? "Shift + Esc 释放键鼠。窗口失焦后自动回到仅查看。" : "画面不会提供给 AI。切到后台或离开此页会停止共享。"}</footer>
</section>
<dialog bind:this={dialog} aria-labelledby="vnc-title" oncancel={() => stop()}>
  <form onsubmit={login} autocomplete="off">
    <h2 id="vnc-title">登录本机 VNC 桌面</h2>
    <label hidden={!needUser}>用户名<input bind:this={username} autocomplete="off" required={needUser}/></label>
    <label>VNC 密码<input type="password" required autocomplete="off" bind:this={password}/></label>
    <div class="actions"><button type="button" onclick={() => stop()}>取消</button><button class="primary" type="submit">连接</button></div>
  </form>
</dialog>
<style>
  section { flex:1; min-height:0; display:flex; flex-direction:column; gap:12px; padding:clamp(12px,2vw,24px); }
  header,.actions { display:flex; flex-wrap:wrap; gap:10px; align-items:center; }
  header .actions { margin-left:auto; }
  strong,h2 { font-size:16px; font-weight:630; }
  p,footer,span,label { font-size:13px; color:var(--text-muted); line-height:1.7; }
  span { color:var(--theme-info); }
  .stage { position:relative; flex:1; min-height:0; overflow:hidden; border:1px solid var(--theme-line); background:var(--surface-subtle); border-radius:12px; }
  .display,video,.empty { position:absolute; inset:0; width:100%; height:100%; object-fit:contain; }
  .hidden { display:none; }
  .display:focus-within { outline:2px solid var(--theme-info); outline-offset:-3px; }
  .empty { overflow:auto; display:flex; flex-direction:column; align-items:center; gap:14px; padding:20px; text-align:center; }
  .empty::before,.empty::after { content:""; margin-block:auto; }
  .empty .actions { justify-content:center; }
  p { max-width:410px; overflow-wrap:anywhere; }
  svg { width:46px; color:var(--theme-primary); flex:none; }
  button,input { border-radius:8px; border:1px solid var(--theme-border); background:var(--surface-elevated); font-size:13px; padding:9px 14px; }
  button { cursor:pointer; font-weight:600; }
  button:hover { background:var(--surface-hover); }
  .primary { color:var(--theme-inverse); background:var(--theme-primary); border-color:transparent; }
  .primary:hover { background:color-mix(in srgb,var(--theme-primary),white 15%); }
  .danger,[role=alert] { color:var(--theme-danger); }
  code,.manual { color:var(--theme-primary); }
  dialog { margin:auto; width:min(372px,100vw - 28px); border-radius:12px; padding:24px; color:var(--text-main); background:var(--surface-card); border:1px solid var(--theme-border); }
  dialog::backdrop { background:rgb(5 10 18 / 68%); }
  form { display:grid; gap:16px; }
  form .actions { justify-content:flex-end; }
  input { display:block; font-size:16px; width:100%; }
  @media(max-width:620px) {
    header .actions { width:100%; gap:6px; }
    header button { flex:1; padding:10px 4px; }
    footer { font-size:12px; }
  }
</style>
