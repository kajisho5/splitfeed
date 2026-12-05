<script lang="ts">
  import { t } from '../lib/i18n.svelte';
</script>

<main class="page">
  <h1>{t('translate.title')}</h1>
  <p class="status"><span class="mark ring"></span>{t('translate.status')}</p>
  <p class="sub">{t('translate.body')}</p>
</main>

<style>
  .status {
    display: flex;
    align-items: center;
    gap: 10px;
    margin: 20px 0 8px;
    font-size: 16px;
    color: var(--sub);
  }
</style>
