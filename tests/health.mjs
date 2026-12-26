// SPDX-License-Identifier: AGPL-3.0-or-later
// Health checks: breaks things on purpose and reads what the Telegram bot says. Simulators only, one round per second.
// Its data sits on the normal disk, because the storage check looks at real free space.
import { spawn } from 'node:child_process'
import { createHmac } from 'node:crypto'
import { mkdtempSync, rmSync } from 'node:fs'
import { connect, createServer } from 'node:net'
import { setTimeout as nap } from 'node:timers/promises'
const root = new URL('..', import.meta.url).pathname, dir = mkdtempSync(root + 'target/pb-health-'), U = 'http://127.0.0.1:18490', S = 'http://127.0.0.1:18443', bin = process.env.PB_BIN || root + 'target/debug/'
const kids = []; let log = '', bad = 0, n = 0, cookie = ''
const run = (c, env) => { const p = spawn(bin + c, { env: { ...process.env, ...env } }); p.stdout.on('data', d => log += d); p.stderr.on('data', d => log += d); kids.push(p); return p }
const ok = (c, m, x) => { n++; if (!c) { bad++; console.log('FAIL', m, x === undefined ? '' : JSON.stringify(x).slice(0, 700)) } else console.log('ok  ', m) }
const until = async (f, ms = 12000) => { const t = Date.now(); let v; while (Date.now() - t < ms) { try { v = await f(); if (v) return v } catch { } await nap(100) } return v }
const as = async (ck, m, p, b) => { const r = await fetch(U + p, { method: m, headers: { cookie: ck, origin: U, ...(b && !(b instanceof FormData) ? { 'content-type': 'application/json' } : {}) }, body: b ? b instanceof FormData ? b : JSON.stringify(b) : undefined }); const c = r.headers.get('set-cookie')?.split(';')[0], t = Buffer.from(await r.arrayBuffer()); let j; try { j = JSON.parse(t) } catch { j = t } return { s: r.status, j, c, h: r.headers } }
const api = (m, p, b) => as(cookie, m, p, b)
const totp = s => { const A = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'; let b = ''; for (const c of s) b += A.indexOf(c).toString(2).padStart(5, '0'); const k = Buffer.from(b.match(/.{8}/g).map(x => parseInt(x, 2))), m = Buffer.alloc(8); m.writeBigInt64BE(BigInt(Math.floor(Date.now() / 30000))); const h = createHmac('sha1', k).update(m).digest(), o = h[19] & 15; return String((h.readUInt32BE(o) & 0x7fffffff) % 1e6).padStart(6, '0') }
const enrol = async (code, name) => { const r = await as('', 'POST', '/api/enrol', { code, name, password: 'correct horse battery' }); return (await as('', 'POST', '/api/enrol/finish', { code, totp: totp(r.j.secret) })).c }
const json = async (u, b) => (await fetch(u, b ? { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(b) } : undefined)).json()
const seen = () => json(S + '/seen')
// A clock that says it is just past 9 in the morning.
const h9 = (new Date().getUTCHours() - 9 + 24) % 24, TZ = `XXX${h9 > 12 ? h9 - 24 : h9}`
const env = { PB_DATA: dir, PB_LISTEN: '127.0.0.1:18490', PB_PUBLIC_URL: 'http://localhost:18490', PB_TELEGRAM_API: S, PB_HEALTH_TICK: '1', TZ }
// The printer sits behind this, so its connection can be cut.
let open = true; const socks = new Set(), gate = createServer(a => { if (!open) return a.destroy(); const b = connect(17125, '127.0.0.1'); for (const x of [a, b]) { socks.add(x); x.on('error', () => {}); x.on('close', () => { socks.delete(x); a.destroy(); b.destroy() }) } a.pipe(b); b.pipe(a) }).listen(19125, '127.0.0.1')
const cut = () => { open = false; for (const x of socks) x.destroy() }
try {
  run('printbay-sim', { SIM_PRINT_SECS: '300' }); run('printbay', env)
  const code = await until(() => log.match(/setup code: (\S+)/)?.[1]); cookie = await enrol(code, 'tester')
  let r = await as('', 'GET', '/api/health'); ok(r.s === 401, 'health needs a sign-in')
  await api('PUT', '/api/alerts', { channels: [{ kind: 'telegram', on: true, token: '123:abc', to: '42', commands: true }], login: false })
  const id = (await api('POST', '/api/printers', { name: 'K1', kind: 'klipper', address: '127.0.0.1:19125' })).j.id
  const texts = async (k = 0) => (await seen()).slice(k).filter(x => /^send/.test(x.method)).map(x => x.caption ?? x.text ?? ''), says = (re, ms = 20000, k = 0) => until(async () => (await texts(k)).find(t => re.test(t)), ms)
  let uid = 1; const tell = async text => { const k = (await seen()).length; await fetch(S + '/say', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ update_id: uid++, message: { from: { id: 42, first_name: 'T' }, chat: { id: 42, type: 'private' }, date: Math.floor(Date.now() / 1000), text } }) }); return says(/health|Health|OK |CHECK|K1/, 6000, k) }
  r = await says(/^Good morning\. /); ok(/^Good morning\. /.test(r), 'a report every morning', r)
  ok(await until(async () => (await api('GET', '/api/health')).j.some(c => c.name === 'K1' && c.text === 'connected')), 'the page lists the checks')
  r = await tell('/health'); ok(/^Everything is fine\.\n\nOK K1: connected/.test(r) && /OK Storage: \d+ GB free/.test(r) && /OK Database/.test(r) && /OK Telegram bot: listening/.test(r), 'bot: /health', r)
  await nap(3000); ok((await texts()).filter(t => /Good morning/.test(t)).length === 1, 'the morning report comes once'); ok(!(await texts()).some(t => /Needs attention/.test(t)), 'no false alarm while all is well', await texts())
  const f = new FormData(); f.append('file', new Blob(['; HEADER\n; model printing time: 1h; total estimated time: 1h\nG28\n' + 'G1 X1\n'.repeat(3000)]), 'a.gcode'); const fid = (await api('POST', '/api/files', f)).j.id
  await api('POST', `/api/printers/${id}/bed`, { clear: true }); r = await api('POST', `/api/printers/${id}/print`, { file_id: fid, opts: {} }); ok(r.s === 200, 'print started', r.j); await nap(2500)
  let k = (await seen()).length; cut(); r = await says(/Needs attention/, 20000, k); ok(/K1: offline for .*and it was printing/.test(r), 'bot: says a printer was lost during a print', r)
  await nap(5000); ok((await texts(k)).filter(t => /K1: offline/.test(t)).length === 1, 'and says it once', await texts(k)); r = await tell('/status'); ok(/Health: 1 thing needs attention/.test(r), 'bot: /status mentions it', [r, await texts(), (await api('GET', '/api/health')).j.filter(c => c.level !== 'ok')])
  k = (await seen()).length; open = true; r = await says(/Fine again/, 25000, k); ok(/K1: connected/.test(r), 'bot: says when it is back', r)
  for (let i = 0; i < 4; i++) { cut(); await nap(700); open = true; await until(async () => (await api('GET', '/api/health')).j.some(c => c.id === id + ':link' && c.text === 'connected'), 9000); await nap(500) }
  r = await says(/K1 connection: dropped 5 times/, 9000, k); ok(r, 'bot: says the Wi-Fi is weak', await texts(k))
  k = (await seen()).length; r = (await api('GET', '/api/alerts')).j; await api('PUT', '/api/alerts', { ...r, channels: [...r.channels, { kind: 'webhook', on: true, url: S + '/hook/web' }] }); ok(await until(async () => (await seen()).slice(k).some(x => x.hook === 'web' && /Needs attention/.test(JSON.stringify(x.body)) && /K1 connection/.test(JSON.stringify(x.body)))), 'a service added later hears about trouble that is already there', (await seen()).slice(k))
  k = (await seen()).length; for (let i = 0; i < 14; i++) await as('', 'POST', '/api/login', { name: 'nobody' + i, password: 'wrong wrong wrong', code: '000000' })
  r = await says(/Sign-ins: \d+ failed/, 9000, k); ok(r, 'bot: says someone is guessing passwords', [r, (await api('GET', '/api/audit')).j.slice(0, 3)])
} catch (e) { bad++; console.log('FAIL crashed', e) }
finally { gate.close(); for (const k of kids) k.kill(); await nap(400); if (bad) console.log(log.slice(-1500)); rmSync(dir, { recursive: true, force: true }); console.log(`${n - bad}/${n} passed`); process.exit(bad ? 1 : 0) }
