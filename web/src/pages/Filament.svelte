<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { api, get, post } from '../lib/api'
  import { app, printer, run } from '../lib/store.svelte'
  import { grams, money } from '../lib/fmt'
  import Sheet from '../lib/Sheet.svelte'
  import Twice from '../lib/Twice.svelte'
  import type { Spool } from '../lib/types'
  let list = $state.raw<Spool[] | null>(null), cur = $state(''), e = $state<(Spool & { left: number }) | null>(null), place = $state(''), old = $state(false)
  $effect(() => { app.rev.spools; run(async () => { list = await get('spools') }) })
  $effect(() => { run(async () => { cur = (await get('costs')).currency }) })
  const left = (s: Spool) => Math.max(0, s.weight_g - s.used_g)
  const kinds = ['PLA', 'PETG', 'ABS', 'ASA', 'TPU', 'PLA-CF', 'PETG-CF', 'PET-CF', 'PA', 'PA-CF', 'PPA-CF', 'PC', 'PVA']
  // Every place a spool can sit.
  const places = $derived(app.printers.flatMap(p => [{ k: p.id + '|', t: p.s.ams.length ? `${p.name}, spool holder` : p.name }, ...p.s.ams.filter(a => a.id !== 'ext').flatMap(a => a.trays.map(t => ({ k: `${p.id}|${Number(a.id) * 4 + Number(t.id)}`, t: `${p.name}, ${a.name} slot ${Number(t.id) + 1}` })))]))
  const at = (s: Spool) => !s.printer ? '' : places.find(p => p.k === `${s.printer}|${s.slot}`)?.t ?? printer(s.printer)?.name ?? ''
  const open = (s?: Spool) => { e = s ? { ...s, left: Math.round(left(s)) } : { id: 0, name: '', material: 'PLA', color: '#F7F7F7', price: 0, weight_g: 1000, used_g: 0, printer: '', slot: '', archived: false, left: 1000 }; place = s?.printer ? `${s.printer}|${s.slot}` : '' }
  const save = async (o: Partial<Spool> = {}) => { const { left, ...s } = $state.snapshot(e!), [p, slot] = place.split('|'); if (await run(() => post('spools', { ...s, used_g: Math.max(0, s.weight_g - left), printer: p ?? '', slot: slot ?? '', ...o }), 'Saved')) e = null }
  const live = $derived((list ?? []).filter(s => !s.archived)), gone = $derived((list ?? []).filter(s => s.archived))
</script>
{#snippet row(s: Spool)}<button class="spool" onclick={() => { if (!app.view) open(s) }}><span class="sw big" style:background={s.color || 'transparent'}></span><span class="grow"><b>{s.material}{s.name ? ` ${s.name}` : ''}</b><span class="small soft">{at(s) ? `Loaded: ${at(s)}` : 'On the shelf'}</span>
  <span class="bar"><i style:width={Math.min(100, left(s) / s.weight_g * 100) + '%'}></i></span></span><span class="end"><span class="num">{grams(left(s)) || '0 g'}</span>{#if left(s) < 100}<span class="tag warn">Low</span>{:else}<span class="small soft">left</span>{/if}</span></button>{/snippet}
<div class="page">
  <div class="head"><div><h1>Filament</h1><p class="soft">Print Bay counts down each spool as you print.</p></div>{#if !app.view}<button class="main" onclick={() => open()}>Add a spool</button>{/if}</div>
  {#if list && !live.length}<div class="hatch empty"><h2>No spools yet</h2><p class="soft">Add the spool that is loaded now. You will see what each print costs, and get a warning before a print that needs more than is left.</p></div>{/if}
  {#if live.length}<section class="panel list">{#each live as s (s.id)}{@render row(s)}{/each}</section>{/if}
  {#if gone.length}<button onclick={() => old = !old}>{old ? 'Hide' : 'Show'} used-up spools ({gone.length})</button>{#if old}<section class="panel list">{#each gone as s (s.id)}{@render row(s)}{/each}</section>{/if}{/if}
</div>
{#if e}<Sheet title={e.id ? 'Edit spool' : 'Add a spool'} close={() => e = null}><form class="stack" onsubmit={x => { x.preventDefault(); save({ archived: false }) }}>
  <label><span>Where is it?</span><select bind:value={place}><option value="">On the shelf</option>{#each places as p}<option value={p.k}>Loaded: {p.t}</option>{/each}</select></label>
  <div class="two"><label><span>Material</span><input bind:value={e.material} list="mats" maxlength="20" required autocapitalize="characters"><datalist id="mats">{#each kinds as k}<option value={k}></option>{/each}</datalist></label><label><span>Brand or name (optional)</span><input bind:value={e.name} maxlength="60"></label></div>
  <div class="three"><label><span>Colour</span><input type="color" bind:value={e.color}></label><label><span>Left on it, g</span><input class="num" type="number" inputmode="numeric" min="0" bind:value={e.left} required></label><label><span>Full spool, g</span><input class="num" type="number" inputmode="numeric" min="1" bind:value={e.weight_g} required></label></div>
  <label><span>What you paid{cur ? `, ${cur}` : ''} (optional)</span><input class="num" type="number" inputmode="decimal" min="0" step="any" bind:value={e.price}></label>
  {#if e.price > 0 && e.weight_g > 0}<p class="small soft">{money(e.price / e.weight_g * 1000, cur)} per kg</p>{/if}
  <button class="main">Save</button></form>
  {#if e.id}{@const id = e.id}<div class="two">{#if !e.archived}<button onclick={() => save({ archived: true })}>It is used up</button>{/if}<Twice ask="Tap to delete for good" act={() => { run(() => api('DELETE', 'spools/' + id), 'Deleted'); e = null }}>Delete</Twice></div>{/if}</Sheet>{/if}
<style>
  .spool { width: 100%; border-width: 0; } .spool:not(:first-child) { border-top: 1px solid var(--rule); } .spool { text-align: left; font-weight: 400; display: flex; align-items: center; gap: 14px; padding: 12px 0; } .spool:hover { background: none !important; } .spool .grow { display: grid; gap: 3px; } .bar { display: block; height: 8px; } .sw.big { width: 32px; height: 44px; } .end { text-align: right; display: grid; gap: 3px; justify-items: end; min-width: 68px; }
  .three { display: grid; grid-template-columns: 72px 1fr 1fr; gap: 12px; align-items: end; } input[type=color] { padding: 4px; }
</style>
