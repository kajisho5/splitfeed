// バージョン1の追加機能の見本を作る。
// 使い方：node v1.mjs <書体の入った node_modules の場所> <出力先フォルダ>
import { readFileSync, writeFileSync, mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { createRequire } from 'node:module';

const [fonts, outDir] = process.argv.slice(2).map(p => resolve(p));
const { chromium } = createRequire(import.meta.url)('playwright');
const template = readFileSync(new URL('./v1.html', import.meta.url), 'utf8');
const css = w => `<link rel="stylesheet" href="${pathToFileURL(join(fonts, '@fontsource/ibm-plex-sans-jp', `${w}.css`))}">`;

const head = (current, right = '<button>受付を停止</button>') => `
<header>
  <div class="brand">SPLITFEED</div>
  <nav>${['中継', '配信先', '入力', '翻訳', '診断'].map(n => `<a ${n === current ? 'aria-current="page"' : ''}>${n}</a>`).join('')}</nav>
  ${right}
</header>`;
const stat = (k, v, unit) => `<div class="stat"><div class="k">${k}</div><div class="v ${/^0(\.0+)?$/.test(v) ? 'zero' : ''}">${v}<small>${unit}</small></div></div>`;
const stats = (kbps = '0', queue = '0.00', retries = '0') => `<div class="stats">${stat('送信', kbps, 'kbps')}${stat('待ち行列', queue, '秒')}${stat('再接続', retries, '回')}</div>`;
const STATE = {
  live: ['配信中', 'live', ''], backoff: ['入り直し待ち', 'ring', 'warn'], attention: ['要確認', 'square', 'stop'],
  held: ['開始待ち', 'ring', 'idle'], needkey: ['キー待ち', 'ring', 'idle'],
};
const dest = (name, state, numbers = [], extra = '') => {
  const [text, mark, tone] = STATE[state];
  return `<li class="dest" data-state="${state}"><div><div class="name">${name}</div><div class="status ${tone}"><span class="mark ${mark}"></span>${text}</div></div>${stats(...numbers)}${extra}</li>`;
};
const check = (k, v, bad) => `<dt>${k}</dt><dd class="${bad ? 'warn' : ''}"><span class="mark ${bad ? 'ring' : 'live'}"></span>${v}</dd>${bad ? `<p class="why warn">${bad}</p>` : ''}`;
const checks = (rows) => `<dl class="checks">${rows.map(r => check(...r)).join('')}</dl>`;
const input = (label, kbps, shape, more = '') => `
  <div class="input"><div class="label">${label}</div><div class="state">OBSから受信中</div>
    <div class="rate">${kbps}<small>kbps</small></div>${shape ? `<div class="shape">${shape}</div>` : ''}${more}</div>`;
const foot = `<footer><div>稼働時間<b>00:03:12</b></div><div>メモリ<b>36</b> / 256 MiB</div></footer>`;
const cap = text => `<p class="cap">${text}</p>`;

const landscapeChecks = checks([
  ['解像度', '1920×1080'], ['フレーム数', '60fps'], ['映像', 'H.264　6,012 kbps'],
  ['キーフレーム', '4.0秒ごと', 'みなと配信は2秒以下を求めています。OBS の「キーフレーム間隔」を 2 にしてください。'],
  ['音声', 'AAC　160 kbps'],
]);
const portraitChecks = checks([['解像度', '1080×1920'], ['フレーム数', '60fps'], ['映像', 'H.264　4,506 kbps'], ['キーフレーム', '2.0秒ごと'], ['音声', 'AAC　160 kbps']]);
const heldLandscape = [dest('あおぞら動画 メイン', 'held'), dest('あおぞら動画 予備', 'held'), dest('みなと配信', 'held')];
const heldPortrait = [dest('こもれびショート', 'held'), dest('ひかりライブ たて', 'needkey', [],
  `<div class="detail idle"><p>この配信先は、配信のたびにキーが変わります。始めたあとからでも入れられます。</p></div>`)];

const scenes = {
  // 案1「関所」：線の途中にスイッチ。確認と開始ボタンは入力の所に。
  'ready-1-gate': head('中継') + `<main>
    <section class="group" data-mode="gate">
      ${input('横型の入力', '6,012', '', landscapeChecks)}
      <svg class="wires" aria-hidden="true"></svg>
      <ol class="dests">${heldLandscape.join('')}</ol>
    </section>
    <section class="group" data-mode="gate">
      ${input('縦型の入力', '4,506', '', portraitChecks)}
      <svg class="wires" aria-hidden="true"></svg>
      <ol class="dests">${heldPortrait.join('')}</ol>
    </section>
    <div class="row" style="margin-top:28px; padding-top:20px; border-top:1px solid var(--rule); gap:20px; flex-wrap:wrap;">
      <button class="main big">5件に配信を始める</button>
      <div class="box sel" style="width:220px">セット：ふだん</div>
      <p class="warn small" style="flex:1; min-width:240px;">確認することが1件あります。このまま始めることもできます。</p>
    </div>
  </main>` + foot + cap('案1「関所」　線の途中のスイッチが開いていて、まだどこにも送っていないことを線で見せる。確認の結果は、それぞれの入力の下。'),

  // 案2「上の帯」：上に帯を出し、確認は1行にまとめる。
  'ready-2-band': head('中継') + `
    <div class="band">
      <div class="grow"><div class="t">準備中です。まだどこにも送っていません。</div>
        <div class="warn small">確認することが1件：横型のキーフレームが4.0秒ごとです（みなと配信は2秒以下）。</div></div>
      <div class="box sel" style="width:200px">セット：ふだん</div>
      <button class="main big">5件に配信を始める</button>
    </div>
    <main>
    <section class="group" data-mode="held">
      ${input('横型の入力', '6,012', '1920×1080　60fps　キーフレーム 4.0秒')}
      <svg class="wires" aria-hidden="true"></svg>
      <ol class="dests">${heldLandscape.join('')}</ol>
    </section>
    <section class="group" data-mode="held">
      ${input('縦型の入力', '4,506', '1080×1920　60fps　キーフレーム 2.0秒')}
      <svg class="wires" aria-hidden="true"></svg>
      <ol class="dests">${heldPortrait.join('')}</ol>
    </section>
  </main>` + foot + cap('案2「上の帯」　いちばん上に、状態・セット・開始ボタンをまとめる。下の中継の図は、いまの形のまま（線は点線）。確認は問題がある項目だけを1行で。'),

  // 案3「準備の画面」：始めるまでは、手順の画面にする。
  'ready-3-steps': head('中継') + `<main class="narrow" style="max-width:820px">
    <h1>配信の準備</h1><p class="lead">まだどこにも送っていません。下まで確かめたら、始めます。</p>
    <ol class="steps">
      <li class="done"><div class="body"><h2>OBS から届いています</h2>
        <p class="sub small" style="margin-top:4px">横型 6,012 kbps、縦型 4,506 kbps</p></div></li>
      <li class="now"><div class="body"><h2>映像と音声の確認</h2>
        <div class="two">
          <div><p class="sub small" style="margin-top:12px">横型の入力</p>${landscapeChecks}</div>
          <div><p class="sub small" style="margin-top:12px">縦型の入力</p>${portraitChecks}</div>
        </div></div></li>
      <li><div class="body"><h2 style="color:var(--text)">送る配信先</h2>
        <div class="row" style="margin-top:12px; flex-wrap:wrap"><div class="box sel" style="width:220px">セット：ふだん</div>
          <p class="sub small">横型：あおぞら動画 メイン、あおぞら動画 予備、みなと配信　縦型：こもれびショート、ひかりライブ たて（キー待ち）</p></div></div></li>
    </ol>
    <div class="row" style="margin-top:8px; padding-top:20px; border-top:1px solid var(--rule); gap:20px; flex-wrap:wrap">
      <button class="main big">5件に配信を始める</button>
      <p class="warn small">確認することが1件あります。このまま始めることもできます。</p>
    </div>
  </main>` + cap('案3「準備の画面」　始めるまでは中継の図を出さず、上から順に確かめる画面にする。始めたら、いまの中継の画面に切り替わる。'),

  // 始めたあと：キー待ちの配信先を後から始める、縦と横の入れ違い。
  'live-late-and-mismatch': head('中継') + `<main>
    <section class="group" data-mode="live">
      ${input('横型の入力', '6,012', '1920×1080　60fps')}
      <svg class="wires" aria-hidden="true"></svg>
      <ol class="dests">${[dest('あおぞら動画 メイン', 'live', ['6,010', '0.04']), dest('あおぞら動画 予備', 'live', ['6,008', '0.06']), dest('みなと配信', 'live', ['6,011', '0.05'])].join('')}</ol>
    </section>
    <section class="group" data-mode="live">
      ${input('縦型の入力', '6,010', '1920×1080　60fps', `<p class="note warn">横長の映像が届いています。OBS の縦型の出力と、キーの入れ先が入れ違っていないか確かめてください。</p>`)}
      <svg class="wires" aria-hidden="true"></svg>
      <ol class="dests">${[dest('こもれびショート', 'live', ['6,008', '0.04']),
        dest('ひかりライブ たて', 'needkey', [], `<div class="detail"><p class="sub">今回のキーを入れると、この配信先だけ後から始められます。</p>
          <div class="actions"><div class="box" style="width:240px"><span class="ph">今回のストリームキー</span></div><button>この配信先を始める</button></div></div>`)].join('')}</ol>
    </section>
  </main>` + `<footer><div>稼働時間<b>00:12:40</b></div><div>メモリ<b>41</b> / 256 MiB</div><div style="margin-left:auto"><button>配信を終える</button></div></footer>`
    + cap('始めたあと　「キー待ち」の配信先は、その行でキーを入れて後から始める。縦型の入力に横長の映像が届いたら、入力の所に注意を出す（送るのは止めない）。'),

  // 配信先を足す：ひな形から。
  'destination-template': head('配信先', '') + `<main class="narrow">
    <h1>配信先を足す</h1>
    <label class="field"><span>サービス</span><div class="box sel">あおぞら動画</div></label>
    <p class="hint">選ぶと、配信前チェックの目安が入ります。接続先は、公式の資料で確かめられたサービスだけ自動で入ります。一覧に無いサービスは「自分で入れる」を選びます。</p>
    <label class="field"><span>表示名</span><div class="box">あおぞら動画 メイン</div></label>
    <label class="field"><span>送る入力</span></label>
    <div class="row" style="gap:28px"><div class="radio on"><i></i>横型</div><div class="radio"><i></i>縦型</div></div>
    <label class="field"><span>接続先（サーバーURL）</span><div class="box"><span class="sub">ひな形から入りました　</span>rtmps://••••••••••••••••</div></label>
    <p class="hint">変えるときだけ「書き換える」を押します。</p>
    <label class="field"><span>ストリームキー</span></label>
    <div class="radio on"><i></i>いつも同じキーを使う</div>
    <div class="box" style="margin:4px 0 8px 26px"><span class="ph">入力した文字は伏せて表示します</span></div>
    <div class="radio"><i></i>配信のたびにキーが変わる（始めるときに入れる）</div>
    <div class="row" style="margin-top:28px"><button class="main">保存</button><button>やめる</button></div>
  </main>` + cap('配信先を足す　はじめにサービスを選ぶ。接続先は伏せたまま入る。キーが毎回変わる配信先は、ここで印を付けておく。'),

  // 配信セット
  'sets': head('配信先', '') + `<main>
    <div class="row" style="justify-content:space-between"><div><h1>配信先</h1><p class="lead">最大8件。セットは、いっしょに始める配信先の組み合わせです。</p></div><button>配信先を足す</button></div>
    <table class="sets">
      <thead><tr><th>配信先</th><th class="wide">送る入力</th><th class="c">ふだん</th><th class="c">コラボ</th><th class="c">ためし</th><th class="wide"></th></tr></thead>
      <tbody>${[
        ['あおぞら動画 メイン', '横型', 1, 1, 0], ['あおぞら動画 予備', '横型', 1, 0, 0], ['みなと配信', '横型', 1, 1, 0],
        ['こもれびショート', '縦型', 1, 0, 0], ['ひかりライブ たて', '縦型　キーは毎回', 1, 1, 0], ['ひかりライブ（限定公開）', '横型', 0, 0, 1],
      ].map(([n, i, ...s]) => `<tr><th>${n}<small>${i}</small></th><td class="sub wide">${i}</td>${s.map(on => `<td class="c"><span class="tick ${on ? 'on' : ''}"></span></td>`).join('')}<td class="wide" style="text-align:right;padding-right:0"><button>編集</button></td></tr>`).join('')}</tbody>
    </table>
    <div class="row" style="margin-top:20px"><button>セットを足す</button><button>セットの名前を変える</button></div>
  </main>` + cap('配信先とセット　配信先の一覧に、セットの列を並べる。印を付けた配信先が、そのセットで始まる。'),

  // 初回設定
  'first-run': head('', '') + `<main class="narrow" style="max-width:760px">
    <h1>はじめての設定</h1><p class="lead">3つで終わります。あとから、いつでも変えられます。</p>
    <ol class="steps">
      <li class="done"><div class="body"><h2>配信先を足す</h2><p class="sub small" style="margin-top:4px">あおぞら動画 メイン、みなと配信</p>
        <div class="row" style="margin-top:12px"><button>もう1つ足す</button></div></div></li>
      <li class="now"><div class="body"><h2>OBS に、SPLITFEED を配信先として入れる</h2>
        <p class="sub small" style="margin-top:4px">OBS の「設定」→「配信」で、サービスを「カスタム」にして、下の2つを貼ります。</p>
        <div class="copy"><div class="k">サーバー</div><div class="box">rtmp://127.0.0.1:1935/live</div><button>コピー</button>
          <div class="k">ストリームキー</div><div class="box">••••••••••••••••••••••••</div><button>コピー</button></div>
        <p class="hint">キーは伏せたままコピーできます。この画面を離れると、もう表示できません。</p></div></li>
      <li><div class="body"><h2>OBS で「配信開始」を押して、届くか確かめる</h2>
        <p class="sub small" style="margin-top:4px">届いたら、ここに映像の大きさが出ます。配信先には、まだ送りません。</p></div></li>
    </ol>
  </main>` + cap('はじめての設定　配信先が1つも無いときに出す。3つの手順を上から順に。'),
};

const dir = mkdtempSync(join(tmpdir(), 'splitfeed-v1-'));
const browser = await chromium.launch();
for (const [name, body] of Object.entries(scenes)) {
  const html = template.replace('<!--FONT-->', css(400) + css(500) + css(600)).replace('<!--BODY-->', body);
  const file = join(dir, `${name}.html`);
  writeFileSync(file, html);
  for (const [suffix, width, scale] of [['', 1280, 2], ['-390', 390, 2]]) {
    const page = await browser.newPage({ viewport: { width, height: 720 }, deviceScaleFactor: scale });
    await page.goto(pathToFileURL(file).href);
    // 書体が届くまで待つ（届かなければここで失敗させる。代わりの書体で撮らない）
    await page.waitForFunction(() => document.fonts.status === 'loaded' && document.fonts.check('400 14px "IBM Plex Sans JP"', '中継'), null, { timeout: 15000 });
    await page.waitForTimeout(200);
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
    console.log(name + suffix, 'height', await page.evaluate(() => document.documentElement.scrollHeight), 'x-overflow', overflow);
    if (overflow !== 0) process.exitCode = 1;
    await page.screenshot({ path: join(outDir, `${name}${suffix}.png`), fullPage: true });
    await page.close();
  }
}
await browser.close();
