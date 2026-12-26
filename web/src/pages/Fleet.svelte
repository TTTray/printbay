<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { app, cmd, run } from '../lib/store.svelte'
  import { get, post } from '../lib/api'
  import { active, base, dur, eta, grams, pct, ready, tone, when, word } from '../lib/fmt'
  import Last from '../lib/Last.svelte'
  import type { Printer, Spool } from '../lib/types'
  type Todo = { why: { id: number; printer: string; file: string; at: number; snap: boolean }[]; low: Spool[]; care: { id: number; printer: string; name: string }[]; setup: { alerts: boolean; spools: boolean } }
  let todo = $state.raw<Todo | null>(null), hide = $state<string[]>(JSON.parse(localStorage.getItem('pb-hide') ?? '[]'))
  $effect(() => { app.rev.history; app.rev.spools; app.rev.care; if (!app.view) get('todo').then(t => todo = t).catch(() => {}) })
  const skip = (k: string) => { hide = [...hide, k].slice(-60); localStorage.setItem('pb-hide', JSON.stringify(hide)) }
  const name = (id: string) => app.printers.find(p => p.id === id)?.name ?? 'A printer'
  // Everything waiting for a person, each with the one thing to do about it.
  const items = $derived(!todo || !app.printers.length ? [] : [
    ...todo.why.map(x => ({ k: 'w' + x.id, tag: 'Stopped', t: `${base(x.file)} did not finish on ${name(x.printer)}.`, b: 'Say what happened', to: '/history?why=' + x.id })),
    ...todo.care.map(x => ({ k: '', tag: 'Due', t: `${name(x.printer)}: ${x.name}`, b: 'Open', to: '/maintenance' })),
    ...todo.low.map(x => ({ k: `l${x.id}`, tag: 'Low', t: `${x.material} on ${name(x.printer)} has ${grams(Math.max(0, x.weight_g - x.used_g)) || '0 g'} left.`, b: 'Open', to: '/filament' })),
    ...(todo.setup.alerts ? [] : [{ k: 'alerts', tag: 'Set up', t: 'Get a message when a print finishes or fails.', b: 'Choose where', to: '/settings?tab=alerts' }]),
    ...(todo.setup.spools ? [] : [{ k: 'spools', tag: 'Set up', t: 'Add your spools to see costs and what is left.', b: 'Add a spool', to: '/filament' }]),
  ].filter(x => !hide.includes(x.k)))
  let tick = $state(Date.now())
  $effect(() => { const t = setInterval(() => { if (!document.hidden) tick = Date.now() }, 10000), v = () => { if (!document.hidden) tick = Date.now() }; document.addEventListener('visibilitychange', v); return () => { clearInterval(t); document.removeEventListener('visibilitychange', v) } })
  // Keep the last good picture while the next one loads.
  let shots = $state<Record<string, string>>({}), miss = $state<Record<string, boolean>>({})
  $effect(() => { const t = tick; for (const p of app.printers) if (p.s.camera && p.s.status !== 'offline') { const i = new Image(); i.onload = () => { shots[p.id] = i.src; miss[p.id] = false }; i.onerror = () => miss[p.id] = true; i.src = `/api/printers/${p.id}/snap.jpg?t=${t}` } })
  const count = $derived({ printing: app.printers.filter(p => p.s.status === 'printing').length, attention: app.printers.filter(p => need(p)).length, total: app.printers.length })
  const need = (p: Printer) => p.s.status === 'paused' || p.s.status === 'error' || p.s.problems.length > 0 || (p.s.risk ?? 0) > .5
</script>
{#snippet todos(l: typeof items, title: string)}{#if l.length}<section class="panel list todo" aria-label={title}>{#each l as x (x.k + x.t)}<div class="row"><a href={x.to}><span class="tag" class:warn={x.tag !== 'Set up'}>{x.tag}</span><span class="t">{x.t} <u>{x.b}</u></span></a>{#if x.k}<button class="link" aria-label="Hide: {x.t}" onclick={() => skip(x.k)}>Hide</button>{/if}</div>{/each}</section>{/if}{/snippet}
<div class="page">
  <div class="head"><h1>Printers</h1>{#if count.total}<p class="cap">{count.printing} printing / {count.total} total{#if count.attention}{' / '}{count.attention} need{count.attention === 1 ? 's' : ''} attention{/if}</p>{/if}</div>
  {#if !app.printers.length}
    {#if app.live}<div class="hatch empty"><h2>No printers yet</h2><p class="soft">Print Bay can look for them on your network, or you can type an address.</p><a class="btn" href="/settings?tab=printers">Add a printer</a></div>{/if}
  {/if}
  {@render todos(items.filter(x => x.tag !== 'Set up'), 'Needs you')}
  <div class="grid">
    {#each app.printers as p, i (p.id)}
      {@const s = p.s}
      <article class="panel card">
        <a href="/p/{p.id}" aria-label="Open {p.name}">
          <div class="shot" class:tall={s.status === 'offline' || miss[p.id]} class:hatch={s.status !== 'offline' && !miss[p.id] && !shots[p.id]}>
            {#if s.status === 'offline' || miss[p.id]}<Last id={p.id} rotate={p.rotate} fresh={s.last_shot ?? tick} link />{:else if shots[p.id]}<img src={shots[p.id]} alt="{p.name} camera" style:transform={p.rotate ? `rotate(${p.rotate}deg)` : null}>{:else}<span class="cap">{s.camera ? 'Waiting for camera' : 'No camera'}</span>{/if}
          </div>
          <div class="row top"><div class="grow"><h2 class="cut">{p.name}</h2><span class="cap cut" style="display:block">{String(i + 1).padStart(2, '0')} / {p.model || p.kind}</span></div><span class="tag {tone(s.status)}">{word(s)}</span></div>
          {#if active(s)}
            <div class="cut">{base(s.job.file)}</div>
            <div class="bar" class:still={s.status === 'paused'} role="progressbar" aria-valuenow={Math.round(s.job.progress * 100)} aria-label="Progress"><i style:width={s.job.progress * 100 + '%'}></i></div>
            <div class="row num small" style="justify-content:space-between"><b>{pct(s.job.progress)}</b><span>{dur(s.job.remaining)} left</span><span class="soft">{eta(s.job.remaining)}</span></div>
          {:else if s.status === 'offline' && s.offline_since}<p class="small">Offline since <b class="num">{when(s.offline_since)}</b>. Still trying to reach it.</p>{#if s.cut_print}<p class="soft small msg">It was printing {base(s.job.file)}, {pct(s.job.progress)} done{s.job.remaining ? `, due about ${when(s.offline_since + s.job.remaining)}` : ''}.</p>{:else if s.message}<p class="soft small msg">{s.message}</p>{/if}
          {:else if s.message && s.status === 'error'}<p class="soft small msg">{s.message}</p>
          {:else if s.job.file && (s.status === 'complete' || s.status === 'cancelled')}<p class="soft cut">{base(s.job.file)}</p>{/if}
          {#each s.problems.slice(0, 1) as x}<p class="small"><span class="tag warn">Problem</span> {x.text}</p>{/each}
          {#if (s.risk ?? 0) > .5}<p class="small"><span class="tag warn">Check print</span> It may be failing.</p>{/if}
          {#if s.status !== 'offline'}<div class="temps num small">{#each s.heaters.slice(0, 3) as h}<span><i class="cap">{h.name}</i> {h.temp.toFixed(0)}°{h.target ? `/${h.target.toFixed(0)}°` : ''}</span>{/each}</div>{/if}
        </a>
        {#if s.caps.control && active(s)}<button class:main={s.status === 'paused'} onclick={() => cmd(p.id, { do: s.status === 'paused' ? 'resume' : 'pause' })}>{s.status === 'paused' ? 'Resume' : 'Pause'}</button>
        {:else if app.view}<!-- nothing to press -->{:else if ready(s) && s.status !== 'idle' && !s.bed_clear}<button class="main" onclick={() => run(() => post(`printers/${p.id}/bed`, { clear: true }))}>Bed is clear</button>{:else if ready(s) && s.caps.start}<a class="plain" href="/files">Print something</a>{/if}
      </article>
    {/each}
  </div>
  {@render todos(items.filter(x => x.tag === 'Set up'), 'Set up')}
</div>
<style>
  .grid { display: grid; gap: 16px; grid-template-columns: repeat(auto-fill, minmax(min(100%, 320px), 1fr)); align-items: start; }
  .card { padding: 0; display: grid; } .card > a:not(.plain) { text-decoration: none; color: inherit; display: grid; gap: 10px; padding-bottom: 14px; min-width: 0; } .card > a:not(.plain) > :not(.shot) { margin: 0 14px; min-width: 0; } .card > :not(a), .card .plain { text-decoration: none; margin: 0 14px 14px; }
  .shot { aspect-ratio: 16/9; overflow: hidden; display: grid; place-items: center; border-bottom: 1px solid var(--line); } .shot.tall { aspect-ratio: auto; } .shot.hatch { border: 0; border-bottom: 1px dashed var(--rule); } img { width: 100%; height: 100%; object-fit: cover; display: block; }
  .top { padding-top: 4px; align-items: start; } .temps { display: flex; flex-wrap: wrap; gap: 4px 16px; } .temps i { font-style: normal; } .msg { overflow-wrap: anywhere; }
  .todo { padding: 6px 14px; } .todo > .row { padding: 6px 0; } .todo a { flex: 1; min-width: 0; min-height: 44px; display: flex; gap: 12px; align-items: center; text-decoration: none; } .todo u { font-weight: 600; text-underline-offset: 3px; } .todo .tag { flex: none; }
  .card .plain { border: 1px solid var(--line); min-height: 44px; display: grid; place-items: center; font-weight: 600; padding: 0; }
  .btn { background: #fff; color: var(--canvas); font-weight: 600; padding: 12px 22px; text-decoration: none; }
</style>
