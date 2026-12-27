// SPDX-License-Identifier: AGPL-3.0-or-later
// Records what the real server answers for the pretend printers of printbay-sim, for the demo page. Nothing in it comes from a real printer.
// cargo build, then: PW_ORCA=... PW_PROFILES=... node web/demo/record.mjs   (best inside: unshare -cn --keep-caps sh -c 'ip link set lo up; ...')
import { spawn, execFileSync } from 'node:child_process'
import { createHmac } from 'node:crypto'
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { setTimeout as nap } from 'node:timers/promises'
const root = new URL('../..', import.meta.url).pathname, dir = mkdtempSync(join(tmpdir(), 'pb-demo-')), U = 'http://127.0.0.1:18890', KEY = 'k'.repeat(16), kids = []; let log = '', cookie = ''
const run = (c, env) => { const p = spawn(root + 'target/debug/' + c, { env: { ...process.env, ...env } }); p.stdout.on('data', d => log += d); p.stderr.on('data', d => log += d); kids.push(p) }
const until = async (f, ms = 15000) => { const t = Date.now(); let v; while (Date.now() - t < ms) { try { v = await f(); if (v) return v } catch { } await nap(100) } throw new Error('gave up waiting: ' + f) }
const api = async (m, p, b) => { const form = b instanceof FormData, r = await fetch(U + '/api/' + p, { method: m, headers: { cookie, origin: U, ...(b && !form ? { 'content-type': 'application/json' } : {}) }, body: b ? form ? b : JSON.stringify(b) : undefined }), t = await r.text(); if (!r.ok) throw new Error(`${m} ${p}: ${r.status} ${t}`); cookie = r.headers.get('set-cookie')?.split(';')[0] ?? cookie; return t ? JSON.parse(t) : null }
const totp = s => { const A = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'; let b = ''; for (const c of s) b += A.indexOf(c).toString(2).padStart(5, '0'); const k = Buffer.from(b.match(/.{8}/g).map(x => parseInt(x, 2))), m = Buffer.alloc(8); m.writeBigInt64BE(BigInt(Math.floor(Date.now() / 30000))); const h = createHmac('sha1', k).update(m).digest(), o = h[19] & 15; return String((h.readUInt32BE(o) & 0x7fffffff) % 1e6).padStart(6, '0') }
const g = (min, g, kind, color, printer, layers) => `; HEADER\n; model printing time: ${min}m; total estimated time: ${min}m\n; total layer number: ${layers}\n; layer_height = 0.2\n; nozzle_diameter = 0.4\n; filament used [g] = ${g}\n; filament used [mm] = ${Math.round(g * 335)}\n; filament_type = ${kind}\n; filament_colour = ${color}\n; printer_model = ${printer}\nG28\n`
try {
  const F = dir + '/models'; for (const d of ['Lamp/Drafts', 'Planter', 'Workshop', 'Finished']) mkdirSync(`${F}/${d}`, { recursive: true })
  for (const f of ['Lamp/Shade.stl', 'Lamp/Shade v2.stl', 'Lamp/Base.step', 'Lamp/Drafts/Shade sketch.stl', 'Planter/Planter.stl', 'Planter/Saucer.stl', 'Workshop/Cable clip.stl', 'Workshop/Drawer divider.step', 'Workshop/Drill holder.stl', 'Notes.txt']) writeFileSync(`${F}/${f}`, 'x'.repeat(2000 + f.length * 90000))
  writeFileSync(F + '/Lamp/Shade PLA Basic.gcode', g(214, 86, 'PLA', '#F5F5F5', 'Creality K1', 420)); writeFileSync(F + '/Workshop/Cable clip PETG.gcode', g(38, 9.4, 'PETG', '#26A69A', 'Creality K1', 60))
  run('printbay-sim', { SIM_PRINT_SECS: '9000', SIM_DEV_MODE: '1' }); run('printbay-worker', { PW_KEY: KEY, PW_DATA: dir + '/w', PW_LISTEN: '127.0.0.1:18895' })
  run('printbay', { PB_DATA: dir + '/d', PB_LISTEN: '127.0.0.1:18890', PB_BAMBU_MQTT_PORT: '18883', PB_BAMBU_FTP_PORT: '10990', PB_FOLDER: F, PB_FOLDER_NAME: '3D models', PB_WORKER_URL: 'http://127.0.0.1:18895', PB_WORKER_KEY: KEY })
  const code = (await until(() => log.match(/setup code: (\S+)/)))[1], e = await api('POST', 'enrol', { code, name: 'demo', password: 'correct horse battery' }); await api('POST', 'enrol/finish', { code, totp: totp(e.secret) })
  const add = async p => (await api('POST', 'printers', p)).id, k1 = await add({ name: 'K1', model: 'Creality K1', kind: 'klipper', address: '127.0.0.1:17125', watts: 120 }), p2 = await add({ name: 'P2S', model: 'P2S', kind: 'bambu', address: '127.0.0.1', secret: '12345678', watts: 110 })
  const S = {}, mix = (d, x) => { for (const k in x) if (x[k] && typeof x[k] === 'object' && !Array.isArray(x[k]) && d[k] && typeof d[k] === 'object') mix(d[k], x[k]); else d[k] = x[k] }
  let list; const ws = new WebSocket(U.replace('http', 'ws') + '/ws', { headers: { cookie, origin: U } }); ws.onmessage = e => { const m = JSON.parse(e.data); if (m.t === 'all') { list = m.printers; list.forEach(p => S[p.id] = p.s) } if (m.t === 'p' && S[m.id]) mix(S[m.id], m.s) }
  await until(() => S[k1]?.status === 'idle' && S[p2]?.status && S[p2].status !== 'offline')
  const up = async (n, b) => { const f = new FormData(); f.append('file', new Blob([b]), n); return api('POST', 'files', f) }
  const vase = await up('Spiral vase.gcode', g(168, 62, 'PLA', '#1E88E5', 'Creality K1', 500)); await up('Headphone hook.gcode', g(72, 24.8, 'PETG', '#26A69A', 'Creality K1', 180)); await up('Phone stand.stl', 'solid x\nendsolid x')
  for (const s of [['PLA Basic', 'PLA', '#1E88E5', 21.99, 1000, 412, k1, ''], ['PETG HF', 'PETG', '#26A69A', 24.99, 1000, 930, p2, '0:0'], ['PLA Matte', 'PLA', '#F5F5F5', 22.99, 1000, 155, p2, '0:1'], ['ASA', 'ASA', '#111111', 29.99, 1000, 300, '', '']]) await api('POST', 'spools', { name: s[0], material: s[1], color: s[2], price: s[3], weight_g: s[4], used_g: s[5], printer: s[6], slot: s[7] }).catch(x => console.log('spool', x.message))
  for (const c of [[k1, 'Clean the nozzle', 50], [k1, 'Grease the lead screws', 300], [p2, 'Wipe the camera', 100]]) await api('POST', 'care', { printer: c[0], name: c[1], every_h: c[2] }).catch(x => console.log('care', x.message))
  // Past prints, made up.
  execFileSync('python3', ['-I', '-c', `import sqlite3,sys,time,random
c=sqlite3.connect(sys.argv[1],timeout=5);random.seed(7);now=int(time.time())
F=[('Spiral vase',168,62,'PLA'),('Headphone hook',72,25,'PETG'),('Cable clip',38,9,'PETG'),('Planter',310,140,'PLA'),('Drawer divider',95,41,'PLA'),('Lamp shade',214,86,'PLA'),('Drill holder',130,58,'ASA'),('Phone stand',64,22,'PLA')]
W=['Came loose','Spaghetti','Clog or jam','Stopped on purpose']
for i in range(64):
    n,m,g,k=random.choice(F);p=sys.argv[2+(i%2)];t=now-int((64-i)*2.1*86400*(0.8+0.3*random.random()))-20000;bad=random.random()<(.32 if k=='ASA' else .11);s=m*60*(random.uniform(.05,.8) if bad else 1)
    st=random.choice(['error','cancelled']) if bad else 'complete'
    c.execute('INSERT INTO history(printer,ext,file,status,started,ended,print_s,filament_mm,weight_g,material,reason,layer,layers,progress,settled) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,1)',(p,'demo%d'%i,n+('.gcode' if i%2==0 else '.gcode.3mf'),st,t,t+int(s),s,g*335*s/(m*60),g*s/(m*60),k,random.choice(W) if bad and i<60 else '',int(m*2.2*s/(m*60)),int(m*2.2),s/(m*60)))
c.commit()`, dir + '/d/printbay.db', k1, p2])
  await api('POST', `printers/${k1}/print`, { file_id: vase.id }); await until(() => S[k1].status === 'printing' && S[k1].heaters[0].temp > 60)
  await api('POST', 'queue', { printer: k1, file_id: 2, copies: 2 }); await api('POST', 'folder/open', { path: 'Lamp/Shade PLA Basic.gcode' }); await nap(5000)
  const out = { k1, p2, printers: list, get: {} }, keep = async p => out.get[p] = await api('GET', p).catch(x => (console.log(x.message), null))
  for (const p of ['account', 'agents', 'alerts', 'audit', 'bambu/devices', 'bambu/status', 'care', 'costs', 'files', 'health', 'helper', 'history?printer=', 'insights?printer=', 'push', 'queue', 'session', 'slice', 'slice/profiles', 'spools', 'timelapses', 'todo', 'users']) await keep(p)
  for (const i of [k1, p2]) for (const x of ['config', 'temps', 'console', 'files', 'backups']) await keep(`printers/${i}/${x}`)
  for (const i of [k1, p2]) for (const x of ['history', 'insights']) await keep(`${x}?printer=${i}`)
  const M = ['Creality K1 (0.4 nozzle)', 'Bambu Lab P2S 0.4 nozzle'], pr = out.get['slice/profiles']; pr.machines = pr.machines.filter(m => M.includes(m.name))
  for (const m of M) { const r = await api('GET', 'slice/profiles?machine=' + encodeURIComponent(m)); r.filaments = r.filaments.filter(f => /generic|basic|petg hf/i.test(f.name)).slice(0, 24); out.get['slice/profiles?machine=' + m] = r }
  out.folder = (await Promise.all(['', 'Lamp', 'Lamp/Drafts', 'Planter', 'Workshop', 'Finished'].map(p => api('GET', 'folder?path=' + encodeURIComponent(p))))).flatMap(r => r.items)
  out.at = Math.floor(Date.now() / 1000)
  let s = JSON.stringify(out); s = s.replaceAll(dir, '/demo').replaceAll('127.0.0.1', 'printer.example').replace(/"api_key":"[^"]*"/g, '"api_key":"demo-key"').replace(/"cert":"[^"]+"/g, '"cert":""')
  writeFileSync(root + 'web/demo/data.json', s); console.log('recorded', (s.length / 1024).toFixed(0), 'KB'); for (const [k, v] of Object.entries(out.get)) if (JSON.stringify(v).length > 15000) console.log(k, JSON.stringify(v).length)
} catch (e) { console.log('FAILED', e, log.slice(-1500)); process.exitCode = 1 }
finally { kids.forEach(k => k.kill('SIGKILL')); await nap(200); rmSync(dir, { recursive: true, force: true }); process.exit() }
