<script lang="ts">
  import { onMount } from "svelte";
  import { Terminal } from "@xterm/xterm";
  import { FitAddon } from "@xterm/addon-fit";
  import "@xterm/xterm/css/xterm.css";
  import type { SshDesk } from "../ssh.svelte";

  let { ssh, web, onLeave }: { ssh: SshDesk; web: boolean; onLeave: () => void } = $props();
  let host: HTMLDivElement;
  const keys = [
    ["Esc", "\x1b", "退出键"], ["Tab", "\t", "制表键"], ["Ctrl+C", "\x03", "中断"],
    ["←", "\x1b[D", "左"], ["↓", "\x1b[B", "下"], ["↑", "\x1b[A", "上"], ["→", "\x1b[C", "右"],
  ];
  let focusTerminal: () => void;
  function sendKey(event: MouseEvent, key: string) {
    if (!event.isTrusted || !document.hasFocus() || document.hidden) return;
    focusTerminal();
    ssh.input(new TextEncoder().encode(key));
  }

  onMount(() => {
    const styles = getComputedStyle(host);
    const token = (name: string) => styles.getPropertyValue(name).trim();
    const term = new Terminal({
      fontFamily: token("--mono-font"), fontSize: 14, lineHeight: 1.22,
      theme: { background: token("--terminal-bg"), foreground: token("--terminal-text"), cursor: token("--theme-primary") },
      cursorBlink: false, cursorStyle: "block", scrollback: 1600,
      linkHandler: null, logLevel: "off", allowProposedApi: false,
    });
    // Untrusted PTY streams must never update the host title, open a link,
    // access the system clipboard or load external content.
    for (const code of [0, 1, 2, 8, 52, 1337]) term.parser.registerOscHandler(code, () => true);
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(host);
    focusTerminal = () => term.focus();
    term.textarea?.setAttribute("aria-label", "人工 SSH 终端，Shift 加 Esc 返回工具栏");
    term.attachCustomKeyEventHandler(event => {
      if (event.key !== "Escape" || !event.shiftKey) return true;
      if (event.type === "keydown") {
        event.preventDefault();
        onLeave();
      }
      return false;
    });
    const encoder = new TextEncoder();
    const focused = () => document.hasFocus() && !document.hidden && document.activeElement === term.textarea;
    term.onData(text => { if (focused()) ssh.input(encoder.encode(text)); });
    term.onBinary(binary => { if (focused()) ssh.input(Uint8Array.from(binary, c => c.charCodeAt(0))); });
    let size = "";
    const resize = () => {
      if (!host.clientWidth || !host.clientHeight) return;
      fit.fit();
      const next = term.cols + "x" + term.rows;
      if (size !== next && !ssh.busy) {
        size = next;
        ssh.resize(term.cols, term.rows);
      }
    };
    const observer = new ResizeObserver(resize);
    observer.observe(host);
    const frame = requestAnimationFrame(() => {
      resize();
      if (host.clientWidth && !document.querySelector("dialog[open]")) term.focus();
    });
    const detach = ssh.attach(bytes => term.write(bytes));
    return () => {
      detach();
      cancelAnimationFrame(frame);
      observer.disconnect();
      term.dispose();
    };
  });
</script>

<div class="frame">
  <div class="terminal" bind:this={host}></div>
  {#if web}
    <div class="keys" role="group" aria-label="终端快捷键">
      {#each keys as [label, key, title]}
        <button aria-label={title + " " + label} disabled={ssh.busy || ssh.offline}
          onpointerdown={event => event.preventDefault()} onclick={event => sendKey(event, key)}>{label}</button>
      {/each}
    </div>
  {/if}
</div>

<style>
  .frame { width: 100%; min-width: 0; display: flex; flex-direction: column; gap: 12px; }
  .terminal { flex: 1; min-height: 0; min-width: 0; background: var(--terminal-bg); }
  .terminal:focus-within { outline: 1px solid var(--theme-info); outline-offset: 6px; border-radius: 2px; }
  .keys { display: none; }
  @media (max-width: 760px), (pointer: coarse) {
    .keys { display: flex; gap: 4px; }
    button {
      height: 38px; border: 1px solid var(--theme-border); color: var(--text-main); background: var(--surface-elevated);
      flex: 1 0 auto; border-radius: 7px; padding: 0 4px; font: 13px var(--mono-font); cursor: pointer;
    }
    button:active { background: var(--surface-hover); }
  }
</style>
