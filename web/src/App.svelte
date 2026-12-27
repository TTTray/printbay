<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { app, drop, load } from './lib/store.svelte'
  import Login from './pages/Login.svelte'
  import Fleet from './pages/Fleet.svelte'
  import Printer from './pages/Printer.svelte'
  import Files from './pages/Files.svelte'
  import Queue from './pages/Queue.svelte'
  load()
  const nav = [['/', 'Printers'], ['/files', 'Files'], ['/queue', 'Queue'], ['/history', 'History'], ['/more', 'More']]
  const wide = [['/', 'Printers'], ['/files', 'Files'], ['/queue', 'Queue'], ['/filament', 'Filament'], ['/history', 'History'], ['/timelapses', 'Timelapses'], ['/maintenance', 'Maintenance'], ['/settings', 'Settings']]
  const top = $derived('/' + (app.path.split('/')[1] ?? ''))
  const on = (p: string) => top === p || (p === '/files' && top === '/folder') || (p === '/' && top === '/p')
  const isMore = $derived(['/more', '/slice', '/filament', '/maintenance', '/timelapses', '/settings'].includes(top))
  // Pages used less often load when first opened.
  const lazy: Record<string, () => Promise<any>> = { '/folder': () => import('./pages/Folder.svelte'), '/slice': () => import('./pages/Slice.svelte'), '/filament': () => import('./pages/Filament.svelte'), '/maintenance': () => import('./pages/Care.svelte'), '/timelapses': () => import('./pages/Lapses.svelte'), '/history': () => import('./pages/History.svelte'), '/settings': () => import('./pages/Settings.svelte') }
  let recovering = $state(false), box: HTMLElement | undefined = $state()
  // Shown again for each message, so it always lands above an open form.
  $effect(() => { const n = app.toasts.length; if (!box?.showPopover) return; if (box.matches(':popover-open')) box.hidePopover(); if (n) box.showPopover() })
</script>

{#snippet toasts()}<div class="toasts" popover="manual" bind:this={box} role="status" aria-live="polite">{#each app.toasts as t (t.id)}<button class:bad={t.bad} onclick={() => drop(t.id)}>{#if t.bad}<b>{t.mark}</b>{/if}<span>{t.text}</span></button>{/each}</div>{/snippet}

{#if !app.loaded}
  <p class="wait cap">Connecting</p>
{:else if !app.user || recovering}
  <Login bind:recovering />
{:else}
  <header class="bar1">
    <a class="name" href="/"><b>Print Bay</b><span class="cap">DWG PB-001</span></a>
    <nav aria-label="Main">{#each wide as [p, t]}<a href={p} aria-current={on(p) ? 'page' : undefined}>{t}</a>{/each}</nav>
    {#if app.view}<span class="tag">View only</span>{/if}<span class="tag" class:dim={app.live} class:warn={!app.live}>{app.live ? 'Live' : 'Reconnecting'}</span>
  </header>
  <main>
    {#if top === '/'}<Fleet />
    {:else if top === '/p'}{#key app.path}<Printer id={app.path.split('/')[2]} />{/key}
    {:else if top === '/files'}<Files />
    {:else if top === '/queue'}<Queue />
    {:else if top === '/more'}
      <div class="page"><h1>More</h1><div class="panel list more">
        {#each [['/filament', 'Filament', 'Your spools and how much is left'], ['/timelapses', 'Timelapses', 'Watch, download or delete recordings'], ['/maintenance', 'Maintenance', 'Reminders by print hours, copies of printer settings'], ...(app.view ? [] : [['/slice', 'Slice', 'Turn a model into a print']]), ['/settings', 'Settings', app.view ? 'Notifications and your account' : 'Printers, alerts, costs, people and your account']] as [p, t, d]}<a href={p}><h2>{t}</h2><span class="soft">{d}</span></a>{/each}
      </div></div>
    {:else if lazy[top]}{#await lazy[top]() then m}<m.default />{:catch}<div class="page"><p class="err">This page could not be loaded. Reload to try again.</p></div>{/await}
    {:else}<div class="page"><h1>Page not found</h1><a href="/">Back to printers</a></div>{/if}
  </main>
  <nav class="tabs" aria-label="Main">{#each nav as [p, t]}<a href={p} aria-current={on(p) || (p === '/more' && isMore) ? 'page' : undefined}>{t}</a>{/each}</nav>
{/if}
{@render toasts()}

<style>
  .wait { padding: 40vh 0; text-align: center; }
  .bar1 { position: sticky; top: 0; z-index: 20; display: flex; align-items: center; gap: 24px; padding: var(--top) max(16px, env(safe-area-inset-right)) 0 max(16px, env(safe-area-inset-left)); min-height: calc(52px + var(--top)); background: var(--nav); backdrop-filter: blur(16px); -webkit-backdrop-filter: blur(16px); border-bottom: 1px solid rgba(255,255,255,.35); }
  .name { text-decoration: none; display: flex; align-items: baseline; gap: 12px; flex: 1; }
  .bar1 nav { display: none; }
  main { padding-bottom: calc(60px + var(--bot)); }
  .tabs { position: fixed; inset: auto 0 0; z-index: 20; display: grid; grid-template-columns: repeat(5, 1fr); background: var(--solid); border-top: 1px solid var(--line); padding-bottom: var(--bot); }
  .tabs a { min-height: 56px; display: grid; place-items: center; font-size: 12px; font-weight: 600; text-decoration: none; color: var(--t3); border-top: 3px solid transparent; letter-spacing: -.02em; }
  .tabs a[aria-current] { color: #fff; border-top-color: #fff; }
  .more a { display: grid; gap: 2px; text-decoration: none; }
  .toasts { position: fixed; z-index: 60; inset: calc(124px + var(--top)) 12px auto; margin: 0; padding: 0; border: 0; width: auto; background: none; color: inherit; overflow: visible; }
  /* Safari gives this area the height of the screen, so nothing in it may stretch. */
  .toasts:popover-open { display: grid; gap: 8px; justify-items: center; height: max-content; align-content: start; align-items: start; grid-auto-rows: max-content; pointer-events: none; }
  .toasts button { pointer-events: auto; background: var(--solid); border: 1px solid #fff; max-width: 560px; text-align: left; font-weight: 400; overflow-wrap: anywhere; display: flex; gap: 10px; }
  .toasts button.bad { background: #fff; color: var(--fault); font-weight: 600; } .toasts b { flex: none; text-transform: uppercase; font: 700 11px/22px var(--mono); }
  @media (min-width: 1100px) { .name .cap { display: inline !important; } }
  @media (min-width: 900px) {
    .name { flex: none; } .name .cap { display: none; } .bar1 nav { display: flex; gap: 20px; flex: 1; } .bar1 nav a { text-decoration: none; color: var(--t2); line-height: 50px; border-bottom: 2px solid transparent; } .bar1 nav a[aria-current] { color: #fff; border-color: #fff; }
    .tabs { display: none; } main { padding-bottom: 0; } .toasts { inset: auto 24px 24px auto; } .toasts:popover-open { justify-items: end; }
  }
</style>
