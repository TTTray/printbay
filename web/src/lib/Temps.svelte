<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { get } from './api'
  import type { State } from './types'
  let { id, s }: { id: string; s: State } = $props()
  type Pt = [number, number]
  let data = $state.raw<{ start: number; step: number; series: Record<string, Pt[]> } | null>(null), w = $state(600), at = $state<number | null>(null), mins = $state(20), table = $state(false)
  const h = 190, L = 34, R = 74, T = 8, B = 22
  $effect(() => {
    let live = true
    const load = async () => { if (!document.hidden) try { const d = await get(`printers/${id}/temps`); if (live) data = d } catch { } }
    load(); const t = setInterval(load, 5000)
    return () => { live = false; clearInterval(t) }
  })
  const dash = ['', '7 4', '2 3', '10 3 2 3']
  const view = $derived.by(() => {
    if (!data) return null
    const want = Math.round(mins * 60 / data.step), all = s.heaters.filter(x => data!.series[x.id]).map((x, i) => ({ name: x.name, i, p: data!.series[x.id].slice(-want) }))
    const n = Math.max(2, ...all.map(a => a.p.length)), hi = Math.max(60, ...all.flatMap(a => a.p.flatMap(p => p))), top = Math.ceil(hi / 50) * 50
    const x = (k: number, len: number) => L + (w - L - R) * (want - len + k) / (want - 1), y = (v: number) => T + (h - T - B) * (1 - v / top)
    const line = (p: Pt[], j: 0 | 1) => { let d = '', pen = false; p.forEach((q, k) => { if (j && !q[1]) { pen = false; return } d += (pen ? 'L' : 'M') + x(k, p.length).toFixed(1) + ' ' + y(q[j]).toFixed(1); pen = true }); return d }
    const ends = all.map(a => ({ i: a.i, name: a.name, y: y(a.p.at(-1)?.[0] ?? 0) })).sort((a, b) => a.y - b.y)
    for (let k = 1; k < ends.length; k++) ends[k].y = Math.max(ends[k].y, ends[k - 1].y + 14)
    const over = (ends.at(-1)?.y ?? 0) - (h - B); if (over > 0) ends.forEach(e => e.y -= over)
    return { all, n, top, want, x, y, line, ends, end: data.start + data.step * Math.max(0, ...Object.values(data.series).map(v => v.length)) }
  })
  const pick = $derived(view && at != null ? view.all.map(a => ({ ...a, q: a.p[a.p.length - 1 - at!] })).filter(a => a.q) : null)
  const move = (e: PointerEvent) => { if (!view) return; const b = (e.currentTarget as Element).getBoundingClientRect(); at = Math.max(0, Math.min(view.want - 1, Math.round((1 - (e.clientX - b.left - L) / (w - L - R)) * (view.want - 1)))) }
  const time = (back: number) => new Date((view!.end - back * data!.step) * 1000).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })
</script>
<div class="row wrap" style="justify-content:space-between">
  <div class="row" style="gap:0">{#each [5, 20, 60] as m}<button class:on={mins === m} aria-pressed={mins === m} onclick={() => mins = m}>{m} min</button>{/each}</div>
  <button class="link" onclick={() => table = !table}>{table ? 'Show chart' : 'Show numbers'}</button>
</div>
{#if view && table}
  <table><thead><tr><th>Time</th>{#each view.all as a}<th>{a.name}</th>{/each}</tr></thead><tbody>{#each Array.from({ length: 8 }, (_, k) => Math.round(k * (view.want - 1) / 7)) as b}<tr><td class="num">{time(b)}</td>{#each view.all as a}<td class="num">{a.p[a.p.length - 1 - b]?.[0].toFixed(0) ?? '--'}</td>{/each}</tr>{/each}</tbody></table>
{:else}
<div class="chart" bind:clientWidth={w}>
  {#if view}
    <svg width={w} height={h} role="img" aria-label="Temperatures over the last {mins} minutes" onpointermove={move} onpointerdown={move} onpointerleave={() => at = null}>
      {#each [0, .25, .5, .75, 1] as f}<line x1={L} x2={w - R} y1={view.y(f * view.top)} y2={view.y(f * view.top)} class="g" /><text x={L - 6} y={view.y(f * view.top) + 4} text-anchor="end">{Math.round(f * view.top)}</text>{/each}
      <text x={L} y={h - 4}>{mins} min ago</text><text x={w - R} y={h - 4} text-anchor="end">now</text>
      {#each view.all as a}<path d={view.line(a.p, 1)} class="t" /><path d={view.line(a.p, 0)} class="l" class:b={a.i > 0} stroke-dasharray={dash[a.i % 4]} />{/each}
      {#each view.ends as e}<text x={w - R + 8} y={e.y + 4} class="n">{e.name.slice(0, 9)}</text>{/each}
      {#if at != null}<line x1={view.x(view.want - 1 - at, view.want)} x2={view.x(view.want - 1 - at, view.want)} y1={T} y2={h - B} class="x" />{/if}
    </svg>
    {#if pick && at != null}<div class="tip" style:left={view.x(view.want - 1 - at, view.want) > w / 2 ? L + 6 + 'px' : 'auto'} style:right={view.x(view.want - 1 - at, view.want) > w / 2 ? 'auto' : R + 6 + 'px'}><span class="cap">{time(at)}</span>{#each pick as p}<div><span>{p.name}</span> <b class="num">{p.q[0].toFixed(0)}°{p.q[1] ? ` / ${p.q[1].toFixed(0)}°` : ''}</b></div>{/each}</div>{/if}
  {:else}<div style="height:{h}px"></div>{/if}
</div>
<p class="small soft">Faint line: target. Degrees C.</p>
{/if}
<style>
  .chart { position: relative; margin-top: 8px; touch-action: pan-y; } svg { display: block; } text { font: 11px var(--mono); fill: var(--t3); } .n { fill: #fff; }
  .g { stroke: var(--grid); } .l { fill: none; stroke: #fff; stroke-width: 1.5; } .l.b { stroke: var(--t3); } .t { fill: none; stroke: #fff; stroke-opacity: .3; } .x { stroke: var(--rule); }
  .tip { position: absolute; top: 8px; background: var(--solid); border: 1px solid #fff; padding: 8px 10px; font-size: 13px; pointer-events: none; } .tip div { display: flex; gap: 14px; justify-content: space-between; }
  table { width: 100%; border-collapse: collapse; margin-top: 8px; } th { text-align: left; font-weight: 600; } td, th { padding: 8px 8px 8px 0; border-bottom: 1px solid var(--faint); }
</style>
