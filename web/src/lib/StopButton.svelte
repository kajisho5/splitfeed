<script lang="ts">
  // 受付の開始と停止。停止は取り返しがつかない（配信が切れる）ので、2回押させる。
  import { ApiFailure, api } from './api';
  import { errorText, t } from './i18n.svelte';
  import { live } from './live.svelte';

  let asking = $state(false);
  let failure = $state('');

  const accepting = $derived(live.state?.relay.accepting ?? false);

  async function run(action: () => Promise<unknown>) {
    failure = '';
    asking = false;
    try {
      await action();
    } catch (error) {
      if (error instanceof ApiFailure) failure = errorText(error.code);
      else throw error;
    }
  }
</script>

{#if failure}
  <span class="stop" role="alert">{failure}</span>
{/if}
{#if !live.state}
  <!-- 状態がまだ届いていない。押せるボタンを出さない。 -->
{:else if !accepting}
  <button onclick={() => run(api.startRelay)}>{t('relay.start')}</button>
{:else if asking}
  <span class="ask">{t('relay.stop.ask')}</span>
  <button class="danger" onclick={() => run(api.stopRelay)}>{t('relay.stop.confirm')}</button>
  <button onclick={() => (asking = false)}>{t('relay.stop.cancel')}</button>
{:else}
  <button onclick={() => (asking = true)}>{t('relay.stop')}</button>
{/if}

<style>
  .ask {
    color: var(--sub);
    font-size: 13px;
  }
</style>
