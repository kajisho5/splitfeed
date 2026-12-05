<script lang="ts">
  import { clock, mib } from '../lib/format';
  import { locale, t } from '../lib/i18n.svelte';
  import { live } from '../lib/live.svelte';
  import type { FindingText, InputId, PcCheck } from '../lib/types';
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
      })),
    ].sort((left, right) => place(left.id) - place(right.id));
    return view.inputs.map((input) => ({
      input,
      rows: all.filter((row) => row.input === input.id),
    }));
  });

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
      <section class="empty">
        <h1>{t('relay.empty.title')}</h1>
        <p class="sub">{t('relay.empty.body')}</p>
        <a class="button" href="#/destinations/new">{t('relay.empty.action')}</a>
      </section>
    {/if}

    {#each groups as group (group.input.id)}
      {#if !empty || group.input.state !== 'idle'}
        <Group input={group.input} rows={group.rows} {now} />
      {/if}
    {/each}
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

  .empty {
    padding: 28px 0 36px;
  }

  .empty p {
    margin: 8px 0 20px;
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
  }

  @media (max-width: 640px) {
    main {
      padding: 20px 20px 0;
    }

    footer {
      margin: 24px 20px 0;
      gap: 20px;
    }
  }
</style>
