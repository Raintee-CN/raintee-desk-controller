<script lang="ts">
  import { onMount, tick } from "svelte";
  import DeskIcon from "./DeskIcon.svelte";
  import RelaySetup from "./RelaySetup.svelte";
  import { api } from "../api";
  import type { DeviceRoster, RemoteHostInfo } from "../types";

  let {
    onPatchConfig, onSettings, current, locked, sessionActive, onPreview, onRemove,
  }: {
    onSettings: () => void;
    current: string;
    locked: boolean;
    sessionActive: boolean;
    onPreview: (device: string, follow: boolean) => void;
    onRemove: (device: string) => void;
    onPatchConfig: (patch: Record<string, unknown>) => Promise<boolean>;
  } = $props();

  let hostInfo = $state<RemoteHostInfo>({
    remote_access_enabled: false,
    remote_read_only: false,
    device_name: "本机",
    device_id: "LK-000-000",
    temp_pin: "------",
    lan_ip: "127.0.0.1",
    port: 19828,
    endpoint: "http://127.0.0.1:19828",
    remote_token: "",
    pair_string: "",
    relay_enabled: false,
    relay_url: "",
    relay_setup_pending: false,
    relay_connected: false,
    relay_endpoint: "",
    relay_pair_string: "",
  });

  let roster = $state<DeviceRoster>({
    active_device_id: "local",
    devices: [],
  });

  let remoteCodeInput = $state("");
  let remotePinInput = $state("");
  let remoteNameInput = $state("");
  let statusMsg = $state<string | null>(null);
  let copyCodeDone = $state(false);
  let pingMap = $state<Record<string, string>>({});
  let codeField: HTMLInputElement;
  let more = $state("");
  let connecting = $state(false);
  export function focusCode() { codeField.focus(); }
  async function connect(event: SubmitEvent, pair = false) {
    event.preventDefault();
    if (locked || connecting) return;
    connecting = true;
    try {
      if (pair) await importByPairString();
      else await connectByCodeAndPin();
    } catch { statusMsg = "连接失败，请检查本机服务。"; }
    finally { connecting = false; }
  }
  let pairInput = $state("");

  let loaded = $state(false);
  let pinBusy = $state(false);
  let trustInput = $state("");
  let trustMessage = $state("");
  let savingTrust = $state(false);
  async function copyControllerCode() {
    if (!hostInfo.controller_code) return;
    try {
      await navigator.clipboard.writeText(hostInfo.controller_code);
      trustMessage = "已复制，请在被控端粘贴。";
    } catch { trustMessage = "复制失败，请检查剪贴板权限。"; }
  }
  async function setTrust(code: string) {
    if (savingTrust || !loaded) return;
    if (code && (!/^LK-[0-9]{3}-[0-9]{3}\.[A-Za-z0-9_-]{43}$/.test(code) ||
        code.split(".")[0] === hostInfo.device_id)) {
      trustMessage = "请粘贴另一台主控机的完整信任码。";
      return;
    }
    savingTrust = true;
    try {
      if (!await onPatchConfig({trusted_controller: code})) {
        trustMessage = "未保存，请检查主控信任码。";
        return;
      }
      trustInput = "";
      await refreshHost();
      trustMessage = code ? "已保存，配对后可直接连接。" : "已撤销，下次连接需确认。";
    } finally { savingTrust = false; }
  }
  let setup = $state<"first" | "manual" | null>(null);
  let prompted = false;
  let setupButton = $state<HTMLButtonElement>();
  let advancedButton: HTMLButtonElement;
  const emptyRelay = $derived(loaded && !hostInfo.relay_enabled && !hostInfo.relay_url.trim());
  const setupBusy = $derived(locked || sessionActive);

  function promptIfNeeded() {
    if (prompted || setup || !emptyRelay || !hostInfo.relay_setup_pending || setupBusy ||
        document.hidden || !document.hasFocus() || document.querySelector("dialog[open]")) return;
    prompted = true;
    setup = "first";
  }

  async function finishSetup(advanced: boolean) {
    setup = null;
    prompted = true;
    if (advanced) return onSettings();
    void refreshAll();
    await tick();
    (setupButton ?? advancedButton)?.focus({ preventScroll: true });
  }

  let infoRequest = 0;
  async function refreshHost() {
    const id = ++infoRequest;
    try {
      const info = await api.remoteInfo();
      if (id !== infoRequest || !info.ok) return;
      hostInfo = info;
      loaded = true;
      promptIfNeeded();
    } catch {
      // A failed request is never evidence of a fresh installation.
    }
  }

  async function refreshAll() {
    const host = refreshHost();
    try {
      const devRes = await api.listDevices();
      if (devRes.ok && devRes.roster) roster = devRes.roster;
    } catch {
      // Retry the roster independently of the local configuration.
    }
    await host;
  }

  async function refreshPin() {
    if (pinBusy) return;
    pinBusy = true;
    try {
      const res = await api.refreshTempPin();
      if (!res.ok) throw new Error();
      infoRequest++;
      hostInfo = res;
      copyCodeDone = false;
      statusMsg = "已生成新的临时验证码，旧验证码立即失效。";
      setTimeout(() => statusMsg = null, 2400);
    } catch { statusMsg = "刷新失败，请检查本机服务。"; }
    finally { pinBusy = false; }
  }

  async function copyCodeAndPin() {
    const txt = `灵控识别码：${hostInfo.device_id}\n6位临时验证码：${hostInfo.temp_pin}`;
    try { await navigator.clipboard.writeText(txt); }
    catch { statusMsg = "复制失败，请手动选择识别码和验证码。"; return; }
    copyCodeDone = true;
    setTimeout(() => (copyCodeDone = false), 1800);
  }

  async function connectByCodeAndPin() {
    if (locked) return;
    const code = remoteCodeInput.trim();
    const pin = remotePinInput.trim();
    if (!code || !pin) {
      statusMsg = "请同时填写对方的识别码与 6 位数字验证码";
      return;
    }
    statusMsg = "正在连接远程设备…";
    const addRes = await api.manageDevices({
      action: "connect",
      device_code: code,
      pin,
      name: remoteNameInput.trim() || undefined,
    });
    if (!addRes.ok) {
      statusMsg = `连接失败：${addRes.error}`;
      return;
    }
    if (addRes.roster) roster = addRes.roster;
    const newId = addRes.device_id as string;
    statusMsg = "配对成功，已切换 AI 目标，正在连接画面。";
    remoteCodeInput = remotePinInput = remoteNameInput = "";
    onPreview(newId, true);
    setTimeout(() => (statusMsg = null), 3500);
  }

  async function importByPairString() {
    const raw = pairInput.trim();
    if (!raw) return;
    const res = await api.manageDevices({ action: "connect", pair_string: raw });
    if (res.ok && res.roster) {
      roster = res.roster;
      pairInput = "";
      onPreview(res.device_id, true);
      statusMsg = "已通过配对串导入并切换设备！";
    } else {
      statusMsg = `导入失败：${res.error || "格式错误"}`;
    }
    setTimeout(() => (statusMsg = null), 2600);
  }

  async function useDevice(deviceId: string) {
    const res = await api.manageDevices({ action: "use", device_id: deviceId });
    if (res.ok && res.roster) {
      roster = res.roster;
      onPreview(deviceId, true);
    }
  }

  async function removeDevice(deviceId: string) {
    const res = await api.manageDevices({ action: "remove", device_id: deviceId });
    if (res.ok && res.roster) {
      roster = res.roster;
      more = "";
      onRemove(deviceId);
    }
  }

  async function pingDevice(deviceId: string) {
    pingMap[deviceId] = "测速中…";
    const res = await api.manageDevices({ action: "ping", device_id: deviceId }).catch(() => ({ ok: false }));
    if (res.ok) pingMap[deviceId] = `在线 ${res.latency_ms}ms`;
    else if (res.status_code === 503) pingMap[deviceId] = "对方离线 (503)";
    else if (res.status_code === 401) pingMap[deviceId] = "验证码已过期 (401)";
    else pingMap[deviceId] = "不可达";
  }

  async function toggleRemoteReadOnly(input: HTMLInputElement) {
    if (!await onPatchConfig({ remote_read_only: input.checked })) input.checked = hostInfo.remote_read_only;
    await refreshHost();
  }

  onMount(() => {
    refreshAll();
    const t = setInterval(() => { if (!document.hidden) void refreshAll(); }, 3500);
    window.addEventListener("focus", promptIfNeeded);
    return () => {
      clearInterval(t);
      window.removeEventListener("focus", promptIfNeeded);
    };
  });
</script>

<section class="card stack">
  <header class="line between">
    <h2 class="title">本机设备</h2>
    {#if hostInfo.relay_enabled && hostInfo.relay_connected}
      <span class="pill good">中继在线</span>
    {:else if hostInfo.relay_enabled}
      <span class="pill warn">正在连接中继</span>
    {:else}
      <span class="pill">{loaded ? "中继未开启" : "正在读取"}</span>
    {/if}
  </header>
  <div class="credentials inset">
    <div><span class="soft">识别码</span><strong>{hostInfo.device_id}</strong></div>
    <div>
      <div class="line between"><span class="soft">临时验证码</span>
        <button class="refresh" aria-label="刷新验证码" title="刷新验证码" disabled={!loaded || pinBusy} onclick={refreshPin}>
          <DeskIcon name="refresh" size={14}/></button>
      </div>
      <strong class="pin">{hostInfo.temp_pin}</strong>
    </div>
  </div>
  <div class="line between">
    <button class="btn" disabled={!loaded || pinBusy} onclick={copyCodeAndPin}><DeskIcon name="copy" size={14} />
      {copyCodeDone ? "已复制" : "复制识别码和验证码"}</button>
    <label class="choice"><input type="checkbox" disabled={!loaded} checked={hostInfo.remote_read_only}
      onchange={(e) => toggleRemoteReadOnly(e.currentTarget)} />仅观屏</label>
  </div>
  <details class="trust divider">
    <summary>免确认连接 <span class="soft">{hostInfo.trusted_controller_id || "未设置"}</span></summary>
    <div class="stack trust-settings">
      {#if hostInfo.trusted_controller_id}
        <p class="note">此主控配对后可直接观屏{hostInfo.remote_read_only ? "，无法操作键鼠" : "、使用 AI 和接管键鼠"}。撤销会结束当前共享。</p>
        <button class="btn compact danger" disabled={savingTrust} onclick={() => setTrust("")}>撤销免确认</button>
      {:else}
        <p class="note">在主控机复制信任码，在被控机粘贴。仅信任自己的主控，配对后它可直接观屏和操作键鼠。「仅观屏」仍有效。</p>
        <form class="line" onsubmit={(e) => { e.preventDefault(); if (trustInput.trim()) void setTrust(trustInput.trim()); }}>
          <input class="field mono" bind:value={trustInput} placeholder="粘贴主控信任码"
            aria-label="主控信任码" autocomplete="off" spellcheck="false" required />
          <button class="btn" disabled={!loaded || savingTrust || !trustInput.trim()}>信任主控</button>
        </form>
      {/if}
      <button class="btn compact" disabled={!hostInfo.controller_code} onclick={copyControllerCode}>复制本机信任码</button>
      {#if trustMessage}<p class="note" role="status">{trustMessage}</p>{/if}
    </div>
  </details>
  <div class="line between divider">
    {#if emptyRelay}
      <button class="btn compact" bind:this={setupButton} disabled={setupBusy} onclick={() => setup = "manual"}>配置中继</button>
    {:else}
      <span class="soft clip">{hostInfo.device_name}</span>
    {/if}
    <button bind:this={advancedButton} class="btn flat compact" disabled={locked} onclick={onSettings}>
      <DeskIcon name="settings" size={14} />连接设置</button>
  </div>
</section>

<section class="card stack">
  <h2 class="title">连接其他设备</h2>
  <form class="stack" onsubmit={(e) => connect(e)}>
    <input bind:this={codeField} class="field mono" type="text" bind:value={remoteCodeInput}
      autocomplete="off" required aria-label="对方识别码" placeholder="对方识别码" />
    <input class="field mono" type="password" autocomplete="off" maxlength="38" required
      bind:value={remotePinInput} aria-label="临时验证码" placeholder="6 位临时验证码" />
    <div class="line">
      <input type="text" class="field" bind:value={remoteNameInput} aria-label="设备备注" placeholder="设备备注（选填）" />
      <button class="btn primary" disabled={locked || connecting}>{connecting ? "连接中…" : "立即连接"}</button>
    </div>
  </form>
  <details>
    <summary class="soft">使用局域网配对串</summary>
    <form class="line pair" onsubmit={(e) => connect(e,true)}>
      <input class="field" type="password" autocomplete="off" required bind:value={pairInput}
        aria-label="局域网配对串" placeholder="粘贴配对串" />
      <button class="btn" disabled={locked || connecting}>导入连接</button>
    </form>
  </details>
  {#if statusMsg}<p class="notice-text" role="status">{statusMsg}</p>{/if}
</section>

<section class="card stack">
  <header class="line between">
    <h2 class="title">已配对设备</h2><span class="soft">{roster.devices.length} 台</span>
  </header>
  <div class="line between">
    <span class="clip">本机 · {hostInfo.device_name}</span>
    {#if roster.active_device_id === "local"}
      <span class="pill accent">当前目标</span>
    {:else}
      <button class="btn compact" disabled={locked} onclick={() => useDevice("local")}>切回本机</button>
    {/if}
  </div>
  {#each roster.devices as dev (dev.id)}
    <div class="device divider">
      <div class="line between">
        <div class="name">
          <div class="clip" title={dev.name}>{dev.name}</div>
          <div class="clip soft">{dev.id}</div>
        </div>
        <div class="line">
          <button class="btn compact" disabled={locked} onclick={() => onPreview(dev.id, false)}>
            {current === dev.id ? "查看" : "观屏"}</button>
          <button class="btn compact flat" aria-expanded={more === dev.id} aria-label={"更多操作 " + dev.name}
            onclick={() => more = more === dev.id ? "" : dev.id}><DeskIcon name="more"/></button>
        </div>
      </div>
      {#if roster.active_device_id === dev.id}
        <span class="pill accent">当前目标</span>
      {:else}
        <button class="btn compact flat" disabled={locked} onclick={() => useDevice(dev.id)}>设为 AI 目标</button>
      {/if}
      {#if more === dev.id}
        <div class="line wrap">
          <button class="btn compact" onclick={() => pingDevice(dev.id)}>测速</button>
          <button class="btn compact danger" disabled={locked} onclick={() => removeDevice(dev.id)}>移除设备</button>
          <span role="status" class="soft">{pingMap[dev.id] || ""}</span>
        </div>
      {/if}
    </div>
  {/each}
  <p class="note">{locked ? "接管期间已锁定当前设备。" : roster.devices.length ?
    "观屏只固定画面。设置目标会同时切换 AI 和 CLI 的默认设备。" : "配对成功后，可以在这里观屏或切换 AI 目标。"}</p>
</section>
{#if setup}
  <RelaySetup firstRun={setup === "first"} online={hostInfo.relay_enabled && hostInfo.relay_connected}
    refresh={refreshHost} finish={finishSetup} />
{/if}

<style>
  section + section { margin-top: 12px; }
  @media (max-height: 700px) and (min-width: 721px) {
    section + section { margin-top: 8px; }
    section.card.stack { padding: 10px 12px; gap: 7px; }
    .card .divider { padding-top: 6px; }
    .card .inset { padding: 8px 10px; }
    .card form.stack { gap: 6px; }
  }
  section.card { padding: 14px; gap: 11px; }
  .trust summary { cursor: pointer; color: var(--text-main); }
  .trust summary span { margin-inline-start: 6px; font-variant-numeric: tabular-nums; }
  .trust summary:focus-visible { outline: 2px solid var(--theme-info); outline-offset: 2px; }
  .trust-settings { padding-top: 8px; gap: 8px; min-width: 0; }
  .trust-settings input { flex: 1; min-width: 0; }
  .credentials { display: grid; grid-template-columns: 1.15fr 1fr; gap: 10px; }
  .credentials > div + div { padding-left: 12px; border-left: 1px solid var(--theme-line); }
  strong { display: block; margin-top: 3px; font: 600 17px/1.5 var(--mono-font); letter-spacing: .02em; user-select: all; }
  .pin { color: var(--theme-primary); letter-spacing: .12em; }
  .refresh { color: var(--text-muted); padding: 2px 4px; border-radius: 5px; }
  .refresh:hover { color: var(--theme-primary); }
  form.stack { gap: 9px; }
  .pair { padding-top: 10px; }
  .name { min-width: 0; }
  .device { display: grid; gap: 7px; justify-items: start; }
  .device > .line { width: 100%; }
  .choice { font-size: 12px; gap: 6px; }
</style>
