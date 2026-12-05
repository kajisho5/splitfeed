<script lang="ts">
  // 入力1つと、その先の配信先。線は行の位置を測ってから描く（行の高さが変わってもずれない）。
  import { ApiFailure, api } from '../lib/api';
  import { fps, kbps, seconds2, secondsLeft, count } from '../lib/format';
  import { errorText, has, locale, t, type Key } from '../lib/i18n.svelte';
  import { live } from '../lib/live.svelte';
  import type { DestinationState, InputView } from '../lib/types';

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
  }

  let { input, rows, now }: { input: InputView; rows: Row[]; now: number } = $props();

  type Tone = '' | 'sub' | 'warn' | 'stop';
  type Line = 'solid' | 'dashed' | 'cut';
  const LOOK: Record<DestinationState, { mark: 'dot' | 'ring' | 'square'; tone: Tone; line: Line }> = {
    live: { mark: 'dot', tone: '', line: 'solid' },
    connecting: { mark: 'ring', tone: 'sub', line: 'dashed' },
    idle: { mark: 'ring', tone: 'sub', line: 'dashed' },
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
    wires = {
      width,
      x: Math.round(width * 0.39),
      inY: mid(inputBox),
      ys: [...group.querySelectorAll('.name')].map(mid),
    };
  }

  // 行の数や文が変わったら、描き直す。
  $effect(() => {
    void rows.map((row) => `${row.id}${row.state}${message(row)}`).join();
    void input.state;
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
      {#if shape}<div class="shape">{shape}</div>{/if}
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
    {#if wires && rows.length > 0 && wires.ys.length === rows.length}
      {@const all = [wires.inY, ...wires.ys]}
      {@const stub = Math.min(44, wires.width - wires.x - 20)}
      <g fill="none" stroke-width="2">
        <path
          stroke={trunk.stroke}
          stroke-dasharray={trunk.dash}
          d={`M0 ${wires.inY}H${wires.x}M${wires.x} ${Math.min(...all)}V${Math.max(...all)}`}
        />
        {#each rows as row, index (row.id)}
          {@const look = LOOK[row.state]}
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

  {#if rows.length === 0}
    <p class="none sub">{t('relay.group.empty')}</p>
  {:else}
    <ol class="dests">
      {#each rows as row (row.id)}
        {@const look = LOOK[row.state]}
        {@const text = message(row)}
        <li class="dest" data-state={row.state}>
          <div class="who">
            <div class="name" title={row.name}>{row.name}</div>
            <div class={`status ${look.tone}`}>
              <span class={`mark ${look.mark}`}></span>{t(`state.${row.state}`)}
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
        </li>
      {/each}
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
  }
</style>
