// SPDX-License-Identifier: AGPL-3.0-or-later
// The owner's linked folder: looking, sorting out, slicing and printing in place, and staying inside it. Simulators only.
import { spawn } from 'node:child_process'
import { createHmac } from 'node:crypto'
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, symlinkSync, utimesSync, writeFileSync } from 'node:fs'
import { request } from 'node:http'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { setTimeout as nap } from 'node:timers/promises'
const root = new URL('..', import.meta.url).pathname, dir = mkdtempSync(join(tmpdir(), 'pb-folder-')), U = 'http://127.0.0.1:18790', bin = process.env.PB_BIN || root + 'target/debug/', F = dir + '/models', H = !!process.env.PW_ORCA
let log = '', bad = 0, n = 0, cookie = ''; const kids = []
const run = (c, env) => { const p = spawn(bin + c, { env: { ...process.env, ...env } }); p.stdout.on('data', d => log += d); p.stderr.on('data', d => log += d); kids.push(p) }
const ok = (c, m, x) => { n++; if (!c) { bad++; console.log('FAIL', m, x === undefined ? '' : JSON.stringify(x).slice(0, 700)) } else console.log('ok  ', m) }
const until = async (f, ms = 12000) => { const t = Date.now(); let v; while (Date.now() - t < ms) { try { v = await f(); if (v) return v } catch { } await nap(100) } return v }
const as = async (ck, m, p, b) => { const form = b instanceof FormData, r = await fetch(U + p, { method: m, headers: { cookie: ck, origin: U, ...(b && !form ? { 'content-type': 'application/json' } : {}) }, body: b ? form ? b : JSON.stringify(b) : undefined }), t = Buffer.from(await r.arrayBuffer()); let j; try { j = JSON.parse(t) } catch { } return { s: r.status, j, t, h: r.headers, c: r.headers.get('set-cookie')?.split(';')[0] } }
const api = (m, p, b) => as(cookie, m, p, b)
const totp = s => { const A = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'; let b = ''; for (const c of s) b += A.indexOf(c).toString(2).padStart(5, '0'); const k = Buffer.from(b.match(/.{8}/g).map(x => parseInt(x, 2))), m = Buffer.alloc(8); m.writeBigInt64BE(BigInt(Math.floor(Date.now() / 30000))); const h = createHmac('sha1', k).update(m).digest(), o = h[19] & 15; return String((h.readUInt32BE(o) & 0x7fffffff) % 1e6).padStart(6, '0') }
const enrol = async (code, name) => { const r = await as('', 'POST', '/api/enrol', { code, name, password: 'correct horse battery' }); return (await as('', 'POST', '/api/enrol/finish', { code, totp: totp(r.j.secret) })).c }
const e = encodeURIComponent, ls = async (p = '', s = '') => (await api('GET', `/api/folder?path=${e(p)}&search=${e(s)}`)), names = r => r.j.items?.map(i => i.name)
const cube = () => { const v = []; for (const x of [0, 20]) for (const y of [0, 20]) for (const z of [0, 20]) v.push([x, y, z]); const q = [[0, 1, 3, 2], [4, 6, 7, 5], [0, 4, 5, 1], [2, 3, 7, 6], [0, 2, 6, 4], [1, 5, 7, 3]], t = q.flatMap(([a, b, c, d]) => [[a, b, c], [a, c, d]]), o = Buffer.alloc(84 + 50 * t.length); o.writeUInt32LE(t.length, 80); t.forEach((f, i) => f.forEach((k, j) => v[k].forEach((c, l) => o.writeFloatLE(c, 84 + 50 * i + 12 + 12 * j + 4 * l)))); return o }
const gcode = g => `; HEADER\n; model printing time: 1h; total estimated time: 1h\n; total layer number: 100\n; filament used [g] = ${g}\n; filament_type = PLA\n; printer_model = Creality K1\nG28\n`
try {
  mkdirSync(F + '/Projects/Lamp shade', { recursive: true }); mkdirSync(F + '/step'); mkdirSync(dir + '/private'); writeFileSync(dir + '/private/secret.stl', 'x'); symlinkSync(dir + '/private', F + '/out')
  writeFileSync(F + '/Projects/Lamp shade/cube é.stl', cube()); writeFileSync(F + '/Projects/Lamp shade/ready.gcode', gcode(12)); writeFileSync(F + '/notes.pdf', 'hello'); writeFileSync(F + '/.hidden', 'x'); chmodSync(F + '/step', 0o777)
  run('printbay-sim', { SIM_PRINT_SECS: '6' })
  if (H) run('printbay-worker', { PW_KEY: 'k'.repeat(16), PW_DATA: dir + '/w', PW_LISTEN: '127.0.0.1:18795' })
  const env = { PB_DATA: dir + '/d', PB_LISTEN: '127.0.0.1:18790', PB_BAMBU_MQTT_PORT: '18883', PB_BAMBU_FTP_PORT: '10990', PB_FOLDER: F, PB_FOLDER_NAME: '3D', PB_MAX_UPLOAD_MB: '2', ...(H ? { PB_WORKER_URL: 'http://127.0.0.1:18795', PB_WORKER_KEY: 'k'.repeat(16) } : {}) }
  run('printbay', env); cookie = await enrol(await until(() => log.match(/setup code: (\S+)/)?.[1]), 'owner')
  let r = await api('GET', '/api/session'); ok(r.j.folder === '3D', 'the page knows the folder', r.j)
  const k1 = (await api('POST', '/api/printers', { name: 'K1', model: 'Creality K1', kind: 'klipper', address: '127.0.0.1:17125' })).j.id
  // ---- looking ----
  r = await ls(); ok(JSON.stringify(names(r)) === '["Projects","step","notes.pdf"]' && r.j.items[2].kind === '' && r.j.items[0].dir, 'folders first; hidden files and links out are left out', r.j)
  r = await ls('Projects/Lamp shade'); ok(r.j.items.find(i => i.name === 'cube é.stl')?.kind === 'model' && r.j.items.find(i => i.name === 'ready.gcode')?.kind === 'print', 'models and prints told apart', r.j)
  r = await ls('', 'CUBE'); ok(r.j.items.length === 1 && r.j.items[0].path === 'Projects/Lamp shade/cube é.stl', 'search looks in every folder', r.j); r = await ls('step', 'cube'); ok(!r.j.items.length, 'search starts where you are')
  r = await api('GET', '/api/folder/file?path=' + e('Projects/Lamp shade/cube é.stl')); ok(r.s === 200 && r.t.equals(cube()) && /attachment/.test(r.h.get('content-disposition')), 'download', r.s)
  // ---- staying inside ----
  for (const p of ['..', '../private', '../private/secret.stl', 'Projects/../../private', 'out', 'out/secret.stl', '/etc/passwd', '.hidden', '.deleted', 'a\u0000b', '..\\..']) {
    const all = [await ls(p), await api('GET', '/api/folder/file?path=' + e(p)), await api('POST', '/api/folder/open', { path: p }), await api('DELETE', '/api/folder?path=' + e(p)), await api('PATCH', '/api/folder', { from: p, to: 'got' }), await api('PATCH', '/api/folder', { from: 'notes.pdf', to: p + '/x/notes.pdf' })]
    ok(all.every(x => x.s === 400), `refused: ${JSON.stringify(p)}`, all.map(x => [x.s, x.j]))
  }
  r = await api('PATCH', '/api/folder', { from: 'notes.pdf', to: 'out/notes.pdf' }); ok(r.s === 400 && !existsSync(dir + '/private/notes.pdf'), 'nothing goes out through a link', r.j)
  r = await api('POST', '/api/folder', { path: 'out/new' }); ok(r.s === 400 && !existsSync(dir + '/private/new'), 'no folder made outside', r.j)
  for (const [m, p, b] of [['DELETE', '/api/folder?path=', undefined], ['PATCH', '/api/folder', { from: '', to: 'x' }]]) { r = await api(m, p, b); ok(r.s === 400 && existsSync(F + '/Projects'), `${m} on the folder itself refused`, r.j) }
  ok((await as('', 'GET', '/api/folder')).s === 401, 'not without signing in')
  { const g = await enrol((await api('POST', '/api/users/invite', { view: true })).j.code, 'guest'); const all = [await as(g, 'GET', '/api/folder'), await as(g, 'GET', '/api/folder/file?path=notes.pdf'), await as(g, 'DELETE', '/api/folder?path=notes.pdf')]; ok(all.every(x => x.s === 403), 'view-only accounts stay out', all.map(x => x.s)) }
  // ---- sorting out ----
  r = await api('POST', '/api/folder', { path: 'step/New: one' }); ok(r.j.path === 'step/New_ one' && statSync(F + '/step/New_ one').isDirectory() && (statSync(F + '/step/New_ one').mode & 0o777) === 0o777, 'new folder, with the rights of the one it is in', r.j)
  r = await api('POST', '/api/folder', { path: 'step/New_ one' }); ok(r.s === 400 && /already/.test(r.j.error), 'same name refused', r.j)
  const send = (p, name, body) => { const f = new FormData(); f.append('file', new Blob([body]), name); return api('POST', '/api/folder/upload?path=' + e(p), f) }
  r = await send('step', '../../evil.stl', 'one'); ok(r.j.path === 'step/evil.stl' && (statSync(F + '/step/evil.stl').mode & 0o777) === 0o666, 'upload, name cleaned, others may edit it', r.j)
  r = await send('step', 'evil.stl', 'two'); ok(r.j.path === 'step/evil (2).stl' && readFileSync(F + '/step/evil.stl', 'utf8') === 'one', 'an upload never writes over a file', r.j)
  r = await send('step', 'big.stl', Buffer.alloc(3 << 20)); ok(r.s !== 200 && !readdirSync(F + '/step').some(x => /big|part/.test(x)), 'too big is refused, nothing left behind', r.s)
  r = await api('PATCH', '/api/folder', { from: 'step/evil.stl', to: 'step/evil (2).stl' }); ok(r.s === 400 && readFileSync(F + '/step/evil (2).stl', 'utf8') === 'two', 'a move never writes over a file', r.j)
  r = await api('PATCH', '/api/folder', { from: 'step', to: 'step/New_ one/step' }); ok(r.s === 400, 'a folder cannot go into itself', r.j)
  r = await api('PATCH', '/api/folder', { from: 'step/evil.stl', to: 'step/Evil.stl' }); ok(r.s === 200 && existsSync(F + '/step/Evil.stl'), 'rename', r.j)
  // ---- printing from it ----
  const G = 'Projects/Lamp shade/ready.gcode', files = async () => (await api('GET', '/api/files')).j
  r = await api('POST', '/api/folder/open', { path: G }); const f = r.j; ok(f.meta?.kind === 'print' && f.meta.g === 12 && f.folder === G, 'opened: read, and on the list', r.j)
  r = await api('POST', '/api/folder/open', { path: G }); ok(r.j.id === f.id && (await files()).length === 1 && !readdirSync(dir + '/d/files').length, 'opened again: the same one, nothing copied', r.j)
  r = await api('PATCH', '/api/folder', { from: 'Projects/Lamp shade', to: 'Projects/Lamp' }); ok((await files())[0].folder === 'Projects/Lamp/ready.gcode', 'the list follows a moved folder', await files())
  await api('PATCH', '/api/folder', { from: 'Projects/Lamp/ready.gcode', to: 'Projects/Lamp/go.gcode' }); ok((await files())[0].name === 'go.gcode', 'and a new name')
  r = await api('PATCH', '/api/files/' + f.id, { name: 'x' }); ok(r.s === 400 && /3D folder/.test(r.j.error), 'renaming happens in the folder', r.j)
  r = await api('GET', `/api/files/${f.id}/download`); ok(r.t.toString() === gcode(12), 'download from the list')
  const print = async () => { await api('POST', `/api/printers/${k1}/bed`, { clear: true }); return api('POST', `/api/printers/${k1}/print`, { file_id: f.id }) }
  writeFileSync(F + '/Projects/Lamp/go.gcode', gcode(99)); utimesSync(F + '/Projects/Lamp/go.gcode', 1.8e9, 1.8e9)
  await until(async () => { r = await print(); return !/not ready|view only/.test(r.j?.error ?? '') }); ok(r.s === 400 && /changed after you opened it/.test(r.j.error), 'a file saved again since is not printed unseen', r.j)
  r = await api('POST', '/api/folder/open', { path: 'Projects/Lamp/go.gcode' }); ok(r.j.id === f.id && r.j.meta.g === 99, 'opening it again reads the new one', r.j)
  r = await print(); ok(r.s === 200, 'printed straight from the folder', r.j)
  r = await api('DELETE', '/api/files/' + f.id); ok(r.s === 200 && existsSync(F + '/Projects/Lamp/go.gcode') && !(await files()).length, 'taking it off the list leaves the file alone', r.j)
  // ---- slicing in it ----
  r = await api('POST', '/api/folder/open', { path: 'Projects/Lamp/cube é.stl' }); const m = r.j; ok(m.meta.kind === 'model', 'model opened', r.j)
  if (H) {
    const go = async () => { const j = await api('POST', '/api/slice', { file_id: m.id, set: { machine: 'Creality K1 (0.4 nozzle)', process: '0.20mm Standard @Creality K1 (0.4 nozzle)', filaments: ['Generic PLA @System'] } }); return j.s !== 200 ? j : until(async () => (await api('GET', '/api/slice')).j.find(x => x.id === j.j.id && x.state !== 'slicing'), 60000) }
    let j = await go(); const made = 'Projects/Lamp/cube é Generic PLA.gcode'; ok(j.state === 'done' && j.note === `Saved as ${made}.` && existsSync(join(F, made)), 'sliced, and saved next to the model', j)
    const s = (await files()).find(x => x.id === j.file_id); ok(s?.folder === made && s.meta.kind === 'print' && s.meta.est_s > 60, 'ready to print from there', s)
    { chmodSync(F + '/Projects/Lamp', 0o555); let locked = false; try { writeFileSync(F + '/Projects/Lamp/t', ''); rmSync(F + '/Projects/Lamp/t') } catch { locked = true } if (locked) { j = await go(); ok(j.state === 'done' && /Print Bay kept it instead/.test(j.note) && !(await files()).find(x => x.id === j.file_id).folder, 'a folder that cannot be written to loses nothing', j) } chmodSync(F + '/Projects/Lamp', 0o777) }
  }
  // ---- deleting ----
  await api('POST', '/api/queue', { printer: '*', file_id: 1 }); r = await api('DELETE', '/api/folder?path=' + e('Projects/Lamp')); const old = readdirSync(F + '/.deleted'); ok(r.s === 200 && !existsSync(F + '/Projects/Lamp') && old.length === 1 && existsSync(`${F}/.deleted/${old[0]}/Lamp/cube é.stl`), 'deleted things wait in .deleted', [r.j, old])
  ok(!(await files()).some(x => x.folder), 'and leave the list'); r = await api('POST', '/api/folder/open', { path: 'Projects/Lamp/go.gcode' }); ok(r.s === 400 && /no longer/.test(r.j.error), 'a missing file says so', r.j)
  // ---- agents ----
  await api('PUT', '/api/agents', { on: true, open: false, home: '' }); const key = (await api('POST', '/api/agents', { name: 'Bot' })).j.key; let id = 0
  const tool = async (name, args = {}) => { const r = await (await fetch(U + '/mcp', { method: 'POST', headers: { 'content-type': 'application/json', accept: 'application/json, text/event-stream', authorization: 'Bearer ' + key }, body: JSON.stringify({ jsonrpc: '2.0', id: ++id, method: 'tools/call', params: { name, arguments: args } }) })).json(); let v = r.result?.content?.[0]?.text; try { v = JSON.parse(v) } catch { } return { v, bad: !r.result || !!r.result.isError } }
  let t = await tool('make_folder', { path: 'Bots' }); ok(!t.bad && existsSync(F + '/Bots'), 'agent: make a folder', t); t = await tool('upload_file', { name: 'a.gcode', text: gcode(3), folder: 'Bots' }); ok(t.v?.path === 'Bots/a.gcode', 'agent: save into it', t)
  t = await tool('move_in_folder', { from: 'Bots/a.gcode', to: 'Bots/b & c.gcode' }); ok(!t.bad, 'agent: rename', t); t = await tool('list_folder', { search: 'b & c' }); ok(t.v?.items?.length === 1, 'agent: search', t)
  t = await tool('open_from_folder', { path: 'Bots/b & c.gcode' }); ok(t.v?.id > 0 && t.v.meta.g === 3, 'agent: get its file id', t); t = await tool('delete_from_folder', { path: 'Bots' }); ok(!t.bad && !existsSync(F + '/Bots'), 'agent: delete', t); t = await tool('list_folder', { path: '../private' }); ok(t.bad, 'agent: stays inside too', t)
  const put = await new Promise(y => { const q = request(U + '/mcp/files/big.stl?folder=step', { method: 'PUT', headers: { authorization: 'Bearer ' + key } }, r => { let s = ''; r.on('data', d => s += d); r.on('end', () => y([r.statusCode, s])) }); q.end(cube()) }); ok(put[0] === 200 && existsSync(F + '/step/big.stl'), 'agent: send a file from disk', put)
  r = await api('GET', '/api/audit'); ok(/deleted Bots from the folder/.test(JSON.stringify(r.j)), 'changes are in the activity log')
  rmSync(F, { recursive: true }); r = await ls(); ok(r.s === 400 && /3D folder cannot be reached/.test(r.j.error), 'a folder that is away says so', r.j); r = await api('GET', '/api/files'); ok(r.s === 200, 'and the rest keeps working')
  ok(!readdirSync(dir + '/d/tmp').length, 'no leftovers', readdirSync(dir + '/d/tmp'))
} catch (x) { bad++; console.log('CRASH', x) }
finally { kids.forEach(k => k.kill('SIGKILL')); await nap(200); rmSync(dir, { recursive: true, force: true }); console.log(`\n${n - bad}/${n} passed`); if (bad) console.log(log.split('\n').slice(-15).join('\n')); process.exit(bad ? 1 : 0) }
