// サーバーとのやりとり。状態を変える要求には CSRF 用の合言葉を付ける。

import type {
  DestinationInfo,
  DestinationInput,
  Diagnostics,
  IngestInfo,
  InputId,
  LineResult,
  Marker,
  NotifySettings,
  Report,
  ReportSummary,
  Service,
  Settings,
  SessionInfo,
  SetEntry,
  StartMode,
  StateView,
} from './types';

/// サーバーが断った、または届かなかった。
export class ApiFailure extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    readonly field: string | null,
  ) {
    super(code);
  }
}

let csrf = '';

async function request(method: string, path: string, body?: unknown): Promise<Response> {
  const headers: Record<string, string> = {};
  if (method !== 'GET') headers['X-CSRF-Token'] = csrf;
  if (body !== undefined) headers['Content-Type'] = 'application/json';
  let response: Response;
  try {
    response = await fetch(path, {
      method,
      headers,
      body: body === undefined ? undefined : JSON.stringify(body),
      credentials: 'same-origin',
    });
  } catch {
    throw new ApiFailure(0, 'unreachable', null);
  }
  if (!response.ok) {
    let code = `http_${response.status}`;
    let field: string | null = null;
    try {
      const payload: unknown = await response.json();
      if (payload && typeof payload === 'object') {
        const record = payload as Record<string, unknown>;
        if (typeof record.error === 'string') code = record.error;
        if (typeof record.field === 'string') field = record.field;
      }
    } catch {
      // 本文が JSON でない応答（大きすぎる本文への 413 など）。番号だけで伝える。
    }
    throw new ApiFailure(response.status, code, field);
  }
  return response;
}

async function json<T>(method: string, path: string, body?: unknown): Promise<T> {
  return (await (await request(method, path, body)).json()) as T;
}

/// 合い鍵が有効なら、合言葉などを受け取る。無効なら null。
export async function openSession(): Promise<SessionInfo | null> {
  try {
    const info = await json<SessionInfo>('GET', '/api/session');
    csrf = info.csrf;
    return info;
  } catch (error) {
    if (error instanceof ApiFailure && error.status === 401) return null;
    throw error;
  }
}

export const api = {
  state: () => json<StateView>('GET', '/api/state'),
  startRelay: () => request('POST', '/api/relay/start'),
  stopRelay: () => request('POST', '/api/relay/stop'),
  destinations: () => json<DestinationInfo[]>('GET', '/api/destinations'),
  createDestination: (input: DestinationInput) =>
    json<DestinationInfo>('POST', '/api/destinations', input),
  updateDestination: (id: string, input: DestinationInput) =>
    json<DestinationInfo>('PUT', `/api/destinations/${encodeURIComponent(id)}`, input),
  deleteDestination: (id: string) =>
    request('DELETE', `/api/destinations/${encodeURIComponent(id)}`),
  retryDestination: (id: string) =>
    request('POST', `/api/destinations/${encodeURIComponent(id)}/retry`),
  /// その配信先だけ始める。配信のたびに変わるキーは、ここで渡す（保存されない）。
  startDestination: (id: string, streamKey: string) =>
    request('POST', `/api/destinations/${encodeURIComponent(id)}/start`, { stream_key: streamKey }),
  startBroadcast: () => request('POST', '/api/broadcast/start'),
  stopBroadcast: () => request('POST', '/api/broadcast/stop'),
  createSet: (name: string, destinations: string[]) =>
    json<SetEntry>('POST', '/api/sets', { name, destinations }),
  updateSet: (id: string, name: string, destinations: string[]) =>
    json<SetEntry>('PUT', `/api/sets/${encodeURIComponent(id)}`, { name, destinations }),
  deleteSet: (id: string) => request('DELETE', `/api/sets/${encodeURIComponent(id)}`),
  activateSet: (id: string | null) => request('POST', '/api/sets/active', { id }),
  services: () => json<Service[]>('GET', '/api/services'),
  updateSettings: (startMode: StartMode) =>
    request('PUT', '/api/settings', { start_mode: startMode }),
  settings: () => json<Settings>('GET', '/api/settings'),
  updateRecording: (dir: string, withBroadcast: boolean) =>
    json<Settings>('PUT', '/api/settings/recording', { dir, with_broadcast: withBroadcast }),
  updateNotify: (notify: NotifySettings) => json<Settings>('PUT', '/api/settings/notify', notify),
  testNotification: () => request('POST', '/api/notify/test'),
  startRecording: () => request('POST', '/api/recording/start'),
  stopRecording: () => request('POST', '/api/recording/stop'),
  /// 入力1つぶんだけ止める（止まった録画の知らせを片づける）。
  stopRecordingOf: (input: InputId) => request('POST', `/api/recording/${input}/stop`),
  openRecordingFolder: () => request('POST', '/api/recording/open-folder'),
  mark: () => json<Marker>('POST', '/api/markers'),
  /// 配信先ごとに、つながるかを確かめる。キーは送らない。
  lineCheck: () => json<LineResult[]>('POST', '/api/line-check'),
  reports: () => json<ReportSummary[]>('GET', '/api/reports'),
  report: (id: string) => json<Report>('GET', `/api/reports/${encodeURIComponent(id)}`),
  ingest: () => json<IngestInfo>('GET', '/api/ingest'),
  regenerateInputKey: (input: InputId) =>
    json<{ input: InputId; key: string }>('POST', '/api/ingest/key', { input }),
  diagnostics: () => json<Diagnostics>('GET', '/api/diagnostics'),
  exportDiagnostics: async () => (await request('POST', '/api/diagnostics/export')).blob(),
};
