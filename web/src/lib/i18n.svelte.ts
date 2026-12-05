// 画面の文言（日本語と英語）。

export type Lang = 'ja' | 'en';

const STORAGE_KEY = 'splitfeed.lang';

function initial(): Lang {
  try {
    const saved = localStorage.getItem(STORAGE_KEY);
    if (saved === 'ja' || saved === 'en') return saved;
  } catch {
    // 保存できない設定のブラウザ。ブラウザの言語に合わせる。
  }
  return navigator.language.toLowerCase().startsWith('ja') ? 'ja' : 'en';
}

export const locale = $state<{ lang: Lang }>({ lang: initial() });

export function setLang(lang: Lang): void {
  locale.lang = lang;
  document.documentElement.lang = lang;
  try {
    localStorage.setItem(STORAGE_KEY, lang);
  } catch {
    // 保存できなくても、この画面を開いているあいだは切り替わる。
  }
}

const ja = {
  'nav.relay': '中継',
  'nav.destinations': '配信先',
  'nav.inputs': '入力',
  'nav.translate': '翻訳',
  'nav.diagnostics': '診断',
  'nav.label': '画面の切り替え',

  'relay.stop': '受付を停止',
  'relay.stop.confirm': '停止する',
  'relay.stop.cancel': 'やめる',
  'relay.stop.ask': '配信中の入力と配信先をすべて閉じます。',
  'relay.start': '受付を開始',
  'relay.stopped': '受付を止めています。OBS からの入力は受け付けません。',
  'relay.listenError': '入力の受け口を開けませんでした。ほかのアプリが同じポートを使っていないか確かめてください。',
  'relay.stale': '状態が届いていません。表示は {seconds}秒前のものです。',
  'relay.empty.title': '配信先がまだありません',
  'relay.empty.body': '配信先を足すと、ここに線が伸びます。',
  'relay.empty.action': '配信先を足す',
  'relay.group.empty': 'この入力を送る配信先はありません',

  'input.landscape': '横型の入力',
  'input.portrait': '縦型の入力',
  'input.name.landscape': '横型',
  'input.name.portrait': '縦型',
  'input.publishing': 'OBSから受信中',
  'input.idle': '入力を待っています',
  'input.lost': '入力が切れました',
  'input.lost.note': 'あと{seconds}秒待ちます。届かなければ、{name}の配信先を閉じます。',
  'input.codecUnverified': '{codec} は確認していない映像方式です。切れた配信先は、次の配信開始まで入り直せません。',

  'stat.send': '送信',
  'stat.queue': '待ち行列',
  'stat.reconnects': '再接続',
  'unit.kbps': 'kbps',
  'unit.seconds': '秒',
  'unit.times': '回',
  'unit.fps': 'fps',

  'state.live': '配信中',
  'state.connecting': '接続しています',
  'state.idle': '入力待ち',
  'state.backoff': '入り直し待ち',
  'state.needs_attention': '要確認',
  'state.needs_resync': '次の配信開始まで待機',
  'state.disabled': 'オフ',
  'state.stopping': '閉じています',

  'action.fixKey': 'キーを直す',
  'action.fixSettings': '設定を直す',
  'action.retry': 'もう一度試す',
  'action.setKey': 'キーを入れる',

  'retry.in': '{seconds}秒後に入り直します。',
  'retry.now': 'まもなく入り直します。',
  'noRetry': '自動では再試行しません。',

  'reason.auth_rejected': '配信先にキーを拒否されました。',
  'reason.auth_rejected.fix': 'キーを確かめてください。',
  'reason.connect_rejected': '配信先に接続を断られました。',
  'reason.connect_rejected.fix': '接続先のアドレスを確かめてください。',
  'reason.tls_certificate_invalid': '配信先の証明書を確かめられませんでした。',
  'reason.tls_certificate_invalid.fix': '接続先のアドレスが正しいか確かめてください。',
  'reason.invalid_config': '配信先の設定が正しくありません。',
  'reason.invalid_config.fix': '設定を確かめてください。',
  'reason.keyless': 'キーが保存されていません。',
  'reason.keyless.fix': 'キーを入れ直してください。',
  'reason.codec_unverified': '確認していない映像方式のため、途中から入り直せません。OBS の配信を始め直すと再開します。',
  'reason.missing_init_data': '入り直しに要る情報を受け取っていません。OBS の配信を始め直すと再開します。',
  'reason.dns_failed': '配信先の名前を引けません。',
  'reason.connect_failed': '配信先につながりません。',
  'reason.connect_timeout': '配信先から返事がありません。',
  'reason.tls_handshake_failed': '配信先と暗号化の取り決めができませんでした。',
  'reason.setup_timeout': '配信先との準備が時間内に終わりませんでした。',
  'reason.write_timeout': '配信先が受け取りを止めたため、この配信先だけ切断しました。',
  'reason.remote_closed': '配信先から接続を閉じられました。',
  'reason.remote_error': '配信先からエラーを知らされました。',
  'reason.io': '配信先との通信でエラーが起きました。',
  'reason.protocol': '配信先の返事を読めませんでした。',
  'reason.queue_bytes_exceeded': '待ち行列が上限の大きさに達したため、この配信先だけ切断しました。',
  'reason.queue_age_exceeded': '待ち行列が上限の{seconds}秒に達したため、この配信先だけ切断しました。',
  'reason.global_memory_budget': 'メモリの上限を守るため、いちばん滞っていたこの配信先を切断しました。',
  'reason.unknown': '配信先との接続が切れました。',

  'foot.uptime': '稼働時間',
  'foot.memory': 'メモリ',
  'pc.title': 'PCの点検（Livecanary）',
  'pc.clear': '気になる点はありません',
  'pc.look': '確認することが{count}件',
  'pc.look.none': '確認することがあります',
  'pc.alert': 'いま問題が{count}件起きています',
  'pc.alert.none': 'いま問題が起きています',
  'pc.more': 'ほか{count}件',
  'pc.unknown.not_judged': '判断できない項目がありました',
  'pc.unknown.format': '結果の形が新しく、読めません',
  'pc.unknown.broken': '結果を読めません',
  'pc.unknown.unreadable': '結果を読めません',
  'pc.unknown.old': '結果が古くなっています。Livecanary が動いていないかもしれません',
  'pc.unknown.ahead': '結果の時刻がこのPCの時刻より先です',

  'notice.recovered_from_backup': '設定が壊れていたため、1つ前の設定に戻しました。配信先を確かめてください。',
  'notice.secrets_not_persistent': 'このOSではキーを保存できません。アプリを閉じると、キーは消えます。',
  'notice.no_trusted_roots': 'このPCから信頼できる認証局を読めませんでした。rtmps:// の配信先にはつながりません。',

  'access.checking': '読み込んでいます',
  'access.denied.title': 'ここからは開けません',
  'access.denied.body': 'タスクトレイ（Mac はメニューバー）の SPLITFEED から「管理画面を開く」を選んでください。',
  'access.unreachable.title': 'SPLITFEED に届きません',
  'access.unreachable.body': 'アプリが終了しているようです。起動すると、この画面は自動でつながります。',

  'dest.title': '配信先',
  'dest.lead': '最大{max}件。キーは保存したあと、二度と表示しません。',
  'dest.add': '配信先を足す',
  'dest.none': '配信先はまだありません。',
  'dest.edit': '編集',
  'dest.off': 'オフ',
  'dest.noKey': 'キーなし',
  'dest.local': 'このPCか、家の中のネットワークを指しています',
  'dest.form.new': '配信先を足す',
  'dest.form.edit': '配信先を編集',
  'dest.field.name': '表示名',
  'dest.field.input': '送る入力',
  'dest.field.url': '接続先（サーバーURL）',
  'dest.field.url.hint': 'rtmp:// か rtmps:// で始まるアドレス。キーは下の欄に分けて入れます。',
  'dest.field.key': 'ストリームキー',
  'dest.field.key.saved': '保存済み。変えるときだけ入力します。',
  'dest.field.key.hint': '入力した文字は伏せて表示します。',
  'dest.field.enabled': 'この配信先へ送る',
  'dest.save': '保存',
  'dest.cancel': 'やめる',
  'dest.delete': '削除',
  'dest.delete.ask': '「{name}」を削除します。保存したキーも消えます。',
  'dest.delete.confirm': '削除する',
  'dest.full': '配信先は{max}件までです。',

  'inputs.title': '入力',
  'inputs.lead': 'OBS の配信設定に、下のサーバーとキーを入れます。横型と縦型でキーが違います。',
  'inputs.server': 'サーバー',
  'inputs.key': 'ストリームキー',
  'inputs.key.hidden': '作り直したときに1回だけ受け取れます。',
  'inputs.key.regenerate': 'キーを作り直す',
  'inputs.key.ask': '{name}のキーを作り直します。OBS に入れてあるキーは使えなくなります（いま配信中の入力は切れません）。',
  'inputs.key.confirm': '作り直す',
  'inputs.key.new': '新しいキーです。この画面を離れると、もう表示できません。',
  'inputs.key.show': '表示する',
  'inputs.key.hide': '隠す',
  'inputs.copy': 'コピー',
  'inputs.copied': 'コピーしました',
  'inputs.copyFailed': 'コピーできませんでした',
  'inputs.codecs': '確認している方式は、映像が H.264、音声が AAC です。ほかの方式は中継はしますが、切れた配信先の入り直しができません。',

  'translate.title': '翻訳',
  'translate.status': '外部連携未設定',
  'translate.body': 'コメントの翻訳は、このバージョンでは動きません。つなぐ先のサービスがまだ決まっていないためです。',

  'diag.title': '診断',
  'diag.lead': '直近{count}件までの出来事です。キーやアドレスの中身は記録していません。',
  'diag.export': '診断ファイルを保存',
  'diag.export.what': '保存するファイルには、アプリのバージョン、OS の種類、設定（配信先の名前と接続先のアドレス）、いまの状態、下の出来事が入ります。キー・合い鍵・一回限りのコードは入りません。',
  'diag.col.time': '時刻',
  'diag.col.event': '出来事',
  'diag.col.where': '場所',
  'diag.col.detail': '補足',
  'diag.none': '出来事はまだありません。',
  'diag.version': 'バージョン {version}（{os} / {arch}）',
  'diag.reload': '読み直す',

  'error.unreachable': 'アプリに届きませんでした。',
  'error.relay_busy': 'いま受け付けられませんでした。もう一度試してください。',
  'error.relay_closed': '中継が止まっています。アプリを起動し直してください。',
  'error.save_failed': '設定を保存できませんでした。',
  'error.secret_store_failed': 'キーを保存できませんでした。',
  'error.too_many_destinations': '配信先はこれ以上足せません。',
  'error.destination_not_found': 'この配信先は、もうありません。',
  'error.name_invalid': '表示名は1〜60文字で入れてください。',
  'error.key_required': 'ストリームキーを入れてください。',
  'error.key_invalid': 'ストリームキーに使えない文字があります。前後の空白も確かめてください。',
  'error.url_too_long': 'アドレスが長すぎます。',
  'error.url_malformed': 'アドレスを読めません。rtmp:// か rtmps:// から書いてください。',
  'error.url_scheme': '使えるのは rtmp:// と rtmps:// だけです。',
  'error.url_credentials': 'アドレスに利用者名やパスワードを入れないでください。',
  'error.url_query': 'アドレスに「?」や「#」を入れないでください。キーは下の欄に入れます。',
  'error.url_host': 'アドレスに接続先の名前がありません。',
  'error.url_app': 'アドレスの最後に、アプリ名（例：/live）が要ります。',
  'error.unauthenticated': 'この画面は使えなくなりました。トレイの SPLITFEED から開き直してください。',
  'error.other': 'うまくいきませんでした（{code}）。',

  'lang.switch': 'English',
} as const;

export type Key = keyof typeof ja;

const en: Record<Key, string> = {
  'nav.relay': 'Relay',
  'nav.destinations': 'Destinations',
  'nav.inputs': 'Inputs',
  'nav.translate': 'Translation',
  'nav.diagnostics': 'Diagnostics',
  'nav.label': 'Screens',

  'relay.stop': 'Stop accepting',
  'relay.stop.confirm': 'Stop',
  'relay.stop.cancel': 'Cancel',
  'relay.stop.ask': 'This closes every input and destination that is live.',
  'relay.start': 'Start accepting',
  'relay.stopped': 'Not accepting. Input from OBS is refused.',
  'relay.listenError': 'Could not open the input port. Check that no other app is using it.',
  'relay.stale': 'No updates are arriving. This is from {seconds} s ago.',
  'relay.empty.title': 'No destinations yet',
  'relay.empty.body': 'Add a destination and a line will reach it from here.',
  'relay.empty.action': 'Add a destination',
  'relay.group.empty': 'No destination sends this input',

  'input.landscape': 'Landscape input',
  'input.portrait': 'Portrait input',
  'input.name.landscape': 'landscape',
  'input.name.portrait': 'portrait',
  'input.publishing': 'Receiving from OBS',
  'input.idle': 'Waiting for input',
  'input.lost': 'Input lost',
  'input.lost.note': 'Waiting {seconds} s more. Then the {name} destinations are closed.',
  'input.codecUnverified': '{codec} is not a verified video codec. A destination that drops cannot rejoin until the stream restarts.',

  'stat.send': 'Sending',
  'stat.queue': 'Queue',
  'stat.reconnects': 'Reconnects',
  'unit.kbps': 'kbps',
  'unit.seconds': 's',
  'unit.times': '',
  'unit.fps': 'fps',

  'state.live': 'Live',
  'state.connecting': 'Connecting',
  'state.idle': 'Waiting for input',
  'state.backoff': 'Waiting to rejoin',
  'state.needs_attention': 'Needs attention',
  'state.needs_resync': 'Waiting for the next stream',
  'state.disabled': 'Off',
  'state.stopping': 'Closing',

  'action.fixKey': 'Fix the key',
  'action.fixSettings': 'Fix settings',
  'action.retry': 'Try again',
  'action.setKey': 'Enter the key',

  'retry.in': 'Rejoining in {seconds} s.',
  'retry.now': 'Rejoining shortly.',
  'noRetry': 'It will not retry by itself.',

  'reason.auth_rejected': 'The destination refused the key.',
  'reason.auth_rejected.fix': 'Check the key.',
  'reason.connect_rejected': 'The destination refused the connection.',
  'reason.connect_rejected.fix': 'Check the server address.',
  'reason.tls_certificate_invalid': 'The destination’s certificate could not be verified.',
  'reason.tls_certificate_invalid.fix': 'Check that the server address is correct.',
  'reason.invalid_config': 'The destination’s settings are not valid.',
  'reason.invalid_config.fix': 'Check the settings.',
  'reason.keyless': 'No key is saved.',
  'reason.keyless.fix': 'Enter the key again.',
  'reason.codec_unverified': 'The video codec is not verified, so this destination cannot rejoin mid-stream. It resumes when OBS starts streaming again.',
  'reason.missing_init_data': 'The data needed to rejoin was not received. It resumes when OBS starts streaming again.',
  'reason.dns_failed': 'The destination’s name could not be resolved.',
  'reason.connect_failed': 'Cannot connect to the destination.',
  'reason.connect_timeout': 'The destination did not answer.',
  'reason.tls_handshake_failed': 'Could not set up encryption with the destination.',
  'reason.setup_timeout': 'Setting up with the destination took too long.',
  'reason.write_timeout': 'The destination stopped receiving, so only this one was disconnected.',
  'reason.remote_closed': 'The destination closed the connection.',
  'reason.remote_error': 'The destination reported an error.',
  'reason.io': 'A network error occurred with the destination.',
  'reason.protocol': 'The destination’s reply could not be read.',
  'reason.queue_bytes_exceeded': 'The queue reached its size limit, so only this destination was disconnected.',
  'reason.queue_age_exceeded': 'The queue reached its {seconds} s limit, so only this destination was disconnected.',
  'reason.global_memory_budget': 'To stay within the memory limit, this destination, the furthest behind, was disconnected.',
  'reason.unknown': 'The connection to the destination was lost.',

  'foot.uptime': 'Uptime',
  'foot.memory': 'Memory',
  'pc.title': 'PC check (Livecanary)',
  'pc.clear': 'nothing to look at',
  'pc.look': '{count} to check',
  'pc.look.none': 'something to check',
  'pc.alert': '{count} problem(s) right now',
  'pc.alert.none': 'a problem right now',
  'pc.more': '{count} more',
  'pc.unknown.not_judged': 'some items could not be judged',
  'pc.unknown.format': 'the result is in a newer format and cannot be read',
  'pc.unknown.broken': 'the result cannot be read',
  'pc.unknown.unreadable': 'the result cannot be read',
  'pc.unknown.old': 'the result is old; Livecanary may not be running',
  'pc.unknown.ahead': 'the result is dated later than this PC’s clock',

  'notice.recovered_from_backup': 'The settings file was damaged, so the previous settings were restored. Check your destinations.',
  'notice.secrets_not_persistent': 'Keys cannot be saved on this OS. They are lost when the app closes.',
  'notice.no_trusted_roots': 'No trusted certificate authorities could be read from this PC. rtmps:// destinations cannot connect.',

  'access.checking': 'Loading',
  'access.denied.title': 'This page cannot be opened from here',
  'access.denied.body': 'Choose “Open dashboard” from the SPLITFEED icon in the system tray (menu bar on Mac).',
  'access.unreachable.title': 'Cannot reach SPLITFEED',
  'access.unreachable.body': 'The app seems to have quit. This page reconnects by itself when it starts.',

  'dest.title': 'Destinations',
  'dest.lead': 'Up to {max}. A key is never shown again after it is saved.',
  'dest.add': 'Add a destination',
  'dest.none': 'No destinations yet.',
  'dest.edit': 'Edit',
  'dest.off': 'Off',
  'dest.noKey': 'No key',
  'dest.local': 'Points to this PC or your local network',
  'dest.form.new': 'Add a destination',
  'dest.form.edit': 'Edit destination',
  'dest.field.name': 'Name',
  'dest.field.input': 'Input to send',
  'dest.field.url': 'Server URL',
  'dest.field.url.hint': 'An address starting with rtmp:// or rtmps://. The key goes in its own field below.',
  'dest.field.key': 'Stream key',
  'dest.field.key.saved': 'Saved. Type only to change it.',
  'dest.field.key.hint': 'What you type is hidden.',
  'dest.field.enabled': 'Send to this destination',
  'dest.save': 'Save',
  'dest.cancel': 'Cancel',
  'dest.delete': 'Delete',
  'dest.delete.ask': 'Delete “{name}”. Its saved key is deleted too.',
  'dest.delete.confirm': 'Delete',
  'dest.full': 'You can have up to {max} destinations.',

  'inputs.title': 'Inputs',
  'inputs.lead': 'Enter the server and key below in OBS’s stream settings. Landscape and portrait use different keys.',
  'inputs.server': 'Server',
  'inputs.key': 'Stream key',
  'inputs.key.hidden': 'You receive it once, when you regenerate it.',
  'inputs.key.regenerate': 'Regenerate key',
  'inputs.key.ask': 'Regenerate the {name} key. The key now in OBS stops working (an input that is live is not cut).',
  'inputs.key.confirm': 'Regenerate',
  'inputs.key.new': 'This is the new key. It cannot be shown again after you leave this screen.',
  'inputs.key.show': 'Show',
  'inputs.key.hide': 'Hide',
  'inputs.copy': 'Copy',
  'inputs.copied': 'Copied',
  'inputs.copyFailed': 'Could not copy',
  'inputs.codecs': 'Verified codecs are H.264 video and AAC audio. Other codecs are relayed, but a destination that drops cannot rejoin.',

  'translate.title': 'Translation',
  'translate.status': 'No external service connected',
  'translate.body': 'Comment translation does not work in this version, because the service to connect to has not been decided.',

  'diag.title': 'Diagnostics',
  'diag.lead': 'The latest events, up to {count}. Keys and address contents are not recorded.',
  'diag.export': 'Save diagnostics file',
  'diag.export.what': 'The file contains the app version, the OS type, settings (destination names and server addresses), the current state and the events below. It never contains keys, session tokens or one-time codes.',
  'diag.col.time': 'Time',
  'diag.col.event': 'Event',
  'diag.col.where': 'Where',
  'diag.col.detail': 'Detail',
  'diag.none': 'No events yet.',
  'diag.version': 'Version {version} ({os} / {arch})',
  'diag.reload': 'Reload',

  'error.unreachable': 'Could not reach the app.',
  'error.relay_busy': 'It could not be accepted right now. Try again.',
  'error.relay_closed': 'The relay has stopped. Restart the app.',
  'error.save_failed': 'The settings could not be saved.',
  'error.secret_store_failed': 'The key could not be saved.',
  'error.too_many_destinations': 'No more destinations can be added.',
  'error.destination_not_found': 'This destination no longer exists.',
  'error.name_invalid': 'Enter a name of 1 to 60 characters.',
  'error.key_required': 'Enter the stream key.',
  'error.key_invalid': 'The stream key has characters that cannot be used. Check for spaces at either end.',
  'error.url_too_long': 'The address is too long.',
  'error.url_malformed': 'The address cannot be read. Start it with rtmp:// or rtmps://.',
  'error.url_scheme': 'Only rtmp:// and rtmps:// can be used.',
  'error.url_credentials': 'Do not put a user name or password in the address.',
  'error.url_query': 'Do not put “?” or “#” in the address. The key goes in the field below.',
  'error.url_host': 'The address has no server name.',
  'error.url_app': 'The address needs an app name at the end (for example /live).',
  'error.unauthenticated': 'This page can no longer be used. Open it again from the SPLITFEED tray icon.',
  'error.other': 'That did not work ({code}).',

  'lang.switch': '日本語',
};

const tables: Record<Lang, Record<Key, string>> = { ja, en };

export function has(key: string): key is Key {
  return key in ja;
}

/// 文言を引く。`{name}` の形の所に値を入れる。
export function t(key: Key, params: Record<string, string | number> = {}): string {
  return tables[locale.lang][key].replace(/\{(\w+)\}/g, (whole, name: string) =>
    name in params ? String(params[name]) : whole,
  );
}

/// サーバーが返したエラーの名前を文にする。
export function errorText(code: string): string {
  const key = `error.${code}`;
  return has(key) ? t(key) : t('error.other', { code });
}
