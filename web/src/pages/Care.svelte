<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { api, get, post } from '../lib/api'
  import { app, run, toast } from '../lib/store.svelte'
  import { size, when } from '../lib/fmt'
  import Sheet from '../lib/Sheet.svelte'
  import Twice from '../lib/Twice.svelte'
  type Item = { id: number; printer: string; name: string; every_h: number; left_h: number; done_at: number }
  let list = $state.raw<Item[] | null>(null), add = $state(''), name = $state(''), every = $state(200), copies = $state<Record<string, { at: number; size: number }[]>>({}), busy = $state('')
  $effect(() => { app.rev.care; run(async () => { list = await get('care') }) })
  const load = (id: string) => run(async () => { copies[id] = await get(`printers/${id}/backups`) })
  $effect(() => { app.rev.backups; if (!app.view) for (const p of app.printers) if (p.kind === 'klipper' && !copies[p.id]) load(p.id) })
  const ideas: [string, number][] = [['Clean the nozzle', 50], ['Oil or grease the rails', 200], ['Check belt tension', 300], ['Clean the fans', 300], ['Replace the nozzle', 600]]
  const save = async () => { if (await run(() => post('care', { printer: add, name, every_h: every }), 'Reminder added')) add = '' }
  const copy = async (id: string) => { busy = id; const r = await run(() => post(`printers/${id}/backups`)); if (r) toast(r.new ? 'Settings copied' : 'Nothing has changed since the last copy'); await load(id); busy = '' }
</script>
<div class="page">
  <div><h1>Maintenance</h1><p class="soft">Reminders count the hours each printer has really printed.</p></div>
  {#each app.printers as p (p.id)}{@const mine = (list ?? []).filter(c => c.printer === p.id)}
    <section class="panel stack"><header style="margin:0"><h2>{p.name}</h2>{#if !app.view}<button onclick={() => { add = p.id; name = ''; every = 200 }}>Add a reminder</button>{/if}</header>
      {#if !mine.length}<p class="soft">No reminders yet.</p>{/if}
      <div class="list">{#each mine as c (c.id)}<div class="stack" style="gap:8px"><div class="row"><div class="grow"><h3>{c.name}</h3><span class="small soft">Every <span class="num">{c.every_h}</span> h, last done {when(c.done_at)}</span></div>{#if c.left_h <= 0}<span class="tag warn">Due</span>{:else}<span class="num small">{Math.ceil(c.left_h)} h left</span>{/if}</div>
        <div class="bar"><i style:width={Math.max(0, Math.min(100, (1 - c.left_h / c.every_h) * 100)) + '%'}></i></div>
        {#if !app.view}<div class="row"><button class="grow" class:main={c.left_h <= 0} onclick={() => run(() => post('care/' + c.id), 'Marked done')}>Done just now</button><Twice ask="Tap to delete" act={() => run(() => api('DELETE', 'care/' + c.id))}>Delete</Twice></div>{/if}</div>{/each}</div>
      {#if p.kind === 'klipper' && !app.view}<details><summary>Copies of the printer's settings files ({copies[p.id]?.length ?? 0})</summary><div class="stack"><p class="small soft">Checked once a day while the printer is idle, and kept when something changed. The newest 20 are kept.</p>
        <button disabled={busy === p.id} onclick={() => copy(p.id)}>{busy === p.id ? 'Copying' : 'Copy now'}</button>
        <div class="list">{#each copies[p.id] ?? [] as b}<div class="row"><span class="grow">{when(b.at)} <span class="small soft num">{size(b.size)}</span></span><a href="/api/printers/{p.id}/backups/{b.at}" download>Download</a></div>{/each}</div></div></details>{/if}
    </section>{:else}<div class="hatch empty"><h2>No printers yet</h2></div>{/each}
</div>
{#if add}<Sheet title="Add a reminder" close={() => add = ''}>
  <div class="row wrap">{#each ideas as [t, h]}<button class:on={name === t} onclick={() => { name = t; every = h }}>{t}</button>{/each}</div>
  <form class="stack" onsubmit={e => { e.preventDefault(); save() }}><label><span>What</span><input bind:value={name} maxlength="80" required></label><label><span>Every how many print hours</span><input class="num" type="number" inputmode="numeric" min="1" max="10000" bind:value={every} required></label><p class="small soft">The hours are only starting points. Follow your printer's manual where it says something else.</p><button class="main">Add</button></form></Sheet>{/if}
<style>summary { cursor: pointer; min-height: 44px; line-height: 1.4; padding: 10px 0; }</style>
