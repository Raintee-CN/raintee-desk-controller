<script lang="ts">
  import { onMount, untrack } from "svelte";
  import type { Profile, SshDesk } from "../ssh.svelte";

  let { ssh, kind: action, profile: selected, onClose, ready }: {
    ssh: SshDesk;
    ready: boolean;
    kind: "edit" | "connect" | "delete" | "grant";
    profile: Profile;
    onClose: (id?: string) => void;
  } = $props();
  let dialog: HTMLDialogElement;
  let first = $state<HTMLInputElement>();
  let cancel: HTMLButtonElement;
  let passphrase = $state<HTMLInputElement>();
  let token = $state<HTMLInputElement>();
  // This dialog is mounted once per action. Bind authorization to the target
  // and phase the user actually saw, even while status polling continues.
  const { session, phase, profile, kind } = untrack(() => ({
    session: ssh.snapshot.session, phase: ssh.snapshot.phase, profile: selected, kind: action,
  }));
  const manual = phase === "manual";
  let draft = $state<Profile>({ ...profile });
  let viaRelay = $state(!!profile.relay);
  let relay = $state({ address: profile.relay?.address ?? "", agent: profile.relay?.agent ?? "", caPath: profile.relay?.caPath ?? "" });
  const title = { edit: profile.id ? "编辑 SSH 主机" : "添加 SSH 主机", connect: "确认 SSH 连接",
    delete: "移除 SSH 主机", grant: manual ? "交还 AI" : "授权 AI 只读查询" }[kind];
  const confirm = { edit: "保存主机", connect: "连接", delete: "确认移除", grant: manual ? "结束人工终端并交还" : "允许只读查询" }[kind];
  let problem = $state("");

  function erase() {
    if (passphrase) passphrase.value = "";
    if (token) token.value = "";
  }

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (!event.isTrusted || !document.hasFocus() || !dialog.open || !ready || ssh.busy || ssh.offline ||
        phase !== ssh.snapshot.phase || session !== ssh.snapshot.session) return;
    problem = "";
    if (kind === "edit") {
      const old = ssh.snapshot.profiles.map(p => p.id);
      const saved: Profile = {
        id: draft.id, name: draft.name.trim(), host: draft.host.trim(), user: draft.user.trim(),
        port: draft.port, keyPath: draft.keyPath.trim(), fingerprint: draft.fingerprint.trim(),
        relay: viaRelay ? { agent: relay.agent.trim(), address: relay.address.trim(), caPath: relay.caPath.trim() } : null,
      };
      if (!/^SHA256:[A-Za-z0-9+/]{43}$/.test(saved.fingerprint)) {
        problem = "请填写完整的 OpenSSH SHA256 指纹，含 SHA256 前缀和后面的 43 个字符。";
        return;
      }
      if (!/^(?:\/(?!\/)|[a-z]:[\\/])/i.test(saved.keyPath)) {
        problem = "请填写主控机上的私钥文件绝对路径，勿粘贴私钥内容。";
        return;
      }
      if (await ssh.act({ op: "save", profile: saved })) onClose(saved.id || ssh.snapshot.profiles.find(p => !old.includes(p.id))?.id);
    } else if (kind === "connect") {
      const result = ssh.act({
        op: "connect", id: profile.id,
        passphrase: passphrase?.value || undefined, token: token?.value || undefined,
      });
      erase();
      if (await result) onClose();
    } else if (kind === "delete") {
      if (await ssh.act({ op: "delete", id: profile.id })) onClose();
    } else if (await ssh.act({ op: "grant" })) onClose();
  }

  onMount(() => {
    const previous = document.activeElement;
    dialog.showModal();
    if (first) first.focus(); else cancel.focus();
    return () => {
      erase();
      dialog.close();
      if (previous instanceof HTMLElement && previous.isConnected) previous.focus();
    };
  });

  $effect(() => {
    if (!ssh.busy && (ssh.snapshot.session !== session || ssh.snapshot.phase !== phase)) onClose();
  });
</script>

<dialog bind:this={dialog} aria-labelledby="ssh-dialog-title" class:wide={kind === "edit"}
  oncancel={event => { event.preventDefault(); if (!ssh.busy) onClose(); }}>
  <form autocomplete="off" autocapitalize="off" onsubmit={submit}>
    <header>
      <h2 id="ssh-dialog-title">{title}</h2>
      <button type="button" class="icon" aria-label="关闭对话框" disabled={ssh.busy} onclick={() => onClose()}>
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6l12 12M6 18L18 6" /></svg>
      </button>
    </header>
    <section>
      {#if kind === "edit"}
        <div class="line">
          <label>主机名称<input required maxlength="48" bind:value={draft.name} bind:this={first} placeholder="例如，开发服务器" /></label>
          <fieldset>
            <legend>连接方式</legend>
            <div class="segments">
              <button type="button" aria-pressed={!viaRelay} onclick={() => viaRelay = false}>直接连接</button>
              <button type="button" aria-pressed={viaRelay} onclick={() => viaRelay = true}>SSH 中继</button>
            </div>
          </fieldset>
        </div>
        <div class="line hosts">
          <label>目标主机<input class="mono" required maxlength="253" bind:value={draft.host} placeholder="主机名或 IP" spellcheck="false" /></label>
          <label>端口<input class="mono" type="number" required min="1" max="65535" bind:value={draft.port} /></label>
          <label>登录用户<input class="mono" required maxlength="64" bind:value={draft.user} spellcheck="false" /></label>
        </div>
        <label>主机指纹
          <input class="mono" required maxlength="64" bind:value={draft.fingerprint} oninput={() => problem = ""} spellcheck="false" placeholder="SHA256:…" aria-describedby="fingerprint-tip" />
          <small id="fingerprint-tip">请向管理员核对目标 SSH 主机的 SHA256 指纹。指纹不符时将拒绝连接。</small>
        </label>
        <label>主控机私钥文件路径
          <input class="mono" required maxlength="1024" bind:value={draft.keyPath} spellcheck="false" placeholder="填写本机绝对路径，请勿粘贴私钥内容" />
        </label>
        {#if viaRelay}
          <div class="inset">
            <div class="line">
              <label>中继地址<input class="mono" required maxlength="260" bind:value={relay.address} placeholder="主机名:端口" spellcheck="false" /></label>
              <label>节点 ID<input class="mono" required maxlength="128" bind:value={relay.agent} spellcheck="false" /></label>
            </div>
            <label>中继 CA 证书路径（可选）<input class="mono" maxlength="1024" bind:value={relay.caPath} placeholder="留空使用系统信任的证书" spellcheck="false" /></label>
          </div>
        {/if}
        <p>配置仅保存在本机。连接时再输入凭据，保存主机不会发起连接。</p>
      {:else}
        <div class="inset">
          <strong><bdi>{profile.name}</bdi></strong>
          <code><bdi>{profile.user}@{profile.host}</bdi> · {profile.port}</code>
          {#if profile.relay}<p>经中继 <code><bdi>{profile.relay.address}</bdi> · <bdi>{profile.relay.agent}</bdi></code></p>{/if}
          {#if kind === "connect"}<code class="fingerprint">{profile.fingerprint}</code>{/if}
        </div>
        {#if kind === "connect"}
          {#if profile.relay}
            <label>中继客户端令牌<input bind:this={token} type="password" autocomplete="off" required maxlength="4096" spellcheck="false" /></label>
          {/if}
          <label>私钥口令（可选）<input bind:this={passphrase} type="password" autocomplete="off" maxlength="4096" spellcheck="false" placeholder="未加密的私钥可留空" /></label>
          <p>仅本次连接使用凭据。私钥保留在主控机，连接后 AI 保持暂停。</p>
        {:else if kind === "delete"}
          <p>仅移除本机上的连接配置。私钥文件和目标主机不受影响。</p>
        {:else}
          {#if manual}
            <p class="warning">将关闭当前人工终端。请先保存工作，已启动的远端任务可能仍会运行。</p>
          {/if}
          <p>允许本机 MCP 和 CLI 在当前连接中读取以下 Linux 系统信息并接收查询结果。</p>
          <div class="queries">
            <span>运行时间</span><code>uptime</code>
            <span>内存</span><code>free -h</code>
            <span>根分区</span><code>df -h /</code>
            <span>系统负载</span><code>cat /proc/loadavg</code>
          </div>
          <p>AI 无法使用人工终端，也看不到其中的输入与输出。连续 10 分钟无 AI 操作将自动暂停授权。</p>
        {/if}
      {/if}
      {#if problem || ssh.message || ssh.offline || !ready}
        <p class="warning" role="alert">{problem || ssh.message || "SSH 状态暂不可用。"}</p>
      {/if}
    </section>
    <footer>
      <button bind:this={cancel} type="button" disabled={ssh.busy} onclick={() => onClose()}>取消</button>
      <button type="submit" class:danger={kind === "delete"} class:primary={kind !== "delete"} disabled={ssh.busy || ssh.offline || !ready}>{confirm}</button>
    </footer>
  </form>
</dialog>

<style>
  dialog {
    margin: auto; width: min(436px, 100vw - 32px); max-height: calc(100dvh - 28px);
    padding: 0; overflow: auto; background: var(--surface-card); color: var(--text-muted);
    border: 1px solid var(--theme-border); border-radius: 14px; box-shadow: 0 20px 72px rgb(0 0 0 / 48%);
    line-height: 1.6; text-wrap: pretty; overflow-wrap: anywhere; font-size: 12px;
  }
  dialog.wide { width: min(548px, 100vw - 32px); }
  dialog::backdrop { background: rgb(5 10 18 / 68%); }
  form, .inset, section { display: grid; grid-template-columns: minmax(0, 1fr); }
  section { gap: 14px; padding: 18px 20px; }
  header, footer { display: flex; align-items: center; gap: 8px; }
  header { justify-content: space-between; padding: 11px 15px 11px 20px; border-bottom: 1px solid var(--theme-line); }
  h2 { color: var(--text-main); font-size: 15px; font-weight: 650; }
  footer { justify-content: flex-end; padding: 14px 20px; border-top: 1px solid var(--theme-line); }
  label, fieldset { min-width: 0; color: var(--text-main); }
  input { width: 100%; min-width: 0; height: 32px; margin-top: 5px; padding-inline: 9px; background: var(--surface-subtle); border: 1px solid var(--theme-border); border-radius: 8px; }
  input::placeholder { color: var(--text-soft); }
  input:focus-visible, button:focus-visible { outline: 2px solid var(--theme-info); outline-offset: 2px; }
  .inset, .queries { background: var(--surface-subtle); border-radius: 10px; padding: 12px 14px; border: 1px solid var(--theme-line); }
  .inset { gap: 6px; }
  .inset input { background: var(--surface-card); }
  .inset strong { color: var(--text-main); font-size: 14px; }
  code, .mono { font: 13px/1.4 var(--mono-font); font-variant-numeric: tabular-nums; }
  .fingerprint { color: var(--theme-info); }
  .line, .queries { display: grid; gap: 12px; grid-template-columns: 1fr 1fr; }
  .queries { row-gap: 6px; grid-template-columns: 88px 1fr; }
  .queries code { color: var(--terminal-text); }
  .hosts { grid-template-columns: 1.45fr 84px 1fr; }
  .segments { display: flex; border-radius: 8px; padding: 3px; background: var(--surface-subtle); margin-top: 5px; }
  .segments button { height: 26px; flex: 1; margin: 0; padding: 0; background: transparent; border: none; color: var(--text-muted); border-radius: 6px; }
  .segments button[aria-pressed="true"] { background: var(--surface-elevated); color: var(--theme-primary); }
  small { display: block; margin-top: 6px; font-size: 11px; color: var(--text-soft); }
  .warning { color: var(--theme-danger); }
  button { height: 32px; flex-shrink: 0; border-radius: 8px; padding-inline: 14px; background: var(--surface-elevated); color: var(--text-main); font-weight: 550; border: 1px solid var(--theme-border); cursor: pointer; }
  button:enabled:hover { background: var(--surface-hover); }
  .icon { display: grid; place-items: center; width: 30px; height: 30px; padding: 0; border: none; background: transparent; }
  .icon svg { height: 17px; width: 17px; stroke: currentColor; stroke-width: 1.8; stroke-linecap: round; }
  .primary { color: var(--theme-inverse); background: var(--theme-primary); border: none; font-weight: 650; }
  .primary:enabled:hover { background: color-mix(in srgb, var(--theme-primary), var(--text-main) 15%); }
  .danger { color: var(--theme-danger); border-color: currentColor; }
  @media (max-height: 700px) {
    section { gap: 10px; padding-block: 12px; }
    header, footer { padding-block: 9px; }
    .inset { padding-block: 9px; }
  }
  @media (max-width: 540px) {
    dialog, dialog.wide { width: calc(100vw - 20px); max-height: calc(100dvh - 20px); }
    section { padding-inline: 14px; gap: 12px; }
    header, footer { padding-inline: 14px; }
    .line { grid-template-columns: minmax(0, 1fr); }
    .hosts { grid-template-columns: minmax(0, 1fr) 86px; }
    .hosts label:last-child { grid-column: 1 / -1; }
    input, input.mono { font-size: 16px; height: 40px; }
    input::placeholder { font-size: 12px; }
    button, .icon { height: 40px; }
    .icon { width: 40px; }
    .segments button { height: 34px; }
    .queries { grid-template-columns: 65px minmax(0, 1fr); }
    .inset, .queries { padding: 10px; }
  }
</style>
