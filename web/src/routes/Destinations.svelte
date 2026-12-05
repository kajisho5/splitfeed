<script lang="ts">
  import { onMount } from 'svelte';
  import { ApiFailure, api } from '../lib/api';
  import { errorText, t } from '../lib/i18n.svelte';
  import { live, refresh } from '../lib/live.svelte';
  import type {
    DestinationInfo,
    DestinationInput,
    InputId,
    Service,
    SetEntry,
    StartMode,
  } from '../lib/types';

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
    credential: 'saved',
    service: null,
  });
  let form = $state<DestinationInput>(blank());

  let services = $state<Service[]>([]);
  const chosen = $derived(services.find((service) => service.id === form.service) ?? null);
  /// サービスを選んだ結果の一言（接続先を入れた／貼ってもらう）。
  let serviceNote = $state('');

  const sets = $derived(live.state?.broadcast.sets ?? []);
  const startMode = $derived(live.state?.broadcast.start_mode ?? null);
  let adding = $state(false);
  let newSetName = $state('');
  /// 名前を変えている最中のセットと、その欄。
  let renaming = $state<string | null>(null);
  let renameTo = $state('');

  async function load() {
    try {
      [list, services] = await Promise.all([api.destinations(), api.services()]);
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
    serviceNote = '';
    form = target
      ? {
          name: target.name,
          enabled: target.enabled,
          input: target.input,
          url: target.url,
          stream_key: '',
          credential: target.credential,
          service: target.service,
        }
      : blank();
  });

  function chooseService(event: Event) {
    form.service = (event.currentTarget as HTMLSelectElement).value || null;
    const service = services.find((entry) => entry.id === form.service);
    if (!service) {
      serviceNote = '';
      return;
    }
    form.credential = service.credential;
    if (service.endpoint) {
      const { scheme, host, port, app } = service.endpoint;
      form.url = `${scheme}://${host}:${port}/${app}`;
      serviceNote = t('dest.service.filled', { name: service.name });
    } else {
      serviceNote = t('dest.service.paste', { name: service.name });
    }
  }

  /// セットと始め方の変更。終わったら、中継の状態を取り直す。
  /// 断られたら `undo` で、押す前の見た目に戻す。
  async function change(action: () => Promise<unknown>, undo?: () => void) {
    failure = '';
    try {
      await action();
    } catch (error) {
      undo?.();
      fail(error);
    }
    await refresh();
  }

  function toggle(set: SetEntry, id: string, event: Event) {
    const box = event.currentTarget as HTMLInputElement;
    const members = box.checked
      ? [...set.destinations, id]
      : set.destinations.filter((member) => member !== id);
    const before = set.destinations.includes(id);
    void change(
      () => api.updateSet(set.id, set.name, members),
      () => (box.checked = before),
    );
  }

  async function createSet(event: SubmitEvent) {
    event.preventDefault();
    await change(async () => {
      await api.createSet(newSetName, (list ?? []).map((entry) => entry.id));
      adding = false;
      newSetName = '';
    });
  }

  async function rename(event: SubmitEvent, set: SetEntry) {
    event.preventDefault();
    await change(async () => {
      await api.updateSet(set.id, renameTo, set.destinations);
      renaming = null;
    });
  }

  function chooseMode(mode: StartMode, event: Event) {
    const form = (event.currentTarget as HTMLInputElement).form;
    const before = startMode;
    void change(
      () => api.updateSettings(mode),
      () => {
        const radio = form?.querySelector<HTMLInputElement>(`input[name="start-mode"][value="${before}"]`);
        if (radio) radio.checked = true;
      },
    );
  }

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
      await Promise.all([load(), refresh()]);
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
      await Promise.all([load(), refresh()]);
      close();
    } catch (error) {
      fail(error);
    }
  }

  const inputs: InputId[] = ['landscape', 'portrait'];
  const modes: StartMode[] = ['manual', 'auto'];
  const errorFor = (field: string) => (fieldError?.field === field ? fieldError.text : '');
</script>

<main class="page">
  <h1>{t('dest.title')}</h1>
  <p class="lead">{t('dest.lead.sets', { max })}</p>

  {#if failure}<p class="stop failure" role="alert">{failure}</p>{/if}

  {#if editing && (editing === 'new' || target)}
    <form onsubmit={save} novalidate>
      <h2>{target ? t('dest.form.edit') : t('dest.form.new')}</h2>

      <label for="service">{t('dest.field.service')}</label>
      <select id="service" value={form.service ?? ''} onchange={chooseService} aria-describedby="service-hint">
        <option value="">{t('dest.service.custom')}</option>
        {#each services as service (service.id)}
          <option value={service.id}>{service.name}</option>
        {/each}
      </select>
      <p class="hint sub" id="service-hint">
        {#if errorFor('service')}<span class="stop">{errorFor('service')}</span>
        {:else}{serviceNote || t('dest.service.hint')}{/if}
      </p>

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

      <fieldset class="keys">
        <legend>{t('dest.field.key')}</legend>
        <label class="choice">
          <input type="radio" name="credential" value="saved" bind:group={form.credential} />
          {t('dest.key.saved')}
        </label>
        {#if form.credential === 'saved'}
          <div class="inset">
            <input
              id="key"
              type="password"
              autocomplete="off"
              spellcheck="false"
              aria-label={t('dest.field.key')}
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
          </div>
        {/if}
        <label class="choice">
          <input
            type="radio"
            name="credential"
            value="each_time"
            bind:group={form.credential}
            onchange={() => (form.stream_key = '')}
          />
          {t('dest.key.eachTime')}
        </label>
        {#if form.credential === 'each_time'}
          <p class="hint sub inset">{t('dest.key.eachTime.hint')}</p>
        {/if}
      </fieldset>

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
      <div class="scroll">
        <table>
          <thead>
            <tr>
              <th scope="col">{t('dest.col.name')}</th>
              {#each sets as set (set.id)}
                <th scope="col" class="set" title={set.name}>{set.name}</th>
              {/each}
              <th></th>
            </tr>
          </thead>
          <tbody>
            {#each list as entry (entry.id)}
              {@const eachTime = entry.credential === 'each_time'}
              <tr>
                <td class="who">
                  <div class="name" title={entry.name}>{entry.name}</div>
                  <div class="sub where">{t(`input.${entry.input}`)} → {entry.url}</div>
                  {#if !entry.enabled || eachTime || (!entry.has_key && !eachTime) || entry.local_address}
                    <div class="tags">
                      {#if !entry.enabled}<span class="sub">{t('dest.off')}</span>{/if}
                      {#if eachTime}<span class="sub">{t('dest.eachTime')}</span>
                      {:else if !entry.has_key}<span class="stop">{t('dest.noKey')}</span>{/if}
                      {#if entry.local_address}<span class="warn">{t('dest.local')}</span>{/if}
                    </div>
                  {/if}
                </td>
                {#each sets as set (set.id)}
                  <td class="set">
                    <input
                      type="checkbox"
                      aria-label={t('set.member', { set: set.name, name: entry.name })}
                      checked={set.destinations.includes(entry.id)}
                      onchange={(event) => toggle(set, entry.id, event)}
                    />
                  </td>
                {/each}
                <td class="edit">
                  <a
                    class="button"
                    href={`#/destinations/${encodeURIComponent(entry.id)}`}
                    aria-label={t('set.edit', { name: entry.name })}
                  >
                    {t('dest.edit')}
                  </a>
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/if}
    {#if full}
      <p class="sub">{t('dest.full', { max })}</p>
    {:else}
      <a class="button" href="#/destinations/new">{t('dest.add')}</a>
    {/if}

    {#if list.length > 0}
      <section class="sets">
        <h2>{t('go.set')}</h2>
        {#each sets as set (set.id)}
          <div class="setline">
            {#if renaming === set.id}
              <form class="inline" onsubmit={(event) => rename(event, set)}>
                <input type="text" maxlength="40" aria-label={t('set.name')} bind:value={renameTo} />
                <button type="submit" disabled={!renameTo.trim()}>{t('dest.save')}</button>
                <button type="button" onclick={() => (renaming = null)}>{t('dest.cancel')}</button>
              </form>
            {:else}
              <span class="setname" title={set.name}>{set.name}</span>
              <button
                onclick={() => {
                  renaming = set.id;
                  renameTo = set.name;
                }}
              >
                {t('set.rename')}
              </button>
              <button class="danger" onclick={() => change(() => api.deleteSet(set.id))}>
                {t('set.delete')}
              </button>
            {/if}
          </div>
        {/each}
        {#if adding}
          <form class="inline" onsubmit={createSet}>
            <input type="text" maxlength="40" aria-label={t('set.name')} placeholder={t('set.name')} bind:value={newSetName} />
            <button type="submit" disabled={!newSetName.trim()}>{t('set.create')}</button>
            <button type="button" onclick={() => (adding = false)}>{t('dest.cancel')}</button>
          </form>
          <p class="sub small">{t('set.add.hint')}</p>
        {:else}
          <button onclick={() => (adding = true)}>{t('set.add')}</button>
        {/if}
      </section>
    {/if}

    {#if startMode}
      <form class="mode" aria-labelledby="mode-title">
        <h2 id="mode-title">{t('mode.title')}</h2>
        {#each modes as mode (mode)}
          <label class="choice">
            <input
              type="radio"
              name="start-mode"
              value={mode}
              checked={startMode === mode}
              onchange={(event) => chooseMode(mode, event)}
            />
            {t(`mode.${mode}`)}
          </label>
        {/each}
      </form>
    {/if}
  {/if}
</main>

<style>
  .failure {
    margin-bottom: 16px;
  }

  .scroll {
    overflow-x: auto;
    margin-bottom: 24px;
  }

  table {
    width: 100%;
    border-collapse: collapse;
  }

  th {
    text-align: left;
    font-size: 13px;
    font-weight: 400;
    color: var(--sub);
    padding: 0 0 10px;
    border-bottom: 1px solid var(--rule);
  }

  td {
    padding: 16px 0;
    border-bottom: 1px solid var(--rule);
    vertical-align: middle;
  }

  .who {
    min-width: 200px;
    max-width: 0;
    width: 100%;
    padding-right: 24px;
  }

  th.set,
  td.set {
    text-align: center;
    padding-left: 12px;
    padding-right: 12px;
    max-width: 120px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  td.set input {
    width: 20px;
    height: 20px;
    accent-color: var(--text);
  }

  td.edit {
    text-align: right;
    padding-left: 12px;
    white-space: nowrap;
  }

  .sets {
    margin-top: 36px;
    border-top: 1px solid var(--rule);
    padding-top: 20px;
    max-width: 560px;
  }

  .sets h2 {
    margin-bottom: 12px;
  }

  .setline,
  .inline {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 12px;
    margin-bottom: 12px;
  }

  .inline {
    max-width: none;
    border: 0;
    padding: 0;
    flex: 1;
  }

  .inline input {
    flex: 1;
    min-width: 160px;
  }

  .setname {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .small {
    font-size: 13px;
  }

  .mode {
    margin-top: 36px;
  }

  .mode h2 {
    margin-bottom: 8px;
  }

  .mode .choice {
    display: flex;
    margin-right: 0;
  }

  .keys .choice {
    display: flex;
    margin-right: 0;
  }

  .inset {
    margin-left: 26px;
  }

  select {
    width: 100%;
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
