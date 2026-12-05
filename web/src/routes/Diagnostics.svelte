<script lang="ts">
  import { onMount } from 'svelte';
  import { ApiFailure, api } from '../lib/api';
  import { mib, timeOfDay } from '../lib/format';
  import { errorText, t } from '../lib/i18n.svelte';
  import { live } from '../lib/live.svelte';
  import type { Diagnostics } from '../lib/types';

  let data = $state<Diagnostics | null>(null);
  let failure = $state('');

  async function load() {
    failure = '';
    try {
      data = await api.diagnostics();
    } catch (error) {
      if (error instanceof ApiFailure) failure = errorText(error.code);
      else throw error;
    }
  }

  async function save() {
    failure = '';
    try {
      const blob = await api.exportDiagnostics();
      const link = document.createElement('a');
      link.href = URL.createObjectURL(blob);
      link.download = 'splitfeed-diagnostics.json';
      link.click();
      URL.revokeObjectURL(link.href);
    } catch (error) {
      if (error instanceof ApiFailure) failure = errorText(error.code);
      else throw error;
    }
  }

  /// 配信先の番号を、いまの表示名に直す。もう無い配信先は番号のまま出す。
  function destinationName(id: string): string {
    const state = live.state;
    const found =
      state?.destinations.find((entry) => entry.id === id) ??
      state?.keyless.find((entry) => entry.id === id);
    return found ? found.name : id;
  }

  // 新しいものを上に。
  const events = $derived(data ? [...data.events].reverse() : []);

  onMount(load);
</script>

<main class="page wide">
  <h1>{t('diag.title')}</h1>
  <p class="lead">{t('diag.lead', { count: 200 })}</p>

  {#if failure}<p class="stop" role="alert">{failure}</p>{/if}

  <section class="export">
    <p class="sub">{t('diag.export.what')}</p>
    <div class="buttons">
      <button onclick={save}>{t('diag.export')}</button>
      <button class="quiet" onclick={load}>{t('diag.reload')}</button>
    </div>
  </section>

  {#if data}
    <p class="sub version">
      {t('diag.version', { version: data.app_version, os: data.os, arch: data.arch })}
      {#if data.process}
        <br />{t('diag.process', {
          memory: mib(data.process.memory_bytes),
          cpu: data.process.cpu_percent.toFixed(1),
        })}
      {/if}
      <br />{t('diag.logs')}
    </p>
    {#if events.length === 0}
      <p class="sub">{t('diag.none')}</p>
    {:else}
      <div class="scroll">
        <table>
          <thead>
            <tr>
              <th>{t('diag.col.time')}</th>
              <th>{t('diag.col.event')}</th>
              <th>{t('diag.col.where')}</th>
              <th>{t('diag.col.detail')}</th>
            </tr>
          </thead>
          <tbody>
            {#each events as event (event.seq)}
              <tr>
                <td class="time">{timeOfDay(event.at_unix_ms)}</td>
                <td>{event.code}</td>
                <td>
                  {event.input ? t(`input.name.${event.input}`) : ''}
                  {event.destination ? destinationName(event.destination) : ''}
                </td>
                <td class="detail">{event.detail}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/if}
  {/if}
</main>

<style>
  .wide {
    max-width: 1100px;
  }

  .export {
    border-top: 1px solid var(--rule);
    border-bottom: 1px solid var(--rule);
    padding: 16px 0;
    margin-bottom: 20px;
    font-size: 13px;
  }

  .buttons {
    display: flex;
    gap: 8px;
    margin-top: 12px;
  }

  .version {
    font-size: 13px;
    margin-bottom: 12px;
  }

  .scroll {
    overflow-x: auto;
  }

  table {
    width: 100%;
    /* 狭い窓では、列をつぶさずに表ごと横へ送る。 */
    min-width: 600px;
    border-collapse: collapse;
    font-size: 13px;
  }

  th {
    text-align: left;
    font-weight: 400;
    color: var(--sub);
    padding: 8px 16px 8px 0;
    border-bottom: 1px solid var(--rule);
    white-space: nowrap;
  }

  td {
    padding: 8px 16px 8px 0;
    border-bottom: 1px solid var(--rule);
    vertical-align: top;
  }

  .time {
    white-space: nowrap;
    color: var(--sub);
  }

  .detail {
    overflow-wrap: anywhere;
    color: var(--sub);
  }
</style>
