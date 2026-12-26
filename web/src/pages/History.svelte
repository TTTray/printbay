<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { api, get } from '../lib/api'
  import { app, go, printer, run } from '../lib/store.svelte'
  import { base, dur, grams, money, pct, when } from '../lib/fmt'
  import Sheet from '../lib/Sheet.svelte'
  type Row = { id: number; printer: string; file: string; status: string; started: number; ended: number | null; print_s: number; g: number; cost: number | null; material: string; reason: string; note: string; layer: number | null; layers: number | null; progress: number | null; temps: string; snap: boolean }
  let who = $state(''), rows = $state.raw<Row[]>([]), total = $state.raw<any>(null), weeks = $state.raw<{ at: number; s: number }[]>([]), end = $state(false), w = $state(600), at = $state<number | null>(null)
  let cur = $state(''), cost = $state<number | null>(null), ins = $state.raw<any>(null), open = $state<Row | null>(null), note = $state('')
  const reasons = ['Came loose', 'Spaghetti', 'Clog or jam', 'Layer shift', 'Ran out of filament', 'Wrong settings', 'Stopped on purpose', 'Something else']
  const why = $derived(Number(new URLSearchParams(app.search).get('why')) || 0)
  const show = (r: Row) => { open = r; note = r.note }
  $effect(() => { if (why && !open) { const r = rows.find(r => r.id === why); if (r) { show(r); go('/history', true) } } })
  const tell = async (reason: string) => { const o = open!, n = note; o.reason = reason; if (await run(() => api('PATCH', 'history/' + o.id, { reason, note: n }), 'Saved')) o.note = n }
  $effect(() => { app.rev.history; const q = who; get(`insights?printer=${q}`).then(r => { if (q === who) ins = r }).catch(() => {}) })
  $effect(() => { app.rev.history; const q = who; run(async () => { const r = await get(`history?printer=${q}`); if (q === who) { rows = r.rows; total = r.total; weeks = r.weeks; cur = r.currency; cost = r.cost; end = r.rows.length < 100 } }) })
  const older = () => run(async () => { const r = await get(`history?printer=${who}&before=${rows.at(-1)!.started}`); rows = [...rows, ...r.rows]; end = r.rows.length < 100 })
  const label: Record<string, [string, string]> = { complete: ['Finished', 'ok'], cancelled: ['Cancelled', 'dim'], error: ['Failed', 'bad'], printing: ['Printing', ''], interrupted: ['Interrupted', 'warn'] }
  const H = 150, B = 20, L = 34
  const bars = $derived.by(() => {
    const mon = (t: number) => { const d = new Date(t * 1000); d.setHours(12, 0, 0, 0); d.setDate(d.getDate() - (d.getDay() + 6) % 7); return d }
    const n = w < 520 ? 12 : 26, now = mon(Date.now() / 1000), all = Array.from({ length: n }, (_, i) => { const d = new Date(now); d.setDate(d.getDate() - 7 * (n - 1 - i)); return { d, h: 0 } })
    for (const x of weeks) { const k = mon(x.at).toDateString(), b = all.find(a => a.d.toDateString() === k); if (b) b.h += x.s / 3600 }
    const m = Math.max(1, ...all.map(a => a.h)), step = [1, 2, 5, 10, 20, 50, 100, 200, 500].find(s => m / s <= 4) ?? 1000, top = Math.ceil(m / step) * step, bw = (w - L) / n
    return { all, top, step, bw, y: (v: number) => 6 + (H - B - 6) * (1 - v / top) }
  })
  const day = (d: Date) => d.toLocaleDateString([], { month: 'short', day: 'numeric' })
</script>
<div class="page">
  <div class="head"><h1>History</h1><label class="who"><select bind:value={who} aria-label="Printer"><option value="">All printers</option>{#each app.printers as p}<option value={p.id}>{p.name}</option>{/each}</select></label></div>
  {#if total}
    <dl class="stats panel"><div><dt class="cap">Prints</dt><dd>{total.jobs}</dd></div><div><dt class="cap">Finished</dt><dd>{total.jobs ? Math.round(total.ok / total.jobs * 100) + '%' : '--'}</dd></div><div><dt class="cap">Print time</dt><dd>{Math.round(total.print_s / 3600)} h</dd></div><div><dt class="cap">Filament</dt><dd>{grams(total.g) || '--'}</dd></div>{#if cost != null}<div><dt class="cap">Cost</dt><dd>{money(cost, cur)}</dd></div>{/if}</dl>
    {#if cost == null && !app.view}<p class="soft">Want to see what prints cost? <a href="/settings?tab=costs">Add your prices</a>.</p>{/if}
    {#if weeks.some(x => x.s > 0)}<section class="panel stack"><h2>Hours printed per week</h2><div class="chart" bind:clientWidth={w}>
      <svg width={w} height={H} role="img" aria-label="Hours printed per week">
        {#each Array.from({ length: Math.round(bars.top / bars.step) + 1 }, (_, i) => i * bars.step) as v}<line x1={L} x2={w} y1={bars.y(v)} y2={bars.y(v)} /><text x={L - 6} y={bars.y(v) + 4} text-anchor="end">{v}</text>{/each}
        {#each bars.all as b, i}<rect x={L + i * bars.bw + 2} width={Math.max(1, bars.bw - 4)} y={bars.y(b.h)} height={H - B - bars.y(b.h)} fill="#fff" fill-opacity={at === null || at === i ? 1 : .5} /><rect role="presentation" x={L + i * bars.bw} width={bars.bw} y="0" height={H} fill="transparent" onpointerenter={() => at = i} onpointerleave={() => at = null} />{/each}
        <text x={L} y={H - 4}>{day(bars.all[0].d)}</text><text x={w} y={H - 4} text-anchor="end">This week</text></svg></div>
      <p class="small soft num">{at == null ? 'Touch a bar for its week.' : `Week of ${day(bars.all[at].d)}: ${bars.all[at].h.toFixed(1)} h`}</p></section>{/if}
    {#if ins?.materials.some((m: any) => m.name !== 'Not recorded') || ins?.reasons.some((x: any) => x.name !== 'No reason given')}<section class="panel stack"><h2>What works and what does not</h2>
      <div class="ins"><div class="stack"><span class="cap">Finished, by material</span>{#each ins.materials as m}<div><div class="row"><span class="grow">{m.name}</span><span class="num small">{m.ok} of {m.n}</span></div><div class="bar"><i style:width={m.ok / m.n * 100 + '%'}></i></div></div>{/each}</div>
      <div class="stack"><span class="cap">Why prints stopped</span>{#each ins.reasons as x}<div class="row"><span class="grow">{x.name}</span><span class="num">{x.n}</span></div>{:else}<p class="soft">Nothing has failed.</p>{/each}
        {#if ins.files.length}<span class="cap" style="margin-top:8px">Files that failed more than once</span>{#each ins.files as f}<div class="row"><span class="grow msg">{base(f.name)}</span><span class="num small">{f.n - f.ok} of {f.n}</span></div>{/each}{/if}</div></div></section>{/if}
    {#if !rows.length}<div class="hatch empty"><h2>No prints yet</h2></div>{:else}
    <section class="panel list">{#each rows as r (r.id)}<button class="row job" onclick={() => show(r)}><span class="grow"><b class="msg">{base(r.file)}</b><span class="small soft num">{who ? '' : (printer(r.printer)?.name ?? 'Removed printer') + ', '}{when(r.started)}, {dur(r.print_s)}{grams(r.g) ? ', ' + grams(r.g) : ''}{r.cost ? ', ' + money(r.cost, cur) : ''}{r.reason ? ', ' + r.reason.toLowerCase() : ''}</span></span><span class="tag {label[r.status]?.[1] ?? ''}">{label[r.status]?.[0] ?? r.status}</span></button>{/each}</section>{/if}
    {#if rows.length && !end}<button onclick={older}>Show older</button>{/if}
  {/if}
</div>
{#if open}{@const r = open}<Sheet title={base(r.file)} close={() => open = null}>
  {#if r.snap}<figure><img src="/api/history/{r.id}/snap.jpg" alt="The print when it stopped"><figcaption class="cap">When it stopped</figcaption></figure>{/if}
  <dl class="facts"><div><dt class="cap">Result</dt><dd>{label[r.status]?.[0] ?? r.status}</dd></div><div><dt class="cap">Printer</dt><dd>{printer(r.printer)?.name ?? 'Removed'}</dd></div><div><dt class="cap">Started</dt><dd class="num">{when(r.started)}</dd></div><div><dt class="cap">Print time</dt><dd class="num">{dur(r.print_s)}</dd></div>
    {#if r.material}<div><dt class="cap">Material</dt><dd>{r.material}</dd></div>{/if}{#if grams(r.g)}<div><dt class="cap">Filament</dt><dd class="num">{grams(r.g)}</dd></div>{/if}{#if r.cost}<div><dt class="cap">Cost</dt><dd class="num">{money(r.cost, cur)}</dd></div>{/if}
    {#if r.layer != null && r.status !== 'complete'}<div><dt class="cap">Stopped at layer</dt><dd class="num">{r.layer}{r.layers ? ` / ${r.layers}` : ''}</dd></div>{/if}{#if r.progress != null && r.status !== 'complete'}<div><dt class="cap">Progress</dt><dd class="num">{pct(r.progress)}</dd></div>{/if}</dl>
  {#if r.temps && r.status !== 'complete'}<p class="small soft num">{r.temps}</p>{/if}
  {#if r.status !== 'complete' && r.status !== 'printing'}{#if app.view}{#if r.reason}<p>{r.reason}</p>{/if}{:else}<div class="stack"><h3>What went wrong?</h3><div class="why">{#each reasons as x}<button class:on={r.reason === x} aria-pressed={r.reason === x} onclick={() => tell(r.reason === x ? '' : x)}>{x}</button>{/each}</div></div>{/if}{/if}
  {#if !app.view && r.status !== 'printing'}<form class="stack" onsubmit={e => { e.preventDefault(); tell(r.reason) }}><label><span>Note</span><textarea rows="2" maxlength="500" bind:value={note}></textarea></label>{#if note !== r.note}<button class="main">Save note</button>{/if}</form>{:else if r.note}<p>{r.note}</p>{/if}</Sheet>{/if}
<style>
  .job { width: 100%; border-width: 0; } .job:not(:first-child) { border-top: 1px solid var(--rule); padding-top: 12px; } .job { padding: 0 0 12px; text-align: left; font-weight: 400; } .job .grow { display: grid; } .msg { overflow-wrap: anywhere; } figure { margin: 0; } img { width: 100%; display: block; border: 1px solid #fff; } figcaption { margin-top: 6px; }
  .facts { display: grid; grid-template-columns: repeat(auto-fit, minmax(110px, 1fr)); gap: 12px; } .facts dd { font-size: 15px !important; font-weight: 400; letter-spacing: 0; } .why { display: grid; grid-template-columns: 1fr 1fr; gap: 8px; } .why button { padding: 8px; }
  .ins { display: grid; gap: 24px; } .ins .bar { height: 8px; margin-top: 4px; } @media (min-width: 700px) { .ins { grid-template-columns: 1fr 1fr; gap: 40px; } }

  .who { min-width: 180px; } .stats { display: grid; grid-template-columns: 1fr 1fr; gap: 16px; } dd { margin: 0; font-size: 28px; font-weight: 700; letter-spacing: -.03em; } svg { display: block; } line { stroke: var(--grid); } text { font: 11px var(--mono); fill: var(--t3); }
  @media (min-width: 700px) { .stats { grid-template-columns: repeat(auto-fit, minmax(110px, 1fr)); } .stats > div + div { border-left: 1px solid var(--rule); padding-left: 20px; } dd { font-size: 36px; } }
</style>
