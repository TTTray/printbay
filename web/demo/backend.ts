// SPDX-License-Identifier: AGPL-3.0-or-later
// Stands in for the server on the demo page: pretend printers that live in this browser tab. Nothing is sent anywhere, and a reload starts over.
import seed from './data.json'
const now = () => Math.floor(Date.now() / 1000), FAST = 20, NO = 'This is a demo, so that does nothing here.'
class Refuse extends Error { constructor(m: string, public status = 400) { super(m) } }
// The recording has the times of the day it was made. Move them to today.
const gap = now() - seed.at
const today = (v: any): any => typeof v === 'number' ? (v > 1.7e9 && v < 2e9 ? v + gap : v) : Array.isArray(v) ? v.map(today) : v && typeof v === 'object' ? Object.fromEntries(Object.entries(v).map(([k, x]) => [k, today(x)])) : v
const D = today(seed), G: Record<string, any> = D.get, K1: string = D.k1, P2: string = D.p2, copy = <T>(v: T): T => structuredClone(v)
let id = 1000
const P: any[] = D.printers, by = (i: string) => { const p = P.find(p => p.id === i); if (!p) throw new Refuse('That printer no longer exists.'); return p }

// ---- how things stand when the page opens ----
const total: Record<string, number> = { [K1]: 168 * 60, [P2]: 310 * 60 }
{
  const a = by(K1).s, b = by(P2).s, job = (s: any, file: string, layers: number, g: number, p: number, t: number) => s.job = { ...s.job, file, layers, layer: Math.round(layers * p), progress: p, elapsed: t * p, remaining: t * (1 - p), weight_g: g, filament_mm: g * 335 * p }
  job(a, 'Spiral vase.gcode', 500, 62, .37, total[K1]); a.objects = []; a.current_object = null; a.nozzle = .4; for (const h of a.heaters) h.temp = h.target
  job(b, 'Planter.gcode.3mf', 682, 140, 1, total[P2]); b.job.remaining = 0; b.status = 'complete'; b.nozzle = .4; b.route = 'Bambu account'
  const c = copy(by(K1)); Object.assign(c, { id: 'ender', name: 'Ender 3', model: 'Ender 3' }); Object.assign(c.s, { status: 'offline', offline_since: now() - 7400, last_shot: now() - 7400, bed_clear: true }); Object.assign(c.s.job, { file: '', progress: 0, layer: null, remaining: null }); P.push(c)
  for (const x of ['temps', 'console', 'files', 'backups', 'config']) G[`printers/ender/${x}`] = copy(G[`printers/${K1}/${x}`]); Object.assign(G['printers/ender/config'], { id: 'ender', name: 'Ender 3', model: 'Ender 3', address: 'ender.example' })
}
const files: any[] = G.files, queue: any[] = G.queue, spools: any[] = G.spools, care: any[] = G.care, rows: any[] = G['history?printer='].rows, folder: any[] = D.folder, jobs: any[] = [], lapses: any[] = []
{ const fil = [{ id: 1, kind: 'PLA', color: '#F7F7F7', g: 18 }]; files.unshift({ ...copy(files[1]), id: ++id, name: 'Wall hook.gcode.3mf', added: now() - 5000, meta: { ...copy(files[1].meta), kind: 'print', est_s: 2700, g: 18, mm: 6030, layers: 140, layer_h: .2, nozzle: .4, printer: 'P2S', filaments: fil, plates: [{ n: 1, est_s: 2700, g: 18, filaments: fil }] } }) }
for (const f of files) f.size = f.meta.kind === 'print' ? Math.round(f.meta.g * 91000) : 1840000
for (const f of folder) if (!f.dir) { if (f.kind === 'print') f.size = f.name.length * 210000; f.at -= (f.path.length * 86400) % 4e6 }
Object.assign(G.costs, { currency: '$', kwh: .16, price_kg: 22 }); G.helper.detect = true; Object.assign(G.health.find((h: any) => h.id === 'helper'), { level: 'ok', text: 'slicing and failure checks ready' }); G.health.push({ id: 'ender:link', name: 'Ender 3', level: 'warn', text: 'offline for 2 hours' }); G.account.api_key = 'demo-key'
Object.assign(rows[0], { started: now() - 3700 }); { const r = rows.find(r => r.printer === K1 && r.status === 'complete'); Object.assign(r, { status: 'error', reason: '', progress: .31, layer: Math.round(r.layers * .31), print_s: r.print_s * .31, g: r.g * .31, snap: true }) }
for (const r of rows) if (r.g) r.cost = Math.round(r.g * 2.4) / 100
rows.filter(r => r.status === 'complete').slice(0, 5).forEach(r => lapses.push({ id: ++id, printer: r.printer, title: r.file, created: r.ended, frames: r.layers, size: 25580 }))

// ---- pictures ----
const cv = document.createElement('canvas'); cv.width = 640; cv.height = 360
/** A drawn camera view: a vase or planter that grows with the print. */
export function draw(kind: string, p: number, light = 1, moving = false, t = Date.now()) {
  const c = cv.getContext('2d')!, W = 640, H = 360, bed = 292, tall = kind === 'vase' ? 196 : 120, half = (y: number) => kind === 'vase' ? 44 + 20 * Math.sin(y * 5.2 + .6) + 8 * y : 62 + 34 * y, col = kind === 'vase' ? [30, 136, 229] : [214, 98, 42]
  c.fillStyle = '#20262e'; c.fillRect(0, 0, W, H); c.fillStyle = '#2a323c'; c.fillRect(70, 26, 500, 270); c.strokeStyle = '#3b4653'; c.lineWidth = 2; c.strokeRect(70, 26, 500, 270)
  c.beginPath(); c.moveTo(70, 26); c.lineTo(0, 0); c.moveTo(570, 26); c.lineTo(W, 0); c.moveTo(70, 296); c.lineTo(0, H); c.moveTo(570, 296); c.lineTo(W, H); c.stroke()
  c.fillStyle = '#4b5663'; c.beginPath(); c.moveTo(150, 262); c.lineTo(490, 262); c.lineTo(560, 322); c.lineTo(80, 322); c.fill(); c.fillStyle = '#39424d'; c.fillRect(80, 322, 480, 10)
  c.strokeStyle = 'rgba(255,255,255,.09)'; c.lineWidth = 1; c.beginPath(); for (let i = 1; i < 8; i++) { c.moveTo(150 + 42.5 * i, 262); c.lineTo(80 + 60 * i, 322) } for (const y of [276, 292, 306]) { const k = (y - 262) / 60; c.moveTo(150 - 70 * k, y); c.lineTo(490 + 70 * k, y) } c.stroke()
  const top = Math.max(0, Math.min(1, p)) * tall
  for (let y = 0; y < top; y += 3) { const h = half(y / tall), s = .72 + .28 * Math.sin(y * .9); c.fillStyle = `rgb(${col.map(v => Math.round(v * s))})`; c.fillRect(320 - h, bed - y - 3, h * 2, 3); c.fillStyle = 'rgba(255,255,255,.13)'; c.fillRect(320 - h * .7, bed - y - 3, h * .28, 3); c.fillStyle = 'rgba(0,0,0,.2)'; c.fillRect(320 + h * .55, bed - y - 3, h * .45, 3) }
  const y = bed - top - 4, x = 320 + (moving ? Math.sin(t / 420) * half(top / tall) : 200), ny = moving ? y : 70
  c.fillStyle = '#11151a'; c.fillRect(70, ny - 58, 500, 9); c.fillStyle = '#c9d2dc'; c.fillRect(x - 24, ny - 66, 48, 40); c.fillStyle = '#7e8994'; c.fillRect(x - 17, ny - 26, 34, 12); c.fillStyle = '#d8a657'; c.beginPath(); c.moveTo(x - 9, ny - 14); c.lineTo(x + 9, ny - 14); c.lineTo(x + 2, ny); c.lineTo(x - 2, ny); c.fill()
  if (!light) { c.fillStyle = 'rgba(4,8,14,.72)'; c.fillRect(0, 0, W, H) }
  c.fillStyle = 'rgba(255,255,255,.8)'; c.font = '13px "JetBrains Mono", monospace'; c.fillText('DEMO, DRAWN PICTURE', 14, H - 14)
  return cv
}
const shot = (i: string) => { const s = by(i).s; return draw(i === P2 ? 'planter' : 'vase', s.job.file || s.status === 'offline' ? s.job.progress || (s.status === 'offline' ? .6 : 0) : 0, s.lights[0]?.value, s.status === 'printing') }
const blob = (c: HTMLCanvasElement) => new Promise<Blob>(r => c.toBlob(b => r(b!), 'image/jpeg', .8))
const video = new URL('./lapse.mp4', import.meta.url).href
/** Where a picture or video the page asks the server for really comes from. */
const media = (u: string) => { const m = u.match(/^\/api\/printers\/([^/]+)\/snap/); return m ? shot(m[1]).toDataURL('image/jpeg', .8) : u.startsWith('/api/history/') ? draw('vase', .31).toDataURL('image/jpeg', .8) : u.startsWith('/api/timelapses/') ? video + (u.includes('#') ? '#t=3' : '') : 'data:,' }

// ---- live messages ----
const live = new Set<Line>()
const tell = (m: object) => { const s = JSON.stringify(m); live.forEach(l => l.say(s)) }, changed = (...w: string[]) => w.forEach(what => tell({ t: 'changed', what })), push = (p: any) => tell({ t: 'p', id: p.id, s: p.s })
const say = (p: any, k: string, s: string) => { const line = { t: now(), k, s }, l = G[`printers/${p.id}/console`] ??= []; l.push(line); if (l.length > 300) l.shift(); tell({ t: 'console', id: p.id, line }) }
class Line extends EventTarget {
  readyState = 0; binaryType = 'blob'; onopen: any = null; onmessage: any = null; onclose: any = null; onerror: any = null
  constructor(private cam = '') { super(); setTimeout(() => { if (this.readyState) return; this.readyState = 1; this.onopen?.({}); if (cam) { if (by(cam).s.status === 'offline') { this.say('{"kind":"error","text":"The printer is offline."}'); return } this.say('{"kind":"jpeg"}'); this.send() } else { live.add(this); this.say(JSON.stringify({ t: 'all', printers: P })) } }, 30) }
  say(data: any) { if (this.readyState === 1) this.onmessage?.({ data }) }
  send() { if (this.cam) setTimeout(async () => { if (this.readyState === 1) this.say(await blob(shot(this.cam))) }, 160) }
  close() { if (this.readyState === 3) return; this.readyState = 3; live.delete(this); setTimeout(() => this.onclose?.({}), 0) }
}

// ---- the printers ----
const temps: Record<string, any> = {}
const heat = (p: any, target: Record<string, number>) => p.s.heaters.forEach((h: any) => { if (h.kind in target) h.target = target[h.kind] })
const over = (p: any, status: string) => {
  const j = p.s.job, f = j.file; p.s.status = status; heat(p, { nozzle: 0, bed: 0 }); if (status === 'complete') Object.assign(j, { progress: 1, layer: j.layers, remaining: 0 }); else j.remaining = null
  const r = rows.find(r => r.printer === p.id && r.status === 'printing'); if (r) Object.assign(r, { status, ended: now(), print_s: j.elapsed, g: (j.weight_g ?? 0) * j.progress, progress: j.progress, layer: j.layer, layers: j.layers, cost: Math.round((j.weight_g ?? 0) * j.progress * 2.4) / 100, snap: status !== 'complete' })
  lapses.unshift({ id: ++id, printer: p.id, title: f, created: now(), frames: j.layer ?? 0, size: 25580 })
  push(p); changed('history', 'timelapses'); tell({ t: 'toast', bad: status === 'error', text: `${p.name}: ${f} ${status === 'complete' ? 'is finished' : status === 'cancelled' ? 'was cancelled' : 'stopped'}.` })
}
const begin = (p: any, name: string, est: number, g: number, layers: number, kind = 'PLA') => {
  if (['printing', 'paused', 'offline', 'error'].includes(p.s.status)) throw new Refuse(`${p.name} is not ready to print.`)
  total[p.id] = est || 3600; Object.assign(p.s, { status: 'printing', bed_clear: false, message: '', homed: 'xyz' }); Object.assign(p.s.job, { file: name, progress: 0, elapsed: 0, layer: 0, layers: layers || 200, remaining: total[p.id], weight_g: g, filament_mm: 0 }); heat(p, { nozzle: kind === 'PLA' ? 220 : 245, bed: kind === 'PLA' ? 60 : 80 })
  rows.unshift({ ...copy(rows[0]), id: ++id, printer: p.id, file: name, status: 'printing', started: now(), ended: null, print_s: 0, g: 0, cost: null, material: kind, reason: '', note: '', progress: null, layer: null, layers: null, snap: false }); push(p); changed('history')
}
setInterval(() => {
  for (const p of P) {
    const s = p.s; if (s.status === 'offline') continue
    for (const h of s.heaters) { const to = h.target || 24, d = to - h.temp; h.temp = Math.round((Math.abs(d) < 1 ? to + Math.random() * .6 - .3 : h.temp + d * (h.kind === 'bed' ? .12 : .2)) * 10) / 10; h.power = h.target ? Math.max(.12, Math.min(1, d / 40)) : 0 }
    if (s.status === 'printing') { const j = s.job, t = total[p.id]; j.elapsed = Math.min(t, j.elapsed + 2 * FAST * s.speed); j.progress = j.elapsed / t; j.remaining = t - j.elapsed; j.layer = Math.round(j.layers * j.progress); j.filament_mm = (j.weight_g ?? 0) * 335 * j.progress; s.pos = [110 + Math.round(Math.random() * 60 - 30), 110 + Math.round(Math.random() * 60 - 30), Math.round(j.layer * 2) / 10]; if (j.progress >= 1) { over(p, 'complete'); continue } }
    push(p)
    const T = temps[p.id] ??= past(p); for (const h of s.heaters) { T.series[h.id].push([h.temp, h.target]); if (T.series[h.id].length > 240) T.series[h.id].shift() } T.start = now() - 5 * T.series[s.heaters[0].id].length
  }
  // Waiting prints start by themselves on a clear bed, like the real one.
  for (const q of [...queue]) { const p = P.find(p => p.id === q.printer); if (p?.s.bed_clear && ['idle', 'complete', 'cancelled'].includes(p.s.status) && q.not_before <= now()) { const f = files.find(f => f.id === q.file_id); if (!f) continue; begin(p, f.name, f.meta.est_s, f.meta.g, f.meta.layers, f.meta.filaments[0]?.kind); if (--q.copies < 1) queue.splice(queue.indexOf(q), 1); changed('queue') } }
}, 2000)
const past = (p: any) => ({ start: now() - 1200, step: 5, series: Object.fromEntries(p.s.heaters.map((h: any) => [h.id, Array.from({ length: 240 }, (_, i) => [Math.round((h.target ? h.target + Math.sin(i * .7) * .5 : p.s.job.progress ? 24 + Math.max(0, (h.kind === 'bed' ? 55 : 220) - 24) * Math.exp(-i / 60) : 24) * 10) / 10, h.target])])) })
const lim = (v: number, a: number, b: number) => Math.min(b, Math.max(a, v))
function command(p: any, c: any) {
  const s = p.s, busy = s.status === 'printing' || s.status === 'paused'; if (s.status === 'offline') throw new Refuse(`${p.name} is offline.`)
  if (busy && ['home', 'jog', 'motors_off', 'mesh_calibrate'].includes(c.do)) throw new Refuse('Not while printing.')
  if (c.do !== 'gcode' && c.do !== 'macro') say(p, 'cmd', c.do + Object.entries(c).filter(([k]) => k !== 'do').map(([k, v]) => ` ${k}=${typeof v === 'object' ? JSON.stringify(v) : v}`).join(''))
  switch (c.do) {
    case 'pause': s.status = 'paused'; break
    case 'resume': s.status = 'printing'; break
    case 'cancel': over(p, 'cancelled'); break
    case 'estop': if (busy) over(p, 'error'); heat(p, { nozzle: 0, bed: 0 }); s.status = 'error'; s.message = 'Emergency stop. Restart the firmware to go on.'; break
    case 'firmware_restart': case 'host_restart': s.status = 'idle'; s.message = ''; s.homed = ''; break
    case 'home': s.homed = 'xyz'; s.pos = c.axes ? s.pos.map((v: number, i: number) => c.axes.toLowerCase().includes('xyz'[i]) ? [110, 110, 10][i] : v) : [110, 110, 10]; break
    case 'jog': { const i = 'XYZ'.indexOf(c.axis); if (!s.homed) throw new Refuse('Home the printer first.'); const l = s.limits ?? [0, 256, 0, 256, 0, 256]; s.pos = s.pos.map((v: number, k: number) => k === i ? lim(v + c.mm, l[i * 2], l[i * 2 + 1]) : v); break }
    case 'temp': { const h = s.heaters.find((h: any) => h.id === c.heater); if (h) h.target = lim(c.target, 0, h.max); break }
    case 'heaters_off': heat(p, { nozzle: 0, bed: 0, chamber: 0 }); break
    case 'fan': { const f = s.fans.find((f: any) => f.id === c.id); if (f) f.speed = c.speed; break }
    case 'light': { const l = s.lights.find((l: any) => l.id === c.id); if (l) l.value = c.value; break }
    case 'speed': s.speed = c.factor; break
    case 'speed_level': s.speed_level = c.level; s.speed = [.5, 1, 1.24, 1.66][c.level - 1]; break
    case 'flow': s.flow = c.factor; break
    case 'z_offset': s.z_offset = Math.round((s.z_offset + c.delta) * 1000) / 1000; break
    case 'extrude': if ((s.heaters[0]?.temp ?? 0) < 170) throw new Refuse('Heat the nozzle to at least 170 °C first.'); break
    case 'gcode': for (const l of String(c.script).split('\n')) say(p, 'cmd', l); setTimeout(() => say(p, 'out', 'ok'), 150); break
    case 'macro': say(p, 'cmd', [c.name, ...Object.entries(c.params ?? {}).map(([k, v]) => `${k}=${v}`)].join(' ')); setTimeout(() => say(p, 'out', `${c.name} done`), 700); break
    case 'filament_sensor': { const f = s.filament.find((f: any) => f.name === c.name); if (f) f.enabled = c.enabled; break }
    case 'mesh_clear': s.mesh = null; break
    case 'mesh_calibrate': s.mesh = { profile: 'default', min: [10, 10], max: [210, 210], z: Array.from({ length: 7 }, (_, y) => Array.from({ length: 7 }, (_, x) => Math.round(((x - 3) * .02 + Math.sin(x * y * .5) * .05 + Math.random() * .02) * 1000) / 1000)) }; break
    case 'motors_off': s.homed = ''; break
    case 'clear_problems': s.problems = []; break
    case 'start': begin(p, c.file, 7200, 40, 300); break
    default: throw new Refuse(NO)
  }
  push(p)
}

// ---- requests ----
const kind = (n: string) => /\.gcode(\.3mf)?$|\.gco$/i.test(n) ? 'print' : /\.(stl|3mf|step|stp|obj)$/i.test(n) ? 'model' : ''
const row = (name: string, size: number, meta: object = {}, folder = '') => ({ id: ++id, name, size, added: now(), folder, meta: { ...copy(files.find(f => f.meta.kind === 'model')?.meta ?? G.files[0].meta), est_s: 0, g: 0, mm: 0, layers: 0, filaments: [], plates: [], printer: '', thumb: false, kind: kind(name), ...(kind(name) === 'print' ? { est_s: 5400, g: 31, layers: 220, filaments: [{ id: 1, kind: 'PLA', color: '#1E88E5', g: 31 }], printer: 'Creality K1' } : {}), ...meta } })
const drop = (l: any[], i: number) => { const n = l.findIndex(x => x.id === i); if (n < 0) throw new Refuse('That no longer exists.'); return l.splice(n, 1)[0] }, one = (l: any[], i: number) => l.find(x => x.id === i) ?? (() => { throw new Refuse('That no longer exists.') })()
const up = (p: string) => p.split('/').slice(0, -1).join('/'), last = (p: string) => p.split('/').pop()!
const place = (name: string, dir: string, size: number) => { let n = name; for (let i = 2; folder.some(f => f.path === (dir ? dir + '/' : '') + n); i++) n = name.replace(/((\.gcode)?\.[^.]*)?$/, ` (${i})$1`); const path = (dir ? dir + '/' : '') + n; folder.push({ name: n, path, dir: false, size, at: now(), kind: kind(n), thumb: false }); return path }
function answer(m: string, path: string, q: URLSearchParams, b: any): any {
  const s = path.split('/'), n = Number(s[1]), at = `${m} ${s[0]}`
  if (s[0] === 'printers' && s[1] && !['order', 'test'].includes(s[1])) {
    const p = by(s[1]), what = s[2]
    if (m === 'POST') switch (what) {
      case 'cmd': command(p, b); return {}
      case 'bed': p.s.bed_clear = b.clear; push(p); return {}
      case 'precheck': { const f = one(files, b.file_id); return [{ bad: false, text: `Sliced for ${f.meta.printer || p.name}.` }, { bad: false, text: 'There is enough filament on the spool.' }] }
      case 'print': { const f = one(files, b.file_id); begin(p, f.name, f.meta.est_s, f.meta.g, f.meta.layers, f.meta.filaments[0]?.kind); return {} }
      case 'backups': (G[`printers/${p.id}/backups`] ??= []).unshift({ at: now(), size: 18400 }); changed('backups'); return { made: true }
    }
    if (m === 'GET') return what === 'temps' ? temps[p.id] ??= past(p) : G[`printers/${p.id}/${what}`] ?? []
    if (m === 'PUT' && what === 'config') { Object.assign(G[`printers/${p.id}/config`], b); Object.assign(p, { name: b.name, model: b.model, rotate: b.rotate }); tell({ t: 'all', printers: P }); return {} }
    if (m === 'DELETE' && what === 'config') { P.splice(P.indexOf(p), 1); tell({ t: 'all', printers: P }); return {} }
    throw new Refuse(NO)
  }
  switch (at) {
    case 'POST printers': if (s[1] !== 'order') break; P.sort((x, y) => b.indexOf(x.id) - b.indexOf(y.id)); tell({ t: 'all', printers: P }); return {}
    case 'GET files': return files
    case 'DELETE files': drop(files, n); for (const x of queue.filter(x => x.file_id === n)) drop(queue, x.id); changed('files', 'queue'); return {}
    case 'PATCH files': one(files, n).name = b.name; changed('files'); return {}
    case 'GET queue': return queue
    case 'POST queue': { if (s[1] === 'order') { queue.sort((x, y) => b.indexOf(x.id) - b.indexOf(y.id)); changed('queue'); return {} } const f = one(files, b.file_id); queue.push({ id: ++id, printer: b.printer, file_id: f.id, file: f.name, copies: b.copies ?? 1, not_before: b.not_before ?? 0, note: '', opts: b.opts ?? {}, pos: queue.length + 1, state: 'waiting', est_s: f.meta.est_s, g: f.meta.g, thumb: false }); changed('queue'); return { id } }
    case 'PATCH queue': Object.assign(one(queue, n), b); changed('queue'); return {}
    case 'DELETE queue': drop(queue, n); changed('queue'); return {}
    case 'GET history': { const w = q.get('printer'), l = rows.filter(r => !w || r.printer === w); if (Number(q.get('before'))) return { rows: l.filter(r => r.started < Number(q.get('before'))) }; const e = l.filter(r => r.ended), sum = (k: string) => e.reduce((a, r) => a + (r[k] ?? 0), 0); return { rows: l, total: { jobs: e.length, ok: e.filter(r => r.status === 'complete').length, g: sum('g'), mm: sum('mm'), print_s: sum('print_s') }, weeks: e.map(r => ({ at: r.started, s: r.print_s })), currency: G.costs.currency, cost: sum('cost') } }
    case 'PATCH history': Object.assign(one(rows, n), b); changed('history'); return {}
    case 'GET insights': { const w = q.get('printer'), l = rows.filter(r => r.ended && (!w || r.printer === w)), c = (f: (r: any) => string, v = l) => Object.entries(v.reduce((a: any, r) => { const k = f(r); if (k) { (a[k] ??= { n: 0, ok: 0 }).n++; if (r.status === 'complete') a[k].ok++ } return a }, {})).map(([name, x]: any) => ({ name, ...x })).sort((x, y) => y.n - x.n); return { files: c(r => r.file).filter(f => f.ok < f.n), materials: c(r => r.material), reasons: c(r => r.reason, l.filter(r => r.status !== 'complete')).map(({ name, n }) => ({ name, n })) } }
    case 'GET todo': return { why: rows.filter(r => r.status === 'error' && !r.reason).slice(0, 3).map(r => ({ id: r.id, printer: r.printer, file: r.file, at: r.ended, snap: true })), low: spools.filter(x => !x.archived && x.weight_g - x.used_g < 100), care: care.filter(c => c.left_h <= 0), setup: { alerts: true, spools: true } }
    case 'GET timelapses': return lapses
    case 'DELETE timelapses': drop(lapses, n); changed('timelapses'); return {}
    case 'GET spools': return spools
    case 'POST spools': { const o = b.id && spools.find(x => x.id === b.id); if (o) Object.assign(o, b); else spools.push({ archived: false, ...b, id: ++id, added: now() }); changed('spools'); return {} }
    case 'DELETE spools': drop(spools, n); changed('spools'); return {}
    case 'GET care': return care
    case 'POST care': if (s[1]) { const c = one(care, n); Object.assign(c, { left_h: c.every_h, done_at: now() }) } else care.push({ id: ++id, ...b, left_h: b.every_h, done_at: now() }); changed('care'); return {}
    case 'DELETE care': drop(care, n); changed('care'); return {}
    case 'GET slice': return s[1] === 'profiles' ? G['slice/profiles' + (q.get('machine') ? '?machine=' + q.get('machine') : '')] ?? { processes: [], filaments: [] } : jobs
    case 'POST slice': {
      if (s[1]) break
      const f = one(files, b.file_id), j: any = { id: ++id, name: f.name, state: 'slicing', note: '', at: now(), file_id: null }; jobs.push(j); changed('slices')
      setTimeout(() => {
        const fil = b.set.filaments[0], bam = b.set.machine.startsWith('Bambu'), name = `${f.name.replace(/\.[^.]*$/, '')} ${fil.split(' @')[0]}.gcode${bam ? '.3mf' : ''}`, k = ['PETG', 'ASA', 'ABS', 'TPU'].find(k => fil.includes(k)) ?? 'PLA', g = 28 + f.name.length, to = f.folder && place(name, up(f.folder), g * 91000), r = row(to ? last(to) : name, g * 91000, { est_s: g * 160, g, layers: g * 5, printer: bam ? 'P2S' : 'Creality K1', filaments: [{ id: 1, kind: k, color: '#1E88E5', g }] }, to || '')
        files.unshift(r); Object.assign(j, { state: 'done', file_id: r.id, note: to ? `Saved as ${to}.` : '' }); changed('files', 'slices')
      }, 3500); return { id: j.id }
    }
    case 'GET folder': { const d = q.get('path') ?? '', w = (q.get('search') ?? '').toLowerCase(); return { name: G.session.folder, path: d, more: false, items: folder.filter(f => w ? f.name.toLowerCase().includes(w) && (!d || f.path.startsWith(d + '/')) : up(f.path) === d).sort((x, y) => Number(y.dir) - Number(x.dir) || x.name.localeCompare(y.name)) } }
    case 'POST folder': {
      if (s[1] === 'open') { const f = folder.find(f => f.path === b.path); let r = files.find(r => r.folder === b.path); if (!f) throw new Refuse('That is no longer in the folder.'); if (!r) { r = row(f.name, f.size, {}, f.path); files.unshift(r); changed('files') } return r }
      if (folder.some(f => f.path === b.path)) throw new Refuse(`There is already something called ${last(b.path)}.`); folder.push({ name: last(b.path), path: b.path, dir: true, size: 0, at: now(), kind: '', thumb: false }); changed('files'); return { path: b.path }
    }
    case 'PATCH folder': { if (folder.some(f => f.path === b.to)) throw new Refuse(`There is already something called ${last(b.to)} there.`); const on = (v: string) => v === b.from || v.startsWith(b.from + '/'); for (const f of folder) if (on(f.path)) { f.path = b.to + f.path.slice(b.from.length); f.name = last(f.path); if (!f.dir) f.kind = kind(f.name) } for (const f of files) if (f.folder && on(f.folder)) { f.folder = b.to + f.folder.slice(b.from.length); f.name = last(f.folder) } changed('files'); return { path: b.to } }
    case 'DELETE folder': { const w = q.get('path')!, on = (v: string) => v === w || v.startsWith(w + '/'); for (let i = folder.length; i--;) if (on(folder[i].path)) folder.splice(i, 1); for (let i = files.length; i--;) if (files[i].folder && on(files[i].folder)) files.splice(i, 1); changed('files'); return {} }
    case 'PUT costs': case 'PUT alerts': case 'PUT agents': Object.assign(G[s[0]], b); return {}
    case 'POST logout': throw new Refuse('This is a demo. There is nothing to sign out of.')
  }
  if (m === 'GET' && G[path] != null) return G[path]
  throw new Refuse(m === 'GET' ? 'That is not part of the demo.' : NO)
}

// ---- in place of the network ----
const json = (v: any, status = 200) => new Response(JSON.stringify(v), { status, headers: { 'content-type': 'application/json' } })
const real = window.fetch.bind(window)
window.fetch = async (input, init) => {
  const u = new URL(input instanceof Request ? input.url : String(input), location.origin); if (u.origin !== location.origin || !u.pathname.startsWith('/api/')) return real(input, init)
  await new Promise(r => setTimeout(r, 40)); const m = init?.method ?? 'GET', path = decodeURIComponent(u.pathname.slice(5))
  try {
    if (/^printers\/[^/]+\/(last|snap)\.jpg/.test(path)) { const p = by(path.split('/')[1]); return new Response(await blob(shot(p.id)), { headers: { 'x-taken': String(p.s.last_shot ?? now()) } }) }
    if (/^timelapses\/\d+$/.test(path) && m === 'GET') return real(video)
    return json(answer(m, path, u.searchParams, typeof init?.body === 'string' ? JSON.parse(init.body) : {}) ?? {})
  } catch (e: any) { if (!(e instanceof Refuse)) console.error(e); return json({ error: e.message }, e.status ?? 400) }
}
// Uploads. The file stays in the browser: only its name and size are used.
window.XMLHttpRequest = class { upload: any = {}; status = 0; responseText = ''; onload: any; onerror: any; private url = ''; open(_: string, u: string) { this.url = u }
  send(b: FormData) { const f = b.get('file') as File, u = new URL(this.url, location.origin); let n = 0; const t = setInterval(() => { this.upload.onprogress?.({ loaded: ++n, total: 6 }); if (n < 6) return; clearInterval(t); let r: any
    if (u.pathname === '/api/folder/upload') { r = { path: place(f.name, u.searchParams.get('path') ?? '', f.size) } } else if (u.pathname === '/api/files' && kind(f.name)) files.unshift(r = row(f.name, f.size)); this.status = r ? 200 : 400; this.responseText = JSON.stringify(r ?? { error: u.pathname === '/api/files' ? 'Use a G-code, 3MF, STL, STEP or OBJ file.' : NO }); if (r) changed('files'); this.onload?.() }, 90) } } as any
window.WebSocket = new Proxy(window.WebSocket, { construct: (_, [u]) => new Line(new URL(u).pathname.match(/^\/ws\/cam\/(.+)/)?.[1]) as any })
// Pictures and videos.
const set = Element.prototype.setAttribute, isApi = (v: any) => typeof v === 'string' && v.startsWith('/api/')
Element.prototype.setAttribute = function (k, v) { set.call(this, k, k === 'src' && isApi(v) ? media(v) : v) }
for (const c of [HTMLImageElement, HTMLMediaElement]) { const d = Object.getOwnPropertyDescriptor(c.prototype, 'src')!; Object.defineProperty(c.prototype, 'src', { ...d, set(v) { d.set!.call(this, isApi(v) ? media(v) : v) } }) }
