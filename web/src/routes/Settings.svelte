<script lang="ts">
  // 録画の置き場所と、通知する出来事。
  import { onMount } from 'svelte';
  import { ApiFailure, api } from '../lib/api';
  import { wholeGb } from '../lib/format';
  import { errorText, t } from '../lib/i18n.svelte';
  import type { NotifySettings, Settings } from '../lib/types';

  let settings = $state<Settings | null>(null);
  let dir = $state('');
  let failure = $state('');
  let dirError = $state('');
  let note = $state('');
  let busy = $state(false);

  function take(next: Settings) {
    settings = next;
    dir = next.recording.dir;
  }

  async function run(action: () => Promise<void>, undo?: () => void) {
    if (busy) return;
    busy = true;
    failure = '';
    dirError = '';
    note = '';
    try {
      await action();
    } catch (error) {
      undo?.();
      if (!(error instanceof ApiFailure)) throw error;
      if (error.field === 'dir') dirError = errorText(error.code);
      else failure = errorText(error.code);
    } finally {
      busy = false;
    }
  }

  onMount(() => run(async () => take(await api.settings())));

  const dirChanged = $derived(settings !== null && dir.trim() !== settings.recording.dir);

  function saveDir(event: Event) {
    event.preventDefault();
    if (!settings) return;
    const withBroadcast = settings.recording.with_broadcast;
    void run(async () => {
      take(await api.updateRecording(dir.trim(), withBroadcast));
      note = t('settings.rec.saved');
    });
  }

  function toggleWith(event: Event) {
    if (!settings) return;
    const box = event.currentTarget as HTMLInputElement;
    const saved = settings.recording.dir;
    // 置き場所の欄は、書きかけのまま残す（保存済みの場所で送る）。
    const typing = dir;
    void run(
      async () => {
        take(await api.updateRecording(saved, box.checked));
        dir = typing;
      },
      () => (box.checked = !box.checked),
    );
  }

  function toggleNotify(key: keyof NotifySettings, event: Event) {
    if (!settings) return;
    const box = event.currentTarget as HTMLInputElement;
    const next = { ...settings.notify, [key]: box.checked };
    const typing = dir;
    void run(
      async () => {
        take(await api.updateNotify(next));
        dir = typing;
      },
      () => (box.checked = !box.checked),
    );
  }

  function test() {
    void run(async () => {
      await api.testNotification();
      note = t('settings.notify.sent');
    });
  }

  const kinds = ['destination', 'input', 'recording'] as const;
</script>

<main class="page">
  <h1>{t('settings.title')}</h1>

  {#if failure}<p class="stop" role="alert">{failure}</p>{/if}

  {#if settings}
    <section>
      <h2>{t('settings.rec')}</h2>
      <p class="sub lead">{t('settings.rec.lead')}</p>

      <form onsubmit={saveDir}>
        <label for="rec-dir">{t('settings.rec.dir')}</label>
        <div class="row">
          <input
            id="rec-dir"
            type="text"
            autocomplete="off"
            autocapitalize="off"
            spellcheck="false"
            bind:value={dir}
            aria-invalid={dirError ? 'true' : undefined}
            aria-describedby="rec-dir-hint"
          />
          {#if dirChanged}
            <button type="submit" disabled={busy}>{t('settings.rec.save')}</button>
          {/if}
        </div>
        <p class="hint" id="rec-dir-hint">
          {#if dirError}
            <span class="stop" role="alert">{dirError}</span>
          {:else}
            <span class="sub" data-testid="rec-free">
              {settings.recording.free_bytes === null
                ? t('settings.rec.freeUnknown')
                : t('settings.rec.free', { free: wholeGb(settings.recording.free_bytes) })}{t(
                'settings.rec.low',
                { min: wholeGb(settings.recording.min_free_bytes) },
              )}
            </span>
          {/if}
        </p>
      </form>

      <label class="choice">
        <input type="checkbox" checked={settings.recording.with_broadcast} onchange={toggleWith} />
        {t('settings.rec.with')}
      </label>
    </section>

    <section>
      <h2>{t('settings.notify')}</h2>
      <p class="sub lead">{t('settings.notify.lead')}</p>
      {#if !settings.notify_available}
        <p class="warn lead">{t('settings.notify.unavailable')}</p>
      {/if}
      {#each kinds as kind (kind)}
        <label class="choice">
          <input
            type="checkbox"
            checked={settings.notify[kind]}
            onchange={(event) => toggleNotify(kind, event)}
          />
          {t(`settings.notify.${kind}`)}
        </label>
      {/each}
      <div class="row test">
        <button disabled={busy || !settings.notify_available} onclick={test}>
          {t('settings.notify.test')}
        </button>
      </div>
    </section>

    {#if note}<p class="sub said" role="status">{note}</p>{/if}
  {/if}
</main>

<style>
  .page {
    max-width: 780px;
  }

  h1 {
    font-size: 22px;
  }

  section {
    margin-top: 24px;
    padding-top: 22px;
    border-top: 1px solid var(--rule);
  }

  h2 {
    font-size: 17px;
  }

  .lead {
    margin-top: 8px;
    text-wrap: pretty;
    word-break: auto-phrase;
  }

  label[for] {
    display: block;
    color: var(--sub);
    font-size: 13px;
    margin: 20px 0 6px;
  }

  .row {
    display: flex;
    gap: 12px;
    align-items: center;
  }

  .row input {
    flex: 1;
    min-width: 0;
  }

  .hint {
    font-size: 13px;
    margin-top: 6px;
  }

  .choice {
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: 44px;
    margin-top: 6px;
    cursor: pointer;
  }

  .choice input {
    width: 18px;
    height: 18px;
    flex: none;
    accent-color: var(--text);
  }

  .test {
    margin-top: 14px;
  }

  .said {
    font-size: 13px;
    margin-top: 16px;
  }

  @media (max-width: 640px) {
    .row {
      flex-wrap: wrap;
    }

    .row input {
      flex-basis: 100%;
    }
  }
</style>
