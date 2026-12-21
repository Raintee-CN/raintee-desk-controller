export type TakeoverMode = "idle" | "controlling" | "thinking" | "yielded" | "blocked";

export interface SessionSnapshot {
  active: boolean;
  mode: TakeoverMode;
  session_id: string;
  status_text: string;
  cursor_x: number;
  cursor_y: number;
  active_monitor: number;
  action_count: number;
  glow_intensity: number;
  hud_full: boolean;
  hud_keys: boolean;
  exclude_hud_from_capture: boolean;
  human_yield_enabled: boolean;
  privacy_shield_enabled: boolean;
  flight_recorder_enabled: boolean;
  remote_access_enabled: boolean;
  remote_read_only: boolean;
  device_name: string;
  device_id: string;
  temp_pin: string;
  relay_enabled: boolean;
  relay_connected: boolean;
  updated_at: string;
}

export interface RemoteHostInfo {
  controller_code?: string | null;
  trusted_controller_id?: string | null;
  remote_access_enabled: boolean;
  remote_read_only: boolean;
  device_name: string;
  device_id: string;
  temp_pin: string;
  lan_ip: string;
  port: number;
  endpoint: string;
  remote_token: string;
  pair_string: string;
  relay_enabled: boolean;
  relay_url: string;
  relay_setup_pending: boolean;
  relay_connected: boolean;
  relay_endpoint: string;
  relay_pair_string: string;
}

export interface RemoteDevice {
  id: string;
  name: string;
}

export interface DeviceRoster {
  active_device_id: string;
  devices: RemoteDevice[];
}

export interface SomElement {
  tag_id: number;
  role: string;
  name: string;
  x: number;
  y: number;
  width: number;
  height: number;
  center_x: number;
  center_y: number;
}

export interface WindowEntry {
  hwnd: number;
  pid: number;
  process_name: string;
  title: string;
  x: number;
  y: number;
  width: number;
  height: number;
  is_foreground: boolean;
  is_minimized: boolean;
  is_privacy_protected: boolean;
  matched_rule?: string | null;
}

export interface PrivacyRule {
  id: string;
  pattern: string;
  enabled: boolean;
}

export interface FlightSessionSummary {
  session_id: string;
  dir_path: string;
  event_count: number;
  frame_count: number;
  updated_at: string;
}

export interface FlightEventEntry {
  seq: number;
  timestamp: string;
  session_id: string;
  kind: string;
  payload: Record<string, unknown>;
  frame_path?: string | null;
}

export type HudEvent =
  | { event: "session_changed"; snapshot: SessionSnapshot }
  | { event: "monitor_changed"; monitor_index: number; origin_x: number; origin_y: number; width: number; height: number }
  | { event: "cursor_moved"; x: number; y: number; smooth: boolean }
  | { event: "mouse_ripple"; x: number; y: number; kind: string }
  | { event: "drag_tether"; active: boolean; start_x: number; start_y: number; cur_x: number; cur_y: number }
  | { event: "keystroke_toast"; label: string }
  | { event: "action_caption"; caption: string; action_count: number }
  | { event: "guard_triggered"; reason: string; mode: TakeoverMode };
