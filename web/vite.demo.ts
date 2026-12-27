// SPDX-License-Identifier: AGPL-3.0-or-later
// The demo page: the same pages, with pretend printers instead of a server. npx vite build -c vite.demo.ts
import { defineConfig } from 'vite'
import { svelte } from '@sveltejs/vite-plugin-svelte'
export default defineConfig({
  mode: 'demo', base: './', build: { target: 'es2022', outDir: 'dist-demo', assetsInlineLimit: 0, modulePreload: { polyfill: false } },
  plugins: [svelte(), { name: 'demo', transformIndexHtml: { order: 'pre', handler: h => h.replace('/src/main.ts', '/demo/main.ts').replace(/<link rel="manifest"[^>]*>\n/, '').replace('<title>Print Bay</title>', '<title>Print Bay demo</title>\n<meta name="description" content="Try Print Bay, a dashboard for Klipper, Bambu Lab and OctoPrint 3D printers, with pretend printers.">') } }],
})
