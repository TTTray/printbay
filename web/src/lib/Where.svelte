<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { app } from './store.svelte'
</script>
{#if app.folder && !app.view}<nav aria-label="Where">{#each [['/files', 'Print Bay'], ['/folder', app.folder]] as [p, t]}<a href={p} aria-current={app.path === p ? 'page' : undefined}>{t}</a>{/each}</nav>{/if}
<style>nav { display: flex; } a { flex: 1; min-height: 44px; padding: 10px 14px; text-align: center; text-decoration: none; font-weight: 600; border: 1px solid var(--line); overflow-wrap: anywhere; } a + a { border-left: 0; } a[aria-current] { background: #fff; color: var(--canvas); } @media (min-width: 640px) { nav { max-width: 420px; } }</style>
