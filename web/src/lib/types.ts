// サーバー（crates/api）が返す形。

export type InputId = 'landscape' | 'portrait';

export type InputState = 'idle' | 'publishing' | 'waiting_reconnect';

export interface InputView {
  id: InputId;
  state: InputState;
  since_unix_ms: number | null;
  bitrate_bps: number;
  received_bytes: number;
  messages: number;
  last_message_unix_ms: number | null;
  last_end_reason: string | null;
  video_codec: string | null;
  video_codec_verified: boolean | null;
  audio_codec: string | null;
  width: number | null;
  height: number | null;
  framerate: number | null;
  keyframe_interval_min_ms: number | null;
  keyframe_interval_max_ms: number | null;
  timestamp_regressions: number;
  ignored_messages: number;
}

export type DestinationState =
  | 'disabled'
  | 'idle'
  | 'held'
  | 'needs_key'
  | 'connecting'
  | 'live'
  | 'backoff'
  | 'needs_attention'
  | 'needs_resync'
  | 'stopping';

export interface LastError {
  code: string;
  at_unix_ms: number;
  detail: string;
}

export interface DestinationView {
  id: string;
  name: string;
  input: InputId;
  state: DestinationState;
  reason: string | null;
  retry_in_ms: number | null;
  attempt: number | null;
  since_unix_ms: number;
  last_connected_unix_ms: number | null;
  sent_bytes: number;
  send_rate_bps: number;
  queue_bytes: number;
  queue_age_ms: number;
  reconnects: number;
  overflow_count: number;
  last_error: LastError | null;
}

export interface Keyless {
  id: string;
  name: string;
  input: InputId;
}

export interface FindingText {
  en: string;
  ja: string;
}

export type PcCheck =
  | { status: 'absent' }
  | { status: 'clear' }
  | { status: 'look'; count: number; first: FindingText | null }
  | { status: 'alert'; count: number; first: FindingText | null }
  | { status: 'unknown'; why: 'not_judged' | 'format' | 'broken' | 'unreadable' | 'old' | 'ahead' };

export type Notice = 'recovered_from_backup' | 'secrets_not_persistent' | 'no_trusted_roots' | 'log_unavailable';

export interface StateView {
  at_unix_ms: number;
  uptime_ms: number;
  relay: { accepting: boolean; listen_error: string | null };
  memory: { payload_bytes: number; budget_bytes: number };
  inputs: InputView[];
  destinations: DestinationView[];
  keyless: Keyless[];
  /// 配信先の並び順（設定に足した順）。
  order: string[];
  pc_check: PcCheck;
  notices: Notice[];
  broadcast: BroadcastView;
  checks: InputCheck[];
}

export type StartMode = 'auto' | 'manual';
export type Credential = 'saved' | 'each_time';

export interface SetEntry {
  id: string;
  name: string;
  destinations: string[];
}

export interface Plan {
  id: string;
  /// 「配信を開始」で送り始める対象か。
  target: boolean;
  credential: Credential;
  service: string | null;
}

export interface BroadcastView {
  start_mode: StartMode;
  active_set: string | null;
  sets: SetEntry[];
  destinations: Plan[];
}

export type WarningKind = 'keyframe_interval' | 'bitrate' | 'portrait_discouraged';

export interface CheckWarning {
  kind: WarningKind;
  destination: string;
  measured: number | null;
  limit: number | null;
}

export interface InputCheck {
  input: InputId;
  orientation: 'ok' | 'mismatch' | 'unknown';
  warnings: CheckWarning[];
}

export interface Service {
  id: string;
  name: string;
  endpoint: { scheme: 'rtmp' | 'rtmps'; host: string; port: number; app: string } | null;
  credential: Credential;
  max_video_kbps: number | null;
  keyframe_recommended_ms: number | null;
  keyframe_max_ms: number | null;
  portrait: 'unknown' | 'accepted' | 'discouraged';
}

export interface SessionInfo {
  csrf: string;
  app_version: string;
  secrets_persistent: boolean;
  input_reconnect_grace_ms: number;
  queue_max_age_ms: number;
  max_destinations: number;
}

export interface DestinationInfo {
  id: string;
  name: string;
  enabled: boolean;
  input: InputId;
  url: string;
  has_key: boolean;
  local_address: boolean;
  credential: Credential;
  service: string | null;
}

export interface DestinationInput {
  name: string;
  enabled: boolean;
  input: InputId;
  url: string;
  stream_key: string;
  credential: Credential;
  service: string | null;
}

export interface IngestInfo {
  server_url: string;
  inputs: InputId[];
}

export interface RelayEvent {
  seq: number;
  at_unix_ms: number;
  code: string;
  input: InputId | null;
  destination: string | null;
  detail: string;
}

export interface Diagnostics {
  app_version: string;
  os: string;
  arch: string;
  secrets_persistent: boolean;
  process: { memory_bytes: number; cpu_percent: number } | null;
  events: RelayEvent[];
}
