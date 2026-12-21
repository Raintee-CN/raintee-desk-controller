<script lang="ts">
  import { onMount, tick } from "svelte";
  import { invoke } from "@tauri-apps/api/core";

  let { firstRun, online, refresh, finish }: {
    firstRun: boolean;
    online: boolean;
    refresh: () => Promise<void>;
    finish: (advanced: boolean) => void;
  } = $props();

  let dialog: HTMLDialogElement;
  let address = $state<HTMLInputElement>();
  let done = $state<HTMLButtonElement>();
  let url = $state("");
  let allowHttp = $state(false);
  let pending = $state<"skip" | "connect" | null>(null);
  let saved = $state(false);
  let timedOut = $state(false);
  let error = $state("");
  let skipFailed = $state(false);
  const cleartext = $derived(/^http:\/\//i.test(url.trim()));
  const canConnect = $derived(!pending && !!url.trim() && (!cleartext || allowHttp));
  const title = $derived(!saved ? "设置桌面中继" : online ? "本机已上线"
    : timedOut ? "设置已保存，尚未上线" : "正在连接中继");

  onMount(() => {
    dialog.showModal();
    address?.focus();
    return () => dialog.close();
  });

  $effect(() => {
    if (!saved || online) return;
    const check = setTimeout(refresh, 800);
    const timeout = setTimeout(() => timedOut = true, 10000);
    return () => { clearTimeout(check); clearTimeout(timeout); };
  });

  function close(advanced = false) {
    dialog.close();
    finish(advanced);
  }

  async function dismiss() {
    if (pending) return;
    if (saved || !firstRun || skipFailed) return close();
    pending = "skip";
    try {
      await invoke("relay_setup", { request: { action: "skip" } });
      close();
    } catch (e) {
      skipFailed = true;
      error = typeof e === "string" ? e : "暂时无法保存选择，下次启动将再次提示。";
    } finally {
      pending = null;
    }
  }

  async function connect(event: SubmitEvent) {
    event.preventDefault();
    if (!event.isTrusted || !canConnect || saved) return;
    error = "";
    pending = "connect";
    try {
      await invoke("relay_setup", {
        request: { action: "connect", url: url.trim(), allowHttp: cleartext && allowHttp },
      });
      saved = true;
      void refresh();
      await tick();
      done?.focus();
    } catch (e) {
      error = typeof e === "string" ? e : "验证失败，请检查本机服务后重试。";
    } finally {
      pending = null;
      await tick();
      if (!saved) address?.focus();
    }
  }
</script>

<dialog bind:this={dialog} aria-labelledby="relay-title" aria-describedby="relay-description"
  oncancel={(event) => { event.preventDefault(); void dismiss(); }}>
  <header>
    <span class="symbol" class:online={saved && online} aria-hidden="true">
      <svg width="23" height="23" viewBox="0 0 24 24" fill="none" stroke="currentColor"
        stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">
        {#if saved && online}
          <circle cx="12" cy="12" r="9"/><path d="m8 12 3 3 5-6"/>
        {:else}
          <rect x="9" y="3" width="6" height="5" rx="1.3"/>
          <path d="M12 8v4m-7 4v-4h14v4"/>
          <rect x="2" y="16" width="6" height="5" rx="1.3"/>
          <rect x="16" y="16" width="6" height="5" rx="1.3"/>
        {/if}
      </svg>
    </span>
    <div>
      <h2 id="relay-title" aria-live="polite">{title}</h2>
      <p id="relay-description">{saved ? "已开启「启动时连接中继」。" : "跨网络远控时，两台设备需要使用同一个中继地址。"}</p>
    </div>
  </header>

  {#if !saved}
    <form onsubmit={connect} novalidate>
      <section>
        <label class="caption" for="relay-base">中继地址</label>
        <input id="relay-base" bind:this={address} bind:value={url} type="url" maxlength="2048"
          placeholder="https://relay.example.com" autocomplete="off" spellcheck="false"
          disabled={!!pending} aria-describedby="relay-help" aria-invalid={!!error}
          oninput={() => { allowHttp = false; error = ""; }} />
        <p id="relay-help">在另一台灵控的「系统设置 → 中继与连接」中查看地址。</p>
        <div class="notice">
          <p>验证通过后，本机会在每次启动时向中继注册设备名称和识别码。中继可以读取转发内容，请只使用可信服务。</p>
          {#if cleartext}
            <label class="consent">
              <input type="checkbox" bind:checked={allowHttp} disabled={!!pending} />
              我了解 HTTP 会明文传输数据，仍要使用此地址
            </label>
          {/if}
        </div>
        {#if error}<p class="error" role="alert">{error}</p>{/if}
      </section>
      <footer>
        <button type="button" disabled={!!pending} onclick={dismiss}>
          {pending === "skip" ? "正在保存…" : skipFailed ? "本次关闭" : firstRun ? "暂不设置" : "取消"}
        </button>
        <button class="primary" type="submit" disabled={!canConnect}>
          {pending === "connect" ? "正在验证…" : "验证并连接"}
        </button>
      </footer>
    </form>
  {:else}
    <section role="status">
      {#if online}
        <p>现在可以在另一台使用相同中继的设备上，输入本机识别码和临时验证码来申请连接。</p>
      {:else if timedOut}
        <p>中继服务可访问，但尚未建立 WebSocket 连接。灵控会自动重试，请检查网络和中继的 WebSocket 转发设置。</p>
      {:else}
        <p>中继验证通过，正在等待本机上线。关闭窗口后可在「桌面远控」查看连接状态。</p>
      {/if}
    </section>
    <footer>
      {#if !online && timedOut}
        <button type="button" onclick={() => close(true)}>查看中继设置</button>
      {/if}
      <button type="button" class="primary" bind:this={done} onclick={() => close()}>
        {online ? "完成" : "关闭"}
      </button>
    </footer>
  {/if}
</dialog>

<style>
  dialog {
    width: min(452px, calc(100vw - 32px));
    max-height: calc(100dvh - 32px);
    margin: auto;
    padding: 0;
    overflow: auto;
    background: var(--surface-card);
    border: 1px solid var(--theme-border);
    border-radius: 14px;
    box-shadow: 0 18px 60px rgb(0 0 0 / 38%);
    color: var(--text-main);
    font-size: 13px;
    line-height: 1.6;
  }
  dialog::backdrop { background: rgb(5 9 16 / 70%); }
  header { display: flex; align-items: flex-start; gap: 12px; padding: 20px 20px 0; }
  header div { min-width: 0; }
  .symbol {
    display: grid; place-items: center; flex: 0 0 40px; height: 40px;
    border-radius: 10px; color: var(--theme-primary);
    background: color-mix(in srgb, currentColor 12%, transparent);
  }
  .online { color: var(--theme-good); }
  h2 { font-weight: 600; font-size: 17px; line-height: 1.4; margin: 0 0 3px; }
  p { color: var(--text-muted); overflow-wrap: anywhere; }
  section { padding: 18px 20px 20px; }
  .caption { display: block; font-weight: 600; }
  input[type="url"] {
    width: 100%; min-width: 0; height: 34px; margin: 6px 0;
    border: 1px solid var(--theme-border); border-radius: 8px;
    background: var(--surface-subtle); font-family: var(--mono-font); padding: 0 10px;
  }
  input::placeholder { color: var(--text-soft); }
  input[aria-invalid="true"] { border-color: var(--theme-danger); }
  #relay-help, header p, .notice { font-size: 12px; }
  .notice { margin-top: 14px; padding: 10px 12px; border-radius: 10px; background: var(--surface-subtle); }
  .consent { display: flex; align-items: flex-start; gap: 8px; margin-top: 8px; cursor: pointer; color: var(--theme-primary); }
  .consent input { margin-top: 3px; flex: none; accent-color: var(--theme-primary); }
  .error { margin-top: 10px; color: var(--theme-danger); }
  footer { display: flex; justify-content: flex-end; flex-wrap: wrap; gap: 8px; padding: 14px 20px; border-top: 1px solid var(--theme-line); }
  button {
    min-height: 32px; padding: 4px 14px; background: var(--surface-elevated);
    border: 1px solid var(--theme-border); border-radius: 8px; font-weight: 500;
  }
  button:enabled { cursor: pointer; }
  button:enabled:hover { background: var(--surface-hover); }
  button.primary { background: var(--theme-primary); border-color: transparent; color: var(--theme-inverse); font-weight: 600; }
  button.primary:enabled:hover { background: color-mix(in srgb, var(--theme-primary) 88%, white); }
  :is(input,button):focus-visible { outline: 2px solid var(--theme-info); outline-offset: 2px; }
  @media (max-width: 400px) {
    header, section, footer { padding-inline: 14px; }
    header { gap: 10px; }
    footer button { flex: 1 1 auto; }
  }
</style>
