// SPDX-License-Identifier: AGPL-3.0-or-later
// Spools, costs, checks, failures, power, any-printer queue, view-only accounts, backups, alert services and bots. Simulators only.
import { spawn, execFileSync } from 'node:child_process'
import { createDecipheriv, createECDH, createHmac, randomBytes } from 'node:crypto'
import { mkdtempSync, readdirSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { setTimeout as nap } from 'node:timers/promises'
const root = new URL('..', import.meta.url).pathname, dir = mkdtempSync(join(tmpdir(), 'pb-shop-')), U = 'http://127.0.0.1:18490', S = 'http://127.0.0.1:18443', bin = process.env.PB_BIN || root + 'target/debug/'
const only = process.argv[2] ?? '' // 'shop' or 'bots' runs half of it
const kids = []; let log = '', bad = 0, n = 0, cookie = ''
const run = (c, env) => { const p = spawn(bin + c, { env: { ...process.env, ...env } }); p.stdout.on('data', d => log += d); p.stderr.on('data', d => log += d); kids.push(p); return p }
const ok = (c, m, x) => { n++; if (!c) { bad++; console.log('FAIL', m, x === undefined ? '' : JSON.stringify(x).slice(0, 700)) } else console.log('ok  ', m) }
const until = async (f, ms = 12000) => { const t = Date.now(); let v; while (Date.now() - t < ms) { try { v = await f(); if (v) return v } catch { } await nap(100) } return v }
const as = async (ck, m, p, b) => { const r = await fetch(U + p, { method: m, headers: { cookie: ck, origin: U, ...(b && !(b instanceof FormData) ? { 'content-type': 'application/json' } : {}) }, body: b ? b instanceof FormData ? b : JSON.stringify(b) : undefined }); const c = r.headers.get('set-cookie')?.split(';')[0], t = Buffer.from(await r.arrayBuffer()); let j; try { j = JSON.parse(t) } catch { j = t } return { s: r.status, j, c, h: r.headers } }
const api = (m, p, b) => as(cookie, m, p, b)
const totp = s => { const A = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'; let b = ''; for (const c of s) b += A.indexOf(c).toString(2).padStart(5, '0'); const k = Buffer.from(b.match(/.{8}/g).map(x => parseInt(x, 2))), m = Buffer.alloc(8); m.writeBigInt64BE(BigInt(Math.floor(Date.now() / 30000))); const h = createHmac('sha1', k).update(m).digest(), o = h[19] & 15; return String((h.readUInt32BE(o) & 0x7fffffff) % 1e6).padStart(6, '0') }
const enrol = async (code, name) => { const r = await as('', 'POST', '/api/enrol', { code, name, password: 'correct horse battery' }); return (await as('', 'POST', '/api/enrol/finish', { code, totp: totp(r.j.secret) })).c }
const json = async (u, b) => (await fetch(u, b ? { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(b) } : undefined)).json()
const seen = () => json(S + '/seen'), ctl = (p, b = {}) => json(`http://127.0.0.1:${p}/ctl`, b)
const up = async (name, model, g, extra = '') => { const f = new FormData(); f.append('file', new Blob([`; HEADER\n; model printing time: 1h; total estimated time: 1h\n; total layer number: 100\n; filament used [g] = ${g}\n; filament_type = PLA\n; filament_colour = #26A69A\n; printer_model = ${model}\n${extra}G28\n` + 'G1 X1\n'.repeat(3000)]), name); return (await api('POST', '/api/files', f)).j }
const env = { PB_DATA: dir, PB_LISTEN: '127.0.0.1:18490', PB_PUBLIC_URL: 'http://localhost:18490', PB_PUSH_TEST_HOST: '127.0.0.1', PB_TELEGRAM_API: S, PB_DISCORD_API: S, PB_PUSHOVER_API: S, PB_BAMBU_MQTT_PORT: '18883', PB_BAMBU_FTP_PORT: '10990' }
try {
  // An older database must gain the new columns and keep its rows.
  execFileSync('python3', ['-I', '-c', `import sqlite3,sys
c=sqlite3.connect(sys.argv[1]);c.executescript("""CREATE TABLE users(id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE COLLATE NOCASE, pass TEXT NOT NULL, totp TEXT NOT NULL, totp_step INTEGER NOT NULL DEFAULT 0, uuid TEXT NOT NULL, recovery TEXT NOT NULL DEFAULT '[]', api_key TEXT NOT NULL, created INTEGER NOT NULL);
CREATE TABLE history(id INTEGER PRIMARY KEY, printer TEXT NOT NULL, ext TEXT NOT NULL, file TEXT NOT NULL, status TEXT NOT NULL, started INTEGER NOT NULL, ended INTEGER, print_s REAL NOT NULL DEFAULT 0, filament_mm REAL NOT NULL DEFAULT 0, weight_g REAL NOT NULL DEFAULT 0, UNIQUE(printer, ext));
INSERT INTO history(printer,ext,file,status,started,ended,print_s,weight_g) VALUES('old','1','old.gcode','complete',1700000000,1700003600,3600,50);""");c.commit()`, dir + '/printbay.db'])
  run('printbay-sim', { SIM_PRINT_SECS: '14', SIM_DEV_MODE: '1' }); run('printbay', env)
  const code = await until(() => log.match(/setup code: (\S+)/)?.[1]); cookie = await enrol(code, 'tester')
  let r = await api('GET', '/api/history'); ok(r.j.rows.length === 1 && r.j.rows[0].file === 'old.gcode', 'older database upgraded, rows kept', r.j)
  const add = async b => (await api('POST', '/api/printers', b)).j.id
  const k1 = await add({ name: 'K1', model: 'Creality K1', kind: 'klipper', address: '127.0.0.1:17125', watts: 100 }), p2 = await add({ name: 'P2S', model: 'P2S', kind: 'bambu', address: '127.0.0.1', secret: '12345678' })
  const L = {}, mergeIn = (d, x) => { for (const k in x) if (x[k] && typeof x[k] === 'object' && !Array.isArray(x[k]) && d[k] && typeof d[k] === 'object') mergeIn(d[k], x[k]); else d[k] = x[k] }
  const w = new WebSocket(U.replace('http', 'ws') + '/ws', { headers: { cookie, origin: U } }); w.onmessage = e => { const m = JSON.parse(e.data); if (m.t === 'all') m.printers.forEach(p => L[p.id] = p.s); if (m.t === 'p') mergeIn(L[m.id], m.s) }
  ok(await until(() => L[k1]?.status === 'idle' && L[p2]?.caps.control && L[k1].nozzle === 0.4), 'printers ready, nozzle size read', [L[k1]?.status, L[k1]?.nozzle, L[p2]?.route])
  const cmd = (id, c) => api('POST', `/api/printers/${id}/cmd`, c)

  const good = await up('good.gcode', 'Creality K1', 50, '; nozzle_diameter = 0.4\n'); let h
  if (only !== 'bots') {
  // ---- spools and checks ----
  await api('PUT', '/api/costs', { currency: '$', kwh: 0.2, price_kg: 20 })
  const mk = o => api('POST', '/api/spools', { name: 'x', material: 'pla', color: '#26A69A', price: 30, weight_g: 1000, used_g: 0, ...o })
  const s1 = (await mk({ printer: k1, used_g: 980 })).j.id
  r = await mk({ color: 'red' }); ok(r.s === 400, 'odd colour refused'); r = await mk({ weight_g: 0 }); ok(r.s === 400, 'empty spool weight refused')
  const wrong = await up('wrong.gcode', 'Elegoo Neptune 3 Max', 5, '; nozzle_diameter = 0.6\n')
  const pre = async (p, f, opts) => (await api('POST', `/api/printers/${p}/precheck`, { file_id: f, opts })).j.filter(c => c.bad).map(c => c.text).join(' ')
  r = await pre(k1, good.id); ok(/needs 50 g.*about 20 g left/.test(r), 'warns when the spool is too short', r)
  r = await pre(k1, wrong.id); ok(/sliced for a Elegoo Neptune 3 Max/.test(r), 'warns when sliced for another printer', r)
  const s2 = (await mk({ printer: k1, material: 'petg' })).j.id
  r = await pre(k1, good.id); ok(/file is for PLA, but PETG is loaded/.test(r), 'warns on the wrong material', r)
  r = await api('GET', '/api/spools'); ok(r.j.find(s => s.id === s1).printer === '' && r.j.find(s => s.id === s2).printer === k1, 'loading a spool takes the old one out', r.j)
  await api('POST', '/api/spools', { ...r.j.find(s => s.id === s1), printer: k1, used_g: 0 }); r = await pre(k1, good.id); ok(r === '', 'no warnings when all is well', r)

  // ---- a finished print uses filament and costs money ----
  await ctl(17125, { len: 5 }); await api('POST', `/api/printers/${k1}/print`, { file_id: good.id }); ok(await until(() => L[k1].status === 'complete', 20000), 'print finishes')
  r = await until(async () => { const s = (await api('GET', '/api/spools')).j.find(s => s.id === s1); return s.used_g > 0 && s }); ok(r?.used_g > 20, 'spool goes down', r)
  r = await until(async () => { const h = (await api('GET', '/api/history?printer=' + k1)).j; return h.rows[0]?.cost && h }); ok(Math.abs(r?.rows[0].cost - r?.rows[0].g * 0.03) < 0.02 && r.cost > 0 && r.currency === '$', 'cost uses the price of that spool', r?.rows[0])

  // ---- a failed print is remembered ----
  await ctl(17125, { len: 14 }); await api('POST', `/api/printers/${k1}/print`, { file_id: good.id }); await until(() => L[k1].status === 'printing' && L[k1].job.layer > 25 && L[k1].job.layer < 90, 20000)
  await cmd(k1, { do: 'temp', heater: 'heater_bed', target: 60 }); await nap(1500); await cmd(k1, { do: 'cancel' })
  h = await until(async () => { const x = (await api('GET', '/api/history?printer=' + k1)).j.rows[0]; return x.status === 'cancelled' && x.snap && x }); ok(h?.layer > 25 && h.material === 'PLA' && h.layers === 100 && /Bed \d+\/60°/.test(h.temps) && h.progress > .2, 'failed print keeps layer and temperatures', h)
  r = await api('GET', `/api/history/${h.id}/snap.jpg`); ok(r.j[0] === 0xff && r.j.length > 2000, 'and its last picture')
  r = await api('GET', '/api/todo'); ok(r.j.why.some(x => x.id === h.id), 'the first page asks what went wrong', r.j)
  r = await api('PATCH', '/api/history/' + h.id, { reason: 'nonsense' }); ok(r.s === 400, 'unknown reason refused'); await api('PATCH', '/api/history/' + h.id, { reason: 'Came loose', note: 'corner lifted' })
  r = await api('GET', '/api/insights?printer=' + k1); ok(r.j.reasons[0].name === 'Came loose' && r.j.materials[0].n === 2 && r.j.materials[0].ok === 1, 'patterns counted', r.j)
  await cmd(k1, { do: 'heaters_off' })

  // ---- maintenance ----
  await api('POST', '/api/care', { printer: k1, name: 'Oil the rails', every_h: 100 }); r = await api('GET', '/api/care'); ok(r.j[0].left_h === 100, 'maintenance counts print hours', r.j)
  await api('POST', '/api/care/' + r.j[0].id); r = await api('POST', '/api/care', { printer: k1, name: '', every_h: 5 }); ok(r.s === 400, 'nameless reminder refused')

  // ---- config copies ----
  r = await api('POST', `/api/printers/${k1}/backups`); ok(r.j.new === true, 'printer settings copied', r.j); r = await api('POST', `/api/printers/${k1}/backups`); ok(r.j.new === false, 'nothing new, no second copy', r.j)
  r = await api('GET', `/api/printers/${k1}/backups`); const z = await api('GET', `/api/printers/${k1}/backups/${r.j[0].at}`); ok(r.j.length === 1 && z.j.toString('latin1').includes('macros/start.cfg') && !z.j.toString('latin1').includes('old.tar'), 'copy downloads as a zip', r.j)
  r = await api('POST', `/api/printers/${p2}/backups`); ok(r.s === 400, 'only for Klipper')

  // ---- power ----
  const cfg = async o => { const c = (await api('GET', `/api/printers/${k1}/config`)).j; return api('PUT', `/api/printers/${k1}/config`, { ...c, ...o }) }
  for (const [kind, address, device] of [['tasmota', '127.0.0.1:18443', ''], ['shelly', '127.0.0.1:18443', ''], ['homeassistant', '127.0.0.1:18443', 'switch.k1'], ['moonraker', '', 'psu']]) { r = await api('POST', `/api/printers/${k1}/plug`, { kind, address, device, secret: 't' }); ok(r.j.on === true, `${kind} plug answers`, r.j) }
  await cfg({ power: { kind: 'shelly', address: '127.0.0.1:18443', secret: 'plugpass', device: '' } }); r = await api('GET', `/api/printers/${k1}/config`); ok(r.j.power.secret === '' && r.j.power.has_secret, 'plug password hidden')
  ok(await until(() => L[k1]?.power === true && L[k1].status !== 'offline'), 'plug state shown', L[k1]?.power)
  await cmd(k1, { do: 'temp', heater: 'extruder', target: 200 }); await until(() => L[k1].heaters[0].temp > 120)
  r = await cmd(k1, { do: 'power', on: false }); ok(r.s === 400 && /still \d+°/.test(r.j.error), 'refuses to cut power while the nozzle is hot', r.j)
  await cmd(k1, { do: 'power', on: false, when: 'cool' }); ok(L[k1].power === true && await until(() => L[k1].cooling_off), 'waits for it to cool'); ok(await until(() => L[k1].power === false, 20000) && L[k1].heaters[0].temp <= 50, 'then turns off', L[k1].heaters?.[0])
  await cmd(k1, { do: 'power', on: true }); ok(await until(() => L[k1].power === true), 'turns on')

  // ---- any free printer ----
  await api('POST', '/api/spools', { ...(await api('GET', '/api/spools')).j.find(s => s.id === s1), printer: k1, used_g: 0 })
  r = await api('POST', '/api/queue', { printer: '*', file_id: wrong.id }); ok(r.s === 400 && /None of your printers/.test(r.j.error), 'a file that fits nothing is refused', r.j)
  await ctl(17125, { len: 3 }); r = await api('POST', '/api/queue', { printer: '*', file_id: good.id }); ok(r.s === 200, 'queued for any printer', r.j); await nap(1200); ok(!['printing'].includes(L[k1].status), 'waits while no bed is clear', L[k1].status)
  await api('POST', `/api/printers/${k1}/bed`, { clear: true }); await api('POST', `/api/printers/${p2}/bed`, { clear: true }); ok(await until(() => L[k1].status === 'printing'), 'the matching printer takes it'); ok(L[p2].status === 'idle' && !(await api('GET', '/api/queue')).j.length, 'and only that one')
  await until(() => L[k1].status === 'complete')

  // ---- view-only account ----
  r = await api('POST', '/api/users/invite', { view: true }); const vc = await enrol(r.j.code, 'guest')
  r = await as(vc, 'GET', '/api/session'); ok(r.j.user.role === 'view', 'view-only account made', r.j)
  const no = [['POST', `/api/printers/${k1}/cmd`, { do: 'home' }], ['POST', `/api/printers/${k1}/print`, { file_id: good.id }], ['POST', '/api/queue', { printer: k1, file_id: good.id }], ['PATCH', '/api/history/' + h.id, {}], ['DELETE', '/api/files/' + good.id], ['POST', '/api/users/invite', {}], ['POST', '/api/account/key'], ['GET', '/api/alerts'], ['GET', '/api/users'], ['GET', `/api/printers/${k1}/config`], ['GET', `/api/printers/${k1}/backups`], ['PUT', '/api/alerts', {}], ['POST', '/api/spools', {}]]
  const got = await Promise.all(no.map(async x => [(await as(vc, ...x)).s, x[1]])); ok(got.every(x => x[0] === 403), 'every change is refused by the server', got.filter(x => x[0] !== 403))
  r = await as(vc, 'GET', '/api/account'); ok(r.s === 200 && r.j.api_key === '', 'no upload key for viewers', r.j); r = await as(vc, 'GET', `/api/printers/${k1}/last.jpg`); ok(r.s === 200 && r.j[0] === 0xff, 'the newest picture is kept for them too'); r = await as(vc, 'GET', `/api/printers/${k1}/snap.jpg`); ok(r.s === 200, 'but the camera works')
  const gid = (await api('GET', '/api/users')).j.find(u => u.name === 'guest').id; await api('POST', `/api/users/${gid}/role`, { role: 'full' }); r = await as(vc, 'GET', '/api/users'); ok(r.s === 200, 'access can be raised'); await api('POST', `/api/users/${gid}/role`, { role: 'view' })
  const me = (await api('GET', '/api/users')).j.find(u => u.you).id; r = await api('POST', `/api/users/${me}/role`, { role: 'view' }); ok(r.s === 400, 'nobody can lock themselves out')

  }
  if (only !== 'shop') {
  // ---- every alert service ----
  const ch = [{ kind: 'telegram', token: '123:abc', to: '42', commands: true }, { kind: 'discord', token: 'dtok', to: '77', user: '555', commands: true }, { kind: 'slack', url: S + '/hook/slack' }, { kind: 'ntfy', url: S + '/hook', to: 'topic' }, { kind: 'pushover', token: 'ptok', user: 'puser' }, { kind: 'gotify', url: S + '/hook', token: 'gtok' }, { kind: 'webhook', url: S + '/hook/web' }].map(c => ({ on: true, ...c }))
  r = await api('PUT', '/api/alerts', { channels: [{ kind: 'slack', on: true, url: 'file:///etc/passwd' }] }); ok(r.s === 400, 'odd address refused'); r = await api('PUT', '/api/alerts', { channels: [{ kind: 'discord', on: true, token: 'a', to: '1', commands: true }] }); ok(r.s === 400 && /only you/.test(r.j.error), 'Discord commands need an owner', r.j)
  r = await api('PUT', '/api/alerts', { channels: ch }); ok(r.s === 200, 'seven services saved', r.j)
  r = await api('GET', '/api/alerts'); ok(r.j.channels.every(c => !c.token) && r.j.channels[2].url === '' && r.j.channels[2].has_url, 'their secrets stay hidden', r.j.channels)
  await api('PUT', '/api/alerts', r.j); r = await api('POST', '/api/alerts/test', {}); ok(r.s === 200, 'a test reaches all seven, and saving again keeps secrets', r.j)
  // A phone, with real encryption.
  const ec = createECDH('prime256v1'); ec.generateKeys(); const au = randomBytes(16), b64 = b => b.toString('base64url')
  r = await api('POST', '/api/push', { sub: { endpoint: 'http://192.168.1.1/x', keys: { p256dh: b64(ec.getPublicKey()), auth: b64(au) } } }); ok(r.s === 400, 'only real push services accepted', r.j)
  await api('POST', '/api/push', { sub: { endpoint: S + '/hook/push', keys: { p256dh: b64(ec.getPublicKey()), auth: b64(au) } }, label: 'phone' }); r = await api('POST', '/api/push/test'); ok(r.s === 200, 'phone notification sent', r.j)
  const m = (await seen()).find(x => x.hook === 'push'), raw = Buffer.from(m.body), hm = (k, ...p) => { const x = createHmac('sha256', k); p.forEach(y => x.update(y)); return x.digest() }
  const pk = raw.subarray(21, 86), ikm = hm(hm(au, ec.computeSecret(pk)), 'WebPush: info\0', ec.getPublicKey(), pk, Buffer.from([1])), prk = hm(raw.subarray(0, 16), ikm), dc = createDecipheriv('aes-128-gcm', hm(prk, 'Content-Encoding: aes128gcm\0\x01').subarray(0, 16), hm(prk, 'Content-Encoding: nonce\0\x01').subarray(0, 12)); dc.setAuthTag(raw.subarray(-16))
  const plain = Buffer.concat([dc.update(raw.subarray(86, -16)), dc.final()]); ok(JSON.parse(plain.subarray(0, -1)).text.includes('Print Bay') && /^vapid t=.+, k=.+/.test(m.authorization), 'and only that phone can read it')

  // ---- bots ----
  let uid = 1; const base = (await seen()).length
  const last = async (f, k = base) => until(async () => (await seen()).slice(k).findLast(f), 6000)
  const tell = async (text, o = {}) => { const k = (await seen()).length; await fetch(S + '/say', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ update_id: uid++, message: { from: { id: 42, first_name: 'T' }, chat: { id: 42, type: 'private' }, date: Math.floor(Date.now() / 1000), text, ...o } }) }); return until(async () => (await seen()).slice(k).find(x => /^send/.test(x.method) && x.chat_id === '42'), o.silent ? 1500 : 6000) }
  const press = async data => { const k = (await seen()).length; await fetch(S + '/say', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ update_id: uid++, callback_query: { id: 'q', from: { id: 42, first_name: 'T' }, message: { chat: { id: 42, type: 'private' } }, data } }) }); return until(async () => (await seen()).slice(k).find(x => /^send/.test(x.method)), 6000) }
  ok((await seen()).some(x => x.method === 'setMyCommands' && x.body.commands.length > 10), 'Telegram menu filled in')
  r = await tell('/status'); ok(/K1: (finished|ready)/.test(r?.text) && /P2S:/.test(r.text), 'bot: status', r)
  r = await tell('/photo k1'); ok(r?.photo > 1000, 'bot: photo', r)
  await api('POST', `/api/printers/${k1}/bed`, { clear: false }); r = await tell('/clear K1'); ok(/marked clear/.test(r?.text), 'bot: bed is clear', r)
  await ctl(17125, { len: 14 }); r = await tell(`/print ${good.id}`); const yes = JSON.parse(r?.reply_markup ?? '{}').inline_keyboard?.[0][0]; ok(/Print good.gcode on K1/.test(r?.caption ?? r?.text) && yes, 'bot: print asks first', r); ok(L[k1].status !== 'printing', 'nothing started yet')
  r = await press(yes.callback_data); ok(await until(() => L[k1].status === 'printing'), 'bot: print starts after yes', r)
  r = await tell('/pause'); ok(await until(() => L[k1].status === 'paused'), 'bot: pause picks the only printing printer', r); r = await tell('/resume K1'); ok(await until(() => L[k1].status === 'printing'), 'bot: resume')
  r = await tell('/speed 75%'); ok(/75%/.test(r?.text) && await until(() => L[k1].speed === .75), 'bot: speed', [r, L[k1].speed]); r = await tell('/speed'); ok(/K1 is at 75% speed/.test(r?.text) && /speed K1 100/.test(r.reply_markup), 'bot: asks which speed, with buttons', r); r = await tell('/speed 900'); ok(/30 to 150/.test(r?.text) && L[k1].speed === .75, 'bot: silly speed refused', r); await tell('/speed K1 100')
  r = await tell('/cancel'); const c = JSON.parse(r?.reply_markup ?? '{}').inline_keyboard?.[0][0]; ok(L[k1].status === 'printing' && c, 'bot: cancel asks first', r)
  const old = c.callback_data.replace(/yes-.*/, 'yes-' + (Math.floor(Date.now() / 1000) - 900).toString(16)); r = await press(old); ok(/too old/.test(r?.text) && L[k1].status === 'printing', 'an old button does nothing', r)
  r = await tell('/cancel', { from: { id: 9 }, chat: { id: 9, type: 'private' }, silent: 1 }); ok(!r, 'strangers get no answer', r); r = await tell('/pause', { date: 1000, silent: 1 }); ok(!r && L[k1].status === 'printing', 'late commands are dropped', r)
  r = await tell('/pause', { from: { id: 9 }, chat: { id: 42, type: 'group' } }); ok(/only answer questions/.test(r?.text) && L[k1].status === 'printing', 'groups cannot control', r)
  // Discord ids carry their time.
  const flake = (ms = 0) => String((BigInt(Date.now() - ms - 1420070400000) << 22n) + BigInt(uid++)), dsay = (content, id = '555', at = 0) => fetch(S + '/say', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ id: flake(at), content, author: { id } }) })
  let k = (await seen()).length; await dsay('!cancel K1 yes', '666'); await dsay('hello'); await nap(1200); ok(L[k1].status === 'printing' && !(await seen()).slice(k).some(x => x.hook === 'discord'), 'Discord: other people and chatter ignored')
  await dsay('!cancel K1'); r = await last(x => x.hook === 'discord' && /Cancel this print/.test(x.payload_json), k); ok(/`!cancel K1 yes`/.test(r?.payload_json), 'Discord: cancel asks first', r)
  await dsay('!cancel K1 yes'); ok(await until(() => L[k1].status === 'cancelled'), 'Discord: cancel')
  r = await until(async () => { const s = (await seen()).slice(k); return ['slack', 'topic', 'message', 'web', 'push', 'discord'].every(h => s.some(x => x.hook === h)) && s.some(x => x.method === 'messages.json') && s.some(x => x.chat_id && /cancelled|stopped/i.test(x.caption ?? x.text)) && s }); ok(r, 'the cancelled print is told everywhere', (await seen()).slice(k).map(x => [x.hook ?? x.method, x.caption ?? x.text ?? x.message ?? x.body?.text ?? x.payload_json]))
  r = await tell('/power K1 off'); ok(/cool|off|No smart plug/.test(r?.text), 'bot: power off when cool', r); r = await api('GET', '/api/audit'); ok(r.j.some(a => /Telegram \(T\)/.test(a.who)) && r.j.some(a => a.who === 'Discord'), 'bot commands are in the activity log', r.j.slice(0, 5))
  }
  if (only !== 'bots') ok(readdirSync(dir + '/snaps').length >= 1, 'pictures of failed prints are kept')
  ok(!/123:abc|dtok|ptok|gtok|plugpass/.test(log), 'no secrets in the log'); w.close()
} catch (e) { bad++; console.log('FAIL crashed', e) }
finally { for (const k of kids) k.kill(); await nap(400); if (bad) console.log(log.slice(-1500)); rmSync(dir, { recursive: true, force: true }); console.log(`${n - bad}/${n} passed`); process.exit(bad ? 1 : 0) }
