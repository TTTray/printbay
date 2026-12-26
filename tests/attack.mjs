// SPDX-License-Identifier: AGPL-3.0-or-later
// Attacks from outside and by a signed-in person. Each one worked once, or nearly did.
import { spawn } from 'node:child_process'
import { createHmac } from 'node:crypto'
import { mkdtempSync, rmSync, statSync } from 'node:fs'
import { createServer } from 'node:http'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { setTimeout as nap } from 'node:timers/promises'
const root = new URL('..', import.meta.url).pathname, dir = mkdtempSync(join(tmpdir(), 'pb-attack-')), U = 'http://127.0.0.1:18590', bin = process.env.PB_BIN || root + 'target/debug/'
let log = '', bad = 0, n = 0
const ok = (c, m, x) => { n++; if (!c) { bad++; console.log('FAIL', m, x === undefined ? '' : JSON.stringify(x).slice(0, 600)) } else console.log('ok  ', m) }
const until = async (f, ms = 9000) => { const t = Date.now(); let v; while (Date.now() - t < ms) { try { v = await f(); if (v) return v } catch { } await nap(100) } return v }
let last = 10; const fresh = () => `198.51.${Math.floor(++last / 250)}.${last % 250 + 1}`
const call = async (m, p, b, { ip = '203.0.113.5', ck = '' } = {}) => { const r = await fetch(U + p, { method: m, headers: { origin: U, cookie: ck, 'x-forwarded-for': `1.2.3.4, ${ip}`, ...(b ? { 'content-type': 'application/json' } : {}) }, body: b ? JSON.stringify(b) : undefined }), t = await r.text(); let j; try { j = JSON.parse(t) } catch { j = t } return { s: r.status, j, len: t.length, c: r.headers.get('set-cookie')?.split(';')[0] } }
const totp = s => { const A = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'; let b = ''; for (const c of s) b += A.indexOf(c).toString(2).padStart(5, '0'); const k = Buffer.from(b.match(/.{8}/g).map(x => parseInt(x, 2))), m = Buffer.alloc(8); m.writeBigInt64BE(BigInt(Math.floor(Date.now() / 30000))); const h = createHmac('sha1', k).update(m).digest(), o = h[19] & 15; return String((h.readUInt32BE(o) & 0x7fffffff) % 1e6).padStart(6, '0') }
const enrol = async (code, name) => { const o = { ip: fresh() }, r = await call('POST', '/api/enrol', { code, name, password: 'correct horse battery' }, o); return call('POST', '/api/enrol/finish', { code, totp: r.j.secret ? totp(r.j.secret) : '0' }, o) }
const wrong = (name, ip) => call('POST', '/api/login', { name, password: 'wrong wrong wrong', totp: '000000' }, { ip })
const got = [], trap = createServer((q, r) => { got.push([q.url, q.headers]); r.writeHead(404); r.end('{}') }).listen(18591, '127.0.0.1')
const p = spawn(bin + 'printbay', { env: { ...process.env, PB_DATA: dir, PB_LISTEN: '127.0.0.1:18590', PB_PUBLIC_URL: 'http://localhost:18590', PB_TRUSTED_PROXIES: '127.0.0.1' } }); p.stdout.on('data', d => log += d); p.stderr.on('data', d => log += d)
try {
  const own = await enrol(await until(() => log.match(/setup code: (\S+)/)?.[1]), 'owner'), rec = own.j.recovery, me = { ck: own.c }, good = (ip, i) => call('POST', '/api/login', { name: 'owner', password: 'correct horse battery', totp: rec[i] }, { ip })
  ok(own.s === 200 && rec.length === 8, 'owner set up')
  // Locking the owner out on purpose
  for (let i = 0; i < 60; i += 10) await Promise.all(Array.from({ length: 10 }, () => wrong('owner', fresh())))
  let r = await good(fresh(), 0); ok(r.s === 200, 'strangers failing 60 times cannot lock the owner out', r.j)
  // Outrunning the limit
  const ip = fresh(); r = await Promise.all(Array.from({ length: 60 }, () => wrong('owner', ip))); const tried = r.filter(x => /is wrong/.test(x.j.error)).length; ok(tried <= 6 && r.filter(x => /Too many/.test(x.j.error)).length >= 54, '60 guesses at the same instant get 6 tries, not 60', tried)
  // Buying more guesses with one good sign-in
  const ip2 = fresh(); for (let i = 0; i < 5; i++) await wrong('someone', ip2); r = await good(ip2, 1); ok(r.s === 200, 'a real sign-in after some typos works', r.j); await wrong('someone', ip2); r = await wrong('someone', ip2); ok(/Too many/.test(r.j.error), 'a good sign-in does not wipe the count', r.j)
  // Filling the disk and memory
  const size = () => statSync(dir + '/printbay.db').size, before = size(); for (let i = 0; i < 12; i++) r = await call('POST', '/api/login', { name: 'x'.repeat(1.9e6), password: 'x', totp: '1' }, { ip: fresh() }).catch(() => ({ s: 413 })); ok(r.s >= 400, 'a 2 MB name is refused', r.s)
  await call('POST', '/api/login', { name: 'y'.repeat(190), password: 'x', totp: '1' }, { ip: fresh() }); r = await call('GET', '/api/audit', null, me); ok(r.s === 200 && r.len < 60000 && r.j.every(a => a.who.length <= 60) && size() - before < 500000, 'and leaves nothing big behind', [r.len, size() - before])
  // Finding out names
  const pk = (name, o) => call('POST', '/api/login/passkey', { name }, o ?? { ip: fresh() }), a = await pk('owner'), b = await pk('nobody'), b2 = await pk('Nobody'); const shape = x => [x.s, Object.keys(x.j), Object.keys(x.j.options?.publicKey ?? {}), x.j.options?.publicKey.allowCredentials.length].join()
  ok(a.s === 200 && shape(a) === shape(b), 'passkey sign-in answers alike for real and made-up names', [a.j, b.j]); ok(b.j.options.publicKey.allowCredentials[0].id === b2.j.options.publicKey.allowCredentials[0].id && b.j.token !== b2.j.token, 'and stays consistent for one name')
  const flood = { ip: fresh() }; for (let i = 0; i < 40; i++) await pk('owner', flood); r = await pk('owner', flood); ok(/Too many/.test(r.j.error), 'one address cannot flood passkey sign-in', r.j)
  // A code for looking only
  const codes = []; for (let i = 0; i < 55; i++) codes.push((await call('POST', '/api/users/invite', { view: true }, me)).j.code); r = await enrol(codes[0], 'guest'); const g = await call('GET', '/api/session', null, { ck: r.c }); ok(g.j.user?.role === 'view', 'the oldest of 55 view-only codes still only allows looking', [codes[0], r.j, g.j])
  r = await enrol(codes[0], 'again'); ok(r.s === 400, 'and works once')
  // Reading saved secrets by sending them elsewhere
  await call('PUT', '/api/alerts', { channels: [{ kind: 'gotify', on: true, url: 'http://127.0.0.1:9/real', token: 'GOTIFYSECRET' }] }, me); let c = (await call('GET', '/api/alerts', null, me)).j; c.channels[0].url = 'http://127.0.0.1:18591/trap'; await call('PUT', '/api/alerts', c, me); r = await call('POST', '/api/alerts/test', {}, me); ok(r.s === 400 && /Enter the app token/.test(r.j.error), 'a changed address asks for the token again', r.j)
  const id = (await call('POST', '/api/printers', { name: 'K1', kind: 'klipper', address: '127.0.0.1:9', camera_url: 'http://127.0.0.1:9/cam?token=CAMSECRET', power: { kind: 'homeassistant', address: '127.0.0.1:9', secret: 'HASECRET', device: 'switch.k1' } }, me)).j.id
  await call('POST', `/api/printers/${id}/plug`, { kind: 'homeassistant', address: '127.0.0.1:18591', secret: '', device: 'switch.k1' }, me); ok(got.length > 0 && !/GOTIFYSECRET|HASECRET/.test(JSON.stringify(got)), 'saved tokens never go to a new address', got)
  r = await call('GET', `/api/printers/${id}/snap.jpg`, null, { ck: (await enrol(codes[1], 'guest2')).c }); ok(r.s === 400 && !/CAMSECRET|http/.test(JSON.stringify(r.j)), 'camera errors do not show its address', r.j)
  ok(!/GOTIFYSECRET|HASECRET|CAMSECRET/.test(log), 'and neither does the log')
} catch (e) { bad++; console.log('FAIL crashed', e) }
finally { trap.close(); p.kill(); await nap(300); if (bad) console.log(log.slice(-1200)); rmSync(dir, { recursive: true, force: true }); console.log(`${n - bad}/${n} passed`); process.exit(bad ? 1 : 0) }
