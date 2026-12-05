<script lang="ts">
  import { onMount } from 'svelte';
  import { ApiFailure, api } from '../lib/api';
  import { errorText, t } from '../lib/i18n.svelte';
  import { live } from '../lib/live.svelte';
  import type { DestinationInfo, DestinationInput, InputId } from '../lib/types';

  /// 開いている編集の相手。配信先の id、新しく作るなら 'new'、一覧だけなら null。
  let { editing }: { editing: string | null } = $props();

  let list = $state<DestinationInfo[] | null>(null);
  let failure = $state('');
  let fieldError = $state<{ field: string; text: string } | null>(null);
  let saving = $state(false);
  let askingDelete = $state(false);

  const max = $derived(live.session?.max_destinations ?? 8);
  const target = $derived(
    editing && editing !== 'new' ? (list?.find((entry) => entry.id === editing) ?? null) : null,
  );
  const full = $derived((list?.length ?? 0) >= max);

  const blank = (): DestinationInput => ({
    name: '',
    enabled: true,
    input: 'landscape',
    url: '',
    stream_key: '',
  });
  let form = $state<DestinationInput>(blank());

  async function load() {
    try {
      list = await api.destinations();
    } catch (error) {
      if (error instanceof ApiFailure) failure = errorText(error.code);
      else throw error;
    }
  }

  onMount(load);

  // 編集の相手が変わったら、欄を入れ直す。キーの欄はいつも空から。
  $effect(() => {
    void editing;
    fieldError = null;
    failure = '';
    askingDelete = false;
    form = target
      ? { name: target.name, enabled: target.enabled, input: target.input, url: target.url, stream_key: '' }
      : blank();
  });

  function close() {
    location.hash = '#/destinations';
  }

  function fail(error: unknown) {
    if (!(error instanceof ApiFailure)) throw error;
    if (error.field) fieldError = { field: error.field, text: errorText(error.code) };
    else failure = errorText(error.code);
  }

  async function save(event: SubmitEvent) {
    event.preventDefault();
    if (saving) return;
    saving = true;
    fieldError = null;
    failure = '';
    try {
      if (target) await api.updateDestination(target.id, form);
      else await api.createDestination(form);
      form.stream_key = '';
      await load();
      close();
    } catch (error) {
      fail(error);
    } finally {
      saving = false;
    }
  }

  async function remove() {
    if (!target) return;
    try {
      await api.deleteDestination(target.id);
      await load();
      close();
    } catch (error) {
      fail(error);
    }
  }

  const inputs: InputId[] = ['landscape', 'portrait'];
  const errorFor = (field: string) => (fieldError?.field === field ? fieldError.text : '');
</script>

<main class="page">
  <h1>{t('dest.title')}</h1>
  <p class="lead">{t('dest.lead', { max })}</p>

  {#if failure}<p class="stop failure" role="alert">{failure}</p>{/if}

  {#if editing && (editing === 'new' || target)}
    <form onsubmit={save} novalidate>
      <h2>{target ? t('dest.form.edit') : t('dest.form.new')}</h2>

      <label for="name">{t('dest.field.name')}</label>
      <input
        id="name"
        type="text"
        maxlength="60"
        autocomplete="off"
        bind:value={form.name}
        aria-invalid={errorFor('name') ? 'true' : undefined}
        aria-describedby="name-error"
      />
      <p class="stop hint" id="name-error">{errorFor('name')}</p>

      <fieldset>
        <legend>{t('dest.field.input')}</legend>
        {#each inputs as input (input)}
          <label class="choice">
            <input type="radio" name="input" value={input} bind:group={form.input} />
            {t(`input.${input}`)}
          </label>
        {/each}
      </fieldset>

      <label for="url">{t('dest.field.url')}</label>
      <input
        id="url"
        type="text"
        inputmode="url"
        autocomplete="off"
        autocapitalize="off"
        spellcheck="false"
        placeholder="rtmps://live.example.com/live"
        bind:value={form.url}
        aria-invalid={errorFor('url') ? 'true' : undefined}
        aria-describedby="url-hint"
      />
      <p class="hint" id="url-hint">
        {#if errorFor('url')}<span class="stop">{errorFor('url')}</span>
        {:else}<span class="sub">{t('dest.field.url.hint')}</span>{/if}
      </p>

      <label for="key">{t('dest.field.key')}</label>
      <input
        id="key"
        type="password"
        autocomplete="off"
        spellcheck="false"
        bind:value={form.stream_key}
        aria-invalid={errorFor('stream_key') ? 'true' : undefined}
        aria-describedby="key-hint"
      />
      <p class="hint" id="key-hint">
        {#if errorFor('stream_key')}<span class="stop">{errorFor('stream_key')}</span>
        {:else}<span class="sub">
            {target?.has_key ? t('dest.field.key.saved') : t('dest.field.key.hint')}
          </span>{/if}
      </p>

      <label class="choice enabled">
        <input type="checkbox" bind:checked={form.enabled} />
        {t('dest.field.enabled')}
      </label>

      <div class="buttons">
        <button type="submit" class="primary" disabled={saving}>{t('dest.save')}</button>
        <button type="button" onclick={close}>{t('dest.cancel')}</button>
        {#if target}
          <span class="spacer"></span>
          {#if askingDelete}
            <span class="sub ask">{t('dest.delete.ask', { name: target.name })}</span>
            <button type="button" class="danger" onclick={remove}>{t('dest.delete.confirm')}</button>
            <button type="button" onclick={() => (askingDelete = false)}>{t('dest.cancel')}</button>
          {:else}
            <button type="button" class="danger" onclick={() => (askingDelete = true)}>
              {t('dest.delete')}
            </button>
          {/if}
        {/if}
      </div>
    </form>
  {:else if list}
    {#if list.length === 0}
      <p class="sub none">{t('dest.none')}</p>
    {:else}
      <ul>
        {#each list as entry (entry.id)}
          <li>
            <div class="who">
              <div class="name" title={entry.name}>{entry.name}</div>
              <div class="sub where">{t(`input.${entry.input}`)} → {entry.url}</div>
              {#if !entry.enabled || !entry.has_key || entry.local_address}
                <div class="tags">
                  {#if !entry.enabled}<span class="sub">{t('dest.off')}</span>{/if}
                  {#if !entry.has_key}<span class="stop">{t('dest.noKey')}</span>{/if}
                  {#if entry.local_address}<span class="warn">{t('dest.local')}</span>{/if}
                </div>
              {/if}
            </div>
            <a class="button" href={`#/destinations/${encodeURIComponent(entry.id)}`}>
              {t('dest.edit')}
            </a>
          </li>
        {/each}
      </ul>
    {/if}
    {#if full}
      <p class="sub">{t('dest.full', { max })}</p>
    {:else}
      <a class="button" href="#/destinations/new">{t('dest.add')}</a>
    {/if}
  {/if}
</main>

<style>
  .failure {
    margin-bottom: 16px;
  }

  ul {
    list-style: none;
    border-top: 1px solid var(--rule);
    margin-bottom: 24px;
  }

  li {
    display: flex;
    align-items: center;
    gap: 24px;
    padding: 16px 0;
    border-bottom: 1px solid var(--rule);
  }

  .who {
    flex: 1;
    min-width: 0;
  }

  .name {
    font-size: 18px;
    font-weight: 500;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .where {
    font-size: 13px;
    overflow-wrap: anywhere;
  }

  .tags {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 16px;
    font-size: 13px;
    margin-top: 4px;
  }

  .none {
    margin-bottom: 24px;
  }

  form {
    max-width: 560px;
    border-top: 1px solid var(--rule);
    padding-top: 20px;
  }

  form h2 {
    margin-bottom: 20px;
  }

  label,
  legend {
    display: block;
    font-size: 13px;
    color: var(--sub);
    margin-bottom: 6px;
  }

  fieldset {
    border: 0;
    margin-bottom: 20px;
  }

  .choice {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    min-height: 44px;
    margin: 0 24px 0 0;
    font-size: 14px;
    color: var(--text);
    cursor: pointer;
  }

  .choice input {
    width: 18px;
    height: 18px;
    accent-color: var(--text);
  }

  .enabled {
    display: flex;
    margin-bottom: 20px;
  }

  .hint {
    font-size: 13px;
    min-height: 20px;
    margin: 4px 0 16px;
  }

  .buttons {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 12px;
  }

  .primary {
    background: var(--text);
    border-color: var(--text);
    color: var(--ground);
    font-weight: 500;
  }

  .primary:disabled {
    background: var(--rule);
    border-color: var(--rule);
    color: var(--sub);
  }

  .spacer {
    flex: 1;
  }

  .ask {
    font-size: 13px;
    flex-basis: 100%;
  }
</style>
