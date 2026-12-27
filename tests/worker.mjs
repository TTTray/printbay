// SPDX-License-Identifier: AGPL-3.0-or-later
// End-to-end check of the helper: Bambu account route (with a fake plugin), slicing, detection.
// Needs: PW_ORCA, PW_PROFILES, PW_MODEL, PW_BAMBU_HOST, PW_BAMBU_LIB. Ports 18190/18195, so it can run beside e2e.mjs.
import { execFileSync, spawn } from 'node:child_process'
import { createHmac } from 'node:crypto'
import { mkdtempSync, rmSync, readFileSync, readdirSync, writeFileSync } from 'node:fs'
import { homedir, tmpdir } from 'node:os'
import { join } from 'node:path'
import { setTimeout as nap } from 'node:timers/promises'
const root = new URL('..', import.meta.url).pathname, U = 'http://127.0.0.1:18190'
const dir = mkdtempSync(join(process.env.TMP_BASE || tmpdir(), 'pb-w-')), bin = process.env.PB_BIN || root + 'target/debug/'
const kids = []; let log = '', bad = 0, n = 0, cookie = ''
const run = (c, env) => { const p = spawn(bin + c, { env: { ...process.env, ...env } }); p.stdout.on('data', d => log += d); p.stderr.on('data', d => log += d); kids.push(p); return p }
const ok = (c, m, x) => { n++; if (!c) { bad++; console.log('FAIL', m, x === undefined ? '' : JSON.stringify(x).slice(0, 500)) } else console.log('ok  ', m) }
const until = async (f, ms = 15000) => { const t = Date.now(); let v; while (Date.now() - t < ms) { try { v = await f(); if (v) return v } catch { } await nap(100) } return v }
const api = async (m, p, b) => {
  const r = await fetch(U + p, { method: m, headers: { cookie, origin: U, ...(b && !(b instanceof FormData || b instanceof Uint8Array) ? { 'content-type': 'application/json' } : {}) }, body: b ? b instanceof FormData || b instanceof Uint8Array ? b : JSON.stringify(b) : undefined })
  const c = r.headers.get('set-cookie'); if (c?.startsWith('pb=')) cookie = c.split(';')[0]
  const t = await r.text(); let j; try { j = JSON.parse(t) } catch { j = t } return { s: r.status, j }
}
const totp = s => {
  const A = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'; let bits = ''; for (const c of s) bits += A.indexOf(c).toString(2).padStart(5, '0')
  const k = Buffer.from(bits.match(/.{8}/g).map(b => parseInt(b, 2))), m = Buffer.alloc(8); m.writeBigInt64BE(BigInt(Math.floor(Date.now() / 30000)))
  const h = createHmac('sha1', k).update(m).digest(), o = h[19] & 15; return String((h.readUInt32BE(o) & 0x7fffffff) % 1e6).padStart(6, '0')
}
const cube = () => {
  const v = []; for (const x of [0, 20]) for (const y of [0, 20]) for (const z of [0, 20]) v.push([x, y, z])
  const q = [[0, 1, 3, 2], [4, 6, 7, 5], [0, 4, 5, 1], [2, 3, 7, 6], [0, 2, 6, 4], [1, 5, 7, 3]], t = q.flatMap(([a, b, c, d]) => [[a, b, c], [a, c, d]])
  const o = Buffer.alloc(84 + 50 * t.length); o.writeUInt32LE(t.length, 80)
  t.forEach((f, i) => f.forEach((k, j) => v[k].forEach((c, l) => o.writeFloatLE(c, 84 + 50 * i + 12 + 12 * j + 4 * l)))); return o
}
const KEY = 'test-worker-key-123'
try {
  run('printbay-worker', { PW_KEY: KEY, PW_DATA: dir + '/w', PW_LISTEN: '127.0.0.1:18195', PW_BAMBU_CERTS: '/tmp', FAKE_H264: root + 'tests/cam.h264', FAKE_LOG: dir + '/cam.log' })
  run('printbay', { PB_DATA: dir + '/c', PB_LISTEN: '127.0.0.1:18190', PB_WORKER_URL: 'http://127.0.0.1:18195', PB_WORKER_KEY: KEY })
  const code = await until(() => log.match(/setup code: (\S+)/)?.[1])
  let r = await api('POST', '/api/enrol', { code, name: 'tester', password: 'correct horse battery' })
  r = await api('POST', '/api/enrol/finish', { code, totp: totp(r.j.secret) }); ok(r.s === 200, 'signed in', r.j)
  r = await api('GET', '/api/helper'); ok(r.j.on && r.j.detect && r.j.slicer && r.j.bambu.installed && !r.j.bambu.account, 'helper reports what it can do', r.j)

  const account = async () => { let r
    r = await api('GET', '/api/bambu/devices'); ok(r.s === 400 && /Sign in/.test(r.j.error), 'no account: asks to sign in', r.j)
    r = await api('POST', '/api/bambu/signin', { url: 'https://evil.example/?ticket=good' }); ok(r.s === 400, 'wrong address refused', r.j)
    r = await api('POST', '/api/bambu/signin', { url: 'http://localhost:13618/?ticket=stale' }); ok(r.s === 400 && /try again/.test(r.j.error), 'expired ticket explained', r.j)
    r = await api('POST', '/api/bambu/signin', { url: 'http://localhost:13618/?ticket=good' }); ok(r.j.account === 'Fake User', 'Bambu sign-in', r.j)
    r = await api('GET', '/api/bambu/devices'); ok(r.j[0]?.serial === 'FAKEP2S00000001' && !JSON.stringify(r.j).includes('SECRET99'), 'account printers listed without access codes', r.j)
    const id = (await api('POST', '/api/printers', { name: 'P2S', kind: 'bambu', address: '', serial: 'FAKEP2S00000001', route: 'cloud' })).j.id
    let s = {}
    const mergeIn = (d, x) => { for (const k in x) if (x[k] && typeof x[k] === 'object' && !Array.isArray(x[k]) && d[k] && typeof d[k] === 'object') mergeIn(d[k], x[k]); else d[k] = x[k] }
    const w = new WebSocket(U.replace('http', 'ws') + '/ws', { headers: { cookie, origin: U } }); w.onmessage = e => { const m = JSON.parse(e.data); if (m.t === 'all') s = m.printers.find(p => p.id === id)?.s ?? s; if (m.t === 'p' && m.id === id) mergeIn(s, m.s) }
    ok(await until(() => s.status === 'idle', 25000), 'P2S with no address comes online through the account', s)
    const pic = async () => { const r = await fetch(U + `/api/printers/${id}/snap.jpg`, { headers: { cookie } }); return [r.status, Buffer.from(await r.arrayBuffer())] }
    let [ps, pb] = await pic(); ok(ps === 200 && pb[0] === 0xff && pb.length > 1500 && s.camera, 'picture through the account, with no access code', [ps, pb.toString().slice(0, 200)])
    r = await api('POST', '/api/printers', { name: 'Again', kind: 'bambu', address: '', serial: 'FAKEP2S00000001', route: 'cloud' }); ok(r.s === 400 && /already here, as P2S/.test(r.j.error), 'the same printer cannot be added twice', r.j)
    r = await api('GET', '/api/bambu/devices'); ok(r.j[0]?.added === true, 'the account list shows it as added, with no Add button', r.j)
    const two = (await api('POST', '/api/printers', { name: 'Two', kind: 'klipper', address: '127.0.0.1:9001' })).j.id, three = (await api('POST', '/api/printers', { name: 'Three', kind: 'klipper', address: 'printer.local' })).j.id
    r = await api('POST', '/api/printers', { name: 'x', kind: 'klipper', address: 'http://Printer.local:7125/' }); ok(r.s === 400 && /as Three/.test(r.j.error), 'nor the same address written another way', r.j); r = await api('POST', '/api/printers', { name: 'x', kind: 'klipper', address: 'http://printer.local' }); ok(r.s === 400, 'nor through its web page', r.j); r = await api('PUT', `/api/printers/${two}/config`, { name: 'Two', kind: 'klipper', address: 'printer.local:7125' }); ok(r.s === 400 && /as Three/.test(r.j.error), 'nor by editing another one', r.j)
    r = await api('PUT', `/api/printers/${two}/config`, { name: 'Two B', kind: 'klipper', address: '127.0.0.1:9001' }); ok(r.s === 200, 'a normal edit still saves', r.j); for (const i of [two, three]) r = await api('DELETE', `/api/printers/${i}/config`); ok(r.s === 200, 'and they can be removed', r.j)
    const direct = new Promise(done => { const g = { n: 0 }; fetch('http://127.0.0.1:18195/bambu/cam/FAKEP2S00000001', { headers: { 'x-worker-key': KEY } }).then(async x => { g.s = x.status; let b = Buffer.alloc(0); for await (const c of x.body) { b = Buffer.concat([b, c]); while (b.length >= 13 && b.length >= 13 + b.readUInt32BE(0)) { if (g.n < 2) (g.flags ??= []).push(b[4]); g.n++; b = b.subarray(13 + b.readUInt32BE(0)) } if (g.n > 40) break } done(g) }) })
    const live = await new Promise(done => { const c = new WebSocket(U.replace('http', 'ws') + '/ws/cam/' + id, { headers: { cookie, origin: U } }), g = { n: 0 }; c.binaryType = 'arraybuffer'; c.onmessage = e => { if (typeof e.data === 'string') g.head = JSON.parse(e.data); else { if (!g.n) g.first = Buffer.from(e.data).toString('latin1', 4, 8); g.n++ } }; setTimeout(() => { c.close(); done(g) }, 2500) })
    ok(live.head?.kind === 'h264' && /^avc1\.[0-9a-f]{6}$/.test(live.head.codec) && live.first === 'ftyp' && live.n > 40, 'live video through the account', live)
    const second = await direct, film = () => readFileSync(dir + '/cam.log', 'utf8').trim().split('\n').join(' ')
    ok(second.s === 200 && second.flags.join() === '2,1' && second.n > 40 && film() === 'open', 'two viewers share one connection, each from a full picture', [second, film()])
    execFileSync('python3', ['-I', '-c', `import zipfile,sys
z=zipfile.ZipFile(sys.argv[1],'w',zipfile.ZIP_DEFLATED)
z.writestr('Metadata/plate_1.gcode','; total layer number: 55\\n'+'G1 X1\\n'*200000)
z.writestr('Metadata/slice_info.config','<config><plate><metadata key="index" value="1"/><metadata key="prediction" value="3600"/><metadata key="weight" value="31.5"/><filament id="1" type="PLA" color="#F7F7F7" used_m="10" used_g="31.5" /></plate></config>')
z.close()`, dir + '/part.gcode.3mf'])
    r = await api('POST', `/api/printers/${id}/cmd`, { do: 'speed', factor: .75 }); ok(r.s === 400 && /once a print is running/.test(r.j.error), 'speed waits for a print', r.j)
    const part = readFileSync(dir + '/part.gcode.3mf'), f = new FormData(); f.append('file', new Blob([part]), 'part.gcode.3mf')
    r = await api('POST', '/api/files', f); const fid = r.j.id
    r = await api('POST', `/api/printers/${id}/print`, { file_id: fid, opts: { plate: 1, use_ams: true, ams_map: [0, 5, -1], level: true, flow_cali: false, timelapse: false } }); ok(r.s === 200, 'print sent through the account', r.j)
    ok(await until(() => s.status === 'printing'), 'print shows as running', s.status)
    r = await api('POST', `/api/printers/${id}/cmd`, { do: 'speed', factor: 9 }); ok(r.s === 400, 'silly speed refused', r.j); r = await api('POST', `/api/printers/${id}/cmd`, { do: 'speed', factor: .75 }); ok(r.s === 200 && await until(() => s.speed === .75 && s.speed_level === 0), '75% speed', [r.j, s.speed, s.speed_level])
    await api('POST', `/api/printers/${id}/cmd`, { do: 'pause' }); await until(() => s.status === 'paused'); await api('POST', `/api/printers/${id}/cmd`, { do: 'resume' }); await until(() => s.status === 'printing'); ok(s.speed === .75, 'and it stays through a pause', s.speed)
    for (const [d, want] of [['pause', 'paused'], ['resume', 'printing'], ['cancel', 'cancelled']]) { r = await api('POST', `/api/printers/${id}/cmd`, { do: d }); ok(r.s === 200 && await until(() => s.status === want), `${d} through the account`, [r.j, s.status]) }
    const bl = dir + '/w/bambu/state/', sent = () => readFileSync(bl + 'calls.log', 'utf8').split('\n').filter(l => l.startsWith('send ')).map(l => JSON.parse(l.slice(8))).filter(x => x.print), move = (axis, mm) => api('POST', `/api/printers/${id}/cmd`, { do: 'jog', axis, mm })
    r = await move('Y', -10); let q = sent().at(-1).print; ok(r.s === 200 && q.command === 'xyz_ctrl' && q.axis === 'Y' && q.dir === -1 && q.mode === 1 && +q.sequence_id > 29999, 'P2S moves with its own command, numbered so it is accepted', [r.j, q])
    r = await move('Z', 1); q = sent().at(-1).print; ok(r.s === 200 && q.axis === 'Z' && q.dir === 1 && q.mode === 0, 'a 1 mm move', [r.j, q]); r = await move('X', 50); q = sent().at(-1).print; ok(r.s === 200 && q.command === 'gcode_line' && q.param.includes('G1 X50 '), 'other distances go as G-code', [r.j, q])
    r = await api('POST', `/api/printers/${id}/cmd`, { do: 'home', axes: '' }); ok(r.s === 200 && sent().at(-1).print.command === 'back_to_center', 'P2S homes', r.j)
    writeFileSync(bl + 'reboot', ''); let k = sent().length; r = await move('X', 10); ok(r.s === 200 && sent().length === k + 2, 'after the printer restarts the first move still works', [r.j, sent().length - k])
    writeFileSync(bl + 'distrust', ''); k = sent().length; r = await move('X', 10); ok(r.s === 400 && /could not verify/.test(r.j.error) && sent().length === k + 2, 'a move the printer refuses is reported, not called OK', [r.j, sent().length - k]); rmSync(bl + 'distrust')
    r = await move('X', 10); ok(r.s === 200, 'and works again afterwards', r.j)
    const calls = readFileSync(dir + '/w/bambu/state/calls.log', 'utf8'), pr = JSON.parse(calls.match(/^print (.*)$/m)?.[1] || '{}')
    ok(pr.dev === 'FAKEP2S00000001' && pr.plate === 1 && pr.bytes === part.length && pr.map === '[0,5,-1]' && JSON.parse(pr.map2)[1].slot_id === 1 && pr.conn === 'cloud' && pr.ams === true && pr.manual === -1 && pr.flow === 0 && pr.bed === 'auto' && pr.tail === '', 'print settings reach the plugin intact', pr)
    ok(/gcode_line/.test(calls) && calls.includes('M220 S75\\nM73.2 R1.33'), 'sent the way Bambu files write it', calls.match(/.*M220.*/)?.[0]); ok(s.speed === 1, 'back to 100% once the print is over', s.speed)
    ok(/track off/.test(calls) && !/track on/.test(calls), 'usage tracking is off')
    const before = film(); for (let i = 0; i < 15; i++) { await pic(); await nap(2000) } ok(film() === before && !/close$/.test(before), 'still pictures alone keep the video open', [before, film()])
    ok(await until(() => /close$/.test(film()), 45000) && film().split(' ').filter(x => x === 'open').length === film().split(' ').filter(x => x === 'close').length, 'video hangs up properly when nobody watches', film())
    r = await api('POST', `/api/printers/${id}/print`, { file_id: fid, opts: { plate: 1 } }); await until(() => s.status === 'printing'); ok((await api('GET', '/api/history')).j.rows.some(h => h.printer === id && h.status === 'printing'), 'a print is running again', r.j)
    const okey = (await api('GET', '/api/account')).j.api_key, send = async (file, name, plate) => { const d = new FormData(); d.append('print', 'true'); d.append('path', ''); if (plate) d.append('plateindex', plate); d.append('file', new Blob([file]), name); const x = await fetch(U + `/orca/${id}/api/files/local`, { method: 'POST', headers: { 'x-api-key': okey }, body: d }); return { s: x.status, t: await x.text() } }
    r = await send(part, 'busy.gcode.3mf', '1'); ok(r.s === 409 && /is saved in Print Bay, but the print did not start\. P2S is not ready/.test(r.t), 'OrcaSlicer to a busy P2S: kept, not started, and it says so', r)
    await api('POST', `/api/printers/${id}/cmd`, { do: 'cancel' }); await until(() => s.status === 'cancelled'); r = await send(part, 'orca part.gcode.3mf', '7'); ok(r.s === 409 && /no plate 7/.test(r.t), 'a plate that is not there is refused', r); r = await send(part, 'orca part.gcode.3mf', '1'); const last = JSON.parse(readFileSync(dir + '/w/bambu/state/calls.log', 'utf8').trim().split('\n').findLast(l => l.startsWith('print ')).slice(6)); ok(r.s === 201 && last.plate === 1 && /orca part/.test(last.name) && await until(() => s.status === 'printing'), 'OrcaSlicer prints on the P2S through the account', [r, last])
    r = await api('DELETE', `/api/printers/${id}/config`); const hs = (await api('GET', '/api/history')).j.rows.filter(h => h.printer === id); ok(r.s === 200 && hs.length > 0 && hs.every(h => h.status !== 'printing'), 'removing a printer keeps its past prints and leaves none open', hs); await nap(1500); ok(!readdirSync(dir + '/c/last').some(f => f.startsWith(id)) && !readdirSync(dir + '/c/tmp').some(f => f.startsWith(id)), 'and leaves no pictures behind', [readdirSync(dir + '/c/last'), readdirSync(dir + '/c/tmp')])
    r = await api('POST', '/api/bambu/signout', {}); r = await api('GET', '/api/bambu/devices'); ok(r.s === 400, 'sign out works', r.j)
    w.close()
  }
  const slicing = async () => { let r
    r = await api('GET', '/api/slice/profiles'); ok(r.j.machines?.some(m => m.name === 'Creality K1 (0.4 nozzle)') && r.j.machines.some(m => m.name === 'Bambu Lab P2S 0.4 nozzle'), 'printer profiles listed', r.j.machines?.length)
    const mine = process.env.MY_PROFILES
    if (mine) { let c = 0; for (const k of ['machine', 'process', 'filament']) for (const f of readdirSync(join(mine, k)).filter(f => f.endsWith('.json'))) { const d = new FormData(); d.append('file', new Blob([readFileSync(join(mine, k, f))]), f); r = await api('POST', '/api/slice/profiles', d); if (r.s !== 200) ok(false, 'profile ' + f, r.j); else c++ } ok(c > 5, `${c} of my own profiles added`) }
    const M = mine ? 'Creality K1 (0.4 nozzle) - High Temp' : 'Creality K1 (0.4 nozzle)', t0 = Date.now()
    r = await api('GET', '/api/slice/profiles?machine=' + encodeURIComponent(M)); ok(r.j.processes?.length > 3 && r.j.filaments?.length > 3, `profiles that fit: ${r.j.processes?.length} qualities, ${r.j.filaments?.length} filaments, ${Date.now() - t0} ms`, r.j)
    const f = new FormData(); f.append('file', new Blob([cube()]), 'my cube.stl'); const fid = (await api('POST', '/api/files', f)).j.id; ok(fid, 'model uploaded')
    const go = async set => { const j = (await api('POST', '/api/slice', { file_id: fid, set })); if (j.s !== 200) return j; return until(async () => (await api('GET', '/api/slice')).j.find(x => x.id === j.j.id && x.state !== 'slicing'), 60000) }
    const text = async id => (await fetch(U + `/api/files/${id}/download`, { headers: { cookie } })).text()
    const k1 = async () => {
      const j = await go({ machine: M, process: mine ? '0.20mm Standard @Creality K1 (0.4 nozzle) - Copy' : '0.20mm Standard @Creality K1 (0.4 nozzle)', filaments: ['Fiberon PET-CF @System'], infill: 20, copies: 2 }); ok(j.state === 'done', 'sliced for the K1', j)
      const file = (await api('GET', '/api/files')).j.find(x => x.id === j.file_id), g = await text(j.file_id)
      ok(file?.meta.est_s > 60 && file.meta.filaments?.[0]?.g > 1, 'time and filament read from the result', file)
      ok(/BED_TEMP=70/.test(g) && /printer_model = Creality K1/.test(g) && /sparse_infill_density = 20%/.test(g), 'bed is hot and settings applied', g.match(/^START_PRINT.*$/m)?.[0])
      ok((g.match(/EXCLUDE_OBJECT_DEFINE/g) || []).length === 2, 'two copies on the plate')
    }
    const p2 = async () => {
      const j = await go({ machine: 'Bambu Lab P2S 0.4 nozzle', process: '0.20mm Standard @BBL P2S', filaments: ['Generic PLA @BBL P2S'] }); ok(j.state === 'done', 'sliced for the P2S', j)
      const file = (await api('GET', '/api/files')).j.find(x => x.id === j.file_id); ok(file?.name.endsWith('.gcode.3mf') && file.meta.est_s > 60, 'P2S result is a 3MF with a time', file)
    }
    const no = async () => { const j = await go({ machine: 'Creality K1 (0.4 nozzle)', process: '0.20mm Standard @Creality K1 (0.4 nozzle)', filaments: ['Fiberon PET-CF @System'], plate: 'Cool Plate' }); ok(j.state === 'failed' && /cold/.test(j.note), 'a plate that would stay cold is refused', j) }
    await Promise.all([k1(), p2(), no()])
  }
  await Promise.all([account(), slicing()])
} catch (e) { bad++; console.log('FAIL crashed', e) }
finally {
  for (const k of kids) k.kill(); await nap(400)
  if (bad) console.log(log.slice(-2500)); rmSync(dir, { recursive: true, force: true })
  console.log(`\n${n - bad}/${n} passed`); process.exit(bad ? 1 : 0)
}
