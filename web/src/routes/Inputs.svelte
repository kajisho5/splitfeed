<script lang="ts">
  import { onMount } from 'svelte';
  import { ApiFailure, api } from '../lib/api';
  import { errorText, t } from '../lib/i18n.svelte';
  import type { IngestInfo, InputId } from '../lib/types';

  let info = $state<IngestInfo | null>(null);
  let failure = $state('');
  /// 作り直しを確かめている入力。
  let asking = $state<InputId | null>(null);
  /// 作り直したキー。この画面を離れると消える（どこにも保存しない）。
  let fresh = $state<Partial<Record<InputId, string>>>({});
  let shown = $state<Partial<Record<InputId, boolean>>>({});
  let copied = $state('');

  onMount(async () => {
    try {
      info = await api.ingest();
    } catch (error) {
      if (error instanceof ApiFailure) failure = errorText(error.code);
      else throw error;
    }
  });

  async function regenerate(input: InputId) {
    failure = '';
    asking = null;
    try {
      const result = await api.regenerateInputKey(input);
      fresh[input] = result.key;
      shown[input] = false;
    } catch (error) {
      if (error instanceof ApiFailure) failure = errorText(error.code);
      else throw error;
    }
  }

  async function copy(what: string, text: string) {
    try {
      await navigator.clipboard.writeText(text);
      copied = what;
    } catch {
      copied = `${what}:failed`;
    }
    setTimeout(() => {
      if (copied.startsWith(what)) copied = '';
    }, 2000);
  }

  function copyLabel(what: string): string {
    if (copied === what) return t('inputs.copied');
    if (copied === `${what}:failed`) return t('inputs.copyFailed');
    return t('inputs.copy');
  }
</script>

<main class="page">
  <h1>{t('inputs.title')}</h1>
  <p class="lead">{t('inputs.lead')}</p>

  {#if failure}<p class="stop" role="alert">{failure}</p>{/if}

  {#if info}
    <section>
      <h2>{t('inputs.server')}</h2>
      <div class="line">
        <code>{info.server_url}</code>
        <button onclick={() => copy('server', info?.server_url ?? '')} aria-live="polite">
          {copyLabel('server')}
        </button>
      </div>
    </section>

    {#each info.inputs as input (input)}
      {@const key = fresh[input]}
      <section>
        <h2>{t(`input.${input}`)}</h2>
        <div class="label sub">{t('inputs.key')}</div>
        {#if key}
          <p class="warn note">{t('inputs.key.new')}</p>
          <div class="line">
            <code data-testid={`key-${input}`}>{shown[input] ? key : '•'.repeat(24)}</code>
            <button onclick={() => copy(input, key)} aria-live="polite">{copyLabel(input)}</button>
            <button class="quiet" onclick={() => (shown[input] = !shown[input])}>
              {shown[input] ? t('inputs.key.hide') : t('inputs.key.show')}
            </button>
          </div>
        {:else}
          <p class="sub note">{t('inputs.key.hidden')}</p>
        {/if}

        {#if asking === input}
          <p class="note">{t('inputs.key.ask', { name: t(`input.name.${input}`) })}</p>
          <div class="line">
            <button class="danger" onclick={() => regenerate(input)}>{t('inputs.key.confirm')}</button>
            <button onclick={() => (asking = null)}>{t('dest.cancel')}</button>
          </div>
        {:else}
          <button onclick={() => (asking = input)}>{t('inputs.key.regenerate')}</button>
        {/if}
      </section>
    {/each}

    <p class="sub codecs">{t('inputs.codecs')}</p>
  {/if}
</main>

<style>
  section {
    border-top: 1px solid var(--rule);
    padding: 20px 0 24px;
  }

  h2 {
    margin-bottom: 12px;
  }

  .label {
    font-size: 13px;
  }

  .note {
    font-size: 13px;
    margin: 4px 0 12px;
  }

  .line {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 12px;
    margin-bottom: 12px;
  }

  code {
    font-family: inherit;
    font-size: 16px;
    background: var(--surface);
    border: 1px solid var(--rule);
    border-radius: 4px;
    padding: 10px 12px;
    min-width: 0;
    overflow-wrap: anywhere;
    user-select: all;
  }

  .codecs {
    border-top: 1px solid var(--rule);
    padding-top: 20px;
    font-size: 13px;
  }
</style>
