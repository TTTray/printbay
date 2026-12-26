<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { api, get } from '../lib/api'
  import { app, printer, run } from '../lib/store.svelte'
  import { base, size, when } from '../lib/fmt'
  import Sheet from '../lib/Sheet.svelte'
  import Twice from '../lib/Twice.svelte'
  type L = { id: number; printer: string; title: string; created: number; frames: number; size: number }
  let list = $state.raw<L[] | null>(null), open = $state<L | null>(null)
  $effect(() => { app.rev.timelapses; run(async () => { list = await get('timelapses') }) })
  const share = async (l: L) => { const f = new File([await (await fetch('/api/timelapses/' + l.id)).blob()], base(l.title) + '.mp4', { type: 'video/mp4' }); try { await navigator.share({ files: [f] }) } catch { } }
  const canShare = !!navigator.canShare?.({ files: [new File([''], 'a.mp4', { type: 'video/mp4' })] })
</script>
<div class="page">
  <div class="head"><h1>Timelapses</h1>{#if list?.length}<p class="cap">{list.length} videos / {size(list.reduce((a, l) => a + l.size, 0))}</p>{/if}</div>
  {#if list && !list.length}<div class="hatch empty"><h2>No timelapses yet</h2><p class="soft">Every print on a printer with a camera is recorded. The video shows up here when the print ends.</p></div>{/if}
  <div class="grid">{#each list ?? [] as l (l.id)}<button class="panel card" onclick={() => open = l}>
    <video src="/api/timelapses/{l.id}#t=0.1" preload="metadata" muted playsinline tabindex="-1"></video>
    <span class="txt"><b>{base(l.title)}</b><span class="small soft">{printer(l.printer)?.name ?? 'Removed printer'}, {when(l.created)}</span></span></button>{/each}</div>
</div>
{#if open}{@const l = open}<Sheet title={base(l.title)} close={() => open = null}>
  <!-- svelte-ignore a11y_media_has_caption -->
  <video class="play" src="/api/timelapses/{l.id}" controls autoplay loop playsinline></video>
  <p class="soft small num">{l.frames} pictures, {size(l.size)}</p>
  <div class="row"><a class="btn grow" href="/api/timelapses/{l.id}?save=true" download>Download</a>{#if canShare}<button class="grow" onclick={() => share(l)}>Share</button>{/if}</div>
  {#if !app.view}<Twice ask="Tap to delete for good" act={() => { run(() => api('DELETE', 'timelapses/' + l.id), 'Deleted'); open = null }}>Delete</Twice>{/if}</Sheet>{/if}
<style>
  .grid { display: grid; gap: 14px; grid-template-columns: repeat(auto-fill, minmax(min(100%, 280px), 1fr)); } .card { padding: 0; text-align: left; font-weight: 400; display: block; } video { width: 100%; aspect-ratio: 16/9; display: block; object-fit: cover; border-bottom: 1px solid var(--line); background: var(--solid); } .play { object-fit: contain; aspect-ratio: auto; max-height: 60dvh; border: 1px solid #fff; }
  .txt { display: grid; padding: 12px; overflow-wrap: anywhere; } .btn { background: #fff; color: var(--canvas); font-weight: 600; padding: 10px; text-align: center; text-decoration: none; }
</style>
