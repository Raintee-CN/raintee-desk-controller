export type Phase = "connecting" | "pending" | "watching" | "requesting" | "manual" | "paused" | "offline" | "ended";
export interface ViewState {
  device: string;
  phase: Phase;
  readOnly: boolean;
  trusted?: boolean;
  image: string;
  region?: { x: number; y: number; width: number; height: number };
  frame: number;
  received: number;
  monitor: number;
  monitors: number;
  follow: boolean;
  message: string;
  activity: string;
  fps: number;
  latency: number;
  busy: boolean;
  transport?: "v2" | "relay" | "lan";
  cloudPair?: boolean;
  lanMs?: number | null;
  offerLan?: boolean;
  routeNote?: string | null;
}
export type ShareAction = "take" | "pause" | "release" | "resume" | "stop" | "retry" | "local" | "lan" | "relay";
export type ManualInput = {
  kind: "click" | "move" | "scroll" | "drag" | "double_click" | "text" | "key";
  x?: number; y?: number; end_x?: number; end_y?: number;
  button?: "left" | "right" | "middle"; delta?: number; text?: string; keys?: string[];
};
export interface AiFocus {
  source: string;
  device: string;
  monitor?: number;
  action: string;
  seq: number;
}
