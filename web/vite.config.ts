// SPDX-License-Identifier: AGPL-3.0-or-later
import { defineConfig } from 'vite'
import { svelte } from '@sveltejs/vite-plugin-svelte'
export default defineConfig({ plugins: [svelte()], build: { target: 'es2022', assetsInlineLimit: 0, modulePreload: { polyfill: false } }, server: { proxy: { '/api': 'http://127.0.0.1:18090', '/ws': { target: 'ws://127.0.0.1:18090', ws: true } } } })
