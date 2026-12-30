import { listen } from "@tauri-apps/api/event";
import { api } from "./api";
import type { AiFocus, ManualInput, ShareAction, ViewState } from "./sharing";
import type { RemoteDevice } from "./types";

type Reply = Partial<ViewState> & {
  ok: boolean; hidden?: boolean; attached?: boolean; recovering?: boolean; error?: string; code?: string; revision: number; localPause?: boolean;
};

function initial(): ViewState {
  return {
    device: "", phase: "connecting", readOnly: true, image: "", frame: 0, received: 0,
    monitor: 0, monitors: 1, follow: false, message: "", activity: "", fps: 0, latency: 0, busy: false,
  };
}
const wait = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

export class DesktopView {
  view = $state<ViewState>(initial());
  device = $state("");
  code = $state("");
  sources = $state<AiFocus[]>([]);
  source = $state("");
  pinNote = $state("");
  locked = $derived(this.view.busy || ["manual", "requesting"].includes(this.view.phase));
  private link = "";
  private generation = 0;
  private revision = 0;
  private sequence = 0;
  private inputs: { input: ManualInput; frame: number; time: number; revision: number }[] = [];
  private draining = false;
  private previous = 0;
  private closing: Promise<unknown> = Promise.resolve();
  private errorUntil = 0;

  private clearPicture() {
    this.inputs = [];
    Object.assign(this.view, { image: "", received: 0, frame: 0, fps: 0, region: undefined });
    this.previous = 0;
  }

  private send(action: string, more: Record<string, unknown> = {}): Promise<Reply> {
    return api.view({ device: this.device, link: this.link, action, revision: this.revision,
      monitor: this.view.monitor, frame: this.view.frame, ...more });
  }

  private disconnect(reason: string, failed = false, stop = false) {
    this.generation++;
    this.clearPicture();
    if (this.link) this.closing = this.send(stop ? "stop" : "detach").catch(() => {});
    this.link = "";
    this.code = "";
    this.pinNote = "";
    Object.assign(this.view, { message: reason, busy: false, phase: failed ? "offline" : "ended", follow: false });
  }

  private hidePreview() {
    if (!this.link) return;
    const follow = this.view.follow;
    this.disconnect("已停止预览。");
    if (follow) {
      this.device = "";
      this.view.follow = true;
    }
  }

  local(follow = false) {
    this.disconnect("");
    this.device = "";
    this.view.follow = follow;
  }

  async open(id: string, follow = false, monitor = 0, attach = false) {
    if (this.locked) return;
    if (!id || id === "local") return this.local(follow);
    if (this.link && this.device === id) {
      this.view.follow = follow;
      if (follow) this.monitor(monitor, true);
      return;
    }
    this.disconnect("");
    const gen = this.generation;
    this.device = id;
    this.view = { ...initial(), device: id, follow, monitor };
    this.revision = this.sequence = this.errorUntil = 0;
    try {
      const [data] = await Promise.all([api.listDevices(), this.closing]);
      if (gen !== this.generation) return;
      const device = data.roster?.devices?.find((item: RemoteDevice) => item.id === id);
      if (!device) return this.disconnect("设备未配对，请在「桌面远控」中重新连接。", true);
      this.view.device = device.name || id;
      this.link = crypto.randomUUID();
      const reply = await this.send(attach ? "attach" : "open");
      if (gen !== this.generation) return;
      if (attach && reply.attached === false) {
        this.link = "";
        this.local(true);
        return;
      }
      if (!reply.ok) return this.disconnect(reply.error || "申请失败", true);
      this.apply(reply);
      await this.stream(gen);
    } catch {
      if (gen === this.generation) this.disconnect("连接中断，请检查网络后重新申请。", true);
    }
  }

  private apply(reply: Reply, started = 0) {
    if (reply.transport && (reply.revision == null || reply.revision >= this.revision)) {
      const { transport, lanMs, offerLan, routeNote, cloudPair } = reply;
      Object.assign(this.view, { transport, lanMs, offerLan, routeNote, cloudPair });
    }
    if (reply.recovering) {
      this.clearPicture();
      this.view.message = "网络波动，正在恢复画面…";
      return;
    }
    if (!reply.phase || reply.revision < this.revision) return;
    if (reply.revision !== this.revision) {
      this.clearPicture();
      this.revision = reply.revision;
      this.errorUntil = 0;
    }
    const view = this.view;
    view.phase = reply.phase;
    if (reply.trusted != null) view.trusted = reply.trusted;
    this.code = reply.code || "";
    view.readOnly = Boolean(reply.readOnly || reply.localPause);
    view.activity = reply.activity || "";
    if (Date.now() >= this.errorUntil) {
      view.message = view.phase === "pending" ? "请与被控端核对代码 " + this.code + "，等待对方同意共享。"
        : view.phase === "requesting" ? "核对码 " + this.code + " · 等待对方授权，AI 已暂停。"
        : reply.localPause ? "被控端已暂停操作，需由对方恢复。"
        : view.phase === "paused" ? view.activity
        : view.readOnly ? "对方仅允许查看画面，无法使用键鼠。" : "";
    }
    if (reply.image && reply.frame && reply.monitor === view.monitor && started) {
      const now = performance.now();
      const latency = now - started;
      if (latency > 1800) return;
      view.fps = this.previous ? view.fps * 0.65 + 350 / Math.max(1, now - this.previous) : 0;
      this.previous = now;
      view.latency = latency;
      view.monitors = Math.max(1, Math.min(64, reply.monitors || 1));
      view.image = "data:image/jpeg;base64," + reply.image;
      view.region = reply.region;
      view.frame = reply.frame;
      view.received = Date.now() - Math.round(latency);
    }
    if (this.locked && !this.view.busy && (!document.hasFocus() || document.hidden)) void this.action("release");
  }

  private async stream(gen: number) {
    let width = 1280;
    let slow = 0;
    while (gen === this.generation) {
      if (document.hidden) {
        this.hidePreview();
        return;
      }
      const start = performance.now();
      const monitor = this.view.monitor;
      const reply = await this.send("frame", { width });
      if (gen !== this.generation) return;
      if (reply.hidden) return this.hidePreview();
      if (monitor !== this.view.monitor) continue;
      if (!reply.ok) return this.disconnect(reply.error || "共享已断开", true);
      this.apply(reply, start);
      const elapsed = performance.now() - start;
      if (elapsed > 1800 && ++slow >= 2) return this.disconnect("连续画面超时，已停止共享。", true);
      if (elapsed < 1800) slow = 0;
      if (reply.recovering || elapsed >= 400) width = 640;
      else if (elapsed > 260) width = Math.max(640, width - 160);
      else if (elapsed < 110) width = Math.min(1280, width + 80);
      // V3 consumes a bounded push stream from the native viewer. A pending
      // read sleeps until a frame is ready, without a remote request per frame.
      if (this.view.transport === "lan" || this.view.transport === "relay") {
        await wait(1);
        continue;
      }
      const interval = this.view.phase === "pending" ? 360 : this.view.phase === "manual" ? 100 : 135;
      await wait(Math.max(8, interval - elapsed));
    }
  }

  async action(action: ShareAction) {
    if (action === "local") return this.local();
    if (action === "stop") return this.disconnect("已停止共享。", false, true);
    if (action === "retry") {
      const target = this.device;
      this.disconnect("");
      return this.open(target);
    }
    if (!this.link || this.view.busy) return;
    if (action === "resume" && Date.now() - this.view.received > 1800) return this.feedback("请等待新的画面后再交还。");
    this.view.busy = true;
    this.inputs = [];
    const gen = this.generation;
    try {
      const reply = await this.send(action);
      if (gen !== this.generation) return;
      if (reply.ok) this.apply(reply);
      else if (action === "release") this.disconnect("未能确认释放，已断开共享。", true);
      else this.feedback(reply.error);
    } catch {
      if (action === "lan" || action === "relay") {
        if (gen === this.generation) this.feedback("未能切换线路，当前连接继续使用。");
        return;
      }
      if (gen === this.generation) this.disconnect("未能确认控制状态，已断开共享。", true);
    } finally {
      if (gen === this.generation) {
        this.view.busy = false;
        if (!document.hasFocus() && this.locked) void this.action("release");
      }
    }
  }

  private feedback(message?: string) {
    this.errorUntil = Date.now() + 3500;
    this.view.message = message || "操作未执行，请等待最新画面。";
  }

  async input(input: ManualInput, frame: number) {
    if (!this.link || this.view.phase !== "manual" || this.view.busy || this.view.readOnly || !frame) return;
    // Never retry a command. Coalesce pointer motion and bind gestures to the decoded frame.
    if (this.inputs.at(-1)?.input.kind === "move") this.inputs.pop();
    if (this.inputs.length >= 12) return this.feedback("操作过快，部分输入已丢弃。");
    this.inputs.push({ input, frame, time: Date.now(), revision: this.revision });
    if (this.draining) return;
    this.draining = true;
    const gen = this.generation;
    try {
      while (gen === this.generation && this.inputs.length) {
        const next = this.inputs.shift()!;
        if (next.revision !== this.revision || this.view.busy || document.hidden || !document.hasFocus()) break;
        if (Date.now() - next.time > 650) {
          this.feedback("网络延迟过高，旧输入已丢弃。");
          break;
        }
        const reply = await this.send("input", { input: next.input, frame: next.frame, sequence: ++this.sequence });
        if (gen === this.generation && next.revision === this.revision && !reply.ok) {
          this.feedback(reply.error);
          break;
        }
      }
    } catch {
      if (gen === this.generation) this.disconnect("输入结果未知，已停止共享。", true);
    } finally {
      this.draining = false;
      this.inputs = [];
    }
  }

  monitor(index: number, follow = false) {
    if (this.locked || !Number.isInteger(index) || index < 0 || index > 63) return;
    this.view.follow = follow;
    if (index === this.view.monitor) return;
    this.clearPicture();
    this.view.monitor = index;
  }

  follow(enabled: boolean) {
    if (this.locked) return;
    this.view.follow = enabled;
    this.pinNote = "";
    if (enabled) this.focus(this.sources.find((s) => s.source === this.source));
  }

  select(source: string) {
    if (this.locked) return;
    this.source = source;
    this.follow(true);
  }

  private focus(item?: AiFocus) {
    if (document.hidden || !item || item.source !== this.source) return;
    if (this.locked || !this.view.follow) {
      this.pinNote = item.device === (this.device || "local") ? "" : "AI 目标已切换至 " + (item.device === "local" ? "本机" : item.device);
      return;
    }
    this.pinNote = "";
    if (item.device === "local") {
      if (this.device) this.local(true);
    } else if (item.device !== this.device) void this.open(item.device, true, item.monitor ?? 0, true);
    else if (item.monitor != null) this.monitor(item.monitor, true);
  }

  private observe(item: AiFocus) {
    if (this.sources.some((s) => s.source === item.source && s.seq >= item.seq)) return;
    this.sources = [item, ...this.sources.filter((s) => s.source !== item.source)].slice(0, 8);
    if (!this.source) this.source = item.source;
    this.focus(item);
  }

  mount() {
    let disposed = false;
    const closed = listen("viewer-closed", () => {
      this.hidePreview();
    }).catch(() => undefined);
    const unlisten = listen<AiFocus>("ai-focus", (event) => this.observe(event.payload)).catch(() => undefined);
    const sync = async () => {
      try {
        const last = this.sources[0]?.seq;
        const { targets }: { targets: AiFocus[] } = await api.aiFocus();
        if (disposed || !Array.isArray(targets) || last !== this.sources[0]?.seq || this.locked) return;
        const selected = targets.find((item) => item.source === this.source) || targets[0];
        const previous = this.sources.find((item) => item.source === this.source);
        const changed = selected?.source !== this.source || selected?.seq !== previous?.seq;
        this.sources = targets;
        this.source = selected?.source || "";
        if (changed && selected) this.focus(selected);
      } catch { /* Daemon may still be starting. */ }
    };
    void sync();
    const poll = setInterval(sync, 1800);
    const hide = () => {
      if (document.hidden) this.hidePreview();
      else if (!this.link && this.view.follow && !this.device) {
        this.focus(this.sources.find((item) => item.source === this.source));
      }
    };
    window.addEventListener("focus", hide);
    const shown = listen("viewer-visible", hide).catch(() => undefined);
    document.addEventListener("visibilitychange", hide);
    return () => {
      disposed = true;
      void closed.then((fn) => fn?.());
      void shown.then((fn) => fn?.());
      void unlisten.then((fn) => fn?.());
      clearInterval(poll);
      document.removeEventListener("visibilitychange", hide);
      window.removeEventListener("focus", hide);
      this.disconnect("");
    };
  }
}
