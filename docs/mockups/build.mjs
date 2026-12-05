// 見本の絵を作る。使い方：node build.mjs <書体の入った node_modules の場所> <出力先フォルダ>
// 書体は @fontsource/ibm-plex-sans-jp 5.3.1（リポジトリには入れていない）。
import { readFileSync, writeFileSync, mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { createRequire } from 'node:module';

const [fonts, outDir] = process.argv.slice(2).map(p => resolve(p));
const { chromium } = createRequire(import.meta.url)('playwright');
const template = readFileSync(new URL('./relay.html', import.meta.url), 'utf8');
const css = w => `<link rel="stylesheet" href="${pathToFileURL(join(fonts, '@fontsource/ibm-plex-sans-jp', `${w}.css`))}">`;

const live = (name, kbps, queue = '0.04') => ({ name, state: 'live', kbps, queue, retries: '0' });
const landscape = dests => ({ label: '横型の入力', live: true, kbps: '6,012', shape: '1920×1080　60fps', dests });
const portrait = dests => ({ label: '縦型の入力', live: true, kbps: '4,506', shape: '1080×1920　60fps', dests });

const scenes = {
  'A2-normal': {
    uptime: '00:42:18', memory: '41',
    pc: { tone: '', mark: 'live', text: 'PCの点検（Livecanary）：気になる点はありません' },
    inputs: [
      landscape([live('あおぞら動画 メイン', '6,010'), live('あおぞら動画 予備', '6,008', '0.06'), live('みなと配信', '6,011', '0.05')]),
      portrait([live('こもれびショート', '4,504'), live('ひかりライブ たて', '4,505', '0.03')]),
    ],
  },
  'A2-alert': {
    uptime: '00:42:18', memory: '38',
    pc: { tone: 'warn', mark: 'ring', text: 'PCの点検（Livecanary）：確認することが1件（USBの省電力が有効です）' },
    inputs: [
      landscape([
        live('あおぞら動画 メイン', '6,010'),
        { name: 'みなと配信', state: 'backoff', kbps: '0', queue: '1.50', retries: '3',
          message: '待ち行列が上限の1.5秒に達したため、この配信先だけ切断しました。4秒後に入り直します。' },
        { name: 'ひかりライブ', state: 'attention', kbps: '0', queue: '0.00', retries: '0',
          message: '配信先にキーを拒否されました。自動では再試行しません。キーを確かめてください。', actions: ['キーを直す', 'もう一度試す'] },
      ]),
      { label: '縦型の入力', live: false,
        note: 'あと7秒待ちます。届かなければ、縦型の配信先を閉じます。',
        dests: [
          { name: 'こもれびショート', state: 'noinput', kbps: '0', queue: '0.00', retries: '0' },
          { name: 'ひかりライブ たて', state: 'noinput', kbps: '0', queue: '0.00', retries: '0' },
        ] },
    ],
  },
  // 崩れの確認用：配信先8件、長い名前、長い説明
  'A2-stress': {
    uptime: '123:42:18', memory: '256',
    pc: { tone: 'stop', mark: 'square', text: 'PCの点検（Livecanary）：いま問題が起きています（キャプチャ機器 Delta Capture 4K が見つからなくなりました。ほか3件）' },
    inputs: [
      landscape([
        live('とてもながいなまえのはいしんさきサービス・メインかいせん（東日本・予備系統つき）', '51,000', '1.49'),
        live('あおぞら動画 予備', '6,008'), live('みなと配信', '6,011'),
        { name: 'Supercalifragilisticexpialidocious-Streaming-Destination-Number-Four', state: 'attention', kbps: '0', queue: '0.00', retries: '128',
          message: '配信先の証明書を確かめられませんでした（certificate_verify_failed）。自動では再試行しません。配信先のアドレスが正しいか確かめてください。長い説明が続いても、ボタンと重ならないことを確かめるための文です。', actions: ['設定を直す', 'もう一度試す'] },
        live('そよかぜ配信', '6,010'),
      ]),
      portrait([
        live('こもれびショート', '4,504'),
        { name: 'ひかりライブ たて', state: 'backoff', kbps: '0', queue: '1.50', retries: '12', message: '配信先につながりません。30秒後に入り直します。' },
        live('たてなが動画', '4,505'),
      ]),
    ],
  },
};

const dir = mkdtempSync(join(tmpdir(), 'splitfeed-mock-'));
const browser = await chromium.launch();
for (const [name, data] of Object.entries(scenes)) {
  const html = template.replace('<!--FONT-->', css(400) + css(500) + css(600)).replace('/*DATA*/null', JSON.stringify(data));
  const file = join(dir, `${name}.html`);
  writeFileSync(file, html);
  for (const [suffix, width, scale] of [['', 1280, 2], ['-narrow', 900, 1]]) {
    if (suffix && name !== 'A2-stress') continue;
    const page = await browser.newPage({ viewport: { width, height: 720 }, deviceScaleFactor: scale });
    await page.goto(pathToFileURL(file).href);
    // 書体が届くまで待つ（届かなければここで失敗させる。代わりの書体で撮らない）
    await page.waitForFunction(() => document.fonts.status === 'loaded' && document.fonts.check('400 14px "IBM Plex Sans JP"', '中継'), null, { timeout: 15000 });
    await page.waitForTimeout(200);
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
    console.log(name + suffix, 'height', await page.evaluate(() => document.documentElement.scrollHeight), 'x-overflow', overflow,
      'font', await page.evaluate(() => document.fonts.check('400 14px "IBM Plex Sans JP"', '中継')));
    await page.screenshot({ path: join(outDir, `${name}${suffix}.png`), fullPage: true });
    await page.close();
  }
}
await browser.close();
