// SPDX-License-Identifier: AGPL-3.0-or-later
// Heater watchdog and failure detection, against the simulators and a stand-in helper that calls every picture a failure.
import { spawn } from 'node:child_process'
import { createHmac } from 'node:crypto'
import { mkdtempSync, rmSync } from 'node:fs'
import { createServer } from 'node:http'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { setTimeout as nap } from 'node:timers/promises'
const root = new URL('..', import.meta.url).pathname, dir = mkdtempSync(join(tmpdir(), 'pb-s-')), U = 'http://127.0.0.1:18390', bin = process.env.PB_BIN || root + 'target/debug/'
const kids = []; let log = '', bad = 0, n = 0, cookie = ''
const run = (c, env) => { const p = spawn(bin + c, { env: { ...process.env, ...env } }); p.stdout.on('data', d => log += d); p.stderr.on('data', d => log += d); kids.push(p) }
const ok = (c, m, x) => { n++; if (!c) { bad++; console.log('FAIL', m, x === undefined ? '' : JSON.stringify(x).slice(0, 500)) } else console.log('ok  ', m) }
const until = async (f, ms = 15000) => { const t = Date.now(); let v; while (Date.now() - t < ms) { try { v = await f(); if (v) return v } catch { } await nap(150) } return v }
const api = async (m, p, b) => { const r = await fetch(U + p, { method: m, headers: { cookie, origin: U, ...(b && !(b instanceof FormData) ? { 'content-type': 'application/json' } : {}) }, body: b ? b instanceof FormData ? b : JSON.stringify(b) : undefined }); const c = r.headers.get('set-cookie'); if (c?.startsWith('pb=')) cookie = c.split(';')[0]; return { s: r.status, j: await r.json().catch(() => null) } }
const totp = s => { const A = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'; let b = ''; for (const c of s) b += A.indexOf(c).toString(2).padStart(5, '0'); const k = Buffer.from(b.match(/.{8}/g).map(x => parseInt(x, 2))), m = Buffer.alloc(8); m.writeBigInt64BE(BigInt(Math.floor(Date.now() / 30000))); const h = createHmac('sha1', k).update(m).digest(), o = h[19] & 15; return String((h.readUInt32BE(o) & 0x7fffffff) % 1e6).padStart(6, '0') }
let seen = 0, jpeg = true
const helper = createServer((q, r) => { const b = []; q.on('data', d => b.push(d)); q.on('end', () => { r.setHeader('content-type', 'application/json'); if (q.url === '/detect') { seen++; jpeg &&= Buffer.concat(b).readUInt16BE(0) === 0xffd8; r.end('{"risk":1}') } else r.end('{}') }) }).listen(18395, '127.0.0.1')
try {
  run('printbay-sim', { SIM_PRINT_SECS: '90', SIM_DEV_MODE: '1' })
  run('printbay', { PB_DATA: dir, PB_LISTEN: '127.0.0.1:18390', PB_WORKER_URL: 'http://127.0.0.1:18395', PB_WORKER_KEY: 'k'.repeat(16), PB_TELEGRAM_API: 'http://127.0.0.1:18443', PB_BAMBU_MQTT_PORT: '18883', PB_BAMBU_FTP_PORT: '10990' })
  const code = await until(() => log.match(/setup code: (\S+)/)?.[1]); let r = await api('POST', '/api/enrol', { code, name: 'tester', password: 'correct horse battery' }); await api('POST', '/api/enrol/finish', { code, totp: totp(r.j.secret) })
  await api('PUT', '/api/alerts', { channels: [{ kind: 'telegram', on: true, token: '123:abc', to: '42' }], failed: true, idle_heat: true })
  const k1 = (await api('POST', '/api/printers', { name: 'K1', kind: 'klipper', address: '127.0.0.1:17125', detect_pause: true, detect_sensitivity: 1 })).j.id
  const p2 = (await api('POST', '/api/printers', { name: 'P2S', kind: 'bambu', address: '127.0.0.1', secret: '12345678', idle_heat_minutes: 1, idle_heat_off: true })).j.id
  const S = {}, mergeIn = (d, x) => { for (const k in x) if (x[k] && typeof x[k] === 'object' && !Array.isArray(x[k]) && d[k] && typeof d[k] === 'object') mergeIn(d[k], x[k]); else d[k] = x[k] }
  const w = new WebSocket(U.replace('http', 'ws') + '/ws', { headers: { cookie, origin: U } }); w.onmessage = e => { const m = JSON.parse(e.data); if (m.t === 'all') m.printers.forEach(p => S[p.id] = p.s); if (m.t === 'p') mergeIn(S[m.id], m.s) }
  const told = async t => JSON.stringify(await (await fetch('http://127.0.0.1:18443/seen')).json()).includes(t)
  const heat = async () => {
    ok(await until(() => S[p2]?.caps.control), 'P2S ready'); r = await api('POST', `/api/printers/${p2}/cmd`, { do: 'temp', heater: 'bed', target: 60 }); ok(r.s === 200 && await until(() => S[p2].heaters.find(h => h.id === 'bed').target === 60), 'bed heating with no print', r.j)
    const t = Date.now(); await nap(40000); ok(S[p2].heaters.find(h => h.id === 'bed').target === 60, 'left alone before the time is up')
    ok(await until(() => S[p2].heaters.every(h => !h.target), 35000), `forgotten heater turned off after ${Math.round((Date.now() - t) / 1000)} s`); ok(await until(() => told('Heaters turned off')), 'told on Telegram')
  }
  const fail = async () => {
    await until(() => S[k1]?.caps.start); const f = new FormData(); f.append('file', new Blob(['G28\n' + 'G1 X1\n'.repeat(3000)]), 'bad.gcode'); const id = (await api('POST', '/api/files', f)).j.id; r = await api('POST', `/api/printers/${k1}/print`, { file_id: id }); ok(r.s === 200, 'print started', r.j)
    ok(await until(() => S[k1].risk > 0, 20000), 'risk shows while printing', S[k1].risk); ok(await until(() => S[k1].status === 'paused', 60000), `print paused after ${seen} bad pictures`, S[k1].risk); ok(seen >= 3 && jpeg, 'one bad picture is not enough', seen); ok(await until(() => told('may be failing') && told('Print paused')), 'told on Telegram')
  }
  await Promise.all([heat(), fail()]); w.close()
} catch (e) { bad++; console.log('FAIL crashed', e) }
finally { for (const k of kids) k.kill(); helper.close(); await nap(400); if (bad) console.log(log.slice(-1500)); rmSync(dir, { recursive: true, force: true }); console.log(`${n - bad}/${n} passed`); process.exit(bad ? 1 : 0) }
