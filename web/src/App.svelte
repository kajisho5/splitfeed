<script lang="ts">
  import { onMount } from 'svelte';
  import { live, retryLater, start } from './lib/live.svelte';
  import { locale, setLang, t } from './lib/i18n.svelte';
  import Relay from './routes/Relay.svelte';
  import Destinations from './routes/Destinations.svelte';
  import Inputs from './routes/Inputs.svelte';
  import Translate from './routes/Translate.svelte';
  import Diagnostics from './routes/Diagnostics.svelte';
  import Reports from './routes/Reports.svelte';
  import Settings from './routes/Settings.svelte';
  import StopButton from './lib/StopButton.svelte';

  const pages = ['relay', 'destinations', 'inputs', 'reports', 'translate', 'diagnostics', 'settings'] as const;
  type Page = (typeof pages)[number];

  function read(): { page: Page; arg: string | null } {
    const [, name = '', arg = ''] = location.hash.split('/');
    const page = pages.find((candidate) => candidate === name) ?? 'relay';
    return { page, arg: arg ? decodeURIComponent(arg) : null };
  }

  let route = $state(read());

  onMount(() => {
    document.documentElement.lang = locale.lang;
    const onHash = () => (route = read());
    addEventListener('hashchange', onHash);
    void start();
    const stopRetry = retryLater();
    return () => {
      removeEventListener('hashchange', onHash);
      stopRetry();
    };
  });
</script>

<header>
  <div class="brand">SPLITFEED</div>
  {#if live.access === 'ok'}
    <nav aria-label={t('nav.label')}>
      {#each pages as page (page)}
        <a href={`#/${page}`} aria-current={route.page === page ? 'page' : undefined}>
          {t(`nav.${page}`)}
        </a>
      {/each}
    </nav>
  {/if}
  <div class="right">
    <button class="quiet" onclick={() => setLang(locale.lang === 'ja' ? 'en' : 'ja')}>
      {t('lang.switch')}
    </button>
    {#if live.access === 'ok' && route.page === 'relay'}
      <StopButton />
    {/if}
  </div>
</header>

{#if live.access === 'checking'}
  <main class="gate"><p class="sub">{t('access.checking')}</p></main>
{:else if live.access === 'denied'}
  <main class="gate">
    <h1>{t('access.denied.title')}</h1>
    <p class="sub">{t('access.denied.body')}</p>
  </main>
{:else if live.access === 'unreachable'}
  <main class="gate">
    <h1>{t('access.unreachable.title')}</h1>
    <p class="sub">{t('access.unreachable.body')}</p>
  </main>
{:else if route.page === 'relay'}
  <Relay />
{:else if route.page === 'destinations'}
  <Destinations editing={route.arg} />
{:else if route.page === 'inputs'}
  <Inputs />
{:else if route.page === 'reports'}
  <Reports open={route.arg} />
{:else if route.page === 'translate'}
  <Translate />
{:else if route.page === 'settings'}
  <Settings />
{:else}
  <Diagnostics />
{/if}

<style>
  header {
    display: flex;
    align-items: center;
    min-height: 60px;
    padding: 0 40px;
    border-bottom: 1px solid var(--rule);
    gap: 16px;
  }

  .brand {
    font-weight: 500;
    letter-spacing: 0.08em;
    margin-right: 26px;
  }

  nav {
    display: flex;
    gap: 32px;
    align-self: stretch;
    min-width: 0;
  }

  nav a {
    display: flex;
    align-items: center;
    color: var(--sub);
    text-decoration: none;
    border-bottom: 2px solid transparent;
    margin-bottom: -1px;
    white-space: nowrap;
  }

  nav a:hover {
    color: var(--text);
  }

  nav a[aria-current] {
    color: var(--text);
    border-bottom-color: var(--text);
  }

  .right {
    margin-left: auto;
    display: flex;
    align-items: center;
    gap: 12px;
  }

  .gate {
    padding: 80px 40px;
    max-width: 640px;
  }

  .gate h1 {
    margin-bottom: 12px;
  }

  @media (max-width: 820px) {
    header {
      flex-wrap: wrap;
      padding: 8px 20px 0;
    }

    nav {
      order: 3;
      flex-basis: 100%;
      gap: 22px;
      min-height: 44px;
      overflow-x: auto;
    }
  }
</style>
