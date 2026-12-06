<script lang="ts">
  // 配信レポート。配信を終えるたびに1件できる。開いた1件を上に、これまでの分を下に並べる。
  import { ApiFailure, api } from '../lib/api';
  import { count, kbps, position, size, span, timeOfDay } from '../lib/format';
  import { errorText, has, locale, t, type Key } from '../lib/i18n.svelte';
  import { live } from '../lib/live.svelte';
  import type { Happening, InputId, Report, ReportSummary } from '../lib/types';

  let { open }: { open: string | null } = $props();

  let list = $state<ReportSummary[] | null>(null);
  let report = $state<Report | null>(null);
  let canOpenFolder = $state(false);
  let failure = $state('');
  let copied = $state('');

  async function load(id: string | null) {
    failure = '';
    copied = '';
    try {
      const [summaries, settings] = await Promise.all([api.reports(), api.settings()]);
      list = summaries;
      canOpenFolder = settings.can_open_folder;
      const target = id ?? summaries[0]?.id ?? null;
      report = target ? await api.report(target) : null;
    } catch (error) {
      if (error instanceof ApiFailure) failure = errorText(error.code);
      else throw error;
    }
  }

  // 開く先（アドレスの最後）が変わったら、読み直す。
  // この画面を開いているあいだに配信が終わって新しいレポートができたときも、読み直す。
  $effect(() => {
    void live.state?.session.last_report;
    void load(open);
  });

  const others = $derived(list?.filter((entry) => entry.id !== report?.id) ?? []);

  const joint = $derived(locale.lang === 'ja' ? '' : ' ');
  const inputName = (input: InputId | null) => (input ? t(`input.name.${input}`) : '');

  function day(unixMs: number): string {
    return new Intl.DateTimeFormat(locale.lang, { month: 'long', day: 'numeric' }).format(unixMs);
  }

  function minute(unixMs: number): string {
    return timeOfDay(unixMs).slice(0, 5);
  }

  /// 一覧に出す長さ（2時間3分、58分）。
  function roughly(ms: number): string {
    const minutes = Math.floor(ms / 60_000);
    if (minutes < 1) return t('report.underMinute');
    if (minutes < 60) return t('report.minutes', { minutes });
    return t('report.hours', { hours: Math.floor(minutes / 60), minutes: minutes % 60 });
  }

  function reasonOf(entry: Happening): string {
    if (!entry.reason) return '';
    const table = entry.kind === 'recording_failed' ? 'rec.reason' : 'reason';
    const key = `${table}.${entry.reason}`;
    return has(key) ? t(key, { seconds: '' }) : '';
  }

  function happening(entry: Happening): string {
    const head = t(`report.h.${entry.kind}`, {
      name: entry.destination ?? '',
      input: inputName(entry.input),
    });
    const why = reasonOf(entry);
    // 切れたときは、名前と理由だけを書く（理由の文が、何が起きたかを言っている）。
    if (entry.kind === 'dropped') return `${head}${locale.lang === 'ja' ? '：' : ': '}${why || t('reason.unknown')}`;
    return why ? `${head}${locale.lang === 'ja' ? '。' : '. '}${why}` : head;
  }

  const TONE: Partial<Record<Happening['kind'], string>> = {
    dropped: 'warn',
    input_lost: 'warn',
    attention: 'stop',
    recording_failed: 'stop',
  };

  const totals = $derived.by(() => {
    if (!report) return null;
    return {
      length: report.ended_unix_ms - report.started_unix_ms,
      reconnects: report.destinations.reduce((sum, row) => sum + row.reconnects, 0),
      overflows: report.destinations.reduce((sum, row) => sum + row.overflows, 0),
    };
  });

  function endNote(state: string): string {
    const key = `report.end.${state}`;
    return has(key) ? t(key as Key) : '';
  }

  function sizeText(bytes: number): string {
    const { value, unit } = size(bytes);
    return `${value} ${unit}`;
  }

  /// 貼り付けて送れる、文字だけのレポート。キーとアドレスは入らない。
  function asText(target: Report): string {
    const out: string[] = [
      t('report.text.title'),
      `${day(target.started_unix_ms)} ${minute(target.started_unix_ms)} 〜 ${minute(target.ended_unix_ms)}`,
      `${t('report.sum.length')} ${span(target.ended_unix_ms - target.started_unix_ms)}`,
      '',
    ];
    for (const row of target.destinations) {
      out.push(
        t('report.text.row', {
          name: row.name,
          live: span(row.live_ms),
          kbps: kbps(row.average_bps),
          reconnects: row.reconnects,
          overflows: row.overflows,
        }),
      );
    }
    if (target.happenings.length > 0) {
      out.push('', t('report.happenings'));
      for (const entry of target.happenings) out.push(`${timeOfDay(entry.at_unix_ms)} ${happening(entry)}`);
    }
    if (target.markers.length > 0) {
      out.push('', t('report.markers'));
      for (const marker of target.markers) {
        const at = marker.recordings.map((entry) => position(entry.position_ms)).join(' / ');
        out.push(`${at || t('report.markers.noRecording')} ${timeOfDay(marker.at_unix_ms)}`);
      }
    }
    if (target.recordings.length > 0) {
      out.push('', t('report.recordings'));
      for (const entry of target.recordings) {
        out.push(`${inputName(entry.input)} ${entry.file_name} ${sizeText(entry.bytes)}`);
      }
    }
    return out.join('\n');
  }

  async function copy() {
    if (!report) return;
    try {
      await navigator.clipboard.writeText(asText(report));
      copied = t('report.copied');
    } catch {
      // 書き込みを許していないブラウザ。できなかったと伝える。
      copied = t('report.copyFailed');
    }
  }

  async function openFolder() {
    failure = '';
    try {
      await api.openRecordingFolder();
    } catch (error) {
      if (error instanceof ApiFailure) failure = errorText(error.code);
      else throw error;
    }
  }
</script>

<main class="page wide">
  <div class="top">
    <div class="title">
      <h1>{t('report.title')}</h1>
      {#if report}
        <p class="sub" data-testid="report-when">
          {day(report.started_unix_ms)}
          {minute(report.started_unix_ms)} 〜 {minute(report.ended_unix_ms)}
        </p>
      {/if}
    </div>
    {#if report}
      <div class="buttons">
        <button onclick={copy}>{t('report.copy')}</button>
        {#if canOpenFolder}
          <button onclick={openFolder}>{t('report.openFolder')}</button>
        {/if}
        {#if copied}<span class="sub small said" role="status">{copied}</span>{/if}
      </div>
    {/if}
  </div>

  {#if failure}<p class="stop" role="alert">{failure}</p>{/if}

  {#if list && !report && !failure}
    <p class="sub">{t('report.none')}</p>
  {/if}

  {#if report && totals}
    <dl class="summary" data-testid="report-summary">
      <div>
        <dt>{t('report.sum.length')}</dt>
        <dd>{span(totals.length)}</dd>
      </div>
      <div>
        <dt>{t('report.sum.destinations')}</dt>
        <dd>{report.destinations.length}<small>{t('unit.items')}</small></dd>
      </div>
      <div>
        <dt>{t('report.sum.reconnects')}</dt>
        <dd class:zero={totals.reconnects === 0}>{count(totals.reconnects)}<small>{t('unit.times')}</small></dd>
      </div>
      <div>
        <dt>{t('report.sum.overflows')}</dt>
        <dd class:zero={totals.overflows === 0}>{count(totals.overflows)}<small>{t('unit.times')}</small></dd>
      </div>
      <div>
        <dt>{t('report.sum.markers')}</dt>
        <dd class:zero={report.markers.length === 0}>{report.markers.length}<small>{t('unit.items')}</small></dd>
      </div>
    </dl>

    <table class="rep" data-testid="report-destinations">
      <thead>
        <tr>
          <th>{t('report.col.name')}</th>
          <th>{t('report.col.live')}</th>
          <th class="wide-only">{t('report.col.average')}</th>
          <th>{t('report.sum.reconnects')}</th>
          <th class="wide-only">{t('report.sum.overflows')}</th>
        </tr>
      </thead>
      <tbody>
        {#each report.destinations as row, index (index)}
          {@const note = endNote(row.last_state)}
          <tr>
            <td>
              {row.name}
              {#if note}
                <p class={row.last_state === 'needs_attention' ? 'stop note' : 'warn note'}>{note}</p>
              {/if}
            </td>
            <td>{span(row.live_ms)}</td>
            <td class="wide-only">{kbps(row.average_bps)} {t('unit.kbps')}</td>
            <td class:warn={row.reconnects > 0}>{count(row.reconnects)}</td>
            <td class="wide-only" class:warn={row.overflows > 0}>{count(row.overflows)}</td>
          </tr>
        {/each}
      </tbody>
    </table>

    <section class="sec">
      <h2>{t('report.happenings')}</h2>
      {#if report.happenings.length === 0}
        <p class="sub">{t('report.happenings.none')}</p>
      {:else}
        <dl class="kv" data-testid="report-happenings">
          {#each report.happenings as entry, index (index)}
            <dt>{timeOfDay(entry.at_unix_ms)}</dt>
            <dd class={TONE[entry.kind] ?? ''}>{happening(entry)}</dd>
          {/each}
        </dl>
        {#if report.happenings_dropped > 0}
          <p class="sub small hint">
            {t('report.happenings.dropped', { count: count(report.happenings_dropped) })}
          </p>
        {/if}
      {/if}
    </section>

    <section class="sec">
      <h2>{t('report.markers')}</h2>
      {#if report.markers.length === 0}
        <p class="sub">{t('report.markers.none')}</p>
      {:else}
        <dl class="kv" data-testid="report-markers">
          {#each report.markers as marker, index (index)}
            <dt>
              {#each marker.recordings as entry, place (entry.file_name)}
                {#if place > 0}{' / '}{/if}{position(entry.position_ms)}{#if marker.recordings.length > 1}{joint}（{inputName(
                    entry.input,
                  )}）{/if}
              {:else}
                {t('report.markers.noRecording')}
              {/each}
            </dt>
            <dd>{timeOfDay(marker.at_unix_ms)}</dd>
          {/each}
        </dl>
        <p class="sub small hint">{t('report.markers.hint')}</p>
      {/if}
    </section>

    <section class="sec">
      <h2>{t('report.recordings')}</h2>
      {#if report.recordings.length === 0}
        <p class="sub">{t('report.recordings.none')}</p>
      {:else}
        <dl class="kv" data-testid="report-recordings">
          {#each report.recordings as entry (entry.file_name)}
            <dt>{inputName(entry.input)}</dt>
            <dd>
              {entry.file_name}　{sizeText(entry.bytes)}
              {#if entry.failure}
                {@const key = `rec.reason.${entry.failure}`}
                <p class="stop note">{has(key) ? t(key) : t('rec.reason.unknown')}</p>
              {/if}
            </dd>
          {/each}
        </dl>
      {/if}
    </section>
  {/if}

  {#if others.length > 0}
    <section class="sec">
      <h2>{t('report.past')}</h2>
      <ul class="list" data-testid="report-list">
        {#each others as entry (entry.id)}
          <li>
            <div class="grow">
              <div class="t">{day(entry.started_unix_ms)} {minute(entry.started_unix_ms)}</div>
              <div class="sub small">
                {t('report.past.line', {
                  length: roughly(entry.ended_unix_ms - entry.started_unix_ms),
                  count: entry.destinations,
                })}
                {#if entry.trouble}<span class="warn">　{t('report.past.trouble')}</span>{/if}
              </div>
            </div>
            <a class="button" href={`#/reports/${encodeURIComponent(entry.id)}`}>{t('report.open')}</a>
          </li>
        {/each}
      </ul>
    </section>
  {/if}
</main>

<style>
  .wide {
    max-width: none;
  }

  .top {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-start;
    gap: 12px 24px;
  }

  .title {
    flex: 1;
    min-width: 0;
  }

  .title h1 {
    font-size: 22px;
  }

  .title p {
    margin-top: 6px;
  }

  .buttons {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 12px;
  }

  .small {
    font-size: 13px;
  }

  .summary {
    display: flex;
    flex-wrap: wrap;
    gap: 12px 48px;
    margin-top: 18px;
  }

  .summary dt {
    color: var(--sub);
    font-size: 13px;
  }

  .summary dd {
    font-size: 22px;
    font-weight: 500;
    letter-spacing: -0.01em;
    line-height: 1.3;
    white-space: nowrap;
  }

  .summary dd.zero {
    color: var(--sub);
  }

  small {
    font-size: 13px;
    font-weight: 400;
    color: var(--sub);
    letter-spacing: 0;
    margin-left: 4px;
  }

  .rep {
    border-collapse: collapse;
    width: 100%;
    margin-top: 12px;
  }

  .rep th,
  .rep td {
    padding: 10px 16px 10px 0;
    border-bottom: 1px solid var(--rule);
    text-align: right;
    font-weight: 400;
    white-space: nowrap;
    vertical-align: top;
  }

  .rep th:first-child,
  .rep td:first-child {
    text-align: left;
    white-space: normal;
    overflow-wrap: anywhere;
  }

  .rep thead th {
    color: var(--sub);
    font-size: 13px;
  }

  .rep tbody td:first-child {
    font-size: 16px;
    font-weight: 500;
  }

  .note {
    font-size: 13px;
    font-weight: 400;
    margin-top: 2px;
  }

  .sec {
    margin-top: 32px;
    padding-top: 20px;
    border-top: 1px solid var(--rule);
  }

  .sec h2 {
    font-size: 17px;
    margin-bottom: 8px;
  }

  .kv {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    gap: 4px 20px;
    margin-top: 8px;
  }

  .kv dt {
    color: var(--sub);
    white-space: nowrap;
  }

  .kv dd {
    min-width: 0;
    overflow-wrap: anywhere;
  }

  .hint {
    margin-top: 6px;
  }

  .list {
    list-style: none;
    margin-top: 16px;
    border-top: 1px solid var(--rule);
  }

  .list li {
    display: flex;
    align-items: center;
    gap: 16px;
    min-height: 60px;
    padding: 8px 0;
    border-bottom: 1px solid var(--rule);
  }

  .grow {
    flex: 1;
    min-width: 0;
  }

  .t {
    font-size: 17px;
    font-weight: 500;
  }

  .said {
    order: -1;
  }

  @media (max-width: 640px) {
    .title {
      flex-basis: 100%;
    }

    .said {
      order: 1;
    }

    .wide-only {
      display: none;
    }

    .rep tbody td:first-child {
      font-size: 15px;
    }

  }
</style>
