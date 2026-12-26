// SPDX-License-Identifier: AGPL-3.0-or-later
// End-to-end check against the simulators. Starts everything itself; touches no real printer.
import { spawn } from 'node:child_process'
import { createHmac } from 'node:crypto'
import { mkdtempSync, rmSync, writeFileSync, readFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { setTimeout as nap } from 'node:timers/promises'

const root = new URL('..', import.meta.url).pathname, dir = mkdtempSync(join(tmpdir(), 'pb-e2e-')), U = 'http://127.0.0.1:18090'
const bin = process.env.PB_BIN || root + 'target/debug/'
const kids = []; let log = '', bad = 0, n = 0
const run = (cmd, env) => { const p = spawn(cmd, { env: { ...process.env, ...env } }); p.stdout.on('data', d => log += d); p.stderr.on('data', d => log += d); kids.push(p); return p }
const ok = (c, m, x) => { n++; if (!c) { bad++; console.log('FAIL', m, x === undefined ? '' : JSON.stringify(x).slice(0, 400)) } else console.log('ok  ', m) }
const until = async (f, ms = 15000) => { const t = Date.now(); let v; while (Date.now() - t < ms) { try { v = await f(); if (v) return v } catch { } await nap(100) } return v }
let cookie = ''
const api = async (m, p, b, h = {}) => {
  const r = await fetch(U + p, { method: m, headers: { cookie, origin: U, ...(b && !(b instanceof FormData) ? { 'content-type': 'application/json' } : {}), ...h }, body: b ? b instanceof FormData ? b : JSON.stringify(b) : undefined })
  const c = r.headers.get('set-cookie'); if (c?.startsWith('pb=')) cookie = c.split(';')[0]
  const t = await r.text(); let j; try { j = JSON.parse(t) } catch { j = t } return { s: r.status, j, h: r.headers }
}
const totp = (s, off = 0) => {
  const A = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'; let bits = ''; for (const c of s) bits += A.indexOf(c).toString(2).padStart(5, '0')
  const k = Buffer.from(bits.match(/.{8}/g).map(b => parseInt(b, 2))), m = Buffer.alloc(8); m.writeBigInt64BE(BigInt(Math.floor(Date.now() / 30000) + off))
  const h = createHmac('sha1', k).update(m).digest(), o = h[19] & 15; return String((h.readUInt32BE(o) & 0x7fffffff) % 1e6).padStart(6, '0')
}
const ctl = async (port, b = {}) => (await fetch(`http://127.0.0.1:${port}/ctl`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(b) })).json()
const env = { PB_DATA: dir, PB_LISTEN: '127.0.0.1:18090', PB_TELEGRAM_API: 'http://127.0.0.1:18443', PB_BAMBU_MQTT_PORT: '18883', PB_BAMBU_FTP_PORT: '10990', PB_TRUSTED_PROXIES: '127.0.0.9', ...(process.env.PB_WORKER_URL ? {} : {}) }

try {
  run(bin + 'printbay-sim', { SIM_PRINT_SECS: '12' })
  let core = run(bin + 'printbay', env)
  const code = await until(() => log.match(/setup code: (\S+)/)?.[1])
  ok(code, 'setup code printed on first start')
  // ---- login ----
  let r = await api('GET', '/api/files'); ok(r.s === 401, 'locked without a session', r.s)
  r = await api('POST', '/api/enrol', { code: 'AAAAA-AAAAA', name: 'x', password: 'longenough1' }); ok(r.s === 400, 'wrong setup code refused')
  r = await api('POST', '/api/enrol', { code, name: 'tester', password: 'short' }); ok(r.s === 400, 'short password refused')
  r = await api('POST', '/api/enrol', { code: code.toLowerCase(), name: 'tester', password: 'correct horse battery' }); ok(r.j.secret && r.j.qr.includes('<svg'), 'enrol gives a QR code', r.j)
  const sec = r.j.secret
  r = await api('POST', '/api/enrol/finish', { code, totp: totp(sec) }); ok(r.s === 200 && r.j.recovery?.length === 8, 'account created with recovery codes', r.j)
  const rec = r.j.recovery
  r = await api('POST', '/api/enrol', { code, name: 'evil', password: 'correct horse battery' }); ok(r.s === 400, 'setup code works only once')
  const good = cookie; cookie = ''
  r = await api('POST', '/api/login', { name: 'tester', password: 'correct horse battery', totp: totp(sec) }); ok(r.s === 400, 'a used code cannot be replayed')
  r = await api('POST', '/api/login', { name: 'tester', password: 'correct horse battery', totp: rec[0] }); ok(r.s === 200, 'recovery code signs in', r.j)
  cookie = ''; r = await api('POST', '/api/login', { name: 'tester', password: 'correct horse battery', totp: rec[0] }); ok(r.s === 400, 'recovery code works only once')
  cookie = good
  r = await api('POST', '/api/logout', {}, { origin: 'https://evil.example' }); ok(r.s === 403, 'other sites cannot send commands', r.s)
  r = await fetch(U + '/api/logout', { method: 'POST', headers: { cookie } }); ok(r.status === 403, 'missing origin refused')
  r = await api('GET', '/api/session', null, { 'x-forwarded-for': '9.9.9.9' }); ok(r.j.user?.name === 'tester', 'session works', r.j)

  // ---- printers ----
  const add = async b => (await api('POST', '/api/printers', b)).j
  const k1 = (await add({ name: 'K1', kind: 'klipper', address: '127.0.0.1:17125' })).id
  const p2 = (await add({ name: 'P2S', kind: 'bambu', address: '127.0.0.1', secret: '12345678' })).id
  const op = (await add({ name: 'Octo', kind: 'octoprint', address: '127.0.0.1:15000', secret: 'k' })).id
  ok(k1 && p2 && op, 'three printers added')
  const live = {}; const msgs = []
  const mergeIn = (d, s) => { for (const k in s) { if (s[k] === null) d[k] = null; else if (typeof s[k] === 'object' && !Array.isArray(s[k]) && d[k] && typeof d[k] === 'object') mergeIn(d[k], s[k]); else d[k] = s[k] } }
  const open = () => { const w = new WebSocket(U.replace('http', 'ws') + '/ws', { headers: { cookie, origin: U } }); w.onmessage = e => { const m = JSON.parse(e.data); msgs.push(m); if (m.t === 'all') for (const p of m.printers) live[p.id] = p.s; if (m.t === 'p') mergeIn(live[m.id], m.s) }; return w }
  const w = open()
  ok(await until(() => ['idle', 'complete'].includes(live[k1]?.status) && live[p2]?.status === 'idle' && live[op]?.status === 'idle'), 'all three come online', { k: live[k1]?.status, km: live[k1]?.message, p: live[p2]?.status, pm: live[p2]?.message, o: live[op]?.status })
  r = await fetch(U + '/ws', { headers: { cookie, origin: 'https://evil.example', upgrade: 'websocket', connection: 'Upgrade', 'sec-websocket-key': 'x3JJHMbDL1EzLkh9GBhXDw==', 'sec-websocket-version': '13' } }).catch(e => ({ status: 'err' })); ok(r.status !== 101, 'live socket refuses other sites', r.status)
  const cmd = async (id, c) => api('POST', `/api/printers/${id}/cmd`, c)

  // The three printers are independent, so test them side by side.
  let fid
  const g = '; HEADER\n; model printing time: 10m; total estimated time: 12m 30s\n; total layer number: 100\n; filament used [g] = 24.8\n; filament_type = PET-CF\n; filament_colour = #26A69A\nG28\n' + 'G1 X1\n'.repeat(5000)
  const up = async (name, body) => { const f = new FormData(); f.append('file', new Blob([body]), name); return api('POST', '/api/files', f) }
  r = await up('../bracket.gcode', g); fid = r.j.id; ok(r.j.name === 'bracket.gcode' && r.j.meta.est_s === 750 && r.j.meta.filaments[0].kind === 'PET-CF', 'upload reads time and filament', r.j)
  await api('PUT', '/api/alerts', { channels: [{ kind: 'telegram', on: true, token: '123:abc', to: '42' }] })
  const klipper = async () => { let r
  // ---- Klipper ----
  ok(live[k1].heaters.map(h => h.name).join() === 'Nozzle,Bed' && live[k1].fans.length === 4 && live[k1].lights.length === 1, 'K1 heaters, fans and light found', live[k1].fans)
  ok(live[k1].macros.map(m => m.name).join() === 'BEEP,PID_HOTEND' && live[k1].macros[1].params[0].default === '230', 'macros listed with parameters, helpers hidden', live[k1].macros)
  r = await cmd(k1, { do: 'jog', axis: 'x', mm: 10 }); ok(r.s === 400 && /Home/.test(r.j.error), 'jog before homing refused', r.j)
  await cmd(k1, { do: 'home' }); ok(await until(() => live[k1].homed === 'xyz'), 'home')
  r = await cmd(k1, { do: 'jog', axis: 'x', mm: 10 }); ok(await until(() => live[k1].pos[0] === 120), 'jog moves 10 mm', live[k1].pos)
  await cmd(k1, { do: 'temp', heater: 'extruder', target: 215 }); ok(await until(() => live[k1].heaters[0].target === 215), 'nozzle temperature')
  r = await cmd(k1, { do: 'temp', heater: 'extruder', target: 900 }); ok(r.s === 400, 'temperature over the limit refused')
  await cmd(k1, { do: 'fan', id: 'output_pin fan0', speed: 0.5 }); ok(await until(() => live[k1].fans[0].speed === 0.5), 'fan at 50%', live[k1].fans)
  await cmd(k1, { do: 'light', id: 'output_pin LED', value: 0 }); ok(await until(() => live[k1].lights[0].value === 0), 'light off')
  r = await cmd(k1, { do: 'gcode', script: 'NONSENSE' }); ok(r.s === 400 && /Unknown command/.test(r.j.error), 'printer errors reach the page', r.j)
  r = await cmd(k1, { do: 'macro', name: 'PID_HOTEND', params: { TEMP: '240\nM112' } }); ok(r.s === 400, 'line breaks in macro values refused')
  r = await cmd(k1, { do: 'macro', name: 'PID_HOTEND', params: { TEMP: '240' } }); ok(r.s === 200 && (await ctl(17125)).log.at(-1) === 'PID_HOTEND TEMP=240', 'macro runs with its value')
  await cmd(k1, { do: 'estop' }); ok(await until(() => live[k1].status === 'error'), 'emergency stop', live[k1].status)
  await cmd(k1, { do: 'firmware_restart' }); ok(await until(() => live[k1].status === 'idle'), 'firmware restart recovers', live[k1])
  await ctl(17125, { deaf: true }); await nap(500); r = await cmd(k1, { do: 'heaters_off' }); ok(r.s === 400 && /not answering/.test(r.j.error), 'a dead connection is not taken for a yes', r.j)
  r = await cmd(k1, { do: 'estop' }); ok(r.s === 200 && (await ctl(17125, { deaf: false })).log !== undefined && await until(() => live[k1].status === 'error'), 'emergency stop finds another way', [r.j, live[k1].status])
  await cmd(k1, { do: 'firmware_restart' }); ok(await until(() => live[k1].status === 'idle'), 'and recovers again', live[k1])

  // ---- files, print, history, timelapse ----
  r = await up('evil.exe', 'x'); ok(r.s === 400, 'other file types refused')
  r = await api('POST', `/api/printers/${p2}/print`, { file_id: fid }); ok(r.s === 400, 'plain G-code refused on the Bambu', r.j)
  r = await api('POST', '/api/alerts/test', {}); ok(r.s === 200, 'Telegram test message', r.j)
  await ctl(17125, { refuse: true }); r = await api('POST', `/api/printers/${k1}/print`, { file_id: fid }); ok(r.s === 400 && /did not start/.test(r.j.error), 'a print that did not start is said', r.j); await ctl(17125, { refuse: false })
  r = await Promise.all([1, 2].map(() => api('POST', `/api/printers/${k1}/print`, { file_id: fid }))); ok(r.filter(x => x.s === 200).length === 1, 'two at once: only one print starts', r.map(x => x.j))
  ok(await until(() => live[k1].status === 'printing' && live[k1].job.file === 'bracket.gcode'), 'shows as printing')
  r = await cmd(k1, { do: 'jog', axis: 'x', mm: 10 }); ok(r.s === 400, 'jog refused while printing')
  await cmd(k1, { do: 'pause' }); ok(await until(() => live[k1].status === 'paused'), 'pause')
  await cmd(k1, { do: 'resume' }); ok(await until(() => live[k1].status === 'printing'), 'resume')
  await cmd(k1, { do: 'exclude_object', name: 'clip' }); ok(await until(() => live[k1].excluded.includes('clip')), 'skip one object')
  ok(await until(() => live[k1].job.layer > 20 && live[k1].job.remaining > 0), 'layer and time left', live[k1].job)

  // ---- camera: many viewers, one connection ----
  const cams = await Promise.all([1, 2, 3, 4].map(() => new Promise(res => { const c = new WebSocket(U.replace('http', 'ws') + '/ws/cam/' + k1, { headers: { cookie, origin: U } }); c.binaryType = 'arraybuffer'; let k = 0; c.onmessage = e => { if (typeof e.data !== 'string') { k++; c.send('n'); if (k === 15) res([c, e.data]) } }; c.onerror = () => res(null) })))
  ok(cams.every(c => c && new Uint8Array(c[1])[0] === 0xff), 'four viewers get pictures')
  ok((await ctl(17125)).cams === 1, 'only one connection to the camera', (await ctl(17125)).cams)
  cams.forEach(c => c[0].close())
  ok(await until(() => live[k1].status === 'complete', 40000), 'print finishes', live[k1].status)
  ok(live[k1].bed_clear === false, 'bed counts as in use after a print')
  r = await until(async () => { const x = await api('GET', '/api/history'); return x.j.rows.some(h => h.status === 'complete') && x }); ok(r?.j.total.ok >= 1 && r.j.rows.find(h => h.printer === k1).g > 20, 'history has the print', r?.j)
  r = await until(async () => { const x = await api('GET', '/api/timelapses'); return x.j.length && x }); ok(r?.j?.[0]?.frames >= 5, 'timelapse saved', r?.j)
  if (r?.j?.[0]) { const v = await fetch(U + '/api/timelapses/' + r.j[0].id, { headers: { cookie, range: 'bytes=4-7' } }); ok(v.status === 206 && await v.text() === 'ftyp', 'timelapse plays with seeking')
    const tag = v.headers.get('etag'), again = await fetch(U + '/api/timelapses/' + r.j[0].id, { headers: { cookie, 'if-none-match': tag } }); ok(tag && again.status === 304 && /no-cache/.test(v.headers.get('cache-control')), 'browsers ask before using their own copy', [tag, again.status]) }
  r = await until(async () => { const s = await (await fetch('http://127.0.0.1:18443/seen')).json(); return s.find(m => /finished bracket/.test(m.caption || '')) && s }); ok(r?.find(m => m.photo > 1000 && /finished/.test(m.caption)), 'Telegram alert with a picture', r)
  ok(await until(async () => (await ctl(17125)).cams === 0, 20000), 'camera connection closes when nobody watches')

  // ---- queue ----
  r = await api('POST', '/api/queue', { printer: k1, file_id: fid, copies: 2 }); await nap(1500)
  ok(live[k1].status === 'complete', 'queued job waits for the bed to be cleared')
  await ctl(17125, { len: 4 })
  await api('POST', `/api/printers/${k1}/bed`, { clear: true }); ok(await until(() => live[k1].status === 'printing'), 'clearing the bed starts it')
  r = await api('GET', '/api/queue'); ok(r.j[0]?.copies === 1, 'one copy left', r.j)
  ok(await until(() => live[k1].status === 'complete'), 'copy one done'); await nap(1000); ok(live[k1].status === 'complete' && !live[k1].bed_clear, 'second copy waits again')
  const later = Math.floor(Date.now() / 1000) + 4
  await api('PATCH', '/api/queue/' + r.j[0].id, { not_before: later }); await api('POST', `/api/printers/${k1}/bed`, { clear: true }); await nap(1500); ok(live[k1].status === 'complete', 'scheduled job waits for its time')
  ok(await until(() => live[k1].status === 'printing', 22000) && Date.now() / 1000 >= later, 'scheduled job starts by itself')

  }
  const bambu = async () => { let r
  // ---- Bambu, Developer Mode off and no helper: view only ----
  ok(/turn on Developer Mode/.test(live[p2].route) && !live[p2].caps.control, 'P2S is view only without Developer Mode or account', live[p2].route)
  r = await cmd(p2, { do: 'pause' }); ok(r.s === 400 && /Developer Mode/.test(r.j.error), 'and says how to fix it', r.j)
  await fetch('http://127.0.0.1:18884/dev/1', { method: 'POST' })
  ok(await until(() => live[p2].route === 'Direct, Developer Mode' && live[p2].caps.control), 'turning Developer Mode on unlocks control', live[p2].route)
  await cmd(p2, { do: 'temp', heater: 'nozzle', target: 230 }); ok(await until(() => live[p2].heaters[0].target === 230), 'P2S nozzle temperature')
  await cmd(p2, { do: 'light', id: 'chamber_light', value: 0 }); ok(await until(() => live[p2].lights[0].value === 0), 'P2S light')
  await cmd(p2, { do: 'speed_level', level: 3 }); ok(await until(() => live[p2].speed_level === 3), 'P2S speed level')
  const { execFileSync } = await import('node:child_process')
  execFileSync('python3', ['-I', '-c', `import zipfile,sys
z=zipfile.ZipFile(sys.argv[1],'w',zipfile.ZIP_DEFLATED)
z.writestr('Metadata/plate_1.gcode','; total layer number: 55\\n'+'G1 X1\\n'*200000)
z.writestr('Metadata/slice_info.config','<config><plate><metadata key="index" value="1"/><metadata key="prediction" value="3600"/><metadata key="weight" value="31.5"/><filament id="1" type="PLA" color="#F7F7F7" used_m="10" used_g="31.5" /></plate></config>')
z.close()`, dir + '/clip.gcode.3mf'])
  r = await up('clip.gcode.3mf', readFileSync(dir + '/clip.gcode.3mf')); ok(r.j.meta?.kind === 'print' && r.j.meta.est_s === 3600 && r.j.meta.layers === 55, '3MF details read', r.j)
  r = await api('POST', `/api/printers/${p2}/print`, { file_id: r.j.id, opts: { use_ams: true, ams_map: [1] } }); ok(r.s === 200, 'P2S file sent over FTPS and started', r.j)
  ok(await until(() => live[p2].status === 'printing'), 'P2S prints', live[p2].status)
  ok(live[p2].ams[0].trays[1].active, 'AMS shows the slot in use')
  await cmd(p2, { do: 'cancel' }); ok(await until(() => live[p2].status === 'cancelled'), 'P2S cancel', live[p2].status)
  r = await until(async () => { const x = await api('GET', '/api/history?printer=' + p2); return x.j.rows[0]?.status === 'cancelled' && x }); ok(r, 'P2S history kept by the dashboard')

  }
  const octo = async () => { let r
  // ---- OctoPrint ----
  await cmd(op, { do: 'temp', heater: 'bed', target: 55 }); ok(await until(() => live[op].heaters[1].target === 55), 'OctoPrint bed temperature')
  // ---- OrcaSlicer upload ----
  const key = (await api('GET', '/api/account')).j.api_key
  r = await fetch(`${U}/orca/${op}/api/version`, { headers: { 'x-api-key': key } }); ok((await r.json()).text.startsWith('OctoPrint'), 'OrcaSlicer connection test')
  r = await fetch(`${U}/orca/${op}/api/version`, { headers: { 'x-api-key': 'no' } }); ok(r.status === 403, 'wrong upload key refused')
  const f = new FormData(); f.append('print', 'true'); f.append('path', ''); f.append('file', new Blob([g]), 'from orca.gcode')
  r = await fetch(`${U}/orca/${op}/api/files/local`, { method: 'POST', headers: { 'x-api-key': key }, body: f }); ok(r.status === 201, 'OrcaSlicer upload and print', r.status); ok(await until(() => live[op].status === 'printing'), 'OctoPrint printer prints')

  }
  await Promise.all([klipper(), bambu(), octo()])

  // ---- secrets stay on the server ----
  r = await api('GET', `/api/printers/${p2}/config`); ok(r.j.secret === '' && r.j.has_secret && r.j.serial === 'SIMP2S000000001' && r.j.cert.length === 64, 'access code hidden, serial and certificate learned', r.j)
  r = await api('GET', '/api/alerts'); ok(r.j.channels[0].token === '' && r.j.channels[0].has_token, 'bot token hidden')
  ok(!log.includes('12345678') && !log.includes('123:abc') && !log.includes('battery'), 'no secrets in the log')

  // ---- the bed mark ----
  r = await api('GET', `/api/printers/${op}/config`); const t1 = await api('POST', '/api/printers/test', r.j); ok(t1.s === 200, 'connection test uses the saved key', t1.j)
  await until(() => live[k1].status === 'complete'); await api('POST', `/api/printers/${k1}/bed`, { clear: true }); await until(() => live[k1].bed_clear); await nap(500); r = await api('GET', `/api/printers/${k1}/config`)
  await api('PUT', `/api/printers/${k1}/config`, r.j); await nap(300); ok(await until(() => live[k1].status === 'complete' && live[k1].bed_clear), 'a cleared bed stays cleared after a settings change', live[k1].bed_clear)
  await cmd(k1, { do: 'start', file: 'bracket.gcode' }); ok(await until(() => live[k1].status === 'printing'), 'print started from the printer'); await until(() => live[k1].status === 'complete')
  // ---- restart ----
  w.close(); core.kill('SIGTERM'); ok(await until(() => core.exitCode !== null || core.signalCode), 'stops cleanly'); core = run(bin + 'printbay', env)
  ok(await until(async () => (await api('GET', '/api/session')).j.user), 'still signed in after a restart'); for (const k in live) delete live[k]; const w2 = open(); ok(await until(() => [k1, p2, op].every(i => live[i] && live[i].status !== 'offline')), 'printers reconnect after a restart')
  ok(live[k1].status === 'complete' && live[k1].bed_clear === false, 'a restart does not bring an old bed mark back', [live[k1].status, live[k1].bed_clear])
  // ---- lockout, last because it locks this address ----
  const c2 = cookie; cookie = ''; for (let i = 0; i < 6; i++) await api('POST', '/api/login', { name: 'tester', password: 'wrong', totp: '000000' })
  r = await api('POST', '/api/login', { name: 'tester', password: 'correct horse battery', totp: totp(sec, 1) }); ok(/Too many/.test(r.j.error), 'locked out after repeated failures', r.j)
  cookie = c2; r = await api('GET', '/api/audit'); ok(r.j.some(a => a.action === 'login failed') && r.j.some(a => /"do":"temp"/.test(a.action)), 'activity log'); w2.close()
} catch (e) { bad++; console.log('CRASH', e) }
finally {
  kids.forEach(k => k.kill('SIGKILL')); rmSync(dir, { recursive: true, force: true })
  console.log(`\n${n - bad}/${n} passed`); if (bad) console.log(log.split('\n').slice(-40).join('\n')); process.exit(bad ? 1 : 0)
}
