export type Relay = { address: string; agent: string; caPath?: string };
export type Profile = {
  id: string; name: string; host: string; port: number; user: string;
  keyPath: string; fingerprint: string; relay?: Relay | null;
};

export const modes = {
  idle: "未连接", connecting: "正在连接", paused: "AI 已暂停", ai: "AI 只读",
  taking: "正在接管", manual: "人工独占", returning: "正在交还",
};
type Entry = { seq: number; kind: "notice" | "ai" | "manual"; text: string };
export type Snapshot = {
  profiles: Profile[]; phase: keyof typeof modes; active: string | null;
  session: string | null; job: string | null; error: string | null;
  events: Entry[]; cursor: number;
};
type Request =
  | { op: "protect" | "release" | "status" | "disconnect" | "grant" | "pause" | "stop" }
  | { op: "take" | "resize"; cols: number; rows: number }
  | { op: "input"; data: string }
  | { op: "save"; profile: Profile }
  | { op: "delete"; id: string }
  | { op: "connect"; id: string; token?: string; passphrase?: string };

const initial = (): Snapshot => ({
  profiles: [], phase: "idle", active: null, session: null, job: null,
  error: null, events: [], cursor: 0,
});

export class SshDesk {
  constructor(private readonly control: (request: Request & { session?: string | null; after: number }) => Promise<Snapshot>) {}

  snapshot = $state.raw<Snapshot>(initial());
  active = $derived(this.snapshot.phase !== "idle");
  busy = $state(false);
  message = $state("");
  offline = $state(false);
  transcript = $state.raw<Entry[]>([]);
  // A single queue orders user actions, PTY input and status polls. A reply
  // includes events since the cursor sent with that request, even for input.
  private tail: Promise<unknown> = Promise.resolve();
  private pending = 0;
  private epoch = 0;
  private output?: (bytes: Uint8Array) => void;
  private waiting: Uint8Array[] = [];

  attach(write: (bytes: Uint8Array) => void) {
    this.output = write;
    for (const chunk of this.waiting) write(chunk);
    this.waiting = [];
    return () => { if (this.output === write) this.output = undefined; };
  }

  clear() {
    this.epoch++;
    this.snapshot = initial();
    this.transcript = [];
    this.message = "";
    this.output = undefined;
    this.waiting = [];
  }

  private accept(next: Snapshot) {
    const old = this.snapshot;
    const changed = !next.session || old.session !== next.session;
    if (changed) this.transcript = [];
    if (changed || !["manual", "taking"].includes(next.phase)) {
      this.waiting = [];
      this.output = undefined;
    }
    this.snapshot = { ...next, events: [] };
    if (!next.session) return;
    const additions: Entry[] = [];
    for (const entry of next.events) {
      if (entry.seq <= old.cursor) continue;
      if (entry.kind === "manual") {
        if (!["manual", "taking"].includes(next.phase)) continue;
        const bytes = Uint8Array.from(atob(entry.text), c => c.charCodeAt(0));
        if (this.output) this.output(bytes);
        else this.waiting.push(bytes);
      } else {
        // Never feed AI output to a terminal parser, HTML or a linkifier.
        const text = entry.text.replace(/[\x00-\x08\x0b-\x1f\x7f-\x9f\u202a-\u202e\u2066-\u2069]/g, "");
        additions.push({ ...entry, text });
      }
    }
    if (additions.length) {
      const all = this.transcript.concat(additions);
      let size = 0, start = all.length;
      while (start && all.length - start < 1200 && (size += all[start - 1].text.length) <= 256 * 1024) start--;
      this.transcript = all.slice(start);
    }
  }

  private queue(request: Request): Promise<boolean> {
    const epoch = this.epoch;
    const session = this.snapshot.session;
    const scoped = !["protect", "release", "status", "connect", "delete", "save"].includes(request.op);
    const terminal = request.op === "input" || request.op === "resize";
    this.pending++;
    const job = this.tail.then(async () => {
      if (epoch !== this.epoch || (scoped && (!session || session !== this.snapshot.session))) return false;
      if (terminal && (this.snapshot.phase !== "manual" || this.busy || this.offline || document.hidden)) return false;
      try {
        const next = await this.control({ ...request, ...(scoped && { session }), after: this.snapshot.cursor });
        if (epoch !== this.epoch) return false;
        this.accept(next);
        this.offline = false;
        return true;
      } catch (reason) {
        if (epoch === this.epoch) {
          if (request.op === "status" || terminal) this.offline = true;
          if (request.op === "input") this.message = "输入可能未完整送达，后续排队输入已丢弃。请核对命令后继续。";
          else if (request.op !== "status") this.message = typeof reason === "string" ? reason : "操作未完成，请检查 SSH 会话。";
        }
        return false;
      }
    }).finally(() => this.pending--);
    this.tail = job;
    return job;
  }

  refresh() {
    if (!this.pending) void this.queue({ op: "status" });
  }

  protection(enabled: boolean) {
    return this.queue({ op: enabled ? "protect" : "release" });
  }

  async act(request: Request) {
    if (this.busy) return false;
    this.busy = true;
    this.message = "";
    try { return await this.queue(request); }
    finally { this.busy = false; }
  }

  input(bytes: Uint8Array) {
    if (this.busy || this.offline || this.snapshot.phase !== "manual") return;
    if (bytes.length > 8192 || this.pending > 100) {
      this.message = "输入过长或过快，已丢弃本次输入。请确认当前命令后再继续。";
      return;
    }
    void this.queue({ op: "input", data: btoa(String.fromCharCode(...bytes)) });
  }

  resize(cols: number, rows: number) {
    if (!this.busy && this.snapshot.phase === "manual") void this.queue({ op: "resize", cols, rows });
  }
}
