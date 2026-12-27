<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { get, post, upload } from '../lib/api'
  import { app, run, toast } from '../lib/store.svelte'
  import { dur, grams } from '../lib/fmt'
  import PrintSheet from '../lib/PrintSheet.svelte'
  import type { FileRow } from '../lib/types'
  type Pro = { name: string; user: boolean; kind?: string; temp?: string; layer?: string }
  type Job = { id: number; name: string; state: string; note: string; at: number; file_id: number | null }
  let help = $state<any>(null), files = $state.raw<FileRow[]>([]), jobs = $state.raw<Job[]>([]), machines = $state.raw<{ name: string; user: boolean; vendor: string }[]>([]), plates = $state.raw<string[]>([])
  let fid = $state(Number(new URLSearchParams(app.search).get('file')) || 0), machine = $state(localStorage.getItem('pb-machine') ?? ''), pro = $state.raw<{ processes: Pro[]; filaments: Pro[]; default_process?: string; default_filament?: string } | null>(null)
  let process = $state(''), fils = $state<string[]>(['']), plate = $state('Textured PEI Plate'), infill = $state(''), walls = $state(''), layer = $state(''), supports = $state(''), brim = $state(''), scale = $state(100), copies = $state(1), orient = $state(false), all = $state(false), busy = $state(false), print = $state<FileRow | null>(null), pick: HTMLInputElement, pickP: HTMLInputElement
  const keep = (k: string) => { try { return JSON.parse(localStorage.getItem('pb-slice-' + k) ?? '{}') } catch { return {} } }
  const loadMachines = () => run(async () => { const r = await get('slice/profiles'); machines = r.machines; plates = r.plates })
  $effect(() => { run(async () => { help = await get('helper'); if (help.on && help.slicer) loadMachines() }) })
  $effect(() => { app.rev.files; run(async () => { files = await get('files') }) })
  $effect(() => { app.rev.slices; run(async () => { jobs = await get('slice') }) })
  $effect(() => { const m = machine; pro = null; if (m && machines.length) run(async () => { const r = await get('slice/profiles?machine=' + encodeURIComponent(m)); if (m !== machine) return; const k = keep(m); pro = r
    process = r.processes.some((x: Pro) => x.name === k.process) ? k.process : r.processes.some((x: Pro) => x.name === r.default_process) ? r.default_process : r.processes[0]?.name ?? ''
    fils = [r.filaments.some((x: Pro) => x.name === k.filament) ? k.filament : r.filaments.some((x: Pro) => x.name === r.default_filament) ? r.default_filament : r.filaments.find((x: Pro) => x.kind === 'PLA')?.name ?? r.filaments[0]?.name ?? '']; if (k.plate) plate = k.plate }) })
  const models = $derived(files.filter(f => f.meta.kind === 'model')), file = $derived(models.find(f => f.id === fid)), multi = $derived(!!file?.name.toLowerCase().endsWith('.3mf'))
  const ml = $derived(machines.filter(m => m.user || all || m.name === machine || app.printers.some(p => m.name.toLowerCase().includes((p.model || p.name).toLowerCase().replace(/^(creality|bambu lab|elegoo)\s*/i, '').trim()))))
  const start = async () => {
    busy = true; const n = (v: string | number | null) => v === '' || v == null ? undefined : Number(v)
    localStorage.setItem('pb-machine', machine); localStorage.setItem('pb-slice-' + machine, JSON.stringify({ process, filament: fils[0], plate }))
    await run(() => post('slice', { file_id: fid, set: { machine, process, filaments: fils, plate, infill: n(infill), walls: n(walls), layer: n(layer), supports: supports === '' ? undefined : supports === 'on', brim: brim === '' ? undefined : brim === 'on', scale, copies: multi ? undefined : copies, orient } }), 'Slicing started'); busy = false
  }
  const addModel = async () => { for (const f of pick.files ?? []) try { fid = (await upload('files', f, () => {})).id } catch (e: any) { toast(e.message, true) } pick.value = '' }
  const addPro = async () => { let n = 0; for (const f of pickP.files ?? []) try { n += (await upload('slice/profiles', f, () => {})).added } catch (e: any) { toast(`${f.name}: ${e.message}`, true) } pickP.value = ''; if (n) { toast(`${n} profile${n > 1 ? 's' : ''} added`); loadMachines() } }
</script>
{#snippet choose(l: Pro[])}{#if l.some(x => x.user)}<optgroup label="Mine">{#each l.filter(x => x.user) as x}<option value={x.name}>{x.name}</option>{/each}</optgroup>{/if}<optgroup label="Built in">{#each l.filter(x => !x.user) as x}<option value={x.name}>{x.name}</option>{/each}</optgroup>{/snippet}
<div class="page">
  <h1>Slice</h1>
  {#if help && (!help.on || !help.slicer)}<div class="hatch empty"><h2>Slicing is not set up</h2><p class="soft">{help.error ?? 'It needs the optional helper container. Everything else works without it.'}</p></div>
  {:else if help}
  <div class="cols">
    <section class="panel stack">
      <label><span>Model</span><select bind:value={fid}><option value={0} disabled>Pick a model</option>{#each models as f}<option value={f.id}>{f.name}</option>{/each}</select></label>
      {#if file?.folder}<p class="small soft">The result is saved next to it in {app.folder}.</p>{/if}
      {#if app.folder}<a class="pickf" href="/folder">Pick from {app.folder}</a>{/if}
      <button onclick={() => pick.click()}>Upload a model</button><input bind:this={pick} type="file" hidden onchange={addModel}>
      <label><span>Printer</span><select bind:value={machine}><option value="" disabled>Pick a printer</option>{#each ml as m}<option value={m.name}>{m.name}{m.user ? ' (mine)' : ''}</option>{/each}</select></label>
      <label class="tick"><input type="checkbox" bind:checked={all}><span>Show every printer OrcaSlicer knows</span></label>
      {#if machine && !pro}<p class="soft">Loading profiles</p>{:else if pro}
        <label><span>Quality</span><select bind:value={process}>{@render choose(pro.processes)}</select></label>
        {#each fils as _, i}<label><span>Filament{fils.length > 1 ? ' ' + (i + 1) : ''}</span><select bind:value={fils[i]}>{@render choose(pro.filaments)}</select></label>{/each}
        {#if multi}<div class="row"><button disabled={fils.length > 15} onclick={() => fils.push(fils[0])}>Add filament</button><button disabled={fils.length < 2} onclick={() => fils.pop()}>Remove last</button></div>{/if}
        <label><span>Build plate</span><select bind:value={plate}>{#each plates as p}<option>{p}</option>{/each}</select></label>
      {/if}
    </section>
    <section class="panel stack"><h2>Changes for this print</h2><p class="small soft">Leave blank to use the profile.</p>
      <div class="two"><label><span>Infill, %</span><input class="num" type="number" inputmode="numeric" min="0" max="100" bind:value={infill} placeholder="Profile"></label><label><span>Walls</span><input class="num" type="number" inputmode="numeric" min="0" max="50" bind:value={walls} placeholder="Profile"></label>
        <label><span>Layer height, mm</span><input class="num" type="number" inputmode="decimal" step=".01" min=".04" max="1" bind:value={layer} placeholder="Profile"></label><label><span>Size, %</span><input class="num" type="number" inputmode="numeric" min="1" max="1000" bind:value={scale}></label>
        <label><span>Supports</span><select bind:value={supports}><option value="">Profile</option><option value="on">On</option><option value="off">Off</option></select></label><label><span>Brim</span><select bind:value={brim}><option value="">Profile</option><option value="on">On</option><option value="off">Off</option></select></label>
        {#if !multi}<label><span>Copies</span><input class="num" type="number" inputmode="numeric" min="1" max="50" bind:value={copies}></label>{/if}</div>
      <label class="tick"><input type="checkbox" bind:checked={orient}><span>Turn the model for the best print</span></label>
      <button class="main" disabled={busy || !file || !pro || !process || fils.some(f => !f)} onclick={start}>Slice</button>
    </section>
  </div>
  {#if jobs.length}<section class="panel"><header><h2>Results</h2></header><div class="list">{#each [...jobs].reverse() as j (j.id)}{@const f = files.find(x => x.id === j.file_id)}<div class="stack" style="gap:8px"><div class="row"><div class="grow"><h3>{f?.name ?? j.name}</h3>{#if f}<span class="small soft num">{dur(f.meta.est_s)}, {grams(f.meta.g)}</span>{/if}</div>{#if j.state === 'slicing'}<span class="tag">Slicing</span>{:else if j.state === 'failed'}<span class="tag bad">Failed</span>{:else if f}<button class="main" onclick={() => print = f}>Print</button>{:else}<span class="tag dim">Deleted</span>{/if}</div>{#if j.note}<p class="small">{j.note}</p>{/if}</div>{/each}</div></section>{/if}
  <section class="panel stack"><h2>My OrcaSlicer profiles</h2><p class="soft">In OrcaSlicer: File, Export, Export Preset Bundle. Upload that zip here, or single profile files.</p><button onclick={() => pickP.click()}>Upload profiles</button><input bind:this={pickP} type="file" multiple accept=".zip,.json,.orca_printer,.orca_filament,.bbscfg,.bbsflmt" hidden onchange={addPro}></section>
  {/if}
</div>
{#if print}<PrintSheet file={print} close={() => print = null} />{/if}
<style>.pickf { display: grid; place-items: center; min-height: 44px; border: 1px solid var(--line); text-decoration: none; font-weight: 600; } .cols { display: grid; gap: 20px; } .cols > * { align-content: start; min-width: 0; } h3 { overflow-wrap: anywhere; } @media (min-width: 900px) { .cols { grid-template-columns: 1fr 1fr; } }</style>
