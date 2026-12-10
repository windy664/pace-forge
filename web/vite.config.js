/* 控制台前端构建（bun + vite）。
 *
 * 源文件仍是 src/web/frontend 下的经典 script：六个 js 按骨架顺序共享全局
 * 词法作用域（core.js 头注释有说明）。这里不把它们改造成 ES module——那会
 * 动到运行期语义；构建只做三件事：
 *   1. 按固定顺序把六个 js 拼成一个 bundle.js（顺序即原骨架顺序），
 *      拼完用 esbuild 解析一遍当语法门（#86 那类多余 `{` 在构建期就炸）；
 *   2. 让 vite 处理 index.html 与 console.css（压缩、接线）；
 *   3. vendor/（Leaflet）原样拷进 dist，不改一个字节——它的 css 里
 *      url(images/…) 与运行期图标路径都按 /vendor/leaflet/ 写死。
 *
 * 产物名固定（不带 hash），dist/ 随仓库提交：cargo 用 include_bytes! 嵌入，
 * 本地没装 bun 也能编；CI 里重新构建并 diff dist，钉住「提交的产物 == 源构建」。
 */
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { transform } from 'esbuild';
import { defineConfig } from 'vite';

const FRONTEND = resolve(import.meta.dirname, '../src/web/frontend');
/* 与旧骨架 <script src> 顺序一致；core.js 的顶层绑定被后面文件直接引用。 */
const ORDER = ['core', 'generate', 'map', 'draw', 'records', 'boot'];
const LEAFLET = [
  'leaflet.js',
  'leaflet.css',
  'LICENSE',
  'images/marker-icon.png',
  'images/marker-icon-2x.png',
  'images/marker-shadow.png',
  'images/layers.png',
  'images/layers-2x.png',
];
const CSS_TAG = '<link rel="stylesheet" href="/vendor/leaflet/leaflet.css">';
const JS_TAG = '<script src="/vendor/leaflet/leaflet.js"></script>';

function classicBundle() {
  return {
    name: 'pace-classic-bundle',
    apply: 'build',
    // Leaflet 两个标签先摘掉，别让 vite 把它的 css 合并/改写 url()；
    // post 阶段再原样放回去。vendor 字节由 generateBundle 原样 emit。
    transformIndexHtml: {
      order: 'pre',
      handler(html) {
        return html
          .replace(CSS_TAG, '<!--PACE_LEAFLET_CSS-->')
          .replace(JS_TAG, '<!--PACE_LEAFLET_JS-->')
          .replace(/[ \t]*<script src="\/js\/[a-z]+\.js"><\/script>\r?\n/g, '');
      },
    },
    async generateBundle() {
      // Windows 检出可能是 CRLF；统一成 LF，保证各平台产物逐字节一致。
      const parts = ORDER.map((n) =>
        readFileSync(resolve(FRONTEND, `js/${n}.js`), 'utf8').replace(/\r\n/g, '\n'),
      );
      const source = parts.join('\n;\n');
      // 只解析不取输出：语法门，同时保持产物字节与源拼接一致（测试对着源断言）。
      await transform(source, { minify: false, target: 'es2020' });
      this.emitFile({ type: 'asset', fileName: 'js/bundle.js', source });
      for (const rel of LEAFLET) {
        this.emitFile({
          type: 'asset',
          fileName: `vendor/leaflet/${rel}`,
          source: readFileSync(resolve(FRONTEND, `vendor/leaflet/${rel}`)),
        });
      }
    },
  };
}

function restoreLeaflet() {
  return {
    name: 'pace-restore-leaflet',
    apply: 'build',
    transformIndexHtml: {
      order: 'post',
      handler(html) {
        return html
          .replace('<!--PACE_LEAFLET_CSS-->', CSS_TAG)
          .replace('<!--PACE_LEAFLET_JS-->', JS_TAG)
          .replace('</body>', '<script src="/js/bundle.js"></script>\n</body>')
          .replace(/\r\n/g, '\n');
      },
    },
  };
}

export default defineConfig({
  root: FRONTEND,
  publicDir: false,
  plugins: [classicBundle(), restoreLeaflet()],
  build: {
    outDir: resolve(import.meta.dirname, 'dist'),
    emptyOutDir: true,
    assetsInlineLimit: 0,
    rollupOptions: {
      output: {
        assetFileNames: (info) =>
          (info.names || []).some((n) => n.endsWith('.css'))
            ? 'assets/console.css'
            : 'assets/[name][extname]',
        entryFileNames: 'js/[name].js',
      },
    },
  },
});