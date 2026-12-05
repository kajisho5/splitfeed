<script lang="ts">
  // はじめての設定。配信先が1つも無いあいだ、中継の画面に出す。
  import { onMount } from 'svelte';
  import { ApiFailure, api } from '../lib/api';
  import { fps } from '../lib/format';
  import { errorText, t } from '../lib/i18n.svelte';
  import type { InputView } from '../lib/types';

  let { inputs }: { inputs: InputView[] } = $props();

  let server = $state('');
  let failure = $state('');
  let copied = $state<'' | 'done' | 'failed'>('');

  onMount(async () => {
    try {
      server = (await api.ingest()).server_url;
    } catch (error) {
      if (error instanceof ApiFailure) failure = errorText(error.code);
      else throw error;
    }
  });

  async function copy() {
    try {
      await navigator.clipboard.writeText(server);
      copied = 'done';
    } catch {
      copied = 'failed';
    }
    setTimeout(() => (copied = ''), 2000);
  }

  const copyLabel = $derived(
    copied === 'done' ? t('inputs.copied') : copied === 'failed' ? t('inputs.copyFailed') : t('inputs.copy'),
  );

  /// OBS から届いている入力。
  const arrived = $derived(inputs.filter((input) => input.state === 'publishing'));

  function shape(input: InputView): string {
    const parts = [t(`input.${input.id}`)];
    if (input.width && input.height) parts.push(`${input.width}×${input.height}`);
    if (input.framerate) parts.push(`${fps(input.framerate)}${t('unit.fps')}`);
    return parts.join('　');
  }
</script>

<section class="first" data-testid="first-run">
  <h1>{t('first.title')}</h1>
  <p class="sub lead">{t('first.lead')}</p>

  <ol>
    <li>
      <span class="number">1</span>
      <div>
        <h2>{t('first.1.title')}</h2>
        <p class="sub">{t('first.1.body')}</p>
        <a class="button" href="#/destinations/new">{t('first.1.action')}</a>
      </div>
    </li>
    <li>
      <span class="number">2</span>
      <div>
        <h2>{t('first.2.title')}</h2>
        <p class="sub">{t('first.2.body')}</p>
        {#if failure}<p class="stop" role="alert">{failure}</p>{/if}
        {#if server}
          <div class="line">
            <span class="sub label">{t('first.2.server')}</span>
            <code>{server}</code>
            <button onclick={copy} aria-live="polite">{copyLabel}</button>
          </div>
        {/if}
        <a class="button" href="#/inputs">{t('first.2.action')}</a>
      </div>
    </li>
    <li>
      <span class="number" class:done={arrived.length > 0}>
        {#if arrived.length > 0}<span class="mark dot"></span>{:else}3{/if}
      </span>
      <div>
        <h2>{t('first.3.title')}</h2>
        <p class="sub">{t('first.3.body')}</p>
        {#each arrived as input (input.id)}
          <p class="arrived">{t('first.3.arrived', { name: shape(input) })}</p>
        {/each}
      </div>
    </li>
  </ol>
</section>

<style>
  .first {
    max-width: 680px;
    padding-bottom: 12px;
  }

  .lead {
    margin: 8px 0 24px;
  }

  ol {
    list-style: none;
    border-top: 1px solid var(--rule);
  }

  li {
    display: grid;
    grid-template-columns: 44px minmax(0, 1fr);
    padding: 22px 0 24px;
    border-bottom: 1px solid var(--rule);
  }

  .number {
    font-size: 22px;
    font-weight: 500;
    line-height: 1.3;
  }

  .number .mark {
    display: inline-block;
    width: 12px;
    height: 12px;
  }

  h2 {
    font-size: 18px;
    font-weight: 500;
  }

  li p {
    font-size: 14px;
    margin: 6px 0 14px;
    text-wrap: pretty;
  }

  li p:last-child {
    margin-bottom: 0;
  }

  .arrived {
    color: var(--text);
  }

  .line {
    display: flex;
    align-items: center;
    gap: 12px;
    margin-bottom: 14px;
  }

  .label {
    font-size: 13px;
    white-space: nowrap;
  }

  code {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }

  @media (max-width: 640px) {
    .line {
      flex-wrap: wrap;
    }

    code {
      flex-basis: 100%;
      order: 3;
    }
  }
</style>
