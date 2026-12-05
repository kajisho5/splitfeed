import { defineConfig, type Plugin } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

// 書体は woff2 だけを積む。woff は woff2 を読めない古いブラウザのための控えで、
// この画面が相手にするブラウザ（es2022 が動くもの）には要らない。積むと配布物がほぼ倍になる。
function woff2Only(): Plugin {
  return {
    name: 'splitfeed-woff2-only',
    enforce: 'pre',
    transform(code, id) {
      if (!id.includes('@fontsource') || !id.endsWith('.css')) return null;
      const trimmed = code.replace(/,\s*url\([^)]*\.woff\)\s*format\(['"]woff['"]\)/g, '');
      if (trimmed.includes('.woff)')) {
        throw new Error(`woff の参照を外せませんでした: ${id}`);
      }
      return { code: trimmed, map: null };
    },
  };
}

// 出来上がったファイルは dist に置き、アプリ本体（crates/app）が実行ファイルに埋め込む。
export default defineConfig({
  plugins: [woff2Only(), svelte()],
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    target: 'es2022',
    // 画面の JS と CSS は1つずつにまとめる（埋め込むファイルを減らす）。
    cssCodeSplit: false,
  },
});
