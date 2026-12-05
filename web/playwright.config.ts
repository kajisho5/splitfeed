import { defineConfig } from '@playwright/test';

// 画面のテスト。本物のアプリ（target/debug/splitfeed）を起動して、ブラウザで操作する。
// 先に `cargo build -p splitfeed -p splitfeed-testkit` を済ませておく。
export default defineConfig({
  testDir: 'e2e',
  // アプリを1つ起動して順に確かめるので、並べて走らせない。
  workers: 1,
  fullyParallel: false,
  timeout: 90_000,
  expect: { timeout: 15_000 },
  reporter: [['list']],
  use: {
    viewport: { width: 1280, height: 800 },
    locale: 'ja-JP',
    trace: 'off',
  },
});
