<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { api, get, post, upload } from '../lib/api'
  import { app, go, run, toast } from '../lib/store.svelte'
  import { size, when } from '../lib/fmt'
  import PrintSheet from '../lib/PrintSheet.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Twice from '../lib/Twice.svelte'
  import Where from '../lib/Where.svelte'
  import type { FileRow } from '../lib/types'
  type Item = { name: string; path: string; dir: boolean; size: number; at: number; kind: '' | 'print' | 'model'; thumb: boolean }
  let got = $state.raw<{ path: string; items: Item[]; more: boolean } | null>(null), err = $state(''), find = $state(''), newest = $state(localStorage.getItem('pb-sort') === 'new'), limit = $state(80), ups = $state<{ name: string; f: number }[]>([]), over = $state(false)
  let print = $state<FileRow | null>(null), more = $state<Item | null>(null), name = $state(''), making = $state(false), moving = $state<Item | null>(null), busy = $state(''), pick: HTMLInputElement
  const path = $derived(new URLSearchParams(app.search).get('path') ?? ''), q = (p: string) => encodeURIComponent(p), to = (p: string) => '/folder' + (p ? '?path=' + q(p) : ''), join = (d: string, n: string) => d ? d + '/' + n : n, up = (p: string) => p.split('/').slice(0, -1).join('/')
  const crumbs = $derived(path ? path.split('/').map((n, i, a) => [n, a.slice(0, i + 1).join('/')]) : [])
  $effect(() => { path; find = ''; limit = 80 })
  $effect(() => {
    app.rev.files; const p = path, s = find.trim(); let on = true
    const t = setTimeout(() => get(`folder?path=${q(p)}&search=${q(s)}`).then(r => { if (on) { got = r; err = '' } }).catch(e => { if (on) { got = null; err = e.message } }), s ? 300 : 0)
    return () => { on = false; clearTimeout(t) }
  })
  const items = $derived(!got ? [] : newest ? [...got.items].sort((a, b) => Number(b.dir) - Number(a.dir) || b.at - a.at) : got.items)
  const add = async (l: FileList | null | undefined) => { const d = path; for (const f of l ?? []) { ups.push({ name: f.name, f: 0 }); const u = ups[ups.length - 1]; try { await upload('folder/upload?path=' + q(d), f, x => u.f = x) } catch (e: any) { toast(`${f.name}: ${e.message}`, true) } ups = ups.filter(x => x !== u) } if (pick) pick.value = '' }
  const use = async (i: Item) => { busy = i.path; await run(async () => { const f: FileRow = await post('folder/open', { path: i.path }); more = null; if (f.meta.kind === 'print') print = f; else go('/slice?file=' + f.id) }); busy = '' }
  const move = (from: string, dest: string, said: string) => run(() => api('PATCH', 'folder', { from, to: dest }), said)
  const make = async () => { if (await run(() => post('folder', { path: join(path, name) }), 'Folder made')) making = false }
</script>
<svelte:window ondragover={e => { e.preventDefault(); over = true }} ondragleave={e => { if (!e.relatedTarget) over = false }} ondrop={e => { e.preventDefault(); over = false; add(e.dataTransfer?.files) }} />
<div class="page">
  <div class="head"><h1>Files</h1><div class="row"><button onclick={() => { making = true; name = '' }}>New folder</button><button class="main" onclick={() => pick.click()}>Upload</button></div><input bind:this={pick} type="file" multiple hidden onchange={() => add(pick.files)}></div>
  <Where />
  <nav class="crumbs" aria-label="Folder"><a href="/folder" aria-current={path ? undefined : 'page'}>{app.folder}</a>{#each crumbs as [n, p]}<span aria-hidden="true">/</span><a href={to(p)} aria-current={p === path ? 'page' : undefined}>{n}</a>{/each}</nav>
  {#if moving}{@const m = moving}<div class="panel row wrap"><span class="grow">Moving <b>{m.name}</b>. Open the folder it should go to.</span><button onclick={() => moving = null}>Cancel</button><button class="main" disabled={up(m.path) === path || path === m.path || path.startsWith(m.path + '/')} onclick={async () => { if (await move(m.path, join(path, m.name), 'Moved')) moving = null }}>Move here</button></div>{/if}
  {#if over}<div class="hatch empty"><h2>Drop to upload here</h2></div>{/if}
  {#each ups as u}<div class="panel stack"><div class="row"><span class="grow cut">{u.name}</span><span class="num">{Math.round(u.f * 100)}%</span></div><div class="bar"><i style:width={u.f * 100 + '%'}></i></div></div>{/each}
  <div class="row wrap"><input class="s" type="search" placeholder={path ? 'Search in this folder' : 'Search everything'} aria-label="Search the folder" bind:value={find}><div class="row" style="gap:0">{#each [[false, 'Name'], [true, 'Newest']] as [k, t]}<button class:on={newest === k} aria-pressed={newest === k} onclick={() => { newest = k as boolean; localStorage.setItem('pb-sort', newest ? 'new' : '') }}>{t}</button>{/each}</div></div>
  {#if err}<p class="err">{err}</p>
  {:else if got && !items.length}<div class="hatch empty"><h2>{find ? 'Nothing matches' : 'This folder is empty'}</h2></div>
  {:else if items.length}<section class="panel list">
    {#each items.slice(0, limit) as i (i.path)}
      <div class="row it">
        {#snippet inner()}<span class="pic" class:hatch={!i.dir}>{#if i.dir}<span class="cap">Folder</span>{:else}<span class="cap">{i.name.includes('.') ? i.name.split('.').pop()!.slice(0, 5) : 'File'}</span>{#if i.thumb}<img loading="lazy" src="/api/folder/thumb?path={q(i.path)}&v={i.at}" alt="" onerror={e => (e.currentTarget as HTMLElement).remove()}>{/if}{/if}</span><span class="txt"><b>{i.name}</b><span class="small soft">{#if find && up(i.path) !== path}In {up(i.path) || app.folder}{:else if i.dir}{when(i.at)}{:else}{size(i.size)}, {when(i.at)}{/if}</span></span>{/snippet}
        {#if i.dir}<a class="open" href={to(i.path)}>{@render inner()}</a><button onclick={() => { more = i; name = i.name }}>More</button>
        {:else}<button class="open" onclick={() => { more = i; name = i.name }}>{@render inner()}</button>{#if i.kind}<button class="main" disabled={busy === i.path} onclick={() => use(i)}>{i.kind === 'print' ? 'Print' : 'Slice'}</button>{/if}{/if}
      </div>
    {/each}</section>
    {#if items.length > limit}<button onclick={() => limit += 80}>Show more</button>{:else if got?.more}<p class="soft">There is more. Search for part of the name.</p>{/if}
  {/if}
</div>
{#if print}<PrintSheet file={print} close={() => print = null} />{/if}
{#if making}<Sheet title="New folder" close={() => making = false}><form class="stack" onsubmit={e => { e.preventDefault(); make() }}><label><span>Name</span><input bind:value={name} required maxlength="120"></label><button class="main">Make it</button></form></Sheet>{/if}
{#if more}{@const m = more}<Sheet title={m.name} close={() => more = null}>
  <p class="soft small">{m.dir ? 'Folder' : size(m.size)}, changed {when(m.at)}, in {up(m.path) || app.folder}</p>
  {#if m.kind}<button class="main" disabled={busy === m.path} onclick={() => use(m)}>{m.kind === 'print' ? 'Print' : 'Slice'}</button>{/if}
  <form class="row" onsubmit={e => { e.preventDefault(); move(m.path, join(up(m.path), name), 'Renamed'); more = null }}><input bind:value={name} aria-label="Name" required><button>Rename</button></form>
  <button onclick={() => { moving = m; more = null }}>Move</button>
  {#if !m.dir}<a class="center" href="/api/folder/file?path={q(m.path)}" download>Download</a>{/if}
  <Twice ask="Tap to delete" act={() => { run(() => api('DELETE', 'folder?path=' + q(m.path)), 'Deleted'); more = null }}>Delete</Twice>
  <p class="small soft">Deleted things stay in .deleted in your folder for 30 days.</p></Sheet>{/if}
<style>
  .crumbs { display: flex; flex-wrap: wrap; align-items: center; gap: 0 8px; } .crumbs a { padding: 10px 2px; min-height: 44px; min-width: 24px; overflow-wrap: anywhere; } .crumbs a[aria-current] { text-decoration: none; font-weight: 600; } .crumbs span { color: var(--t3); }
  .it { padding: 8px 0; } .open { flex: 1; min-width: 0; display: flex; gap: 12px; align-items: center; text-align: left; text-decoration: none; border: 0; background: none; padding: 0; color: inherit; font-weight: 400; }
  .pic { position: relative; flex: none; width: 56px; height: 56px; display: grid; place-items: center; border: 1px solid var(--rule); } .pic img { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: contain; background: var(--solid); padding: 2px; }
  .txt { display: grid; gap: 2px; min-width: 0; } .txt b { font-weight: 600; overflow-wrap: anywhere; } .s { flex: 1 1 200px; } .center { text-align: center; padding: 8px; }
</style>
