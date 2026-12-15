import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import { defineConfig, type Plugin } from 'vite';

// Leaflet 走 npm 依赖（不再往仓库里塞 vendor 副本）：构建时把它的 dist 拷进
// dist/vendor/leaflet，页面仍按 /vendor/leaflet/* 同步加载，离线可用。
const LEAFLET_SRC = resolve(import.meta.dirname, 'node_modules/leaflet/dist');
const LEAFLET_FILES = [
  'leaflet.js',
  'leaflet.css',
  'images/marker-icon.png',
  'images/marker-icon-2x.png',
  'images/marker-shadow.png',
  'images/layers.png',
  'images/layers-2x.png',
];

function copyLeafletVendor(): Plugin {
  return {
    name: 'pace-copy-leaflet-vendor',
    apply: 'build',
    generateBundle() {
      for (const rel of LEAFLET_FILES) {
        this.emitFile({
          type: 'asset',
          fileName: `vendor/leaflet/${rel}`,
          source: readFileSync(resolve(LEAFLET_SRC, rel)),
        });
      }
      this.emitFile({
        type: 'asset',
        fileName: 'vendor/leaflet/LICENSE',
        source: readFileSync(resolve(LEAFLET_SRC, '../LICENSE')),
      });
    },
  };
}

export default defineConfig({
  plugins: [react(), tailwindcss(), copyLeafletVendor()],
  resolve: {
    alias: {
      '@': resolve(import.meta.dirname, 'src'),
    },
  },
  server: {
    port: 5173,
    proxy: {
      '/api': 'http://127.0.0.1:9999',
      '/vendor': 'http://127.0.0.1:9999',
    },
  },
  build: {
    outDir: resolve(import.meta.dirname, 'dist'),
    emptyOutDir: true,
    assetsInlineLimit: 0,
    sourcemap: false,
    rollupOptions: {
      output: {
        // 固定文件名：供 Rust include_bytes!/include_str! 无哈希静态嵌入，零额外 crate 依赖。
        inlineDynamicImports: true,
        entryFileNames: 'assets/app.js',
        assetFileNames: (info) =>
          (info.names || []).some((n) => n.endsWith('.css'))
            ? 'assets/app.css'
            : 'assets/[name][extname]',
      },
    },
  },
});
