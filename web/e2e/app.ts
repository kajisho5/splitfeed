// 本物のアプリと、その相手（偽の配信先・ffmpeg）を動かす補助。

import { spawn, type ChildProcess } from 'node:child_process';
import { mkdtempSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { createInterface } from 'node:readline';

const root = resolve(import.meta.dirname, '../..');
const exe = process.platform === 'win32' ? '.exe' : '';
const APP = process.env.SPLITFEED_BIN ?? join(root, `target/debug/splitfeed${exe}`);
const FAKE = process.env.FAKE_DESTINATION_BIN ?? join(root, `target/debug/fake-destination${exe}`);
const FFMPEG = process.env.FFMPEG ?? 'ffmpeg';

export function freePort(): Promise<number> {
  return new Promise((done, fail) => {
    const server = createServer();
    server.once('error', fail);
    server.listen(0, '127.0.0.1', () => {
      const address = server.address();
      if (address === null || typeof address === 'string') return fail(new Error('no port'));
      server.close(() => done(address.port));
    });
  });
}

/// 1行ずつ読み、条件に合う行を待つ。
class Lines {
  private readonly seen: string[] = [];
  private waiting: { test: (line: string) => boolean; done: (line: string) => void }[] = [];

  constructor(child: ChildProcess) {
    if (!child.stdout) throw new Error('stdout is not piped');
    createInterface({ input: child.stdout }).on('line', (line) => {
      this.seen.push(line);
      this.waiting = this.waiting.filter((waiter) => {
        if (!waiter.test(line)) return true;
        waiter.done(line);
        return false;
      });
    });
  }

  next(test: (line: string) => boolean, what: string): Promise<string> {
    return new Promise((done, fail) => {
      const timer = setTimeout(
        () => fail(new Error(`${what} が出ませんでした。出力：${this.seen.join(' | ')}`)),
        20_000,
      );
      this.waiting.push({
        test,
        done: (line) => {
          clearTimeout(timer);
          done(line);
        },
      });
    });
  }
}

function stop(child: ChildProcess): Promise<void> {
  return new Promise((done) => {
    if (child.exitCode !== null || child.signalCode !== null) return done();
    child.once('exit', () => done());
    child.kill(process.platform === 'win32' ? undefined : 'SIGINT');
  });
}

export class FakeDestination {
  private constructor(
    readonly port: number,
    private readonly child: ChildProcess,
  ) {}

  static async start(mode: 'accept' | 'reject-publish'): Promise<FakeDestination> {
    const port = await freePort();
    const child = spawn(FAKE, [String(port), mode], { stdio: ['ignore', 'pipe', 'inherit'] });
    const lines = new Lines(child);
    await lines.next((line) => line === 'ready', '偽の配信先の ready');
    return new FakeDestination(port, child);
  }

  get url(): string {
    return `rtmp://127.0.0.1:${this.port}/live`;
  }

  stop(): Promise<void> {
    return stop(this.child);
  }
}

export class App {
  private constructor(
    readonly admin: number,
    readonly ingest: number,
    readonly dataDir: string,
    private readonly child: ChildProcess,
    private readonly lines: Lines,
  ) {}

  /// `upgraded` は、前のバージョンの設定ファイルから始める（始め方は「自動」に引き継がれる）。
  /// `fresh` は、入れたばかりのときにアプリが書くのと同じ内容から始める（始め方は「手動」）。
  static async start(from: 'upgraded' | 'fresh'): Promise<App> {
    const dataDir = mkdtempSync(join(tmpdir(), 'splitfeed-e2e-'));
    const admin = await freePort();
    const ingest = await freePort();
    // ほかとぶつからないポートにする。ほかの値は、アプリが初回に書く内容と同じ。
    const shape =
      from === 'upgraded' ? { version: 1 } : { version: 2, start_mode: 'manual', sets: [], active_set: null };
    writeFileSync(
      join(dataDir, 'config.json'),
      JSON.stringify({
        ...shape,
        ingest: { addr: `127.0.0.1:${ingest}`, app_name: 'live' },
        admin_addr: `127.0.0.1:${admin}`,
        limits: {
          max_destinations: 8,
          queue_max_bytes: 33554432,
          queue_max_age_ms: 1500,
          global_budget_bytes: 268435456,
          max_message_size: 16777216,
          connect_timeout_ms: 10000,
          write_timeout_ms: 5000,
          backoff_max_ms: 30000,
          drain_timeout_ms: 5000,
        },
        destinations: [],
      }),
    );
    const child = spawn(APP, ['--headless'], {
      env: { ...process.env, SPLITFEED_DATA_DIR: dataDir },
      stdio: ['pipe', 'pipe', 'inherit'],
    });
    const lines = new Lines(child);
    await lines.next((line) => line.startsWith('ready '), 'アプリの ready');
    return new App(admin, ingest, dataDir, child, lines);
  }

  get origin(): string {
    return `http://127.0.0.1:${this.admin}`;
  }

  /// 管理画面を開くためのファイルを作らせ、その場所を受け取る（トレイの「管理画面を開く」と同じ）。
  async dashboardFile(): Promise<string> {
    const answer = this.lines.next((line) => line.startsWith('open '), 'open の返事');
    this.child.stdin?.write('open\n');
    return (await answer).slice('open '.length);
  }

  async stop(): Promise<void> {
    this.child.stdin?.write('quit\n');
    await stop(this.child);
  }
}

/// 作り物の映像と音声（H.264 + AAC）を、OBS の代わりに送り続ける。
/// `keyframeEvery` は、キーフレームを何フレームごとに入れるか（毎秒30フレーム）。
export function publish(ingest: number, key: string, keyframeEvery = 30): ChildProcess {
  return spawn(
    FFMPEG,
    [
      '-hide_banner', '-nostdin', '-loglevel', 'error', '-re',
      '-f', 'lavfi', '-i', 'testsrc2=size=1280x720:rate=30',
      '-f', 'lavfi', '-i', 'sine=frequency=440:sample_rate=44100',
      '-c:v', 'libx264', '-preset', 'ultrafast', '-g', String(keyframeEvery), '-keyint_min', String(keyframeEvery), '-sc_threshold', '0', '-bf', '0', '-b:v', '1500k',
      '-pix_fmt', 'yuv420p', '-c:a', 'aac', '-b:a', '96k',
      '-f', 'flv', `rtmp://127.0.0.1:${ingest}/live/${key}`,
    ],
    { stdio: ['ignore', 'ignore', 'inherit'] },
  );
}

export function stopProcess(child: ChildProcess): Promise<void> {
  return stop(child);
}
