<script lang="ts">
  import { onMount } from "svelte";
  import { api } from "../api";
  import type { DeviceRoster, RemoteHostInfo } from "../types";

  let {
    onPatchConfig, current, locked, onPreview, onRemove,
  }: {
    current: string;
    locked: boolean;
    onPreview: (device: string, follow: boolean) => void;
    onRemove: (device: string) => void;
    onPatchConfig: (patch: Record<string, unknown>) => Promise<void> | void;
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
  let showAdvanced = $state(false);
  let pairInput = $state("");
  let relayDraft = $state<string | null>(null);

  async function refreshAll() {
    try {
      const [infoRes, devRes] = await Promise.all([api.remoteInfo(), api.listDevices()]);
      if (infoRes.ok) hostInfo = infoRes;
      if (devRes.ok && devRes.roster) roster = devRes.roster;
    } catch {
      // ignore transient
    }
  }

  async function refreshPin() {
    const res = await api.refreshTempPin();
    if (res.ok) {
      hostInfo = res;
      statusMsg = "已生成新的 6 位临时验证码，旧验证码立即失效";
      setTimeout(() => (statusMsg = null), 2400);
    }
  }

  async function copyCodeAndPin() {
    const txt = `灵控识别码：${hostInfo.device_id}\n6位临时验证码：${hostInfo.temp_pin}`;
    await navigator.clipboard.writeText(txt);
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
    statusMsg = "配对成功，已切换 AI 目标并申请观屏。";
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
      onRemove(deviceId);
    }
  }

  async function pingDevice(deviceId: string) {
    pingMap[deviceId] = "测速中…";
    const res = await api.manageDevices({ action: "ping", device_id: deviceId });
    if (res.ok) pingMap[deviceId] = `在线 ${res.latency_ms}ms`;
    else if (res.status_code === 503) pingMap[deviceId] = "对方离线 (503)";
    else if (res.status_code === 401) pingMap[deviceId] = "验证码已过期 (401)";
    else pingMap[deviceId] = "不可达";
  }

  async function toggleRelayEnabled(enabled: boolean) {
    await onPatchConfig({ relay_enabled: enabled });
    setTimeout(refreshAll, 600);
  }

  async function toggleRemoteReadOnly(readOnly: boolean) {
    await onPatchConfig({ remote_read_only: readOnly });
    await refreshAll();
  }

  async function saveRelayUrl() {
    if (relayDraft === null) return;
    const draft = relayDraft;
    await onPatchConfig({ relay_url: draft.trim() });
    await refreshAll();
    if (relayDraft === draft) relayDraft = null;
  }

  onMount(() => {
    refreshAll();
    const t = setInterval(refreshAll, 3500);
    return () => clearInterval(t);
  });
</script>

<!-- Section 1: This Device Identity Card (ToDesk/RustDesk style) -->
<div class="p-4 rounded-lg bg-[#1B2230] border border-white/10 space-y-3">
  <div class="flex items-center justify-between">
    <span class="font-semibold text-white">本机远控凭据</span>
    {#if hostInfo.relay_enabled && hostInfo.relay_connected}
      <span class="px-2 py-0.5 rounded bg-emerald-500/20 text-emerald-300 text-[10px] font-medium">
        云中继已在线
      </span>
    {:else if hostInfo.relay_enabled}
      <span class="px-2 py-0.5 rounded bg-amber-500/20 text-amber-300 text-[10px]">
        正在连接中继…
      </span>
    {:else}
      <span class="px-2 py-0.5 rounded bg-white/6 text-[#94A3B8] text-[10px]">中继未开启</span>
    {/if}
  </div>

  <div class="grid grid-cols-2 gap-2.5">
    <div class="p-2.5 rounded bg-[#10141D] border border-white/8">
      <div class="text-[10px] text-[#8C97A8]">本机设备识别码</div>
      <div class="text-lg font-mono font-bold text-white tracking-wider mt-0.5 select-all">
        {hostInfo.device_id}
      </div>
    </div>
    <div class="p-2.5 rounded bg-[#10141D] border border-[#FF6A1A]/35">
      <div class="flex items-center justify-between text-[10px] text-[#8C97A8]">
        <span>6 位临时验证码</span>
        <button onclick={refreshPin} class="text-[#FF9852] hover:text-white cursor-pointer">
          刷新
        </button>
      </div>
      <div class="text-lg font-mono font-bold text-[#FF8C42] tracking-widest mt-0.5 select-all">
        {hostInfo.temp_pin}
      </div>
    </div>
  </div>

  <div class="flex items-center gap-2">
    <button
      onclick={copyCodeAndPin}
      class="flex-1 py-1.5 rounded-md bg-[#FF6A1A] hover:bg-[#FF7D33] text-white font-medium motion-safe:transition cursor-pointer"
    >
      {copyCodeDone ? "已复制识别码与 6 位验证码" : "一键复制识别码 + 验证码"}
    </button>
    <label class="flex items-center gap-1.5 px-2.5 py-1.5 rounded bg-[#10141D] border border-white/8 text-[11px] text-[#CBD5E1] cursor-pointer shrink-0">
      <input
        type="checkbox"
        checked={hostInfo.remote_read_only}
        onchange={(e) => toggleRemoteReadOnly((e.target as HTMLInputElement).checked)}
        class="accent-[#FF6A1A]"
      />
      仅观屏
    </label>
  </div>
</div>

<!-- Section 2: Connect Remote Device by Code + 6-Digit PIN -->
<div class="p-3.5 rounded-lg bg-[#1B2230] border border-white/8 space-y-2.5">
  <div class="font-medium text-white">远控其他设备（输入识别码 + 6 位验证码）</div>

  <div class="grid grid-cols-2 gap-2">
    <input
      type="text"
      bind:value={remoteCodeInput}
      placeholder="对方识别码（6 位数字）"
      class="min-w-0 px-2.5 py-1.5 rounded bg-[#0E121B] border border-white/12 text-white placeholder:text-slate-500 text-xs font-mono focus:outline-none focus:border-[#FF6A1A]"
    />
    <input
      type="password" autocomplete="off"
      bind:value={remotePinInput}
      maxlength="38"
      placeholder="6 位数字验证码"
      onkeydown={(e) => e.key === "Enter" && connectByCodeAndPin()}
      class="min-w-0 px-2.5 py-1.5 rounded bg-[#0E121B] border border-white/12 text-[#FF9852] placeholder:text-slate-500 text-xs font-mono focus:outline-none focus:border-[#FF6A1A]"
    />
  </div>

  <div class="flex gap-2">
    <input
      type="text"
      bind:value={remoteNameInput}
      placeholder="可选：备注别名（如 公司电脑）"
      onkeydown={(e) => e.key === "Enter" && connectByCodeAndPin()}
      class="min-w-0 flex-1 px-2.5 py-1.5 rounded bg-[#0E121B] border border-white/10 text-white placeholder:text-slate-500 text-xs"
    />
    <button
      disabled={locked} onclick={connectByCodeAndPin}
      class="px-4 py-1.5 rounded bg-[#FF6A1A] hover:bg-[#FF7D33] text-white font-medium cursor-pointer shrink-0"
    >
      立即连接
    </button>
  </div>

  {#if statusMsg}
    <div class="text-[11px] text-[#67E8F9]">{statusMsg}</div>
  {/if}
</div>

<!-- Section 3: Device Roster -->
<div class="p-3.5 rounded-lg bg-[#1B2230] border border-white/8 space-y-2">
  <div class="flex items-center justify-between">
    <span class="font-medium text-white">已配对设备</span>
    <button
      aria-expanded={showAdvanced}
      onclick={() => (showAdvanced = !showAdvanced)}
      class="text-[11px] text-[#8C97A8] hover:text-white cursor-pointer"
    >
      {showAdvanced ? "收起高级设置" : "高级/中继设置"}
    </button>
  </div>

  <p class="text-[11px] leading-relaxed text-slate-400">
    {locked ? "接管期间已锁定当前设备。" : "观屏会固定画面。切换控制会同时更改 AI 和 CLI 的默认设备。"}
  </p>
  <div class="space-y-1.5">
    <div class="flex items-center justify-between gap-2 p-2 rounded bg-[#11151E] border {roster.active_device_id === 'local' ? 'border-[#FF6A1A]/55' : 'border-white/6'}">
      <div>
        <div class="text-white/95 font-medium">本机 ({hostInfo.device_name})</div>
        <div class="text-[10px] text-[#64748B]">127.0.0.1:{hostInfo.port} · 默认本地执行</div>
      </div>
      {#if roster.active_device_id === "local"}
        <span class="px-2 py-0.5 rounded bg-[#FF6A1A]/20 text-[#FF9852] text-[10px] font-medium">当前目标</span>
      {:else}
        <button disabled={locked} onclick={() => useDevice("local")} class="px-2.5 py-1 rounded bg-white/8 hover:bg-white/16 text-white text-[10px] cursor-pointer">
          切回本机
        </button>
      {/if}
    </div>

    {#each roster.devices as dev}
      <div class="p-2 rounded bg-[#11151E] border {roster.active_device_id === dev.id ? 'border-[#FF6A1A]/55' : 'border-white/6'} space-y-1">
        <div class="flex items-center justify-between gap-2">
          <div class="min-w-0">
            <div class="text-white/95 font-medium truncate">{dev.name}</div>
            <div class="text-[10px] text-[#64748B] truncate font-mono">{dev.id}</div>
          </div>
          <div class="flex items-center gap-1.5 shrink-0">
            <button disabled={locked} onclick={() => onPreview(dev.id, false)}
              class="rounded bg-[#245461] text-cyan-100 text-[11px] px-2 py-1 hover:bg-[#306C79]">
              {current === dev.id ? "查看" : "观屏"}
            </button>
            <button onclick={() => pingDevice(dev.id)} class="px-2 py-0.5 rounded bg-white/6 hover:bg-white/14 text-[#67E8F9] text-[10px] cursor-pointer">
              测速
            </button>
            {#if roster.active_device_id === dev.id}
              <span class="px-2 py-0.5 rounded bg-[#FF6A1A]/20 text-[#FF9852] text-[10px] font-medium">当前目标</span>
            {:else}
              <button disabled={locked} onclick={() => useDevice(dev.id)} class="px-2 py-0.5 rounded bg-[#FF6A1A]/20 hover:bg-[#FF6A1A]/35 text-[#FF9852] text-[10px] cursor-pointer">
                切换控制
              </button>
            {/if}
            <button disabled={locked} aria-label={"移除 " + dev.name} onclick={() => removeDevice(dev.id)} class="px-1 text-slate-400 hover:text-red-400 cursor-pointer">×</button>
          </div>
        </div>
        {#if pingMap[dev.id]}
          <div class="text-[10px] text-[#94A3B8]">连通状态：{pingMap[dev.id]}</div>
        {/if}
      </div>
    {/each}
  </div>

  {#if showAdvanced}
    <div class="pt-2 border-t border-white/8 space-y-2 text-[11px]">
      <label class="flex items-center justify-between cursor-pointer">
        <span class="text-[#CBD5E1]">允许受信任局域网内的设备申请共享</span>
        <input type="checkbox" checked={hostInfo.remote_access_enabled} class="accent-[#FF6A1A]"
          onchange={async (e) => {
            await onPatchConfig({ remote_access_enabled: e.currentTarget.checked });
            await refreshAll();
          }} />
      </label>
      {#if hostInfo.remote_access_enabled}
        <button class="px-2.5 py-1.5 rounded bg-white/10 text-white hover:bg-white/15"
          onclick={async () => {
            await navigator.clipboard.writeText(hostInfo.pair_string);
            statusMsg = "已复制含长期凭据的配对串，请仅私下发给可信设备。";
          }}>复制本机局域网配对串（含密钥）</button>
        <p class="text-amber-200">局域网直连使用 HTTP，请只在可信隔离网络中使用。</p>
      {/if}
      <label class="flex items-center gap-2">
        <span class="text-[#8C97A8] shrink-0">中继地址</span>
        <input
          type="url"
          placeholder="填写可信中继地址"
          value={relayDraft ?? hostInfo.relay_url}
          oninput={(e) => (relayDraft = e.currentTarget.value)}
          onblur={saveRelayUrl}
          onkeydown={(e) => e.key === "Enter" && e.currentTarget.blur()}
          class="min-w-0 flex-1 px-2 py-1 rounded bg-[#0E121B] border border-white/10 text-[#CBD5E1] font-mono tabular-nums focus-visible:outline-2 focus-visible:outline-orange-400"
        />
      </label>
      <label class="flex items-center justify-between cursor-pointer">
        <span class="text-[#CBD5E1]">启动时连接中继</span>
        <input
          type="checkbox"
          disabled={!(relayDraft ?? hostInfo.relay_url).trim()}
          checked={hostInfo.relay_enabled}
          onchange={(e) => toggleRelayEnabled((e.target as HTMLInputElement).checked)}
          class="accent-[#FF6A1A]"
        />
      </label>
      <div class="flex gap-1.5">
        <input
          type="password" autocomplete="off"
          bind:value={pairInput}
          placeholder="或粘贴完整配对串 lingkong://..."
          class="min-w-0 flex-1 px-2 py-1 rounded bg-[#0E121B] border border-white/10 text-white"
        />
        <button disabled={locked} onclick={importByPairString} class="px-2.5 py-1 rounded bg-white/10 text-white cursor-pointer">
          导入
        </button>
      </div>
    </div>
  {/if}
</div>
