<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { api, get, post } from '../lib/api'
  import { app, run } from '../lib/store.svelte'
  import { active, dur, grams, ready, tone, when, word } from '../lib/fmt'
  import Sheet from '../lib/Sheet.svelte'
  import type { QItem } from '../lib/types'
  let items = $state.raw<QItem[] | null>(null), edit = $state<QItem | null>(null), copies = $state(1), at = $state('')
  $effect(() => { app.rev.queue; run(async () => { items = await get('queue') }) })
  const groups = $derived(app.printers.map(p => ({ p, l: (items ?? []).filter(i => i.printer === p.id) })))
  const any = $derived((items ?? []).filter(i => i.printer === '*'))
  const move = (l: QItem[], i: number, d: number) => { const o = l.map(x => x.id); [o[i], o[i + d]] = [o[i + d], o[i]]; run(() => post('queue/order', o)) }
  const local = (t: number) => { if (!t) return ''; const d = new Date(t * 1000); d.setMinutes(d.getMinutes() - d.getTimezoneOffset()); return d.toISOString().slice(0, 16) }
  const open = (q: QItem) => { edit = q; copies = q.copies; at = local(q.not_before) }
  // Rough finish times, one print after another.
  const plan = (p: (typeof app.printers)[0], l: QItem[]) => { let t = Date.now() / 1000 + (active(p.s) ? p.s.job.remaining ?? 0 : 0); return l.map(q => { t = Math.max(t, q.not_before); const a = t; t += q.est_s * q.copies; return a }) }
  const why = (p: (typeof app.printers)[0], q: QItem, i: number) => q.state === 'failed' ? '' : i ? '' : p.s.status === 'offline' ? 'Waiting for the printer to come online' : active(p.s) ? 'Starts after the current print, once the bed is clear' : q.not_before > Date.now() / 1000 ? '' : ready(p.s) && !p.s.bed_clear ? 'Waiting for you to clear the bed' : ''
</script>
<div class="page">
  <div class="head"><h1>Queue</h1>{#if !app.view}<a href="/files">Add from files</a>{/if}</div>
  {#if items && !items.length}<div class="hatch empty"><h2>The queue is empty</h2><p class="soft">Pick a file, then "Add to queue" or give it a start time.</p></div>{/if}
  {#if any.length}<section class="panel"><header><h2>Any free printer</h2></header><div class="list">{#each any as q, i (q.id)}<div class="stack" style="gap:8px"><div class="row"><span class="cap">{String(i + 1).padStart(2, '0')}</span><div class="grow"><h3>{q.file}{q.copies > 1 ? ` (${q.copies} left)` : ''}</h3><span class="small soft num">{dur(q.est_s)}{grams(q.g) ? ', ' + grams(q.g) : ''}{q.not_before > Date.now() / 1000 ? `, scheduled ${when(q.not_before)}` : ''}</span></div>{#if q.state === 'failed'}<span class="tag bad">Failed</span>{:else if q.state === 'sending'}<span class="tag">Sending</span>{/if}</div>
    <p class="small soft">{q.note || (q.not_before > Date.now() / 1000 ? 'Waits for its time.' : 'Starts on the first printer it fits, once one is free with a clear bed.')}</p>
    {#if !app.view}<div class="row btns">{#if q.state === 'failed'}<button class="main" onclick={() => run(() => api('PATCH', 'queue/' + q.id, { retry: true }))}>Try again</button>{/if}<button disabled={!i} onclick={() => move(any, i, -1)}>Up</button><button disabled={i === any.length - 1} onclick={() => move(any, i, 1)}>Down</button><button onclick={() => open(q)}>Edit</button></div>{/if}</div>{/each}</div></section>{/if}
  {#each groups.filter(g => g.l.length) as { p, l } (p.id)}{@const t = plan(p, l)}
    <section class="panel"><header><h2>{p.name}</h2><span class="tag {tone(p.s.status)}">{word(p.s)}</span></header>
      {#if ready(p.s) && !p.s.bed_clear && !app.view}<div class="row wrap note"><span class="grow">Take the last print off, then the next one starts.</span><button class="main" onclick={() => run(() => post(`printers/${p.id}/bed`, { clear: true }))}>Bed is clear</button></div>{/if}
      <div class="list">{#each l as q, i (q.id)}<div class="stack" style="gap:8px">
        <div class="row"><span class="cap">{String(i + 1).padStart(2, '0')}</span><div class="grow"><h3>{q.file}{q.copies > 1 ? ` (${q.copies} left)` : ''}</h3><span class="small soft num">{dur(q.est_s)}{grams(q.g) ? ', ' + grams(q.g) : ''}, {q.not_before > Date.now() / 1000 ? 'scheduled' : 'about'} {when(t[i])}</span></div>
          {#if q.state === 'sending'}<span class="tag">Sending</span>{:else if q.state === 'failed'}<span class="tag bad">Failed</span>{/if}</div>
        {#if q.note}<p class="small">{q.note}</p>{:else if why(p, q, i)}<p class="small soft">{why(p, q, i)}</p>{/if}
        {#if !app.view}<div class="row btns">{#if q.state === 'failed'}<button class="main" onclick={() => run(() => api('PATCH', 'queue/' + q.id, { retry: true }))}>Try again</button>{/if}<button disabled={!i} onclick={() => move(l, i, -1)}>Up</button><button disabled={i === l.length - 1} onclick={() => move(l, i, 1)}>Down</button><button onclick={() => open(q)}>Edit</button></div>{/if}
      </div>{/each}</div></section>
  {/each}
</div>
{#if edit}{@const q = edit}<Sheet title={q.file} close={() => edit = null}>
  <div class="two"><label><span>Copies</span><input class="num" type="number" inputmode="numeric" min="1" max="99" bind:value={copies}></label><label><span>Not before</span><input class="num" type="datetime-local" bind:value={at}></label></div>
  <button class="main" onclick={() => { run(() => api('PATCH', 'queue/' + q.id, { copies, not_before: at ? Math.floor(new Date(at).getTime() / 1000) : 0 }), 'Saved'); edit = null }}>Save</button>
  <button onclick={() => { run(() => api('DELETE', 'queue/' + q.id), 'Removed from queue'); edit = null }}>Remove from queue</button></Sheet>{/if}
<style>.btns { gap: 8px; } .btns button { flex: 1; padding: 8px; } h3 { overflow-wrap: anywhere; } .note { padding: 0 0 14px; margin-bottom: 14px; border-bottom: 1px solid var(--rule); }</style>
