// バージョン2（録画・ここ切り抜き・配信レポート・回線チェック・通知）の見本を作る。
// 使い方：node v2.mjs <書体の入った node_modules の場所> <出力先フォルダ>
import { readFileSync, writeFileSync, mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { createRequire } from 'node:module';

const [fonts, outDir] = process.argv.slice(2).map(p => resolve(p));
const { chromium } = createRequire(import.meta.url)('playwright');
const template = readFileSync(new URL('./v2.html', import.meta.url), 'utf8');
const css = w => `<link rel="stylesheet" href="${pathToFileURL(join(fonts, '@fontsource/ibm-plex-sans-jp', `${w}.css`))}">`;

const head = (current, right = '<button>受付を停止</button>') => `
<header>
  <div class="brand">SPLITFEED</div>
  <nav>${['中継', '配信先', '入力', 'レポート', '翻訳', '診断', '設定'].map(n => `<a ${n === current ? 'aria-current="page"' : ''}>${n}</a>`).join('')}</nav>
  ${right}
</header>`;
const stat = (k, v, unit) => `<div class="stat"><div class="k">${k}</div><div class="v ${/^0(\.0+)?$/.test(v) ? 'zero' : ''}">${v}<small>${unit}</small></div></div>`;
const stats = (kbps = '0', queue = '0.00', retries = '0') => `<div class="stats">${stat('送信', kbps, 'kbps')}${stat('待ち行列', queue, '秒')}${stat('再接続', retries, '回')}</div>`;
const STATE = {
  live: ['配信中', 'live', ''], backoff: ['入り直し待ち', 'ring', 'warn'], held: ['開始待ち', 'ring', 'idle'], needkey: ['キー待ち', 'ring', 'idle'],
};
const dest = (name, state, numbers = [], extra = '') => {
  const [text, mark, tone] = STATE[state];
  return `<li class="dest" data-state="${state}"><div><div class="name">${name}</div><div class="status ${tone}"><span class="mark ${mark}"></span>${text}</div></div>${stats(...numbers)}${extra}</li>`;
};
const input = (label, kbps, shape, more = '') => `
  <div class="input"><div class="label">${label}</div><div class="state">OBSから受信中</div>
    <div class="rate">${kbps}<small>kbps</small></div>${shape ? `<div class="shape">${shape}</div>` : ''}${more}</div>`;
const cap = text => `<p class="cap">${text}</p>`;

const liveLandscape = [dest('あおぞら動画 メイン', 'live', ['6,010', '0.04']), dest('あおぞら動画 予備', 'live', ['6,008', '0.06']),
  dest('みなと配信', 'backoff', ['0', '0.00', '1'], `<div class="detail warn"><p>配信先から切られました。4秒後に入り直します。</p></div>`)];
const livePortrait = [dest('こもれびショート', 'live', ['4,502', '0.04']), dest('ひかりライブ たて', 'live', ['4,500', '0.05'])];
const rec = (size, file) => `<li class="dest rec" data-state="live"><div><div class="name">録画</div><div class="status"><span class="mark live"></span>録画中</div></div>
  <div class="stats">${stat('書いた量', size, 'GB')}${stat('経過', '42:10', '')}${stat('印', '3', '件')}</div>
  <div class="path">${file}</div></li>`;
const groups = (landExtra = '', portExtra = '', landRows = liveLandscape, portRows = livePortrait) => `
    <section class="group" data-mode="live">
      ${input('横型の入力', '6,012', '1920×1080　60fps', landExtra)}
      <svg class="wires" aria-hidden="true"></svg>
      <ol class="dests">${landRows.join('')}</ol>
    </section>
    <section class="group" data-mode="live">
      ${input('縦型の入力', '4,506', '1080×1920　60fps', portExtra)}
      <svg class="wires" aria-hidden="true"></svg>
      <ol class="dests">${portRows.join('')}</ol>
    </section>`;
const footStats = `<div>稼働時間<b>00:45:31</b></div><div>メモリ<b>41</b> / 256 MiB</div>`;

const held = n => dest(n, 'held');
const scenes = {
  // 案1「行き先の1つ」：録画を、線の先の行として並べる。
  'live-1-row': head('中継') + `<main>${groups('', '',
      [...liveLandscape, rec('3.1', 'splitfeed-20261206-073012-landscape.flv')],
      [...livePortrait, rec('2.4', 'splitfeed-20261206-073012-portrait.flv')])}
  </main><footer>${footStats}<div class="btns"><button>ここ切り抜き</button><button>録画を止める</button><button>配信を終える</button></div></footer>`
    + cap('案1「行き先の1つ」　録画を、配信先と同じ線の先に並べる。録画が止まったら、その行だけが要確認になる（配信先と同じ見え方）。'),

  // 案2「本番の帯」：上の帯に、経過・録画・操作をまとめる。
  'live-2-band': head('中継') + `
    <div class="band">
      <div class="grow"><div class="t">配信中<small>00:42:10</small></div>
        <div class="line"><span class="mark live" style="width:8px;height:8px"></span>録画中　横型 3.1 GB、縦型 2.4 GB　印 3件</div></div>
      <button>ここ切り抜き</button><button>録画を止める</button><button>配信を終える</button>
    </div>
    <main>${groups()}</main><footer>${footStats}</footer>`
    + cap('案2「本番の帯」　いちばん上に、経過時間・録画・操作をまとめる。下の中継の図は、配信先だけのまま。'),

  // 案3「下の操作盤」：下に固定した帯に操作をまとめ、録画の様子は入力の所に出す。
  'live-3-console': head('中継') + `<main>${groups(
      `<div class="recline"><span class="mark live" style="width:8px;height:8px"></span>録画中　3.1 GB</div>`,
      `<div class="recline"><span class="mark live" style="width:8px;height:8px"></span>録画中　2.4 GB</div>`)}
  </main><div class="console">${footStats}<div>配信<b>00:42:10</b></div><div>印<b>3</b> 件</div>
    <div class="btns"><button>ここ切り抜き</button><button>録画を止める</button><button>配信を終える</button></div></div>`
    + cap('案3「下の操作盤」　操作を、画面の下に留めた帯にまとめる。録画の様子は、それぞれの入力の所に小さく出す。'),

  // 回線チェック（準備中）
  'line-check': head('中継') + `<main>
    <section class="group" data-mode="gate">
      ${input('横型の入力', '6,012', '1920×1080　60fps')}
      <svg class="wires" aria-hidden="true"></svg>
      <ol class="dests">${[
        dest('あおぞら動画 メイン', 'held', [], `<div class="detail idle"><p>つながります（応答 38 ミリ秒）</p></div>`),
        dest('あおぞら動画 予備', 'held', [], `<div class="detail idle"><p>つながります（応答 41 ミリ秒）</p></div>`),
        dest('みなと配信', 'held', [], `<div class="detail warn"><p>つながりません：接続先の名前が見つかりません。接続先のアドレスを確かめてください。</p><div class="actions"><button>接続先を直す</button></div></div>`),
      ].join('')}</ol>
    </section>
    <section class="group" data-mode="gate">
      ${input('縦型の入力', '4,506', '1080×1920　60fps')}
      <svg class="wires" aria-hidden="true"></svg>
      <ol class="dests">${[
        dest('こもれびショート', 'held', [], `<div class="detail idle"><p>つながります（応答 112 ミリ秒）</p></div>`),
        dest('ひかりライブ たて', 'needkey', [], `<div class="detail idle"><p>つながります（応答 57 ミリ秒）</p></div>`),
      ].join('')}</ol>
    </section>
    <div class="gobar">
      <button class="main big">4件に配信を始める</button>
      <div class="box sel" style="width:220px">配信セット：ふだん</div>
      <button>回線を確かめ直す</button>
      <p class="warn small" style="flex:1; min-width:240px;">確認することが1件あります。このまま始めることもできます。</p>
    </div>
    <p class="need sub">必要な上りの目安：約 27 Mbps（横型 6,012 kbps × 3件、縦型 4,506 kbps × 2件）。お使いの回線の上りの速さと比べてください。SPLITFEED は、上りの速さそのものは測りません。</p>
  </main><footer><div>稼働時間<b>00:03:12</b></div><div>メモリ<b>0</b> / 256 MiB</div></footer>`
    + cap('回線チェック　準備中に、配信先ごとに「つながるか」と応答の速さを確かめる。キーは送らない。配信先の数だけ上りが要ることを、数字で見せる。'),

  // 配信レポート
  'report': head('レポート', '') + `<main>
    <div class="row" style="justify-content:space-between; flex-wrap:wrap"><div><h1>レポート</h1><p class="lead">12月6日 07:30 〜 08:42</p></div>
      <div class="row"><button>文字でコピー</button><button>録画のフォルダを開く</button></div></div>
    <div class="summary">${stat('配信した時間', '1:12:05', '')}${stat('配信先', '5', '件')}${stat('入り直し', '1', '回')}${stat('捨てた回数', '0', '回')}${stat('印', '3', '件')}</div>
    <table class="rep">
      <thead><tr><th>配信先</th><th>送った時間</th><th class="wide">平均</th><th>入り直し</th><th class="wide">捨てた回数</th></tr></thead>
      <tbody>${[
        ['あおぞら動画 メイン', '1:12:05', '6,009 kbps', '0', '0'], ['あおぞら動画 予備', '1:12:05', '6,009 kbps', '0', '0'],
        ['みなと配信', '1:11:53', '6,007 kbps', '1', '0'], ['こもれびショート', '1:12:05', '4,503 kbps', '0', '0'], ['ひかりライブ たて', '1:08:40', '4,503 kbps', '0', '0'],
      ].map(([n, t, k, r, d]) => `<tr><td>${n}</td><td>${t}</td><td class="wide">${k}</td><td class="${r !== '0' ? 'warn' : ''}">${r}</td><td class="wide">${d}</td></tr>`).join('')}</tbody>
    </table>
    <div class="sec"><h2>起きたこと</h2><dl class="kv">
      <dt>07:33:25</dt><dd>ひかりライブ たて を後から始めた</dd>
      <dt>08:12:10</dt><dd class="warn">みなと配信 が配信先から切られた。12秒後に入り直した</dd></dl></div>
    <div class="sec"><h2>ここ切り抜きの印</h2><dl class="kv">
      <dt>0:12:34</dt><dd>07:42:46</dd><dt>0:41:07</dt><dd>08:11:19</dd><dt>1:02:55</dt><dd>08:33:07</dd></dl>
      <p class="hint">左は録画の先頭からの時間、右は時刻です。</p></div>
    <div class="sec"><h2>録画</h2><dl class="kv">
      <dt>横型</dt><dd>splitfeed-20261206-073012-landscape.flv　3.3 GB</dd>
      <dt>縦型</dt><dd>splitfeed-20261206-073012-portrait.flv　2.5 GB</dd></dl></div>
    <div class="sec"><h2>これまでのレポート</h2>
      <ul class="list" style="margin-top:8px">${[['12月4日 21:00', '2時間3分', '4件'], ['12月2日 20:30', '1時間41分', '4件'], ['11月30日 21:02', '58分', '3件']]
        .map(([d, l, n]) => `<li><div class="grow"><div class="t">${d}</div><div class="sub small">${l}　配信先 ${n}</div></div><button>開く</button></li>`).join('')}</ul></div>
  </main>` + cap('配信レポート　配信を終えるたびに1件できる。配信先ごとの結果、起きたこと、切り抜きの印、録画のファイルを1画面で。直近30件を残す。'),

  // 設定（録画と通知）
  'settings': head('設定', '') + `<main class="narrow">
    <h1>設定</h1>
    <div class="sec" style="margin-top:20px"><h2>録画</h2>
      <p class="sub small">届いた映像と音声を、作り直さずにそのままファイルに書きます（FLV 形式）。MP4 にしたいときは、OBS の「ファイル」→「録画の再多重化」で変えられます。</p>
      <label class="field"><span>置き場所</span><div class="box">C:\\Users\\aozora\\Videos\\SPLITFEED</div></label>
      <p class="hint">空き 212 GB。空きが 5 GB を切ったら、録画を止めて知らせます（配信は止めません）。</p>
      <div class="check" style="margin-top:8px"><span class="tick on"></span>配信を始めたら、録画も始める</div>
    </div>
    <div class="sec"><h2>通知</h2>
      <p class="sub small">配信中に次のことが起きたら、PC の通知で知らせます。常駐アイコンの形も変わります。</p>
      <div class="check"><span class="tick on"></span>配信先が切れた・要確認になった</div>
      <div class="check"><span class="tick on"></span>OBS からの入力が切れた</div>
      <div class="check"><span class="tick on"></span>録画が止まった</div>
      <div class="row" style="margin-top:12px"><button>ためしに通知を出す</button></div>
    </div>
  </main>` + cap('設定　録画の置き場所と、通知する出来事を選ぶ。通知の中身（配信先の名前と起きたこと）に、キーとアドレスは入れない。'),
};

const dir = mkdtempSync(join(tmpdir(), 'splitfeed-v2-'));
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
