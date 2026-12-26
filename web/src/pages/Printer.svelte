<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { get, post, api } from '../lib/api'
  import { app, cmd, onConsole, printer, run } from '../lib/store.svelte'
  import { active, base, dur, eta, grams, pct, ready, size, tone, when, word } from '../lib/fmt'
  import Cam from '../lib/Cam.svelte'
  import Last from '../lib/Last.svelte'
  import Temps from '../lib/Temps.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Twice from '../lib/Twice.svelte'
  import type { Line, Spool, State } from '../lib/types'
  let { id }: { id: string } = $props()
  const p = $derived(printer(id)), s = $derived(p?.s as State)
  const c = (o: { do: string;[k: string]: any }, done?: string) => cmd(id, o, done)
  let tab = $state('status'), step = $state(10), macro = $state<State['macros'][0] | null>(null), args = $state<Record<string, string>>({})
  let lines = $state<Line[]>([]), text = $state(''), past: string[] = [], pi = 0, log: HTMLElement | undefined = $state()
  let files = $state<{ path: string; size: number; modified: number }[] | null>(null), find = $state(''), picked = $state<string | null>(null), ferr = $state('')
  let nudge = $state<Record<string, string>>({}), len = $state(10), rate = $state(5)
  const on = $derived(!!s && s.status !== 'offline'), can = $derived(!!s && on && s.caps.control)
  const tabs = $derived(s ? [['status', 'Controls', true], ['move', 'Move', s.caps.motion || s.caps.extrude], ['macros', 'Macros', s.caps.macros && s.macros.length > 0], ['files', 'Files', s.caps.files], ['console', 'Console', s.caps.gcode]].filter(t => t[2]) as [string, string, boolean][] : [])
  $effect(() => { const i = id; get<Line[]>(`printers/${i}/console`).then(l => lines = l).catch(() => {}); return onConsole((k, l) => { if (k === i) { lines.push(l); if (lines.length > 400) lines.splice(0, 100) } }) })
  $effect(() => { lines.length; tab; if (log) log.scrollTop = log.scrollHeight })
  const loadFiles = async () => { ferr = ''; try { files = await get(`printers/${id}/files`) } catch (e: any) { ferr = e.message } }
  $effect(() => { if (s?.caps.files && on && !files && !ferr) loadFiles() })
  const shown = $derived((files ?? []).filter(f => f.path.toLowerCase().includes(find.toLowerCase())).sort((a, b) => b.modified - a.modified))
  const send = (e: Event) => { e.preventDefault(); const t = text.trim(); if (!t) return; past.push(t); pi = past.length; text = ''; c({ do: 'gcode', script: t }) }
  const recall = (e: KeyboardEvent) => { if (e.key === 'ArrowUp' && pi > 0) { text = past[--pi]; e.preventDefault() } else if (e.key === 'ArrowDown') { pi = Math.min(past.length, pi + 1); text = past[pi] ?? '' } }
  const setTemp = (h: string, v: string | number) => { const t = Number(v); nudge[h] = ''; if (v !== '' && isFinite(t)) c({ do: 'temp', heater: h, target: t }) }
  const preset: Record<string, number[]> = { nozzle: [200, 220, 240, 300], bed: [60, 70, 80, 100], chamber: [40, 50, 60] }
  const openMacro = (m: State['macros'][0]) => { args = Object.fromEntries(m.params.map(q => [q.name, q.default])); macro = m }
  const heats: [string, number, number][] = [['PLA', 220, 60], ['PETG', 245, 75], ['ABS', 255, 100], ['TPU', 225, 45]]
  const warm = async (n: number, b: number) => { for (const [k, t] of [['nozzle', n], ['bed', b]] as const) { const h = s.heaters.find(h => h.kind === k && h.settable); if (h) await c({ do: 'temp', heater: h.id, target: Math.min(t, h.max) }) } }
  let spools = $state.raw<Spool[]>([])
  $effect(() => { app.rev.spools; get<Spool[]>('spools').then(l => spools = l.filter(x => x.printer === id)).catch(() => {}) })
  const levels = ['Silent', 'Standard', 'Sport', 'Ludicrous']
  const mid = (z: number[][]) => { const f = z.flat(), a = Math.min(...f), b = Math.max(...f); return { a, b, m: Math.max(Math.abs(a), Math.abs(b), .001) } }
</script>
{#if !p}
  <div class="page">{#if app.live}<h1>Printer not found</h1><a href="/">Back to printers</a>{/if}</div>
{:else}
<div class="strip"><div class="in">
  <div class="grow"><h1 class="cut">{p.name}</h1></div><span class="tag {tone(s.status)}">{word(s)}</span>
  {#if s.caps.estop && on}<Twice kind="stop" ask="Tap to stop now" act={() => c({ do: 'estop' })}>Emergency stop</Twice>{/if}
</div></div>
<div class="page body">
  <div class="left stack">
    {#if s.camera && on}<Cam {id} rotate={p.rotate} />{:else if !on}<Last {id} rotate={p.rotate} fresh={s.last_shot} />{/if}
    {#if !on || s.status === 'error'}<div class="panel stack"><p><span class="tag {s.status === 'error' ? 'bad' : 'dim'}">{word(s)}</span>{#if !on && s.offline_since}&nbsp; since <b class="num">{when(s.offline_since)}</b>{/if}</p>
      {#if !on && s.cut_print}<p class="msg">It was printing {base(s.job.file)}: <span class="num">{pct(s.job.progress)}</span>{#if s.job.layer != null}, layer <span class="num">{s.job.layer}{s.job.layers ? ` of ${s.job.layers}` : ''}</span>{/if}{#if s.job.remaining}, due about {when(s.offline_since! + s.job.remaining)}{/if}.</p><p class="soft">If only its Wi-Fi dropped, the print carries on by itself.</p>{/if}
      <p class="msg" class:soft={!on}>{s.message || 'Waiting for the printer.'}{!on ? ' Trying again every few seconds.' : ''}</p>
      {#if s.caps.restart}<div class="row wrap"><button onclick={() => c({ do: 'firmware_restart' }, 'Restarting')}>Restart firmware</button><button onclick={() => c({ do: 'host_restart' }, 'Restarting')}>Restart Klipper</button></div>{/if}</div>{/if}
    {#each s.problems as x}<div class="panel"><span class="tag warn">Problem</span> <span class="msg">{x.text}</span> {#if x.url}<a href={x.url} target="_blank" rel="noreferrer">Help</a>{/if} <span class="cap">{x.code}</span></div>{/each}
    {#if s.problems.length && can}<button onclick={() => c({ do: 'clear_problems' })}>Dismiss problems</button>{/if}
    {#if on && (active(s) || s.job.file)}
      <section class="panel stack" aria-label="Current print">
        <div class="row"><div class="grow"><span class="cap">{active(s) ? 'Printing' : 'Last print'}</span><h2 class="msg">{base(s.job.file)}</h2></div>
          {#if s.job.thumb}<img class="thumb" src="/api/printers/{id}/file?path={encodeURIComponent(s.job.thumb)}" alt="" onerror={e => (e.currentTarget as HTMLElement).remove()}>{/if}</div>
        {#if active(s)}
          <div class="row"><span class="big num">{pct(s.job.progress)}</span><div class="grow"><div class="bar" class:still={s.status === 'paused'} role="progressbar" aria-valuenow={Math.round(s.job.progress * 100)} aria-label="Progress"><i style:width={s.job.progress * 100 + '%'}></i></div></div></div>
        {/if}
        <dl class="facts">
          {#if active(s)}<div><dt class="cap">Left</dt><dd class="num">{dur(s.job.remaining)}</dd></div><div><dt class="cap">Done at</dt><dd class="num">{eta(s.job.remaining)}</dd></div>{/if}
          <div><dt class="cap">Time so far</dt><dd class="num">{dur(s.job.elapsed)}</dd></div>
          {#if s.job.layer != null}<div><dt class="cap">Layer</dt><dd class="num">{s.job.layer}{s.job.layers ? ` / ${s.job.layers}` : ''}</dd></div>{/if}
          {#if s.job.weight_g}<div><dt class="cap">Filament</dt><dd class="num">{grams(s.job.weight_g)}</dd></div>{/if}
          {#if s.risk != null && active(s)}<div><dt class="cap">Failure check</dt><dd>{#if s.risk > .5}<span class="tag warn">Look at it</span>{:else}<span class="num">{pct(s.risk)}</span>{/if}</dd></div>{/if}
        </dl>
        {#if can && active(s)}<div class="row two-btn">
          <button class="main grow" onclick={() => c({ do: s.status === 'paused' ? 'resume' : 'pause' })}>{s.status === 'paused' ? 'Resume' : 'Pause'}</button>
          <div class="grow full"><Twice ask="Tap to cancel print" act={() => c({ do: 'cancel' })}>Cancel print</Twice></div></div>{/if}
        {#if !active(s) && ready(s) && !app.view}<label class="tick"><input type="checkbox" checked={s.bed_clear} onchange={e => run(() => post(`printers/${id}/bed`, { clear: e.currentTarget.checked }))}><span>Bed is clear. The queue may start the next print.</span></label>{/if}
        {#if s.objects.length > 1 && active(s) && s.caps.objects}<details><summary>Skip a failed part ({s.objects.length - s.excluded.length} printing)</summary><div class="list" style="margin-top:12px">{#each s.objects as o}<div class="row"><span class="grow msg">{o}{o === s.current_object ? ' (now)' : ''}</span>{#if s.excluded.includes(o)}<span class="tag dim">Skipped</span>{:else}<Twice ask="Tap to skip" act={() => c({ do: 'exclude_object', name: o })}>Skip</Twice>{/if}</div>{/each}</div></details>{/if}
      </section>
    {:else if on}<div class="panel row wrap"><span class="grow">Nothing printing.</span>{#if !app.view}<a class="btn" href="/files">Print something</a>{/if}</div>{/if}
    {#if !app.view && (s.power !== null || s.cooling_off)}<section class="panel row wrap" aria-label="Power"><span class="grow">{s.cooling_off ? 'Turns off when the nozzle is cool' : s.power ? 'Power is on' : 'Power is off'}</span>
      {#if s.cooling_off}<button onclick={() => c({ do: 'power', on: true }, 'It stays on')}>Keep it on</button>{:else if s.power}{#if !active(s)}<button onclick={() => c({ do: 'power', on: false, when: 'cool' })}>Turn off when cool</button>{/if}{:else}<button class="main" onclick={() => c({ do: 'power', on: true }, 'Turned on')}>Turn on</button>{/if}
      {#if s.power}<Twice ask="Tap to cut power now" act={() => c({ do: 'power', on: false, when: 'now' }, 'Power cut')}>Cut power</Twice>{/if}</section>{/if}
    {#if on && (spools.length || p.kind !== 'bambu')}<div class="panel row wrap"><div class="grow">{#each spools as x}<div class="row" style="gap:8px"><span class="sw" style:background={x.color}></span><span>{x.material}{x.name ? ` ${x.name}` : ''}, <span class="num">{grams(Math.max(0, x.weight_g - x.used_g)) || '0 g'}</span> left</span></div>{:else}<span class="soft">No spool set for this printer.</span>{/each}</div><a href="/filament">{spools.length ? 'Change' : 'Set the spool'}</a></div>{/if}
    {#if on && !can && !app.view}<div class="panel stack"><p><span class="tag warn">View only</span></p><p class="msg">{s.message || s.route}</p>{#if p.kind === 'bambu'}<a href="/settings?tab=bambu">Set up the Bambu account</a>{/if}</div>{:else if p.kind === 'bambu' && s.route && !app.view}<p class="small soft">{s.route}</p>{/if}
  </div>

  {#if on}
  <div class="right">
    {#if tabs.length > 1}<div class="seg" role="tablist">{#each tabs as [k, t]}<button role="tab" aria-selected={tab === k} class:on={tab === k} onclick={() => tab = k}>{t}</button>{/each}</div>{/if}

    <div class="pane" class:show={tab === 'status'}>
      <section class="panel stack"><header><h2>Temperatures</h2>{#if s.caps.temps && s.heaters.some(h => h.target)}<button onclick={() => c({ do: 'heaters_off' })}>All off</button>{/if}</header>
        {#if s.caps.temps && !active(s)}<div><span class="cap">Heat up for</span><div class="row four" style="margin-top:6px">{#each heats as [n, a, b]}<button onclick={() => warm(a, b)}>{n}</button>{/each}</div></div>{/if}
        {#each s.heaters as h (h.id)}
          <div class="heat"><div><h3>{h.name}</h3><span class="num t">{h.temp.toFixed(1)}°</span> <span class="soft small">{h.target ? `target ${h.target.toFixed(0)}°` : 'off'}{h.power ? `, ${pct(h.power)} power` : ''}</span></div>
            {#if h.settable && s.caps.temps}<form class="row" onsubmit={e => { e.preventDefault(); setTemp(h.id, nudge[h.id] ?? '') }}><input class="num" type="text" inputmode="numeric" pattern="[0-9]*" aria-label="{h.name} target" placeholder={h.target.toFixed(0)} bind:value={nudge[h.id]}><button>Set</button></form>
              <div class="row wrap chips"><button onclick={() => setTemp(h.id, 0)}>Off</button>{#each (preset[h.kind] ?? []).filter(v => v <= h.max) as v}<button class="num" class:on={h.target === v} onclick={() => setTemp(h.id, v)}>{v}</button>{/each}</div>{/if}</div>
        {/each}
        {#if s.sensors.length}<dl class="facts">{#each s.sensors as x}<div><dt class="cap">{x.name}</dt><dd class="num">{x.value.toFixed(1)}{x.unit}</dd></div>{/each}</dl>{/if}
        <Temps {id} {s} />
      </section>
      {#if s.ams.length}<section class="panel stack"><h2>Filament</h2>{#each s.ams as a}<div><div class="row" style="justify-content:space-between"><h3>{a.name}</h3><span class="small soft">{a.humidity != null ? `Humidity ${a.humidity}` : ''}{a.temp != null ? `, ${a.temp.toFixed(0)}°` : ''}</span></div><div class="trays">{#each a.trays as t}<div class:act={t.active}><div class="row" style="gap:8px"><span class="sw" style:background={t.color || 'transparent'}></span><span class="num">{Number(t.id) + 1}</span></div><span class="cut">{t.material || 'Empty'}</span><span class="small soft">{t.active ? 'In use' : t.remain != null && t.material ? t.remain + '%' : ' '}</span></div>{/each}</div></div>{/each}</section>{/if}
      <section class="panel stack"><h2>Lights, fans and speed</h2>
        {#each s.lights as l}<div class="row"><span class="grow">{l.name}</span>{#if l.dimmable}<input class="grow" type="range" min="0" max="1" step=".05" value={l.value} aria-label={l.name} disabled={!can} onchange={e => c({ do: 'light', id: l.id, value: +e.currentTarget.value })}>{/if}<button class:on={l.value > 0} aria-pressed={l.value > 0} disabled={!can} onclick={() => c({ do: 'light', id: l.id, value: l.value > 0 ? 0 : 1 })}>{l.value > 0 ? 'On' : 'Off'}</button></div>{/each}
        {#each s.fans as f}<div class="slide"><span>{f.name}</span><span class="num">{pct(f.speed)}</span>{#if f.settable}<input type="range" min="0" max="1" step=".05" value={f.speed} aria-label={f.name} disabled={!can} onchange={e => c({ do: 'fan', id: f.id, speed: +e.currentTarget.value })}>{/if}</div>{/each}
        {#if s.caps.speed}{@const bambu = s.caps.speed_levels}{@const off = !can || (bambu && !active(s))}
          <div class="stack" style="gap:8px"><div class="slide"><span>Print speed</span><b class="num">{pct(s.speed)}</b><input type="range" min={bambu ? .3 : .5} max={bambu ? 1.5 : 2} step=".05" value={s.speed} aria-label="Print speed" disabled={off} onchange={e => c({ do: 'speed', factor: +e.currentTarget.value })}></div>
            <div class="row four">{#each [.5, .75, 1, 1.25] as f}<button class="num" class:on={Math.abs(s.speed - f) < .005} aria-pressed={Math.abs(s.speed - f) < .005} disabled={off} onclick={() => c({ do: 'speed', factor: f })}>{f * 100}%</button>{/each}</div>
            {#if bambu}<span class="cap">Bambu presets</span><div class="row four">{#each levels as l, i}<button class:on={s.speed_level === i + 1} disabled={off} onclick={() => c({ do: 'speed_level', level: i + 1 })}>{l}</button>{/each}</div><span class="small soft">{active(s) ? 'For this print only. The next one starts at 100% again.' : 'You can change this once a print is running.'}</span>{/if}</div>{/if}
        {#if s.caps.flow}<div class="slide"><span>Flow</span><span class="num">{pct(s.flow)}</span><input type="range" min=".8" max="1.2" step=".01" value={s.flow} aria-label="Flow" onchange={e => c({ do: 'flow', factor: +e.currentTarget.value })}></div>{/if}
        {#if s.caps.z_offset}<div><div class="row" style="justify-content:space-between"><span>Z offset</span><span class="num">{s.z_offset.toFixed(3)} mm</span></div><div class="row four" style="margin-top:6px">{#each [-.05, -.01, .01, .05] as d}<button class="num" onclick={() => c({ do: 'z_offset', delta: d })}>{d > 0 ? '+' : ''}{d}</button>{/each}</div></div>{/if}
        {#each s.filament as f}<label class="tick"><input type="checkbox" checked={f.enabled} disabled={!can} onchange={e => c({ do: 'filament_sensor', name: f.name, enabled: e.currentTarget.checked })}><span class="grow">{f.name}</span><span class="tag {f.detected ? 'ok' : 'warn'}">{f.detected ? 'Loaded' : 'No filament'}</span></label>{/each}
      </section>
    </div>

    <div class="pane" class:show={tab === 'move'}>
      {#if s.caps.motion}<section class="panel stack"><header><h2>Move</h2><button onclick={() => c({ do: 'motors_off' })} disabled={active(s)}>Motors off</button></header>
        <div class="row four">{#each [.1, 1, 10, 50] as d}<button class="num" class:on={step === d} aria-pressed={step === d} onclick={() => step = d}>{d}</button>{/each}</div>
        <div class="pad">
          <button style="grid-area:yp" disabled={active(s)} onclick={() => c({ do: 'jog', axis: 'Y', mm: step })}>Y+</button><button style="grid-area:xm" disabled={active(s)} onclick={() => c({ do: 'jog', axis: 'X', mm: -step })}>X-</button>
          <button style="grid-area:h" class="main" disabled={active(s)} onclick={() => c({ do: 'home', axes: '' })}>Home</button>
          <button style="grid-area:xp" disabled={active(s)} onclick={() => c({ do: 'jog', axis: 'X', mm: step })}>X+</button><button style="grid-area:ym" disabled={active(s)} onclick={() => c({ do: 'jog', axis: 'Y', mm: -step })}>Y-</button>
          <button style="grid-area:zp" disabled={active(s)} onclick={() => c({ do: 'jog', axis: 'Z', mm: Math.min(step, 10) })}>Z+</button><button style="grid-area:zm" disabled={active(s)} onclick={() => c({ do: 'jog', axis: 'Z', mm: -Math.min(step, 10) })}>Z-</button>
        </div>
        {#if step > 10}<p class="small soft">Z moves at most 10 mm at a time.</p>{/if}
        {#if p.kind === 'klipper'}<div class="row four">{#each ['X', 'Y', 'Z'] as a}<button disabled={active(s)} onclick={() => c({ do: 'home', axes: a })}>Home {a}{s.homed.toUpperCase().includes(a) ? '' : ' (not homed)'}</button>{/each}</div>
          <dl class="facts">{#each ['X', 'Y', 'Z'] as a, i}<div><dt class="cap">{a}</dt><dd class="num">{s.homed.toUpperCase().includes(a) ? s.pos[i].toFixed(2) : '--'}</dd></div>{/each}</dl>{/if}
      </section>{/if}
      {#if s.caps.extrude}<section class="panel stack"><h2>Filament</h2>
        <div class="two"><label><span>Length, mm</span><input class="num" type="number" inputmode="numeric" min="1" max="100" bind:value={len}></label><label><span>Speed, mm/s</span><input class="num" type="number" inputmode="numeric" min="1" max="25" bind:value={rate}></label></div>
        <div class="row"><button class="grow" onclick={() => c({ do: 'extrude', mm: -len, feed: rate * 60 })}>Pull back</button><button class="grow" onclick={() => c({ do: 'extrude', mm: len, feed: rate * 60 })}>Push out</button></div>
      </section>{/if}
      {#if s.caps.mesh}<section class="panel stack"><header><h2>Bed mesh</h2><div class="row"><button disabled={active(s)} onclick={() => c({ do: 'mesh_clear' })}>Clear</button><button disabled={active(s)} onclick={() => c({ do: 'mesh_calibrate' }, 'Measuring the bed')}>Measure</button></div></header>
        {#if s.mesh?.z.length}{@const r = mid(s.mesh.z)}<div class="mesh" style:grid-template-columns="repeat({s.mesh.z[0].length}, 1fr)">{#each [...s.mesh.z].reverse() as row}{#each row as z}<div class="num" class:lo={z < 0} style:--a={(Math.abs(z) / r.m * .85).toFixed(2)} title="{z.toFixed(3)} mm">{s.mesh.z[0].length <= 7 ? z.toFixed(2) : ''}</div>{/each}{/each}</div>
          <p class="small soft num">High {r.b.toFixed(3)} / Low {r.a.toFixed(3)} / Range {(r.b - r.a).toFixed(3)} mm. Solid is high, hatched is low. Front of the bed is at the bottom.</p>{:else}<p class="soft">No mesh loaded.</p>{/if}</section>{/if}
    </div>

    <div class="pane" class:show={tab === 'macros'}>{#if s.caps.macros && s.macros.length}<section class="panel stack"><h2>Macros</h2><div class="macros">{#each s.macros as m}<button title={m.desc} onclick={() => openMacro(m)}><span class="cut">{m.name.replaceAll('_', ' ')}</span></button>{/each}</div></section>{/if}</div>

    <div class="pane" class:show={tab === 'files'}>{#if s.caps.files}<section class="panel stack"><header><h2>On this printer</h2><button onclick={loadFiles}>Refresh</button></header>
      <input type="search" placeholder="Search files" aria-label="Search files" bind:value={find}>
      {#if ferr}<p class="err">{ferr}</p>{:else if !files}<p class="soft">Loading</p>{:else if !shown.length}<p class="soft">No files.</p>{/if}
      <div class="list">{#each shown.slice(0, 60) as f (f.path)}<div class="row"><div class="grow"><div class="msg">{f.path}</div><span class="small soft num">{size(f.size)}{f.modified ? ', ' + when(f.modified) : ''}</span></div>{#if s.caps.start}<button disabled={active(s)} onclick={() => picked = f.path}>Print</button>{/if}</div>{/each}</div>
      {#if shown.length > 60}<p class="small soft">Showing the newest 60 of {shown.length}. Search to find older ones.</p>{/if}</section>{/if}</div>

    <div class="pane" class:show={tab === 'console'}>{#if s.caps.gcode}<section class="panel stack"><h2>Console</h2>
      <div class="log mono" bind:this={log}>{#each lines as l}<div class={l.k}>{l.k === 'cmd' ? '> ' : ''}{l.s}</div>{/each}</div>
      <form class="row" onsubmit={send}><input class="mono" bind:value={text} onkeydown={recall} aria-label="G-code" placeholder="G-code" autocapitalize="characters" autocomplete="off" spellcheck="false" enterkeyhint="send"><button class="main">Send</button></form></section>{/if}</div>
  </div>
  {/if}
</div>
{#if macro}<Sheet title={macro.name} close={() => macro = null}>
  {#if macro.desc}<p class="soft">{macro.desc}</p>{/if}
  {#if /WARMUP|STRESS|TEST_SPEED/i.test(macro.name)}<p class="msg"><span class="tag warn">Moves fast</span> This may move the printer hard. Make sure the bed is clear.</p>{/if}
  <form class="stack" onsubmit={e => { e.preventDefault(); const m = macro!; macro = null; c({ do: 'macro', name: m.name, params: Object.fromEntries(Object.entries(args).filter(([, v]) => v !== '')) }, `${m.name} sent`) }}>
    {#each macro.params as q}<label><span class="mono">{q.name}</span><input class="num" bind:value={args[q.name]} autocomplete="off"></label>{/each}
    <button class="main">Run</button></form></Sheet>{/if}
{#if picked}<Sheet title={base(picked)} close={() => picked = null}>
  <button class="main" onclick={() => { const f = picked!; picked = null; c({ do: 'start', file: f }, 'Print started') }}>Start print on {p.name}</button>
  <a class="center" href="/api/printers/{id}/file?path={encodeURIComponent('gcodes/' + picked)}&save=true" download>Download</a>
  <Twice ask="Tap to delete from printer" act={async () => { const f = picked!; picked = null; await run(() => api('DELETE', `printers/${id}/files?path=${encodeURIComponent(f)}`), 'Deleted'); loadFiles() }}>Delete</Twice></Sheet>{/if}
{/if}
<style>
  .strip { position: sticky; top: calc(52px + var(--top)); z-index: 15; background: var(--nav); backdrop-filter: blur(16px); -webkit-backdrop-filter: blur(16px); border-bottom: 1px solid var(--faint); } .strip .in { max-width: 1320px; margin: 0 auto; padding: 8px 16px; display: flex; align-items: center; gap: 12px; } .strip h1 { font-size: 22px; } .strip :global(button) { padding: 8px 12px; }
  .left, .pane { align-content: start; } .msg { overflow-wrap: anywhere; }
  .thumb { width: 72px; height: 72px; object-fit: contain; border: 1px solid var(--rule); } .big { font-size: 34px; font-weight: 700; }
  .facts { display: grid; grid-template-columns: repeat(auto-fit, minmax(96px, 1fr)); gap: 10px 14px; } dd { margin: 0; font-size: 15px; }
  .full :global(button) { width: 100%; } summary { cursor: pointer; min-height: 44px; line-height: 44px; }
  .btn { background: #fff; color: var(--canvas); font-weight: 600; padding: 11px 18px; text-decoration: none; }
  .right { display: grid; gap: 16px; align-content: start; } .seg { display: flex; overflow-x: auto; scrollbar-width: none; } .seg button { flex: 1; padding: 8px 10px; } .seg button + button { border-left: 0; }
  .pane { display: none; gap: 16px; } .pane.show { display: grid; } .pane > * { min-width: 0; }
  .heat { display: grid; gap: 8px; border-top: 1px solid var(--faint); padding-top: 12px; } .heat:first-of-type { border: 0; padding: 0; } .t { font-size: 24px; font-weight: 700; } .heat form input { flex: 1; } .chips button { padding: 8px 12px; flex: 1; }
  .slide { display: grid; grid-template-columns: 1fr auto; } .slide input { grid-column: 1/-1; }
  .four { gap: 0; } .four button { flex: 1; padding: 8px 4px; } .four button + button { border-left: 0; }
  .pad { display: grid; gap: 8px; grid-template: '. yp . zp' 60px 'xm h xp .' 60px '. ym . zm' 60px / 1fr 1fr 1fr 1fr; max-width: 420px; width: 100%; margin: 0 auto; } .pad button { font-size: 17px; padding: 0; }
  .trays { display: grid; grid-template-columns: repeat(4, 1fr); margin-top: 8px; } .trays > div { border: 1px solid var(--rule); padding: 8px; display: grid; min-width: 0; gap: 2px; } .trays > div + div { border-left: 0; } .trays .act { background: rgba(255,255,255,.16); }
  .macros { display: grid; gap: 8px; grid-template-columns: repeat(auto-fill, minmax(140px, 1fr)); } .macros button { font-size: 13px; min-width: 0; text-align: left; } .macros span { display: block; }
  .mesh { display: grid; gap: 1px; } .mesh div { aspect-ratio: 1.4; display: grid; place-items: center; font-size: 10px; border: 1px solid var(--faint); background: rgba(255,255,255, calc(var(--a) * .55)); } .mesh .lo { background: repeating-linear-gradient(45deg, rgba(255,255,255,calc(var(--a) * .7)) 0 1px, transparent 1px 5px); }
  .log { height: 320px; overflow-y: auto; overscroll-behavior: contain; font-size: 12px; line-height: 1.6; border: 1px solid var(--faint); padding: 8px 10px; white-space: pre-wrap; overflow-wrap: anywhere; } .log .cmd { color: #fff; font-weight: 500; } .log .err { background: none; color: var(--warn); padding: 0; } .log div { color: var(--t3); }
  .center { text-align: center; padding: 8px; }
  @media (min-width: 1000px) { .body { grid-template-columns: minmax(0, 1.15fr) minmax(0, 1fr); align-items: start; } .left { position: sticky; top: calc(140px + var(--top)); } .strip h1 { font-size: 28px; } }
</style>
