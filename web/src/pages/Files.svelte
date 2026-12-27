<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { api, get, upload } from '../lib/api'
  import { app, go, run, toast } from '../lib/store.svelte'
  import { dur, grams, size, when } from '../lib/fmt'
  import PrintSheet from '../lib/PrintSheet.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Twice from '../lib/Twice.svelte'
  import Where from '../lib/Where.svelte'
  import type { FileRow } from '../lib/types'
  let files = $state.raw<FileRow[] | null>(null), find = $state(''), only = $state(''), ups = $state<{ name: string; f: number }[]>([]), print = $state<FileRow | null>(null), more = $state<FileRow | null>(null), name = $state(''), over = $state(false), pick: HTMLInputElement, limit = $state(60)
  $effect(() => { app.rev.files; run(async () => { files = await get('files') }) })
  const shown = $derived((files ?? []).filter(f => (!only || f.meta.kind === only) && f.name.toLowerCase().includes(find.toLowerCase())))
  const add = async (l: FileList | null | undefined) => { for (const f of l ?? []) { ups.push({ name: f.name, f: 0 }); const u = ups[ups.length - 1]; try { await upload('files', f, x => u.f = x) } catch (e: any) { toast(`${f.name}: ${e.message}`, true) } ups = ups.filter(x => x !== u) } if (pick) pick.value = '' }
</script>
<svelte:window ondragover={e => { e.preventDefault(); over = true }} ondragleave={e => { if (!e.relatedTarget) over = false }} ondrop={e => { e.preventDefault(); over = false; if (!app.view) add(e.dataTransfer?.files) }} />
<div class="page">
  <div class="head"><h1>Files</h1>{#if !app.view}<div class="row"><a href="/slice">Slice a model</a><button class="main" onclick={() => pick.click()}>Upload</button></div>{/if}<input bind:this={pick} type="file" multiple hidden onchange={() => add(pick.files)}></div>
  <Where />
  {#if over}<div class="hatch empty"><h2>Drop to upload</h2></div>{/if}
  {#each ups as u}<div class="panel stack"><div class="row"><span class="grow cut">{u.name}</span><span class="num">{Math.round(u.f * 100)}%</span></div><div class="bar"><i style:width={u.f * 100 + '%'}></i></div></div>{/each}
  <div class="row wrap"><input class="s" type="search" placeholder="Search" aria-label="Search files" bind:value={find}><div class="row" style="gap:0">{#each [['', 'All'], ['print', 'Prints'], ['model', 'Models']] as [k, t]}<button class:on={only === k} aria-pressed={only === k} onclick={() => only = k}>{t}</button>{/each}</div></div>
  {#if files && !files.length}<div class="hatch empty"><h2>No files yet</h2><p class="soft">Upload G-code or sliced 3MF files to print, or models to slice. OrcaSlicer can also send straight here. Settings, then Account, shows how.</p></div>{:else if files && !shown.length}<p class="soft">Nothing matches.</p>{/if}
  <div class="grid">
    {#each shown.slice(0, limit) as f (f.id)}
      <article class="panel card">
        <div class="pic" class:hatch={!f.meta.thumb}>{#if f.meta.thumb}<img loading="lazy" src="/api/files/{f.id}/thumb" alt="">{:else}<span class="cap">{f.name.split('.').pop()}</span>{/if}</div>
        <div class="txt"><h3>{f.name}</h3>
          <p class="small soft num">{f.meta.kind === 'print' ? [dur(f.meta.est_s), grams(f.meta.g)].filter(Boolean).join(', ') : 'Model'}{f.folder ? `, in ${app.folder || 'a folder'}` : ''}</p>
          <p class="small soft row" style="gap:6px">{#each f.meta.filaments.slice(0, 4) as x}<span class="sw" style:background={x.color}></span>{x.kind}{/each}</p>
          {#if !app.view}<div class="row btns">{#if f.meta.kind === 'print'}<button class="main" onclick={() => print = f}>Print</button>{:else}<button class="main" onclick={() => go('/slice?file=' + f.id)}>Slice</button>{/if}<button onclick={() => { more = f; name = f.name }}>More</button></div>{/if}</div>
      </article>
    {/each}
  </div>
  {#if shown.length > limit}<button onclick={() => limit += 60}>Show more</button>{/if}
</div>
{#if print}<PrintSheet file={print} close={() => print = null} />{/if}
{#if more}{@const f = more}<Sheet title={f.name} close={() => more = null}>
  <p class="soft num small">{size(f.size)}, added {when(f.added)}{f.meta.layers ? `, ${f.meta.layers} layers` : ''}{f.meta.printer ? `, for ${f.meta.printer}` : ''}</p>
  {#if f.folder}<p class="soft small">It is in your folder, at {f.folder}</p><a class="center" href="/folder?path={encodeURIComponent(f.folder.split('/').slice(0, -1).join('/'))}">Show it there</a>
  {:else}<form class="row" onsubmit={e => { e.preventDefault(); run(() => api('PATCH', 'files/' + f.id, { name }), 'Renamed'); more = null }}><input bind:value={name} aria-label="File name"><button>Rename</button></form>{/if}
  <a class="center" href="/api/files/{f.id}/download" download>Download</a>
  <Twice ask={f.folder ? 'Tap to take it off' : 'Tap to delete for good'} act={() => { run(() => api('DELETE', 'files/' + f.id), f.folder ? 'Taken off the list' : 'Deleted'); more = null }}>{f.folder ? 'Take off this list' : 'Delete'}</Twice></Sheet>{/if}
<style>
  .grid { display: grid; gap: 12px; grid-template-columns: repeat(auto-fill, minmax(min(100%, 340px), 1fr)); } .card { padding: 0; display: grid; grid-template-columns: 112px 1fr; }
  .pic { display: grid; place-items: center; border: 0 !important; border-right: 1px solid var(--rule) !important; min-height: 132px; } img { width: 100%; height: 100%; max-height: 150px; object-fit: contain; padding: 6px; }
  .txt { padding: 12px; min-width: 0; display: grid; gap: 4px; align-content: space-between; } h3 { overflow-wrap: anywhere; display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; } .btns { margin-top: 4px; } .btns button { flex: 1; padding: 8px; } .s { flex: 1 1 200px; } .center { text-align: center; padding: 8px; }
</style>
