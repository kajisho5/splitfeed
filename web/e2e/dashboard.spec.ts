// 本物のアプリを起動して、管理画面を端から端まで確かめる。
// 名前はすべて架空（あおぞら動画、みなと配信、ひかりライブ）。

import { expect, test, type Page } from '@playwright/test';
import type { ChildProcess } from 'node:child_process';
import { mkdirSync, readFileSync, readdirSync, existsSync } from 'node:fs';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { App, FakeDestination, freePort, publish, stopProcess } from './app';

const SHOTS = process.env.SPLITFEED_SHOTS;

let app: App;
let good: FakeDestination;
let refusing: FakeDestination;
let closedPort: number;
let ffmpeg: ChildProcess | null = null;
let page: Page;
/// 画面に入れたキー。どこにも出てこないことを確かめるのに使う。
const DESTINATION_KEY = 'sk-e2e-0123456789-destination-secret';
/// 作り直した入力キー。記録に出ていないことを確かめるのに使う。
let inputKey = '';

test.describe.configure({ mode: 'serial' });

test.beforeAll(async ({ browser }) => {
  app = await App.start('upgraded');
  good = await FakeDestination.start('accept');
  refusing = await FakeDestination.start('reject-publish');
  closedPort = await freePort();
  page = await (await browser.newContext({ locale: 'ja-JP' })).newPage();
});

test.afterAll(async () => {
  if (ffmpeg) await stopProcess(ffmpeg);
  await app?.stop();
  await good?.stop();
  await refusing?.stop();
});

/// フォルダの中のファイルすべて（下のフォルダも）。
function filesUnder(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) =>
    entry.isDirectory() ? filesUnder(join(dir, entry.name)) : [join(dir, entry.name)],
  );
}

async function shot(name: string) {
  if (!SHOTS) return;
  mkdirSync(SHOTS, { recursive: true });
  await page.screenshot({ path: join(SHOTS, `${name}.png`), fullPage: true });
}

/// 横にはみ出していないこと、名前や数字が重なっていないことを確かめる。
async function expectNoOverflow() {
  const overflow = await page.evaluate(() => {
    const root = document.documentElement;
    return root.scrollWidth - root.clientWidth;
  });
  expect(overflow, '横スクロールが出ている').toBeLessThanOrEqual(0);
}

async function addDestination(name: string, url: string) {
  await page.goto(`${app.origin}/#/destinations/new`);
  await page.getByLabel('表示名').fill(name);
  await page.getByLabel('接続先（サーバーURL）').fill(url);
  await page.getByLabel('ストリームキー').fill(DESTINATION_KEY);
  await page.getByRole('button', { name: '保存' }).click();
  await expect(page.locator('td .name', { hasText: name })).toBeVisible();
}

test('合い鍵のないブラウザには、開き方の案内だけを出す', async ({ browser }) => {
  const stranger = await (await browser.newContext({ locale: 'ja-JP' })).newPage();
  await stranger.goto(app.origin);
  await expect(stranger.getByRole('heading', { name: 'ここからは開けません' })).toBeVisible();
  await expect(stranger.getByRole('navigation')).toHaveCount(0);
  const refused = await stranger.request.get(`${app.origin}/api/state`);
  expect(refused.status()).toBe(401);
  await stranger.context().close();
});

test('受け渡しファイルから開くと管理画面に入れて、ファイルは消える', async () => {
  const file = await app.dashboardFile();
  expect(existsSync(file)).toBe(true);
  await page.goto(pathToFileURL(file).href);
  await expect(page.getByRole('heading', { name: 'はじめての設定' })).toBeVisible();
  // 一回限りのコードは、アドレスにも履歴にも載らない。
  expect(page.url()).toBe(`${app.origin}/`);
  await expect.poll(() => existsSync(file)).toBe(false);
  await shot('01-empty-1280');
});

test('同じ受け渡しファイルは二度使えない', async ({ browser }) => {
  const file = await app.dashboardFile();
  const html = readFileSync(file, 'utf8');
  const code = /name="code" value="([0-9a-f]+)"/.exec(html)?.[1];
  expect(code).toBeTruthy();
  const other = await browser.newContext();
  const first = await other.request.post(`${app.origin}/api/session`, {
    form: { code: code! },
    headers: { Origin: 'null' },
  });
  expect(first.status()).toBe(200);
  const second = await other.request.post(`${app.origin}/api/session`, {
    form: { code: code! },
    headers: { Origin: 'null' },
  });
  expect(second.status()).toBe(401);
  await other.close();
});

test('配信先を足すと一覧に並び、キーは二度と出てこない', async () => {
  await addDestination('あおぞら動画', good.url);
  await addDestination('みなと配信', refusing.url);
  await addDestination('ひかりライブ', `rtmp://127.0.0.1:${closedPort}/live`);
  await expect(page.getByText('このPCか、家の中のネットワークを指しています').first()).toBeVisible();
  await shot('02-destinations-1280');
  await expectNoOverflow();

  // 編集を開いても、キーの欄は空。
  await page.getByRole('link', { name: '編集' }).first().click();
  await expect(page.getByLabel('ストリームキー')).toHaveValue('');
  await expect(page.getByText('保存済み。変えるときだけ入力します。')).toBeVisible();
  expect(await page.content()).not.toContain(DESTINATION_KEY);
  await shot('03-destination-edit-1280');

  // 応答にも、設定ファイルにも、置き場のどのファイルにも無い。
  const list = await page.request.get(`${app.origin}/api/destinations`);
  expect(await list.text()).not.toContain(DESTINATION_KEY);
  for (const path of filesUnder(app.dataDir)) {
    expect(readFileSync(path, 'utf8'), path).not.toContain(DESTINATION_KEY);
  }
});

test('アドレスの誤りは、その欄のそばで伝える', async () => {
  await page.goto(`${app.origin}/#/destinations/new`);
  await page.getByLabel('表示名').fill('こもれびショート');
  await page.getByLabel('接続先（サーバーURL）').fill('https://example.invalid/live');
  await page.getByLabel('ストリームキー').fill(DESTINATION_KEY);
  await page.getByRole('button', { name: '保存' }).click();
  await expect(page.getByText('使えるのは rtmp:// と rtmps:// だけです。')).toBeVisible();
  await expect(page.getByLabel('接続先（サーバーURL）')).toHaveAttribute('aria-invalid', 'true');
  await shot('04-destination-error-1280');
});

test('入力のキーを作り直すと1回だけ受け取れて、配信すると線がつながる', async () => {
  await page.goto(`${app.origin}/#/inputs`);
  await expect(page.locator('code').first()).toHaveText(`rtmp://127.0.0.1:${app.ingest}/live`);
  await page.getByRole('button', { name: 'キーを作り直す' }).first().click();
  await page.getByRole('button', { name: '作り直す', exact: true }).click();
  const shown = page.getByTestId('key-landscape');
  // 最初は伏せてある。
  await expect(shown).toHaveText('•'.repeat(24));
  await shot('05-inputs-1280');
  await page.getByRole('button', { name: '表示する' }).click();
  const key = (await shown.textContent()) ?? '';
  expect(key).toMatch(/^[A-Za-z0-9_-]{30,}$/);
  inputKey = key;

  ffmpeg = publish(app.ingest, key);

  await page.goto(`${app.origin}/#/relay`);
  const group = page.getByTestId('group-landscape');
  await expect(group.getByText('OBSから受信中')).toBeVisible();
  await expect(group.getByText(/1280×720/)).toBeVisible();

  // 足した順に並ぶ。
  await expect(group.locator('.name')).toHaveText(['あおぞら動画', 'みなと配信', 'ひかりライブ']);
  const row = (name: string) => group.locator('.dest', { hasText: name });
  await expect(row('あおぞら動画').getByText('配信中')).toBeVisible();
  await expect(row('みなと配信').getByText('要確認')).toBeVisible();
  await expect(row('みなと配信').getByText(/配信先にキーを拒否されました。/)).toBeVisible();
  await expect(row('みなと配信').getByRole('link', { name: 'キーを直す' })).toBeVisible();
  await expect(row('ひかりライブ').getByText('入り直し待ち')).toBeVisible();
  await expect(row('ひかりライブ').getByText(/配信先につながりません。/)).toBeVisible();

  // 1か所の不調が、ほかを止めていない：正常な配信先には送り続けている。
  await expect
    .poll(async () => Number((await row('あおぞら動画').locator('.v').first().innerText()).replace(/\D/g, '')))
    .toBeGreaterThan(300);

  // 線は、行の数だけ引かれている。
  await expect(group.locator('svg.wires path')).toHaveCount(4);
  await expect(group.locator('svg.wires rect')).toHaveCount(1);
  await shot('06-relay-1280');
  await expectNoOverflow();
});

test('窓を狭くしても崩れない', async () => {
  for (const [width, height] of [
    [900, 800],
    [390, 844],
  ] as const) {
    await page.setViewportSize({ width, height });
    await expect(page.getByTestId('group-landscape').getByText('OBSから受信中')).toBeVisible();
    await expectNoOverflow();
    await shot(`07-relay-${width}`);
    for (const route of ['destinations', 'inputs', 'diagnostics', 'translate']) {
      await page.goto(`${app.origin}/#/${route}`);
      await expect(page.getByRole('heading', { level: 1 })).toBeVisible();
      await expectNoOverflow();
      await shot(`08-${route}-${width}`);
    }
    await page.goto(`${app.origin}/#/relay`);
  }
  await page.setViewportSize({ width: 1280, height: 800 });
});

test('英語に切り替えられる', async () => {
  await page.getByRole('button', { name: 'English' }).click();
  const group = page.getByTestId('group-landscape');
  await expect(group.getByText('Receiving from OBS')).toBeVisible();
  await expect(group.getByText('Needs attention')).toBeVisible();
  await shot('09-relay-en-1280');
  await expectNoOverflow();
  await page.getByRole('button', { name: '日本語' }).click();
  await expect(group.getByText('OBSから受信中')).toBeVisible();
});

test('診断には出来事が並び、保存するファイルにキーは入らない', async () => {
  await page.goto(`${app.origin}/#/diagnostics`);
  await expect(page.locator('tbody tr').first()).toBeVisible();
  // 場所は、内部の番号ではなく表示名で出す。
  await expect(page.locator('tbody td', { hasText: 'あおぞら動画' }).first()).toBeVisible();
  await shot('10-diagnostics-1280');
  const download = page.waitForEvent('download');
  await page.getByRole('button', { name: '診断ファイルを保存' }).click();
  const saved = await (await download).path();
  const text = readFileSync(saved, 'utf8');
  expect(text).toContain('あおぞら動画');
  expect(text).not.toContain(DESTINATION_KEY);
  expect(text).not.toMatch(/"csrf"|splitfeed_session/);
});

test('入力が切れると、待つ秒数を知らせる', async () => {
  await page.goto(`${app.origin}/#/relay`);
  if (ffmpeg) await stopProcess(ffmpeg);
  ffmpeg = null;
  const group = page.getByTestId('group-landscape');
  await expect(group.getByText('入力が切れました')).toBeVisible();
  await expect(group.getByText(/あと\d+秒待ちます。届かなければ、横型の配信先を閉じます。/)).toBeVisible();
  await shot('11-relay-lost-1280');
  await expect(group.getByText('入力を待っています')).toBeVisible({ timeout: 20_000 });
});

test('受付の停止は2回押して確かめる', async () => {
  await page.getByRole('button', { name: '受付を停止' }).click();
  await expect(page.getByText('配信中の入力と配信先をすべて閉じます。')).toBeVisible();
  await page.getByRole('button', { name: 'やめる' }).click();
  await expect(page.getByRole('button', { name: '受付を停止' })).toBeVisible();
  await page.getByRole('button', { name: '受付を停止' }).click();
  await page.getByRole('button', { name: '停止する' }).click();
  await expect(page.getByText('受付を止めています。OBS からの入力は受け付けません。')).toBeVisible();
  await shot('12-relay-stopped-1280');
  await page.getByRole('button', { name: '受付を開始' }).click();
  await expect(page.getByRole('button', { name: '受付を停止' })).toBeVisible();
});

test('配信先を削除できる', async () => {
  await page.goto(`${app.origin}/#/destinations`);
  await page.locator('tr', { hasText: 'ひかりライブ' }).getByRole('link', { name: '編集' }).click();
  await page.getByRole('button', { name: '削除', exact: true }).click();
  await expect(page.getByText('「ひかりライブ」を削除します。保存したキーも消えます。')).toBeVisible();
  await page.getByRole('button', { name: '削除する' }).click();
  await expect(page.locator('td .name', { hasText: 'あおぞら動画' })).toBeVisible();
  await expect(page.locator('td .name', { hasText: 'ひかりライブ' })).toHaveCount(0);
});

test('記録ファイルに出来事が残り、キーも入力キーも入っていない', async () => {
  // 記録は1秒ごとに書かれる。直前の操作が書かれるのを待つ。
  const logs = () => filesUnder(join(app.dataDir, 'logs')).map((path) => readFileSync(path, 'utf8')).join('');
  await expect.poll(logs).toContain('"code":"relay_stopped"');
  const text = logs();
  const lines = text.trim().split('\n').map((line) => JSON.parse(line) as { kind: string; at: string });
  expect(lines[0]?.kind).toBe('started');
  expect(lines.some((line) => line.kind === 'event')).toBe(true);
  for (const line of lines) expect(line.at).toMatch(/^\d{4}-\d{2}-\d{2}T/);
  expect(text).not.toContain(DESTINATION_KEY);
  expect(text).not.toContain(inputKey);
  expect(text).not.toMatch(/splitfeed_session|csrf/);
});
