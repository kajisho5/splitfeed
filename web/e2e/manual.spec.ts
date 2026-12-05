// 入れたばかりの状態（ボタンを押してから送る）で、はじめての設定から配信の終了までを確かめる。
// 名前はすべて架空（あおぞら動画、みなと配信、ひかりライブ）。

import { expect, test, type Page } from '@playwright/test';
import type { ChildProcess } from 'node:child_process';
import { mkdirSync, readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { App, FakeDestination, publish, stopProcess } from './app';

const SHOTS = process.env.SPLITFEED_SHOTS;

let app: App;
let aozora: FakeDestination;
let minato: FakeDestination;
let hikari: FakeDestination;
let ffmpeg: ChildProcess | null = null;
let page: Page;
/// 保存するキーと、その場だけのキー。どこにも出てこないことを確かめるのに使う。
const SAVED_KEY = 'sk-e2e-manual-saved-0123456789';
const ONE_TIME_KEY = 'sk-e2e-manual-one-time-9876543210';

test.describe.configure({ mode: 'serial' });

test.beforeAll(async ({ browser }) => {
  app = await App.start('fresh');
  aozora = await FakeDestination.start('accept');
  minato = await FakeDestination.start('accept');
  hikari = await FakeDestination.start('accept');
  page = await (await browser.newContext({ locale: 'ja-JP' })).newPage();
  await page.goto(pathToFileURL(await app.dashboardFile()).href);
});

test.afterAll(async () => {
  if (ffmpeg) await stopProcess(ffmpeg);
  await app?.stop();
  await aozora?.stop();
  await minato?.stop();
  await hikari?.stop();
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

const group = () => page.getByTestId('group-landscape');
const row = (name: string) => group().locator('.dest', { hasText: name });
const sentKbps = async (name: string) =>
  Number((await row(name).locator('.v').first().innerText()).replace(/\D/g, ''));

test('配信先が無いときは、はじめての設定を出す', async () => {
  const first = page.getByTestId('first-run');
  await expect(first.getByRole('heading', { name: 'はじめての設定' })).toBeVisible();
  await expect(first.locator('code')).toHaveText(`rtmp://127.0.0.1:${app.ingest}/live`);
  await expect(first.getByRole('link', { name: '配信先を足す' })).toBeVisible();
  await shot('20-first-run-1280');
  await expectNoOverflow();
  await page.setViewportSize({ width: 390, height: 844 });
  await expectNoOverflow();
  await shot('20-first-run-390');
  await page.setViewportSize({ width: 1280, height: 800 });
});

test('サービスを選ぶと目安が入り、キーが毎回変わる配信先はキーを保存しない', async () => {
  // ひな形を選ぶと、公式の資料で確かめられた接続先が入る。
  await page.getByTestId('first-run').getByRole('link', { name: '配信先を足す' }).click();
  await page.getByLabel('サービス').selectOption({ label: 'Twitch' });
  await expect(page.getByLabel('接続先（サーバーURL）')).toHaveValue(/^rtmps:\/\/.+:443\/app$/);
  await expect(page.getByText('Twitchの接続先を入れました。')).toBeVisible();
  await shot('21-destination-service-1280');
  // テストでは、偽の配信先へ向ける。
  await page.getByLabel('表示名').fill('あおぞら動画');
  await page.getByLabel('接続先（サーバーURL）').fill(aozora.url);
  await page.getByLabel('ストリームキー', { exact: true }).fill(SAVED_KEY);
  await page.getByRole('button', { name: '保存' }).click();
  await expect(page.locator('td .name', { hasText: 'あおぞら動画' })).toBeVisible();

  await page.goto(`${app.origin}/#/destinations/new`);
  await page.getByLabel('表示名').fill('みなと配信');
  await page.getByLabel('接続先（サーバーURL）').fill(minato.url);
  await page.getByLabel('ストリームキー', { exact: true }).fill(SAVED_KEY);
  await page.getByRole('button', { name: '保存' }).click();
  await expect(page.locator('td .name', { hasText: 'みなと配信' })).toBeVisible();

  await page.goto(`${app.origin}/#/destinations/new`);
  await page.getByLabel('表示名').fill('ひかりライブ');
  await page.getByLabel('接続先（サーバーURL）').fill(hikari.url);
  await page.getByLabel('配信のたびにキーが変わる（始めるときに入れる）').check();
  await expect(page.getByLabel('ストリームキー', { exact: true })).toHaveCount(0);
  await page.getByRole('button', { name: '保存' }).click();
  const added = page.locator('tr', { hasText: 'ひかりライブ' });
  await expect(added.getByText('キーは毎回')).toBeVisible();
  await expect(added.getByText('キーがありません')).toHaveCount(0);
});

test('配信セットを作って、入れる配信先を絞れる', async () => {
  await page.getByRole('button', { name: 'セットを足す' }).click();
  await page.getByLabel('セットの名前').fill('ふだん');
  await page.getByRole('button', { name: '作る' }).click();
  const box = (name: string) => page.getByLabel(`ふだんに${name}を入れる`);
  await expect(box('あおぞら動画')).toBeChecked();
  await box('みなと配信').uncheck();
  await expect(box('みなと配信')).not.toBeChecked();
  await expect(box('ひかりライブ')).toBeChecked();
  await shot('22-sets-1280');
  await expectNoOverflow();
  await page.setViewportSize({ width: 390, height: 844 });
  await expectNoOverflow();
  await shot('22-sets-390');
  await page.setViewportSize({ width: 1280, height: 800 });

  // 中継の画面で、使うセットを選ぶ。
  await page.goto(`${app.origin}/#/relay`);
  await expect(page.getByText('OBS から映像が届くと、ここから配信を始められます。')).toBeVisible();
  await page.getByLabel('配信セット').selectOption({ label: '配信セット：ふだん' });
  await expect(page.getByLabel('配信セット')).toHaveValue(/.+/);
});

test('OBS から届いても、押すまでは送らない。確認の結果は入力の下に出る', async () => {
  await page.goto(`${app.origin}/#/inputs`);
  await page.getByRole('button', { name: 'キーを作り直す' }).first().click();
  await page.getByRole('button', { name: '作り直す', exact: true }).click();
  await page.getByRole('button', { name: '表示する' }).click();
  const key = (await page.getByTestId('key-landscape').textContent()) ?? '';
  // キーフレームを4秒ごとにして送る（あおぞら動画のひな形の目安は2秒）。
  ffmpeg = publish(app.ingest, key, 120);

  await page.goto(`${app.origin}/#/relay`);
  await expect(group().getByText('OBSから受信中')).toBeVisible();
  await expect(row('あおぞら動画').getByText('開始待ち')).toBeVisible();
  await expect(row('みなと配信').getByText('このセットでは送りません')).toBeVisible();
  await expect(row('ひかりライブ').getByText('キー待ち')).toBeVisible();

  const checks = page.getByTestId('checks-landscape');
  await expect(checks.getByText('1280×720')).toBeVisible();
  await expect(checks.getByText('4.0秒ごと')).toBeVisible({ timeout: 30_000 });
  await expect(
    checks.getByText('あおぞら動画の目安は2秒以下です。OBS の「キーフレーム間隔」を 2 にしてください。'),
  ).toBeVisible();
  await expect(page.getByText('確認することが1件あります。このまま始めることもできます。')).toBeVisible();
  await expect(page.getByRole('button', { name: '1件に配信を始める' })).toBeVisible();
  // スイッチが開いている：どこにも送っていない。
  for (const name of ['あおぞら動画', 'みなと配信', 'ひかりライブ']) expect(await sentKbps(name)).toBe(0);
  await expect(page.getByRole('button', { name: '配信を終える' })).toHaveCount(0);
  await shot('23-ready-1280');
  await expectNoOverflow();
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(page.getByRole('button', { name: '1件に配信を始める' })).toBeInViewport();
  await expectNoOverflow();
  await shot('23-ready-390');
  await page.setViewportSize({ width: 1280, height: 800 });
});

test('ボタンで始まり、キー待ちとセット外の配信先は後から始められる', async () => {
  await page.getByRole('button', { name: '1件に配信を始める' }).click();
  await expect(row('あおぞら動画').getByText('配信中')).toBeVisible();
  await expect.poll(() => sentKbps('あおぞら動画')).toBeGreaterThan(300);
  // ほかの2つは、まだ送っていない。
  await expect(row('みなと配信').getByText('このセットでは送りません')).toBeVisible();
  await expect(row('ひかりライブ').getByText('キー待ち')).toBeVisible();
  expect(await sentKbps('みなと配信')).toBe(0);
  // 配信中は、セットを切り替えられない。
  await expect(page.getByLabel('配信セット')).toBeDisabled();
  // 送り始めたあとも、注意は入力の所に残る。
  await expect(group().getByText(/あおぞら動画の目安は2秒以下です。/)).toBeVisible();
  await shot('24-live-late-1280');
  await expectNoOverflow();

  const field = row('ひかりライブ').getByLabel('今回のストリームキー');
  await expect(row('ひかりライブ').getByRole('button', { name: 'この配信先を始める' })).toBeDisabled();
  await field.fill(ONE_TIME_KEY);
  await row('ひかりライブ').getByRole('button', { name: 'この配信先を始める' }).click();
  await expect(row('ひかりライブ').getByText('配信中')).toBeVisible({ timeout: 30_000 });
  await expect(field).toHaveCount(0);

  await row('みなと配信').getByRole('button', { name: 'この配信先も始める' }).click();
  await expect(row('みなと配信').getByText('配信中')).toBeVisible({ timeout: 30_000 });
  await expect.poll(() => sentKbps('みなと配信')).toBeGreaterThan(300);
  await page.setViewportSize({ width: 390, height: 844 });
  await expectNoOverflow();
  await shot('25-live-390');
  await page.setViewportSize({ width: 1280, height: 800 });
});

test('配信中は、始め方を変えられない', async () => {
  await page.goto(`${app.origin}/#/destinations`);
  await page.getByLabel('OBS が送り始めたら、すぐ配信先へ送る').click();
  await expect(page.getByText('配信中は変えられません。配信を終えてから、もう一度試してください。')).toBeVisible();
  await expect(page.getByLabel('ボタンを押してから送る')).toBeChecked();
  await page.goto(`${app.origin}/#/relay`);
});

test('配信を終えると、入力は受けたまま、配信先は待ちに戻る', async () => {
  await page.getByRole('button', { name: '配信を終える' }).click();
  await expect(page.getByText('すべての配信先への送りを止めます。OBS からの入力は切りません。')).toBeVisible();
  await page.getByRole('button', { name: '終える', exact: true }).click();
  await expect(row('あおぞら動画').getByText('開始待ち')).toBeVisible();
  await expect(row('みなと配信').getByText('このセットでは送りません')).toBeVisible();
  // その場だけのキーは忘れているので、もう一度キー待ちになる。
  await expect(row('ひかりライブ').getByText('キー待ち')).toBeVisible();
  await expect(group().getByText('OBSから受信中')).toBeVisible();
  await expect(page.getByRole('button', { name: '1件に配信を始める' })).toBeVisible();
  await expect(page.getByLabel('配信セット')).toBeEnabled();
});

test('キーは、画面にも、置き場のどのファイルにも残らない', async () => {
  expect(await page.content()).not.toContain(ONE_TIME_KEY);
  // 記録は1秒ごとに書かれる。終了の出来事が書かれるのを待つ。
  const logs = () => filesUnder(join(app.dataDir, 'logs')).map((path) => readFileSync(path, 'utf8')).join('');
  await expect.poll(logs).toContain('"kind":"event"');
  for (const path of filesUnder(app.dataDir)) {
    const text = readFileSync(path, 'utf8');
    expect(text, path).not.toContain(ONE_TIME_KEY);
    expect(text, path).not.toContain(SAVED_KEY);
  }
  const state = await page.request.get(`${app.origin}/api/state`);
  expect(await state.text()).not.toContain(ONE_TIME_KEY);
});
