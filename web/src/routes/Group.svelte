<script lang="ts">
  // 入力1つと、その先の配信先。線は行の位置を測ってから描く（行の高さが変わってもずれない）。
  import { ApiFailure, api } from '../lib/api';
  import { fps, kbps, seconds2, secondsLeft, count, size, span } from '../lib/format';
  import { errorText, has, locale, t, type Key } from '../lib/i18n.svelte';
  import { live } from '../lib/live.svelte';
  import type {
    CheckWarning,
    DestinationState,
    InputCheck,
    InputView,
    LineResult,
    RecordingRow,
  } from '../lib/types';

  /// 画面に並べる1行。キーなしの配信先は心臓部に載っていないので、ここで行にする。
  export interface Row {
    id: string;
    name: string;
    state: DestinationState;
    reason: string | null;
    retryInMs: number | null;
    sendRateBps: number;
    queueAgeMs: number;
    reconnects: number;
    /// 「配信を開始」で送り始める対象か（有効で、使う配信セットに入っている）。
    target: boolean;
  }

  let {
    input,
    rows,
    now,
    check,
    recording,
    marks,
    lines,
  }: {
    input: InputView;
    rows: Row[];
    now: number;
    check: InputCheck | null;
    /// この入力の録画。録っていないあいだは無い。
    recording: RecordingRow | null;
    /// その録画に付けた印の数。
    marks: number;
    /// 回線チェックの結果（配信先の番号ごと）。
    lines: Record<string, LineResult>;
  } = $props();

  type Tone = '' | 'sub' | 'warn' | 'stop';
  type Line = 'solid' | 'dashed' | 'cut';
  const LOOK: Record<DestinationState, { mark: 'dot' | 'ring' | 'square'; tone: Tone; line: Line }> = {
    live: { mark: 'dot', tone: '', line: 'solid' },
    connecting: { mark: 'ring', tone: 'sub', line: 'dashed' },
    idle: { mark: 'ring', tone: 'sub', line: 'dashed' },
    held: { mark: 'ring', tone: 'sub', line: 'dashed' },
    needs_key: { mark: 'ring', tone: 'sub', line: 'dashed' },
    disabled: { mark: 'ring', tone: 'sub', line: 'dashed' },
    stopping: { mark: 'ring', tone: 'sub', line: 'dashed' },
    backoff: { mark: 'ring', tone: 'warn', line: 'dashed' },
    needs_resync: { mark: 'ring', tone: 'warn', line: 'dashed' },
    needs_attention: { mark: 'square', tone: 'stop', line: 'cut' },
  };
  const COLOR: Record<Tone, string> = {
    '': 'var(--text)',
    sub: 'var(--sub)',
    warn: 'var(--warn)',
    stop: 'var(--stop)',
  };

  const publishing = $derived(input.state === 'publishing');
  const lost = $derived(input.state === 'waiting_reconnect');

  /// 入力が戻るのを、あと何秒待つか。
  const graceLeft = $derived.by(() => {
    const grace = live.session?.input_reconnect_grace_ms ?? 0;
    if (!lost || input.since_unix_ms === null) return 0;
    return secondsLeft(grace - (now - input.since_unix_ms));
  });

  const shape = $derived.by(() => {
    const parts: string[] = [];
    if (input.width && input.height) parts.push(`${input.width}×${input.height}`);
    if (input.framerate) parts.push(`${fps(input.framerate)} ${t('unit.fps')}`);
    const codecs = [input.video_codec, input.audio_codec].filter(Boolean).join(' / ');
    if (codecs) parts.push(codecs);
    return parts.join(' · ');
  });

  const isSending = (row: Row) =>
    ['connecting', 'live', 'backoff', 'needs_resync', 'stopping'].includes(row.state) ||
    (row.state === 'needs_attention' && row.reason !== 'keyless');

  /// この入力の先へ、いま送っている（つなぎに行っている途中も含む）配信先があるか。
  const sending = $derived(rows.some(isSending));

  /// 録画の行の見え方。配信先と同じ決まり：動いていれば塗った丸と実線、止まったら四角と切れた線。
  const REC_LOOK = {
    starting: { mark: 'ring', tone: 'sub', line: 'dashed' },
    recording: { mark: 'dot', tone: '', line: 'solid' },
    failed: { mark: 'square', tone: 'stop', line: 'cut' },
  } as const;
  const recLook = $derived(recording ? REC_LOOK[recording.state] : null);
  const written = $derived(size(recording?.written_bytes ?? 0));
  const recReason = $derived.by(() => {
    const key = `rec.reason.${recording?.reason ?? 'unknown'}`;
    return has(key) ? t(key) : t('rec.reason.unknown');
  });
  /// 線の先（配信先の行と、録画の行）。
  const outs = $derived([
    ...rows.map((row) => ({ id: row.id, ...LOOK[row.state] })),
    ...(recLook ? [{ id: '(recording)', ...recLook }] : []),
  ]);

  /// その行に出す、回線チェックの結果。送り始めた配信先には出さない（もう古い）。
  function lineOf(row: Row): LineResult | null {
    return isSending(row) ? null : (lines[row.id] ?? null);
  }

  function lineText(line: LineResult): string {
    if (line.failure === null) return t('line.ok', { ms: count(line.elapsed_ms) });
    const key = `reason.${line.failure}`;
    const fix = `${key}.fix`;
    const parts = [has(key) ? t(key) : t('reason.unknown')];
    if (has(fix)) parts.push(t(fix as Key));
    return `${t('line.ng')}${parts.join(joint)}`;
  }

  async function recordingAgain() {
    delete failed['(recording)'];
    try {
      await api.startRecording();
    } catch (error) {
      if (error instanceof ApiFailure) failed['(recording)'] = errorText(error.code);
      else throw error;
    }
  }

  async function recordingDismiss() {
    delete failed['(recording)'];
    try {
      await api.stopRecordingOf(input.id);
    } catch (error) {
      if (error instanceof ApiFailure) failed['(recording)'] = errorText(error.code);
      else throw error;
    }
  }

  /// 受けているが、まだどこにも送っていない（線の途中のスイッチが開いている）。
  const gate = $derived(
    publishing && !sending && rows.some((row) => row.state === 'held' || row.state === 'needs_key'),
  );

  const nameOf = (id: string) => rows.find((row) => row.id === id)?.name ?? '';

  function why(warning: CheckWarning): string {
    const name = nameOf(warning.destination);
    if (warning.kind === 'keyframe_interval') {
      return t('check.why.keyframe_interval', { name, limit: fps((warning.limit ?? 0) / 1000) });
    }
    if (warning.kind === 'bitrate') {
      return t('check.why.bitrate', {
        name,
        limit: count(warning.limit ?? 0),
        measured: count(warning.measured ?? 0),
      });
    }
    return t('check.why.portrait_discouraged', { name });
  }

  const tenth = (ms: number) => (ms / 1000).toFixed(1);

  /// 配信前チェックの行。`whys` があれば、その行に注意の印を付けて理由を下に出す。
  const checks = $derived.by(() => {
    const warnings = check?.warnings ?? [];
    const of = (kinds: string[]) => warnings.filter((w) => kinds.includes(w.kind)).map(why);
    const unknown = t('check.unknown');
    const min = input.keyframe_interval_min_ms;
    const max = input.keyframe_interval_max_ms;
    let keyframe = unknown;
    if (min !== null && max !== null) {
      keyframe =
        tenth(min) === tenth(max)
          ? t('check.keyframe.every', { seconds: tenth(max) })
          : t('check.keyframe.range', { min: tenth(min), max: tenth(max) });
    }
    return [
      {
        id: 'resolution',
        value: input.width && input.height ? `${input.width}×${input.height}` : unknown,
        whys: check?.orientation === 'mismatch' ? [t(`check.why.mismatch.${input.id}`)] : [],
      },
      {
        id: 'framerate',
        value: input.framerate ? `${fps(input.framerate)} ${t('unit.fps')}` : unknown,
        whys: [],
      },
      {
        id: 'video',
        value: input.video_codec ?? unknown,
        whys: of(['bitrate', 'portrait_discouraged']),
      },
      { id: 'keyframe', value: keyframe, whys: of(['keyframe_interval']) },
      { id: 'audio', value: input.audio_codec ?? unknown, whys: [] },
    ] as const;
  });
  /// 送り始めたあとも出し続ける注意。
  const notes = $derived(checks.flatMap((row) => row.whys));

  function reasonText(row: Row): string {
    const code = row.reason ?? 'unknown';
    const key = `reason.${code}`;
    const limit = seconds2(live.session?.queue_max_age_ms ?? 0);
    return has(key) ? t(key, { seconds: limit }) : t('reason.unknown');
  }

  /// 文と文のつなぎ。日本語は句点で切れるので詰める。
  const joint = $derived(locale.lang === 'ja' ? '' : ' ');

  function message(row: Row): string {
    if (row.state === 'backoff') {
      const wait =
        row.retryInMs && row.retryInMs > 0
          ? t('retry.in', { seconds: secondsLeft(row.retryInMs) })
          : t('retry.now');
      return `${reasonText(row)}${joint}${wait}`;
    }
    if (row.state === 'needs_resync') return reasonText(row);
    if (row.state === 'needs_key') return t('row.needsKey');
    // ほかが配信中なのに、この配信先だけ待っている。行から始められる。
    if (row.state === 'held' && publishing && (sending || !row.target)) return t('row.held.late');
    if (row.state === 'needs_attention') {
      const fix = `reason.${row.reason}.fix`;
      const parts = [reasonText(row)];
      if (has(fix)) parts.push(t(fix as Key));
      if (row.reason !== 'keyless') parts.push(t('noRetry'));
      return parts.join(joint);
    }
    return '';
  }

  function fixLabel(row: Row): string {
    if (row.reason === 'keyless') return t('action.setKey');
    if (row.reason === 'auth_rejected') return t('action.fixKey');
    return t('action.fixSettings');
  }

  let failed = $state<Record<string, string>>({});

  async function retry(id: string) {
    delete failed[id];
    try {
      await api.retryDestination(id);
    } catch (error) {
      if (error instanceof ApiFailure) failed[id] = errorText(error.code);
      else throw error;
    }
  }

  /// 配信のたびに変わるキーの欄。始めたら消す。どこにも保存しない。
  let keys = $state<Record<string, string>>({});

  async function begin(row: Row) {
    delete failed[row.id];
    try {
      await api.startDestination(row.id, row.state === 'needs_key' ? (keys[row.id] ?? '') : '');
      delete keys[row.id];
    } catch (error) {
      if (error instanceof ApiFailure) failed[row.id] = errorText(error.code);
      else throw error;
    }
  }

  // ---- 線 ----
  let group = $state<HTMLElement>();
  let wires = $state<{ width: number; x: number; inY: number; ys: number[] } | null>(null);

  function measure() {
    if (!group) return;
    const svg = group.querySelector('svg');
    const inputBox = group.querySelector('.input');
    if (!svg || !inputBox) return;
    const top = group.getBoundingClientRect().top;
    const mid = (element: Element) => {
      const box = element.getBoundingClientRect();
      return Math.round(box.top + box.height / 2 - top);
    };
    const width = svg.getBoundingClientRect().width;
    // 配信前チェックを出しているあいだは入力の箱が縦に長いので、受信量の数字の高さに線を出す。
    const rate = gate ? group.querySelector('.rate') : null;
    wires = {
      width,
      x: Math.round(width * 0.39),
      inY: mid(rate ?? inputBox),
      ys: [...group.querySelectorAll('.name')].map(mid),
    };
  }

  // 行の数や文が変わったら、描き直す。
  $effect(() => {
    void rows.map((row) => `${row.id}${row.state}${message(row)}`).join();
    void input.state;
    void gate;
    void recording?.state;
    void Object.values(lines).map((line) => `${line.id}${line.failure}`).join();
    void checks.map((row) => `${row.value}${row.whys.join()}`).join();
    measure();
  });

  $effect(() => {
    if (!group) return;
    const observer = new ResizeObserver(measure);
    observer.observe(group);
    document.fonts.addEventListener('loadingdone', measure);
    return () => {
      observer.disconnect();
      document.fonts.removeEventListener('loadingdone', measure);
    };
  });

  const trunk = $derived(publishing ? { stroke: COLOR[''], dash: undefined } : { stroke: COLOR.sub, dash: '6 5' });
</script>

<section class="group" bind:this={group} data-testid={`group-${input.id}`}>
  <div class="input" class:lost>
    <div class="label">{t(`input.${input.id}`)}</div>
    {#if publishing}
      <div class="state">{t('input.publishing')}</div>
      <div class="rate">{kbps(input.bitrate_bps)}<small>{t('unit.kbps')}</small></div>
      {#if gate}
        <dl class="checks" data-testid={`checks-${input.id}`}>
          {#each checks as row (row.id)}
            <dt>{t(`check.${row.id}`)}</dt>
            <dd class:warn={row.whys.length > 0}>
              <span class={`mark ${row.whys.length > 0 ? 'ring' : 'dot'}`}></span>{row.value}
            </dd>
            {#each row.whys as text (text)}<p class="why warn">{text}</p>{/each}
          {/each}
        </dl>
      {:else}
        {#if shape}<div class="shape">{shape}</div>{/if}
        {#each notes as text (text)}<p class="note">{text}</p>{/each}
      {/if}
      {#if input.video_codec_verified === false}
        <p class="note">{t('input.codecUnverified', { codec: input.video_codec ?? '' })}</p>
      {/if}
    {:else if lost}
      <div class="state"><span class="mark ring"></span>{t('input.lost')}</div>
      <p class="note">
        {t('input.lost.note', { seconds: graceLeft, name: t(`input.name.${input.id}`) })}
      </p>
    {:else}
      <div class="state waiting">{t('input.idle')}</div>
    {/if}
  </div>

  <svg class="wires" aria-hidden="true">
    {#if wires && outs.length > 0 && wires.ys.length === outs.length}
      {@const all = [wires.inY, ...wires.ys]}
      {@const stub = Math.min(44, wires.width - wires.x - 20)}
      <g fill="none" stroke-width="2">
        {#if gate && !recording}
          <!-- 開いたスイッチ：入力からの線はここで止まり、先は点線。 -->
          {@const hinge = Math.max(12, wires.x - 34)}
          <path stroke={COLOR['']} d={`M0 ${wires.inY}H${hinge - 5}`} />
          <circle cx={hinge} cy={wires.inY} r="5" stroke={COLOR['']} />
          <path stroke={COLOR['']} d={`M${hinge + 4} ${wires.inY - 3}L${hinge + 26} ${wires.inY - 20}`} />
          <circle cx={wires.x - 5} cy={wires.inY} r="5" stroke={COLOR.sub} />
          <path
            stroke={COLOR.sub}
            stroke-dasharray="6 5"
            d={`M${wires.x} ${Math.min(...all)}V${Math.max(...all)}`}
          />
        {:else}
          <path
            stroke={trunk.stroke}
            stroke-dasharray={trunk.dash}
            d={`M0 ${wires.inY}H${wires.x}M${wires.x} ${Math.min(...all)}V${Math.max(...all)}`}
          />
        {/if}
        {#each outs as look, index (look.id)}
          {@const y = wires.ys[index] ?? wires.inY}
          {#if look.line === 'cut'}
            <path stroke={COLOR.stop} d={`M${wires.x} ${y}H${wires.x + stub}`} />
            <rect x={wires.x + stub} y={y - 7} width="14" height="14" fill={COLOR.stop} stroke="none" />
          {:else}
            <path
              stroke={COLOR[look.tone]}
              stroke-dasharray={look.line === 'dashed' ? '6 5' : undefined}
              d={`M${wires.x} ${y}H${wires.width}`}
            />
          {/if}
        {/each}
      </g>
    {/if}
  </svg>

  {#if outs.length === 0}
    <p class="none sub">{t('relay.group.empty')}</p>
  {:else}
    <ol class="dests">
      {#each rows as row (row.id)}
        {@const look = LOOK[row.state]}
        {@const text = message(row)}
        {@const line = lineOf(row)}
        <li class="dest" data-state={row.state}>
          <div class="who">
            <div class="name" title={row.name}>{row.name}</div>
            <div class={`status ${look.tone}`}>
              <span class={`mark ${look.mark}`}></span>{row.state === 'held' && !row.target
                ? t('state.held.out')
                : t(`state.${row.state}`)}
            </div>
          </div>
          <div class="stats">
            <div class="stat">
              <div class="k">{t('stat.send')}</div>
              <div class="v" class:zero={row.sendRateBps === 0}>
                {kbps(row.sendRateBps)}<small>{t('unit.kbps')}</small>
              </div>
            </div>
            <div class="stat">
              <div class="k">{t('stat.queue')}</div>
              <div class="v" class:zero={row.queueAgeMs === 0}>
                {seconds2(row.queueAgeMs)}<small>{t('unit.seconds')}</small>
              </div>
            </div>
            <div class="stat">
              <div class="k">{t('stat.reconnects')}</div>
              <div class="v" class:zero={row.reconnects === 0}>
                {count(row.reconnects)}<small>{t('unit.times')}</small>
              </div>
            </div>
          </div>
          {#if text}
            <div class={`detail ${look.tone}`}>
              <p>{text}{#if failed[row.id]}{joint}{failed[row.id]}{/if}</p>
              {#if row.state === 'needs_key'}
                <form
                  class="actions"
                  onsubmit={(event) => {
                    event.preventDefault();
                    void begin(row);
                  }}
                >
                  <input
                    type="password"
                    autocomplete="off"
                    spellcheck="false"
                    aria-label={t('row.needsKey.field')}
                    placeholder={t('row.needsKey.field')}
                    bind:value={keys[row.id]}
                  />
                  <button type="submit" disabled={!keys[row.id]}>{t('row.start')}</button>
                </form>
              {:else if row.state === 'held'}
                <div class="actions">
                  <button onclick={() => begin(row)}>
                    {row.target ? t('row.start') : t('row.startToo')}
                  </button>
                </div>
              {/if}
              {#if row.state === 'needs_attention'}
                <div class="actions">
                  <a class="button" href={`#/destinations/${encodeURIComponent(row.id)}`}>
                    {fixLabel(row)}
                  </a>
                  {#if row.reason !== 'keyless'}
                    <button onclick={() => retry(row.id)}>{t('action.retry')}</button>
                  {/if}
                </div>
              {/if}
            </div>
          {/if}
          {#if line}
            <div class={`detail ${line.failure === null ? 'sub' : 'warn'}`} data-testid={`line-${row.id}`}>
              <p>{lineText(line)}</p>
              {#if line.failure !== null}
                <div class="actions">
                  <a class="button" href={`#/destinations/${encodeURIComponent(row.id)}`}>
                    {t('line.fix')}
                  </a>
                </div>
              {/if}
            </div>
          {/if}
        </li>
      {/each}
      {#if recording && recLook}
        <li class="dest rec" data-state={recording.state} data-testid={`recording-${input.id}`}>
          <div class="who">
            <div class="name">{t('rec.name')}</div>
            <div class={`status ${recLook.tone}`}>
              <span class={`mark ${recLook.mark}`}></span>{t(`rec.state.${recording.state}`)}
            </div>
          </div>
          <div class="stats">
            <div class="stat">
              <div class="k">{t('rec.stat.written')}</div>
              <div class="v" class:zero={recording.written_bytes === 0}>
                {written.value}<small>{written.unit}</small>
              </div>
            </div>
            <div class="stat">
              <div class="k">{t('rec.stat.elapsed')}</div>
              <div class="v" class:zero={recording.position_ms === 0}>{span(recording.position_ms)}</div>
            </div>
            <div class="stat">
              <div class="k">{t('rec.stat.marks')}</div>
              <div class="v" class:zero={marks === 0}>{count(marks)}<small>{t('unit.items')}</small></div>
            </div>
          </div>
          <div class="path" title={recording.dir}>{recording.file_name}</div>
          {#if recording.state === 'failed'}
            <div class="detail stop">
              <p>
                {recReason}{joint}{t('rec.failed.note')}{#if failed['(recording)']}{joint}{failed[
                    '(recording)'
                  ]}{/if}
              </p>
              <div class="actions">
                {#if publishing}
                  <button onclick={recordingAgain}>{t('rec.again')}</button>
                {/if}
                <button onclick={recordingDismiss}>{t('rec.dismiss')}</button>
              </div>
            </div>
          {/if}
        </li>
      {/if}
    </ol>
  {/if}
</section>

<style>
  .group {
    display: grid;
    grid-template-columns: 230px 180px minmax(0, 1fr);
    position: relative;
  }

  .input {
    align-self: center;
    padding: 12px 0;
    min-width: 0;
  }

  .label {
    color: var(--sub);
    font-size: 13px;
  }

  .state {
    font-size: 20px;
    font-weight: 500;
    margin-top: 6px;
  }

  .state.waiting {
    color: var(--sub);
  }

  .rate {
    font-size: 40px;
    font-weight: 500;
    letter-spacing: -0.02em;
    line-height: 1.15;
    margin-top: 2px;
  }

  small {
    font-size: 13px;
    font-weight: 400;
    color: var(--sub);
    letter-spacing: 0;
    margin-left: 4px;
  }

  .shape {
    color: var(--sub);
    font-size: 13px;
    margin-top: 2px;
  }

  .lost .state {
    color: var(--warn);
    display: flex;
    align-items: center;
    gap: 10px;
  }

  .note {
    color: var(--warn);
    font-size: 13px;
    margin-top: 6px;
    overflow-wrap: anywhere;
  }

  .checks {
    margin-top: 14px;
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    column-gap: 14px;
    row-gap: 4px;
    font-size: 13px;
  }

  .checks dt {
    color: var(--sub);
    white-space: nowrap;
  }

  .checks dd {
    display: flex;
    align-items: baseline;
    gap: 8px;
    min-width: 0;
  }

  .checks dd .mark {
    width: 8px;
    height: 8px;
    align-self: center;
  }

  .checks .why {
    grid-column: 1 / -1;
    margin: 2px 0 4px;
    overflow-wrap: anywhere;
    text-wrap: pretty;
    word-break: auto-phrase;
  }

  .wires {
    position: absolute;
    left: 230px;
    top: 0;
    width: 180px;
    height: 100%;
    overflow: visible;
  }

  .none {
    grid-column: 3;
    align-self: center;
    padding: 18px 0 18px 20px;
  }

  .dests {
    list-style: none;
    grid-column: 3;
    min-width: 0;
  }

  .dest {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    column-gap: 24px;
    padding: 18px 0 18px 20px;
    border-bottom: 1px solid var(--rule);
  }

  .dest:last-child {
    border-bottom: 0;
  }

  .who {
    min-width: 0;
  }

  .name {
    font-size: 20px;
    font-weight: 500;
    line-height: 1.4;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .status {
    display: flex;
    align-items: center;
    gap: 10px;
    margin-top: 2px;
    white-space: nowrap;
  }

  .stats {
    display: grid;
    grid-template-columns: 124px 110px 110px;
    column-gap: 24px;
    text-align: right;
    align-self: start;
  }

  .k {
    color: var(--sub);
    font-size: 13px;
  }

  .v {
    font-size: 22px;
    font-weight: 500;
    letter-spacing: -0.01em;
    line-height: 1.3;
    white-space: nowrap;
  }

  .v.zero {
    color: var(--sub);
  }

  .detail {
    grid-column: 1 / -1;
    display: flex;
    align-items: center;
    gap: 16px;
    margin-top: 8px;
    font-size: 13px;
  }

  .rec .name {
    font-size: 17px;
  }

  .path {
    grid-column: 1 / -1;
    color: var(--sub);
    font-size: 13px;
    margin-top: 6px;
    overflow-wrap: anywhere;
  }

  .detail p {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
    /* 最後の行に1〜2文字だけ残さない。日本語は文節で折る（対応するブラウザだけ）。 */
    text-wrap: pretty;
    word-break: auto-phrase;
  }

  .actions {
    display: flex;
    gap: 12px;
    flex: none;
  }

  .actions button,
  .actions .button {
    color: var(--text);
    font-size: 14px;
  }

  .actions input {
    width: 240px;
    font-size: 14px;
    color: var(--text);
  }

  .actions button:disabled {
    color: var(--sub);
  }

  @media (max-width: 1100px) {
    .group {
      grid-template-columns: 190px 110px minmax(0, 1fr);
    }

    .wires {
      left: 190px;
      width: 110px;
    }

    .dest {
      grid-template-columns: minmax(0, 1fr);
      row-gap: 10px;
    }

    .stats {
      text-align: left;
      grid-template-columns: repeat(3, minmax(0, 120px));
    }

    .detail {
      flex-wrap: wrap;
    }

    .detail p {
      flex-basis: 100%;
    }
  }

  /* 電話の幅：線をやめて、入力の下に配信先を積む。 */
  @media (max-width: 640px) {
    .group {
      display: block;
    }

    .wires {
      display: none;
    }

    .dest,
    .none {
      padding-left: 0;
    }

    .dests {
      border-top: 1px solid var(--rule);
      margin-top: 8px;
    }

    .stats {
      column-gap: 12px;
    }

    .actions {
      flex-wrap: wrap;
      flex-basis: 100%;
    }

    .actions input {
      width: 100%;
    }
  }
</style>
