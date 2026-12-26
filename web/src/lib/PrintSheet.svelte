<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { post } from './api'
  import { app, go, run } from './store.svelte'
  import { active, dur, grams, ready, word } from './fmt'
  import Sheet from './Sheet.svelte'
  import type { FileRow, Tray } from './types'
  let { file, close }: { file: FileRow; close: () => void } = $props()
  const is3mf = $derived(file.name.toLowerCase().endsWith('.3mf'))
  const fits = $derived(app.printers.filter(p => (p.kind === 'bambu') === is3mf))
  let pid = $state(''), plate = $state(1), copies = $state(1), at = $state(''), busy = $state(false), ams = $state(true), level = $state(true), flow = $state(true), lapse = $state(false), map = $state<Record<number, number>>({})
  $effect.pre(() => { if (!pid) { const m = fits.find(p => file.meta.printer && (p.model + p.name).toLowerCase().includes(file.meta.printer.toLowerCase().split(' ').pop()!)); pid = (m ?? fits.find(p => ready(p.s)) ?? fits[0])?.id ?? '' } if (file.meta.plates.length && !file.meta.plates.some(p => p.n === plate)) plate = file.meta.plates[0].n })
  const p = $derived(app.printers.find(x => x.id === pid)), info = $derived(file.meta.plates.find(x => x.n === plate)), need = $derived(info?.filaments ?? file.meta.filaments)
  // The external spool is not an AMS slot: it is used when the AMS is off.
  const trays = $derived((p?.s.ams ?? []).filter(a => a.id !== 'ext').flatMap(a => a.trays.map(t => ({ ...t, n: Number(a.id) * 4 + Number(t.id), label: `${a.name} slot ${Number(t.id) + 1}` }))).filter(t => t.material))
  const rgb = (c: string) => [1, 3, 5].map(i => parseInt(c.slice(i, i + 2), 16) || 0)
  const off = (a: string, b: string) => { const x = rgb(a), y = rgb(b); return Math.hypot(x[0] - y[0], x[1] - y[1], x[2] - y[2]) }
  const alike = (t: Tray, k: string) => t.material.toUpperCase().includes(k.toUpperCase().split('-')[0])
  // Suggest the slot with the same material and nearest colour.
  $effect(() => { const m: Record<number, number> = {}; for (const f of need) { const o = [...trays].sort((a, b) => (alike(b, f.kind) ? 1 : 0) - (alike(a, f.kind) ? 1 : 0) || off(a.color, f.color) - off(b.color, f.color))[0]; if (o) m[f.id] = o.n } map = m })
  const opts = $derived.by(() => { if (p?.kind !== 'bambu') return { plate }; const use = ams && trays.length > 0, n = Math.max(0, ...need.map(f => f.id)); return { plate, use_ams: use, ams_map: use ? Array.from({ length: n }, (_, i) => need.some(f => f.id === i + 1) ? map[i + 1] ?? -1 : -1) : [], level, flow_cali: flow, timelapse: lapse } })
  const any = $derived(pid === '*')
  // The printer's own facts against the file: size, material, what is left on the spool.
  let checks = $state.raw<{ bad: boolean; text: string }[] | null>(null)
  $effect(() => { const b = { file_id: file.id, opts }, id = pid; checks = null; if (!id || id === '*') return; let on = true; const t = setTimeout(() => post(`printers/${id}/precheck`, b).then(r => { if (on) checks = r }).catch(() => { if (on) checks = [] }), 120); return () => { on = false; clearTimeout(t) } })
  const warns = $derived((checks ?? []).filter(c => c.bad))
  const now = async () => { busy = true; if (await run(() => post(`printers/${pid}/print`, { file_id: file.id, opts }), 'Print sent')) { close(); go('/p/' + pid) } busy = false }
  const later = async () => { busy = true; if (await run(() => post('queue', { printer: pid, file_id: file.id, copies, not_before: at ? Math.floor(new Date(at).getTime() / 1000) : 0, opts }), at ? 'Scheduled' : 'Added to queue')) close(); busy = false }
</script>
<Sheet title={file.name} {close}>
  <p class="soft num">{dur((info ?? file.meta).est_s)}{grams((info ?? file.meta).g) ? ', ' + grams((info ?? file.meta).g) : ''}{file.meta.printer ? `, sliced for ${file.meta.printer}` : ''}</p>
  {#if !fits.length}<p class="err">No printer here can print this type of file.</p>{:else}
  <label><span>Printer</span><select bind:value={pid}>{#each fits as x}<option value={x.id}>{x.name} ({word(x.s)})</option>{/each}{#if app.printers.length > 1}<option value="*">Any free printer it fits</option>{/if}</select></label>
  {#if file.meta.plates.length > 1}<label><span>Plate</span><select bind:value={plate}>{#each file.meta.plates as x}<option value={x.n}>Plate {x.n}, {dur(x.est_s)}</option>{/each}</select></label>{/if}
  {#if p?.kind === 'bambu'}
    {#if trays.length}<label class="tick"><input type="checkbox" bind:checked={ams}><span>Use the AMS</span></label>
      {#if ams}{#each need as f}<div class="row"><span class="sw" style:background={f.color}></span><span class="grow">{f.kind} {grams(f.g)}</span><select style="flex:1.4" aria-label="Slot for {f.kind}" bind:value={map[f.id]}>{#each trays as t}<option value={t.n}>{t.label}: {t.material}</option>{/each}</select><span class="sw" style:background={trays.find(t => t.n === map[f.id])?.color}></span></div>{/each}{/if}
{/if}
    <div><label class="tick"><input type="checkbox" bind:checked={level}><span>Level the bed first</span></label><label class="tick"><input type="checkbox" bind:checked={flow}><span>Calibrate flow</span></label><label class="tick"><input type="checkbox" bind:checked={lapse}><span>Record on the printer too</span></label></div>
  {/if}
  {#if any}<p class="soft">It goes to the first printer that is free, has a clear bed, and matches the file's printer, material and amount.</p>{/if}
  {#if checks?.length}<div class="list checks">{#each checks as c}<div class="row"><span class="tag" class:warn={c.bad}>{c.bad ? 'Check' : 'Note'}</span><span class="grow">{c.text}</span></div>{/each}</div>{:else if checks && p && ready(p.s)}<p><span class="tag ok">Ready</span> Nothing stands out.</p>{/if}
  {#if p && !ready(p.s)}<p class="soft">{p.name} is {active(p.s) ? 'printing' : word(p.s).toLowerCase()}, so this can only be queued.</p>{/if}
  {#if p && ready(p.s)}<button class="main" disabled={busy || !p.s.caps.start} onclick={now}>{busy ? 'Sending' : warns.length ? 'Print anyway' : 'Print now'}</button>{/if}
  <div class="stack q"><span class="cap">{p && ready(p.s) ? 'Or do it later' : 'Queue it'}</span>
    <div class="two"><label><span>Copies</span><input class="num" type="number" inputmode="numeric" min="1" max="99" bind:value={copies}></label><label><span>Not before (optional)</span><input class="num" type="datetime-local" bind:value={at}></label></div>
    <button class:main={!p || !ready(p.s)} disabled={busy || !pid} onclick={later}>{at ? 'Schedule' : 'Add to queue'}</button>
    <p class="small soft">A queued print starts when the printer is free and you have marked the bed clear.</p></div>
  {/if}
</Sheet>
<style>.checks { border: 1px solid var(--rule); padding: 12px; } .q { border-top: 1px solid var(--rule); padding-top: 14px; }</style>
