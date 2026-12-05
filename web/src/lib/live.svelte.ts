// 1秒ごとに届く状態。画面はこれを読むだけ。

import { ApiFailure, api, openSession } from './api';
import type { SessionInfo, StateView } from './types';

export type Access = 'checking' | 'ok' | 'denied' | 'unreachable';

export const live = $state<{
  access: Access;
  session: SessionInfo | null;
  state: StateView | null;
  /// 状態が届き続けているか。切れているあいだ、画面の数字は古い。
  connected: boolean;
  /// 最後に状態を受け取った、このPCの時刻。
  receivedAt: number;
}>({
  access: 'checking',
  session: null,
  state: null,
  connected: false,
  receivedAt: 0,
});

let source: EventSource | null = null;

async function probe(): Promise<void> {
  try {
    const session = await openSession();
    if (!session) {
      live.access = 'denied';
      live.session = null;
      stop();
      return;
    }
    live.session = session;
    live.access = 'ok';
  } catch (error) {
    // サーバーに届かない（アプリが終了した、など）。届くようになるまで待つ。
    if (error instanceof ApiFailure) live.access = 'unreachable';
    else throw error;
  }
}

function stop(): void {
  source?.close();
  source = null;
  live.connected = false;
}

function listen(): void {
  if (source) return;
  const stream = new EventSource('/api/events');
  source = stream;
  stream.addEventListener('state', (event) => {
    live.state = JSON.parse((event as MessageEvent<string>).data) as StateView;
    live.connected = true;
    live.receivedAt = Date.now();
    live.access = 'ok';
  });
  stream.onerror = () => {
    live.connected = false;
    // ブラウザが自分でつなぎ直す。合い鍵が切れていないかだけ確かめる。
    void probe();
  };
}

export async function start(): Promise<void> {
  await probe();
  if (live.access === 'ok') {
    listen();
    // 最初の1つは、流れてくるのを待たずに取りに行く。
    try {
      live.state = await api.state();
      live.receivedAt = Date.now();
    } catch (error) {
      if (!(error instanceof ApiFailure)) throw error;
    }
  }
}

/// 設定を変えた直後に、次の1秒を待たずに状態を取り直す。
export async function refresh(): Promise<void> {
  try {
    live.state = await api.state();
    live.receivedAt = Date.now();
  } catch (error) {
    // 届かなければ、流れてくる次の状態に任せる。
    if (!(error instanceof ApiFailure)) throw error;
  }
}

/// アプリに届かなくなったあと、届くようになったらつなぎ直す。
export function retryLater(): () => void {
  const timer = setInterval(() => {
    if (live.access === 'unreachable') void start();
  }, 3000);
  return () => clearInterval(timer);
}
