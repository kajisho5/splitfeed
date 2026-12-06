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
  recordings: RecordingRow[];
  session: SessionView;
}

/// 録画1本。録っていないあいだは、一覧に無い。
export interface RecordingRow {
  input: InputId;
  state: 'starting' | 'recording' | 'failed';
  reason: string | null;
  dir: string;
  file_name: string;
  started_unix_ms: number;
  written_bytes: number;
  /// 録画の先頭からの時間。
  position_ms: number;
  queue_bytes: number;
  queue_age_ms: number;
}

export interface SessionView {
  /// 配信中なら、最初の配信先へ送り始めた時刻。
  started_unix_ms: number | null;
  markers: number;
  recording_markers: { input: InputId; markers: number }[];
  /// 最後に保存したレポートの名前（この起動のあいだ）。
  last_report: string | null;
}

/// 回線チェックの、配信先1件ぶんの結果。
export interface LineResult {
  id: string;
  failure: string | null;
  elapsed_ms: number;
}

export interface NotifySettings {
  destination: boolean;
  input: boolean;
  recording: boolean;
}

export interface Settings {
  start_mode: StartMode;
  recording: {
    dir: string;
    dir_is_default: boolean;
    with_broadcast: boolean;
    free_bytes: number | null;
    min_free_bytes: number;
  };
  notify: NotifySettings;
  notify_available: boolean;
  can_open_folder: boolean;
}

export interface ReportSummary {
  id: string;
  started_unix_ms: number;
  ended_unix_ms: number;
  destinations: number;
  markers: number;
  trouble: boolean;
}

export type HappeningKind =
  | 'started'
  | 'dropped'
  | 'reconnected'
  | 'attention'
  | 'stopped'
  | 'input_lost'
  | 'input_back'
  | 'input_ended'
  | 'recording_started'
  | 'recording_stopped'
  | 'recording_failed';

export interface Happening {
  at_unix_ms: number;
  kind: HappeningKind;
  destination: string | null;
  input: InputId | null;
  reason: string | null;
}

export interface Marker {
  at_unix_ms: number;
  recordings: { input: InputId; file_name: string; position_ms: number }[];
}

export interface Report {
  id: string;
  started_unix_ms: number;
  ended_unix_ms: number;
  destinations: {
    name: string;
    input: InputId;
    live_ms: number;
    sent_bytes: number;
    average_bps: number;
    reconnects: number;
    overflows: number;
    last_state: string;
    last_reason: string | null;
  }[];
  happenings: Happening[];
  happenings_dropped: number;
  markers: Marker[];
  recordings: {
    input: InputId;
    file_name: string;
    bytes: number;
    duration_ms: number;
    failure: string | null;
  }[];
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
