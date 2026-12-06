// 録画、「ここ切り抜き」の印、回線チェック、配信レポート、設定を、本物のアプリで確かめる。
// 名前はすべて架空（あおぞら動画、みなと配信）。

import { expect, test, type Page } from '@playwright/test';
import type { ChildProcess } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, readdirSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { App, FakeDestination, freePort, publish, stopProcess } from './app';

const SHOTS = process.env.SPLITFEED_SHOTS;

let app: App;
let aozora: FakeDestination;
/// だれも聞いていないポート。「つながりません」を出すのに使う。
let deadPort: number;
let ffmpeg: ChildProcess | null = null;
let page: Page;
let videos: string;
/// 保存するキー。レポートにも、印のファイルにも出てこないことを確かめる。
const SAVED_KEY = 'sk-e2e-recording-0123456789';

test.describe.configure({ mode: 'serial' });

test.beforeAll(async ({ browser }) => {
  app = await App.start('fresh');
  aozora = await FakeDestination.start('accept');
  deadPort = await freePort();
  videos = join(app.dataDir, 'videos');
  const context = await browser.newContext({
    locale: 'ja-JP',
    permissions: ['clipboard-read', 'clipboard-write'],
  });
  page = await context.newPage();
  await page.goto(pathToFileURL(await app.dashboardFile()).href);
});

test.afterAll(async () => {
  if (ffmpeg) await stopProcess(ffmpeg);
  await app?.stop();
  await aozora?.stop();
});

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

async function expectNoOverflow() {
  const overflow = await page.evaluate(() => {
    const root = document.documentElement;
    return root.scrollWidth - root.clientWidth;
  });
  expect(overflow, '横スクロールが出ている').toBeLessThanOrEqual(0);
}

/// 幅1280と390の両方で、はみ出しが無いことを確かめて、絵を残す。
async function bothWidths(name: string) {
  await expectNoOverflow();
  await shot(`${name}-1280`);
  await page.setViewportSize({ width: 390, height: 844 });
  await expectNoOverflow();
  await shot(`${name}-390`);
  await page.setViewportSize({ width: 1280, height: 800 });
}

const group = () => page.getByTestId('group-landscape');
const row = (name: string) => group().locator('.dest', { hasText: name });
const recording = () => page.getByTestId('recording-landscape');

async function addDestination(name: string, url: string) {
  await page.goto(`${app.origin}/#/destinations/new`);
  await page.getByLabel('表示名').fill(name);
  await page.getByLabel('接続先（サーバーURL）').fill(url);
  await page.getByLabel('ストリームキー', { exact: true }).fill(SAVED_KEY);
  await page.getByRole('button', { name: '保存' }).click();
  await expect(page.locator('td .name', { hasText: name })).toBeVisible();
}

test('設定：録画の置き場所と、通知の入り切りを保存する', async () => {
  await addDestination('あおぞら動画', aozora.url);
  await addDestination('みなと配信', `rtmp://127.0.0.1:${deadPort}/live`);

  await page.getByRole('link', { name: '設定', exact: true }).click();
  await expect(page.getByRole('heading', { name: '設定', exact: true })).toBeVisible();
  // 決めていないうちは、データの置き場の中の recordings を使う。
  await expect(page.getByLabel('置き場所')).toHaveValue(join(app.dataDir, 'recordings'));
  await expect(page.getByTestId('rec-free')).toContainText('空きが 5 GB を切ったら');

  // フルパスでない場所は断る。
  await page.getByLabel('置き場所').fill('videos');
  await page.getByRole('button', { name: '置き場所を保存' }).click();
  await expect(page.getByText('フォルダの場所は、ドライブ名や「/」から始まる書き方で入れてください。')).toBeVisible();

  await page.getByLabel('置き場所').fill(videos);
  await page.getByRole('button', { name: '置き場所を保存' }).click();
  await expect(page.getByText('保存しました。')).toBeVisible();
  await page.getByLabel('配信を始めたら、録画も始める').check();
  await page.getByLabel('OBS からの入力が切れた').uncheck();

  // この起動の仕方（画面なし）では、PC の通知は出せない。押せないことを、理由と一緒に見せる。
  await expect(page.getByText('この起動の仕方では、PC の通知を出せません。')).toBeVisible();
  await expect(page.getByRole('button', { name: 'ためしに通知を出す' })).toBeDisabled();

  // 開き直しても残っている。
  await page.reload();
  await expect(page.getByLabel('置き場所')).toHaveValue(videos);
  await expect(page.getByLabel('配信を始めたら、録画も始める')).toBeChecked();
  await expect(page.getByLabel('OBS からの入力が切れた')).not.toBeChecked();
  await expect(page.getByLabel('録画が止まった')).toBeChecked();
  await bothWidths('30-settings');
});

test('準備中に回線を確かめると、配信先ごとに結果が出る', async () => {
  await page.goto(`${app.origin}/#/inputs`);
  await page.getByRole('button', { name: 'キーを作り直す' }).first().click();
  await page.getByRole('button', { name: '作り直す', exact: true }).click();
  await page.getByRole('button', { name: '表示する' }).click();
  const key = (await page.getByTestId('key-landscape').textContent()) ?? '';
  ffmpeg = publish(app.ingest, key.trim());

  await page.goto(`${app.origin}/#/relay`);
  await expect(page.getByRole('button', { name: '2件に配信を始める' })).toBeVisible();
  // 必要な上りの目安：入力の量 × 送る配信先の数。
  await expect(page.getByTestId('need')).toContainText('× 2件');
  await expect(page.getByTestId('need')).toContainText('上りの速さそのものは測りません');

  await page.getByTestId('line-check').click();
  await expect(row('あおぞら動画').getByText(/^つながります（応答 [\d,]+ ミリ秒）$/)).toBeVisible();
  await expect(row('みなと配信').getByText('つながりません：配信先につながりません。')).toBeVisible();
  await expect(row('みなと配信').getByRole('link', { name: '接続先を直す' })).toBeVisible();
  await expect(page.getByTestId('line-check')).toHaveText('回線を確かめ直す');
  // まだ送っていない。
  await expect(row('あおぞら動画').getByText('開始待ち')).toBeVisible();
  await bothWidths('31-line-check');
});

test('配信を始めると録画も始まり、印を付けられる', async () => {
  await page.getByRole('button', { name: '2件に配信を始める' }).click();
  await expect(row('あおぞら動画').getByText('配信中')).toBeVisible();
  // 録画は、配信先と同じ線の先の行に出る。
  await expect(recording().getByText('録画中')).toBeVisible();
  await expect(recording().locator('.path')).toHaveText(/^splitfeed-\d{8}-\d{6}-landscape\.flv$/);
  // 送り始めたら、下見の結果は片づく。
  await expect(page.getByText(/^つながります/)).toHaveCount(0);
  await expect(page.getByTestId('line-check')).toHaveCount(0);

  // 書いた量と経過が進む。
  await expect
    .poll(async () => (await recording().locator('.v').nth(1).innerText()).trim(), { timeout: 20_000 })
    .toMatch(/^00:0[3-9]$/);

  await page.getByRole('button', { name: 'ここ切り抜き' }).click();
  await expect(page.getByText('印を付けました（1件め）')).toBeVisible();
  await expect(recording().locator('.v').nth(2)).toHaveText(/^1\s*件$/);
  // つながらない配信先は入り直しを続け、ほかは止まらない。
  await expect(row('みなと配信').getByText('入り直し待ち')).toBeVisible();
  await expect(row('あおぞら動画').getByText('配信中')).toBeVisible();
  await bothWidths('32-live-recording');
});

test('配信を終えるとレポートができ、録画と印のファイルが残る', async () => {
  await page.getByRole('button', { name: '録画を止める' }).click();
  await expect(recording()).toHaveCount(0);
  await page.getByRole('button', { name: '配信を終える' }).click();
  await page.getByRole('button', { name: '終える', exact: true }).click();
  await expect(row('あおぞら動画').getByText('開始待ち')).toBeVisible();
  // 受けているあいだは、いつでも録画を始められる。
  await expect(page.getByRole('button', { name: '録画を始める' })).toBeVisible();

  const flv = readdirSync(videos).filter((name) => name.endsWith('.flv'));
  expect(flv).toHaveLength(1);
  expect(statSync(join(videos, flv[0])).size).toBeGreaterThan(100_000);
  const markers = readFileSync(join(videos, flv[0].replace(/\.flv$/, '.markers.txt')), 'utf8');
  expect(markers).toMatch(/^00:00:\d\d\n$/);

  await page.getByRole('link', { name: 'レポート', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'レポート', exact: true })).toBeVisible();
  const summary = page.getByTestId('report-summary');
  await expect(summary.locator('div', { hasText: '配信先' }).locator('dd')).toHaveText(/^2\s*件$/);
  await expect(summary.locator('div', { hasText: '印' }).locator('dd')).toHaveText(/^1\s*件$/);
  const table = page.getByTestId('report-destinations');
  await expect(table.locator('tr', { hasText: 'あおぞら動画' })).toBeVisible();
  // 一度もつながらなかった配信先は、そのまま終わったと書く。
  await expect(table.locator('tr', { hasText: 'みなと配信' })).toContainText('入り直しの途中で終わりました。');
  const happenings = page.getByTestId('report-happenings');
  await expect(happenings).toContainText('あおぞら動画 へ送り始めた');
  await expect(happenings).toContainText('録画（横型）を始めた');
  await expect(happenings).toContainText('録画（横型）を止めた');
  await expect(page.getByTestId('report-markers').locator('dt')).toHaveText(/^0:00:\d\d$/);
  await expect(page.getByTestId('report-recordings')).toContainText(flv[0]);
  // 画面なしの起動では、フォルダを開くボタンは出さない。
  await expect(page.getByRole('button', { name: '録画のフォルダを開く' })).toHaveCount(0);

  await page.getByRole('button', { name: '文字でコピー' }).click();
  await expect(page.getByText('コピーしました')).toBeVisible();
  const copied = await page.evaluate(() => navigator.clipboard.readText());
  expect(copied).toContain('SPLITFEED 配信レポート');
  expect(copied).toContain('あおぞら動画：送った時間');
  expect(copied).toContain(flv[0]);
  expect(copied).not.toContain(SAVED_KEY);
  expect(copied).not.toContain(String(aozora.port));
  await bothWidths('33-report');

  // 保存したレポートと印のファイルに、キーとアドレスが入っていない。
  const reports = join(app.dataDir, 'reports');
  expect(existsSync(reports)).toBe(true);
  for (const file of [...filesUnder(reports), ...filesUnder(videos).filter((name) => !name.endsWith('.flv'))]) {
    const text = readFileSync(file, 'utf8');
    expect(text, file).not.toContain(SAVED_KEY);
    expect(text, file).not.toContain(`127.0.0.1:${aozora.port}`);
  }
});

test('もう1回配信すると、前のレポートは「これまでのレポート」に並ぶ', async () => {
  await page.goto(`${app.origin}/#/relay`);
  await page.getByRole('button', { name: '2件に配信を始める' }).click();
  await expect(row('あおぞら動画').getByText('配信中')).toBeVisible();
  await expect(recording().getByText('録画中')).toBeVisible();
  await page.getByRole('button', { name: '配信を終える' }).click();
  await page.getByRole('button', { name: '終える', exact: true }).click();
  await expect(row('あおぞら動画').getByText('開始待ち')).toBeVisible();
  // 配信を終えても、録画は止めるまで続く。
  await expect(recording().getByText('録画中')).toBeVisible();
  await page.getByRole('button', { name: '録画を止める' }).click();
  await expect(recording()).toHaveCount(0);

  await page.goto(`${app.origin}/#/reports`);
  const past = page.getByTestId('report-list').locator('li');
  await expect(past).toHaveCount(1);
  await past.getByRole('link', { name: '開く' }).click();
  // 開いたのは1回めのレポート（印が1件ある）。
  await expect(page.getByTestId('report-markers').locator('dd')).toHaveCount(1);
  await expect(page.getByTestId('report-list').locator('li')).toHaveCount(1);
});
