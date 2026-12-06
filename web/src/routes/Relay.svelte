<script lang="ts">
  import { ApiFailure, api } from '../lib/api';
  import { clock, count, kbps, mib } from '../lib/format';
  import { errorText, locale, t } from '../lib/i18n.svelte';
  import { live, refresh } from '../lib/live.svelte';
  import FirstRun from './FirstRun.svelte';
  import type { FindingText, InputId, LineResult, PcCheck } from '../lib/types';
  import Group, { type Row } from './Group.svelte';

  // 届かなくなったことに気づくための、このPCの時計。
  let wall = $state(Date.now());
  $effect(() => {
    const timer = setInterval(() => (wall = Date.now()), 1000);
    return () => clearInterval(timer);
  });

  const view = $derived(live.state);
  /// 最後の状態から何秒たったか。3秒を超えたら、古いと知らせる。
  const staleSeconds = $derived(live.receivedAt ? Math.floor((wall - live.receivedAt) / 1000) : 0);
  /// サーバーの時計で見た「いま」。届いていないあいだは、たった分だけ進める。
  const now = $derived(view ? view.at_unix_ms + Math.max(0, wall - live.receivedAt) : wall);

  const groups = $derived.by(() => {
    if (!view) return [];
    // 設定に足した順に並べる。順番の表にまだ無いもの（足した直後）は最後に置く。
    const place = (id: string) => {
      const index = view.order.indexOf(id);
      return index < 0 ? view.order.length : index;
    };
    const target = (id: string) =>
      view.broadcast.destinations.find((plan) => plan.id === id)?.target ?? false;
    const all: (Row & { input: InputId })[] = [
      ...view.destinations.map((destination) => ({
        id: destination.id,
        name: destination.name,
        input: destination.input,
        state: destination.state,
        // 入り直し待ちの理由は、直近のエラーに入っている。
        reason: destination.reason ?? destination.last_error?.code ?? null,
        retryInMs: destination.retry_in_ms,
        sendRateBps: destination.send_rate_bps,
        queueAgeMs: destination.queue_age_ms,
        reconnects: destination.reconnects,
        target: target(destination.id),
      })),
      // キーが無い配信先は心臓部に載っていないので、ここで行にする。
      ...view.keyless.map((keyless) => ({
        id: keyless.id,
        name: keyless.name,
        input: keyless.input,
        state: 'needs_attention' as const,
        reason: 'keyless',
        retryInMs: null,
        sendRateBps: 0,
        queueAgeMs: 0,
        reconnects: 0,
        target: target(keyless.id),
      })),
    ].sort((left, right) => place(left.id) - place(right.id));
    return view.inputs.map((input) => ({
      input,
      rows: all.filter((row) => row.input === input.id),
      check: view.checks.find((check) => check.input === input.id) ?? null,
      recording: view.recordings.find((recording) => recording.input === input.id) ?? null,
      marks: view.session.recording_markers.find((entry) => entry.input === input.id)?.markers ?? 0,
    }));
  });

  const rows = $derived(groups.flatMap((group) => group.rows));
  /// いま送っている（つなぎに行っている途中も含む）配信先があるか。
  const sending = $derived(
    rows.some(
      (row) =>
        ['connecting', 'live', 'backoff', 'needs_resync', 'stopping'].includes(row.state) ||
        (row.state === 'needs_attention' && row.reason !== 'keyless'),
    ),
  );
  /// 「配信を始める」で、いますぐ送り始められる件数。キー待ちは、行でキーを入れて始める。
  const startable = $derived(rows.filter((row) => row.target && row.state === 'held').length);
  const receiving = $derived(view?.inputs.some((input) => input.state !== 'idle') ?? false);
  /// 受けている入力の、配信前チェックで見つかった件数。
  const issues = $derived(
    groups
      .filter((group) => group.input.state === 'publishing' && group.check)
      .reduce(
        (sum, group) =>
          sum + (group.check?.warnings.length ?? 0) + (group.check?.orientation === 'mismatch' ? 1 : 0),
        0,
      ),
  );
  const sets = $derived(view?.broadcast.sets ?? []);
  const manual = $derived(view?.broadcast.start_mode === 'manual');

  /// 録っている（始めている途中も含む）録画があるか。止まった録画は数えない。
  const recordingNow = $derived(view?.recordings.some((recording) => recording.state !== 'failed') ?? false);
  /// 回線チェックの対象（「配信を始める」で送る配信先）があり、まだ送っていない。
  const canCheck = $derived(!sending && rows.some((row) => row.target));
  /// 必要な上りの目安：受けている入力ごとに、入力の量 × 送る配信先の数。
  const need = $derived.by(() => {
    if (!view || sending) return null;
    const parts = view.inputs
      .filter((input) => input.state === 'publishing' && input.bitrate_bps > 0)
      .map((input) => ({
        input,
        count: rows.filter((row) => row.input === input.id && row.target).length,
      }))
      .filter((part) => part.count > 0);
    if (parts.length === 0) return null;
    const total = parts.reduce((sum, part) => sum + part.input.bitrate_bps * part.count, 0);
    return {
      mbps: Math.ceil(total / 1_000_000),
      parts: parts
        .map((part) =>
          t('go.need.part', {
            name: t(`input.name.${part.input.id}`),
            kbps: kbps(part.input.bitrate_bps),
            count: part.count,
          }),
        )
        .join(t('go.need.join')),
    };
  });

  let lines = $state<Record<string, LineResult>>({});
  let checked = $state(false);
  let checking = $state(false);
  // 送り始めたら、下見の結果は古い。片づける。
  $effect(() => {
    if (sending && checked) {
      lines = {};
      checked = false;
    }
  });

  async function checkLines() {
    checking = true;
    await run(async () => {
      const results = await api.lineCheck();
      lines = Object.fromEntries(results.map((result) => [result.id, result]));
      checked = true;
    });
    checking = false;
  }

  let marked = $state('');
  let markedTimer: ReturnType<typeof setTimeout> | undefined;
  async function mark() {
    await run(async () => {
      await api.mark();
      await refresh();
      marked = t('foot.mark.done', { count: count(live.state?.session.markers ?? 0) });
      clearTimeout(markedTimer);
      markedTimer = setTimeout(() => (marked = ''), 4000);
    });
  }

  let failure = $state('');
  let busy = $state(false);
  let askingStop = $state(false);

  async function run(action: () => Promise<unknown>, undo?: () => void) {
    if (busy) return;
    busy = true;
    failure = '';
    askingStop = false;
    try {
      await action();
      await refresh();
    } catch (error) {
      undo?.();
      if (error instanceof ApiFailure) failure = errorText(error.code);
      else throw error;
    } finally {
      busy = false;
    }
  }

  function chooseSet(event: Event) {
    const select = event.currentTarget as HTMLSelectElement;
    const before = view?.broadcast.active_set ?? '';
    // 断られたら、選ぶ前の値に戻す。
    void run(
      () => api.activateSet(select.value || null),
      () => (select.value = before),
    );
  }

  const empty = $derived(groups.every((group) => group.rows.length === 0));

  function finding(text: FindingText | null): string {
    return text ? text[locale.lang] : '';
  }

  /// Livecanary の1行。入れていないPCでは出さない。
  function pcLine(check: PcCheck): { tone: string; mark: string; text: string } | null {
    switch (check.status) {
      case 'absent':
        return null;
      case 'clear':
        return { tone: 'sub', mark: 'dot', text: t('pc.clear') };
      case 'look':
      case 'alert': {
        const head =
          check.count > 0 ? t(`pc.${check.status}`, { count: check.count }) : t(`pc.${check.status}.none`);
        const first = finding(check.first);
        const more = check.count > 1 ? `（${t('pc.more', { count: check.count - 1 })}）` : '';
        return {
          tone: check.status === 'alert' ? 'stop' : 'warn',
          mark: check.status === 'alert' ? 'square' : 'ring',
          text: first ? `${head}：${first}${more}` : head,
        };
      }
      case 'unknown':
        return { tone: 'sub', mark: 'ring', text: t(`pc.unknown.${check.why}`) };
    }
  }

  const pc = $derived(view ? pcLine(view.pc_check) : null);
</script>

{#if view}
  <main>
    <div class="banners">
      {#if staleSeconds > 3}
        <p class="warn" role="status">{t('relay.stale', { seconds: staleSeconds })}</p>
      {/if}
      {#if view.relay.listen_error}
        <p class="stop" role="alert">{t('relay.listenError')}</p>
      {:else if !view.relay.accepting}
        <p class="warn" role="status">{t('relay.stopped')}</p>
      {/if}
      {#each view.notices as notice (notice)}
        <p class="warn">{t(`notice.${notice}`)}</p>
      {/each}
    </div>

    {#if empty}
      <FirstRun inputs={view.inputs} />
    {:else}
      {#each groups as group (group.input.id)}
        <Group
          input={group.input}
          rows={group.rows}
          {now}
          check={group.check}
          recording={group.recording}
          marks={group.marks}
          {lines}
        />
      {/each}

      {#if failure}<p class="stop failure" role="alert">{failure}</p>{/if}

      {#if startable > 0 || sets.length > 0 || (manual && !sending) || canCheck}
        <section class="go" data-testid="go">
          {#if startable > 0}
            <button class="start" disabled={busy} onclick={() => run(api.startBroadcast)}>
              {t('go.start', { count: startable })}
            </button>
          {/if}
          {#if sets.length > 0}
            <select
              aria-label={t('go.set')}
              title={sending ? t('go.set.locked') : undefined}
              disabled={sending || busy}
              value={view.broadcast.active_set ?? ''}
              onchange={chooseSet}
            >
              <option value="">{t('go.set')}：{t('go.set.all')}</option>
              {#each sets as set (set.id)}
                <option value={set.id}>{t('go.set')}：{set.name}</option>
              {/each}
            </select>
          {/if}
          {#if canCheck}
            <button disabled={busy} onclick={checkLines} data-testid="line-check">
              {checking ? t('line.busy') : checked ? t('line.again') : t('line.check')}
            </button>
          {/if}
          {#if startable > 0 && issues > 0}
            <p class="warn">{t('go.issues', { count: issues })}</p>
          {:else if !receiving && !sending}
            <p class="sub">{t('go.waiting')}</p>
          {:else if sending && sets.length > 0}
            <p class="sub">{t('go.set.locked')}</p>
          {/if}
          {#if need}
            <p class="sub need" data-testid="need">{t('go.need', need)}</p>
          {/if}
        </section>
      {/if}
    {/if}
  </main>

  <footer>
    <div>{t('foot.uptime')}<b>{clock(view.uptime_ms)}</b></div>
    <div>
      {t('foot.memory')}<b>{mib(view.memory.payload_bytes)}</b> / {mib(view.memory.budget_bytes)} MiB
    </div>
    {#if pc}
      <div class={`pc ${pc.tone}`}>
        <span class={`mark ${pc.mark}`}></span>
        <span title={`${t('pc.title')}：${pc.text}`}>{t('pc.title')}：{pc.text}</span>
      </div>
    {/if}
    {#if sending || recordingNow || receiving}
      <div class="end" class:alone={!pc}>
        {#if marked}<span class="ask" role="status">{marked}</span>{/if}
        {#if sending || recordingNow}
          <button disabled={busy} onclick={mark}>{t('foot.mark')}</button>
        {/if}
        {#if recordingNow}
          <button disabled={busy} onclick={() => run(api.stopRecording)}>{t('foot.rec.stop')}</button>
        {:else if receiving}
          <button disabled={busy} onclick={() => run(api.startRecording)}>{t('foot.rec.start')}</button>
        {/if}
        {#if !sending}
          <!-- 配信していないあいだは、「配信を終える」は出さない。 -->
        {:else if askingStop}
          <span class="ask">{t('go.stop.ask')}</span>
          <button class="danger" disabled={busy} onclick={() => run(api.stopBroadcast)}>
            {t('go.stop.confirm')}
          </button>
          <button onclick={() => (askingStop = false)}>{t('relay.stop.cancel')}</button>
        {:else}
          <button onclick={() => (askingStop = true)}>{t('go.stop')}</button>
        {/if}
      </div>
    {/if}
  </footer>
{/if}

<style>
  main {
    padding: 28px 40px 0;
  }

  main > :global(.group + .group) {
    margin-top: 28px;
  }

  .banners p {
    font-size: 13px;
    margin-bottom: 12px;
  }

  .failure {
    font-size: 13px;
    margin-top: 20px;
  }

  .go {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 12px 20px;
    margin-top: 28px;
    padding-top: 20px;
    border-top: 1px solid var(--rule);
  }

  .go .start {
    min-height: 56px;
    padding: 0 30px;
    background: var(--text);
    border-color: var(--text);
    color: var(--ground);
    font-size: 18px;
    font-weight: 500;
  }

  .go .start:disabled {
    background: var(--rule);
    border-color: var(--rule);
    color: var(--sub);
  }

  .go select {
    width: 220px;
    min-height: 44px;
  }

  .go p {
    font-size: 13px;
    min-width: 0;
  }

  .go .need {
    flex-basis: 100%;
  }

  .end {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 12px;
    white-space: normal;
  }

  .end.alone {
    margin-left: auto;
  }

  .end .ask {
    font-size: 13px;
  }

  footer {
    display: flex;
    gap: 40px;
    align-items: baseline;
    margin: 24px 40px 0;
    padding: 16px 0 24px;
    border-top: 1px solid var(--rule);
    color: var(--sub);
    font-size: 13px;
  }

  footer b {
    color: var(--text);
    font-weight: 500;
    font-size: 15px;
    margin-left: 8px;
  }

  footer > div {
    white-space: nowrap;
  }

  .pc {
    margin-left: auto;
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
  }

  .pc span:last-child {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  @media (max-width: 1100px) {
    footer {
      flex-wrap: wrap;
      row-gap: 8px;
    }

    .pc {
      margin-left: 0;
      flex-basis: 100%;
    }

    .end.alone {
      margin-left: 0;
    }
  }

  @media (max-width: 640px) {
    main {
      padding: 20px 20px 0;
    }

    footer {
      margin: 24px 20px 0;
      gap: 20px;
    }

    /* 電話の幅では、開始ボタンを画面の下に留めて、親指で押せるようにする。 */
    .go {
      display: contents;
    }

    .go > * {
      margin-top: 12px;
    }

    .go .start {
      position: sticky;
      bottom: 12px;
      width: 100%;
      margin-top: 28px;
      box-shadow: 0 0 0 12px var(--ground);
    }

    .go select {
      width: 100%;
    }
  }
</style>
