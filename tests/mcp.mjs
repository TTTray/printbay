// SPDX-License-Identifier: AGPL-3.0-or-later
// AI agents over MCP: both generations of the protocol, every tool, and who is let in.
import { spawn, execFile } from 'node:child_process'
import { createHmac } from 'node:crypto'
import { mkdtempSync, rmSync, readdirSync } from 'node:fs'
import { request } from 'node:http'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { setTimeout as nap } from 'node:timers/promises'
import { promisify } from 'node:util'
const root = new URL('..', import.meta.url).pathname, dir = mkdtempSync(join(tmpdir(), 'pb-mcp-')), U = 'http://127.0.0.1:18690', bin = process.env.PB_BIN || root + 'target/debug/', NEW = '2026-07-28'
let log = '', bad = 0, n = 0, cookie = ''; const kids = []
const run = (c, env) => { const p = spawn(bin + c, { env: { ...process.env, ...env } }); p.stdout.on('data', d => log += d); p.stderr.on('data', d => log += d); kids.push(p) }
const ok = (c, m, x) => { n++; if (!c) { bad++; console.log('FAIL', m, x === undefined ? '' : JSON.stringify(x).slice(0, 700)) } else console.log('ok  ', m) }
const until = async (f, ms = 12000) => { const t = Date.now(); let v; while (Date.now() - t < ms) { try { v = await f(); if (v) return v } catch { } await nap(100) } return v }
const api = async (m, p, b) => { const r = await fetch(U + p, { method: m, headers: { cookie, origin: U, 'content-type': 'application/json' }, body: b ? JSON.stringify(b) : undefined }), c = r.headers.get('set-cookie'); if (c?.startsWith('pb=')) cookie = c.split(';')[0]; const t = await r.text(); let j; try { j = JSON.parse(t) } catch { j = t } return { s: r.status, j } }
const totp = s => { const A = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'; let b = ''; for (const c of s) b += A.indexOf(c).toString(2).padStart(5, '0'); const k = Buffer.from(b.match(/.{8}/g).map(x => parseInt(x, 2))), m = Buffer.alloc(8); m.writeBigInt64BE(BigInt(Math.floor(Date.now() / 30000))); const h = createHmac('sha1', k).update(m).digest(), o = h[19] & 15; return String((h.readUInt32BE(o) & 0x7fffffff) % 1e6).padStart(6, '0') }
// Plain requests, so that Host and the address we come from can be anything.
const raw = (body, { h = {}, m = 'POST', path = '/mcp', from } = {}) => new Promise((yes, no) => { const q = request(U + path, { method: m, localAddress: from, headers: { 'content-type': 'application/json', accept: 'application/json, text/event-stream', ...h } }, r => { let t = ''; r.setEncoding('utf8').on('data', d => t += d).on('end', () => { let j; try { j = JSON.parse(t) } catch { j = t } yes({ s: r.statusCode, j, h: r.headers }) }) }); q.on('error', no); q.end(body === undefined ? undefined : typeof body === 'string' ? body : JSON.stringify(body)) })
let key = '', id = 0; const auth = () => key ? { authorization: 'Bearer ' + key } : {}
const meta = { 'io.modelcontextprotocol/protocolVersion': NEW, 'io.modelcontextprotocol/clientCapabilities': {} }
const modern = (method, params = {}, h = {}) => raw({ jsonrpc: '2.0', id: ++id, method, params: { ...params, _meta: meta } }, { h: { ...auth(), 'mcp-protocol-version': NEW, 'mcp-method': method, ...(params.name ? { 'mcp-name': params.name } : {}), ...h } })
const old = (method, params, h = {}) => raw({ jsonrpc: '2.0', id: ++id, method, params }, { h: { ...auth(), ...h } })
const tool = async (name, args = {}) => { const r = await modern('tools/call', { name, arguments: args }), c = r.j.result?.content ?? []; let v = c[0]?.text; try { v = JSON.parse(v) } catch { } return { v, bad: !!r.j.result?.isError || !r.j.result, c, r } }
try {
  run('printbay-sim', { SIM_PRINT_SECS: '20' }); run('printbay', { PB_DATA: dir, PB_LISTEN: '127.0.0.1:18690', PB_BAMBU_MQTT_PORT: '18883', PB_BAMBU_FTP_PORT: '10990', PB_TRUSTED_PROXIES: '127.0.0.9' })
  const code = await until(() => log.match(/setup code: (\S+)/)?.[1]); let r = await api('POST', '/api/enrol', { code, name: 'owner', password: 'correct horse battery' }); await api('POST', '/api/enrol/finish', { code, totp: totp(r.j.secret) })
  await api('POST', '/api/printers', { name: 'K1', kind: 'klipper', address: '127.0.0.1:17125' })
  // ---- who is let in ----
  r = await old('initialize', {}); ok(r.s === 404, 'off until switched on', r)
  r = await api('GET', '/api/agents'); ok(!r.j.on && !r.j.open && r.j.keys.length === 0, 'both switches start off', r.j)
  for (const home of ['8.8.8.0/24', '192.168.0.0/8', 'home']) { r = await api('PUT', '/api/agents', { on: true, open: true, home }); ok(r.s === 400, `${home} is refused as a home network`, r.j) }
  await api('PUT', '/api/agents', { on: true, open: false, home: '192.168.1.0/24' })
  r = await old('initialize', {}); ok(r.s === 401 && r.h['www-authenticate'] === 'Bearer', 'no key: refused', r); r = await raw(undefined, { m: 'GET', path: '/.well-known/oauth-protected-resource' }); ok(r.s === 404, 'no sign-in service is claimed', r.s)
  const ts = { from: '127.0.0.9', h: { host: 'tower.x.ts.net:8450', 'x-forwarded-for': '100.101.102.103' } }, hi = { jsonrpc: '2.0', id: 1, method: 'ping' }
  ok((await raw(hi, ts)).s === 401, 'Tailscale needs a key too, until told otherwise')
  await api('PUT', '/api/agents', { on: true, open: true, home: '192.168.1.0/24' })
  ok((await raw(hi, ts)).s === 200, 'Tailscale without a key')
  ok((await raw(hi, { ...ts, h: { ...ts.h, origin: 'http://tower.x.ts.net:8450' } })).s === 401, 'a web page on such a device is not enough')
  ok((await raw(hi, { from: '127.0.0.9', h: { host: 'print.example.com', 'x-forwarded-for': '192.168.1.5' } })).s === 401, 'a faked home address through the public proxy is refused')
  ok((await raw(hi, { from: '127.0.0.9', h: { host: 'print.example.com', 'x-forwarded-for': '100.101.102.103' } })).s === 401, 'and a faked Tailscale one')
  ok((await raw(hi, { h: { host: 'tower.x.ts.net', 'x-forwarded-for': '100.101.102.103' } })).s === 401, 'nobody but the proxy may pass on an address')
  ok((await raw(hi, { ...ts, h: { ...ts.h, authorization: 'Bearer nope' } })).s === 401, 'a wrong key is refused even there')
  key = (await api('POST', '/api/agents', { name: 'Helper' })).j.key; ok(/^pb_.{40,}/.test(key), 'a key is made'); r = await api('GET', '/api/agents'); ok(r.j.keys[0].name === 'Helper' && !JSON.stringify(r.j).includes(key), 'and never shown again', r.j)
  ok((await raw(hi, { h: { ...auth(), origin: 'https://evil.example' } })).s === 403, 'another site is refused even with a key')
  ok((await raw(undefined, { m: 'GET', path: '/api/users', h: auth() })).s === 401 && (await raw(undefined, { m: 'GET', path: '/api/account', h: auth() })).s === 401, 'the key opens nothing but /mcp')
  // ---- protocol, before 2026 ----
  r = await old('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 't', version: '1' } }); ok(r.j.result?.protocolVersion === '2025-06-18' && r.j.result.serverInfo.name === 'print-bay' && !r.h['mcp-session-id'], 'older agents: handshake', r.j)
  r = await old('initialize', { protocolVersion: '1999-01-01' }); ok(r.j.result?.protocolVersion === '2025-11-25', 'unknown old version: offered ours', r.j)
  r = await raw({ jsonrpc: '2.0', method: 'notifications/initialized' }, { h: auth() }); ok(r.s === 202 && r.j === '', 'notification accepted', r)
  r = await old('tools/list', {}, { 'mcp-protocol-version': '2025-06-18' }); ok(r.j.result.tools.length > 40 && r.j.result.tools.every(t => t.inputSchema.type === 'object') && !r.j.result.resultType, 'tools listed', r.j)
  r = await old('nope'); ok(r.s === 200 && r.j.error.code === -32601, 'unknown method', r)
  for (const m of ['GET', 'DELETE']) ok((await raw(undefined, { m, h: auth() })).s === 405, `${m} is not used`)
  for (const [b, c] of [['{', -32700], ['[]', -32600], ['5', -32600], ['{"jsonrpc":"2.0","id":{},"method":"ping"}', -32600], ['{"jsonrpc":"2.0","id":1,"method":"ping","params":[1]}', -32600]]) { r = await raw(b, { h: auth() }); ok(r.s === 400 && r.j.error.code === c, `nonsense ${b} refused`, r) }
  // ---- protocol, 2026 ----
  r = await modern('server/discover'); ok(r.j.result?.supportedVersions[0] === NEW && r.j.result.resultType === 'complete' && r.j.result.ttlMs > 0 && r.j.result._meta['io.modelcontextprotocol/serverInfo'], 'newer agents: discover', r.j)
  r = await modern('tools/list'); const names = r.j.result.tools.map(t => t.name); ok(r.j.result.cacheScope === 'private', 'tools listed the new way')
  r = await modern('tools/list', {}, { 'mcp-method': 'ping' }); ok(r.s === 400 && r.j.error.code === -32020, 'header that does not match refused', r)
  r = await modern('tools/call', { name: 'list_files', arguments: {} }, { 'mcp-name': '=?base64?bGlzdF9maWxlcw==?=' }); ok(r.s === 200, 'encoded tool name understood', r)
  r = await modern('tools/list', {}, { 'mcp-protocol-version': '2025-06-18' }); ok(r.s === 400 && r.j.error.code === -32020, 'version that does not match refused', r)
  r = await raw({ jsonrpc: '2.0', id: 1, method: 'tools/list', params: { _meta: { ...meta, 'io.modelcontextprotocol/protocolVersion': '2030-01-01' } } }, { h: { ...auth(), 'mcp-protocol-version': '2030-01-01', 'mcp-method': 'tools/list' } }); ok(r.s === 400 && r.j.error.code === -32022 && r.j.error.data.supported.includes(NEW), 'future version: told what works', r)
  r = await modern('initialize'); ok(r.s === 404 && r.j.error.code === -32601, 'no handshake the new way', r)
  // ---- tools ----
  const P = { printer: 'k1' }; await until(async () => (await tool('list_printers')).v[0]?.status === 'idle'); let t = await tool('list_printers'); ok(t.v[0].name === 'K1' && t.v[0].heaters.length, 'printers', t.v)
  t = await tool('get_printer', { printer: 'nope' }); ok(t.bad && /There are: K1/.test(t.v), 'wrong printer explained', t.v)
  t = await tool('printer_command', { ...P, do: 'home' }); ok(t.v === 'Done.', 'home', t.v); t = await tool('printer_command', { ...P, do: 'jog', axis: 'X', mm: 10 }); ok(!t.bad && await until(async () => (await tool('get_printer', P)).v.pos[0] === 120), 'move', t.v)
  t = await tool('printer_command', { ...P, do: 'temp', heater: 'extruder', target: 60 }); ok(!t.bad && await until(async () => (await tool('get_printer', P)).v.heaters.some(h => h.target === 60)), 'heat', t.v)
  t = await tool('printer_command', { ...P, do: 'gcode', script: 'M220 S100' }); ok(!t.bad && /M220 S100/.test(JSON.stringify((await tool('get_console', P)).v)), 'raw G-code and console', t.v)
  t = await tool('printer_command', { ...P, do: 'dance' }); ok(t.bad, 'unknown command explained', t.v); t = await tool('printer_command', P); ok(t.bad, 'missing command explained', t.v)
  t = await until(async () => { const x = await tool('get_camera', P); return x.c[1] && x }); ok(t?.c[1]?.mimeType === 'image/jpeg' && Buffer.from(t.c[1].data, 'base64')[0] === 0xff, 'camera picture', t?.c?.[0])
  const g = '; total layer number: 40\n; estimated printing time (normal mode) = 10m 0s\n; filament used [g] = 12.5\nG1 X1\n'.repeat(3)
  t = await tool('upload_file', { name: 'agent part.gcode', text: g }); const f = t.v.id; ok(f > 0, 'upload as text', t.v); t = await tool('upload_file', { name: 'two.gcode', base64: Buffer.from(g).toString('base64') }); ok(t.v.id > 0, 'upload as base64', t.v)
  r = await raw(g, { m: 'PUT', path: '/mcp/files/' + encodeURIComponent('../../big one.gcode'), h: auth() }); ok(r.s === 200 && !r.j.name.includes('/'), 'upload from disk, with a tidy name', r); ok((await raw(g, { m: 'PUT', path: '/mcp/files/x.gcode' })).s === 401, 'not without a key')
  t = await tool('list_files', { search: 'AGENT' }); ok(t.v.length === 1, 'search files', t.v); t = await tool('rename_file', { file: f, name: 'renamed' }); ok(!t.bad && (await tool('list_files')).v.some(x => x.name === 'renamed.gcode'), 'rename', t.v)
  t = await tool('check_print', { ...P, file: f }); ok(t.v.started === false && Array.isArray(t.v.warnings), 'check first', t.v)
  t = await tool('start_print', { ...P, file: f }); ok(t.v.started === true && t.v.bed_was_clear === false, 'start, with the bed not marked clear', t.v); ok(await until(async () => (await tool('list_printers')).v[0].status === 'printing'), 'it prints')
  t = await tool('start_print', { ...P, file: f }); ok(t.bad && /not ready/.test(t.v), 'a busy printer says so', t.v)
  for (const [d, s] of [['pause', 'paused'], ['resume', 'printing'], ['cancel', 'cancelled']]) { t = await tool('printer_command', { ...P, do: d }); ok(!t.bad && await until(async () => (await tool('list_printers')).v[0].status === s), d, t.v) }
  t = await tool('queue_print', { printer: 'any', file: f, not_before: 4e9, copies: 2 }); const q = t.v.id; ok(q > 0, 'queue', t.v); t = await tool('change_queue', { id: q, copies: 3 }); ok((await tool('list_queue')).v[0].copies === 3, 'change the queue', t.v); await tool('order_queue', { ids: [q] }); t = await tool('remove_from_queue', { id: q }); ok(!t.bad && (await tool('list_queue')).v.length === 0, 'and empty it', t.v)
  t = await tool('set_bed_clear', { ...P, clear: true }); ok(!t.bad && (await tool('list_printers')).v[0].bed_clear, 'mark the bed', t.v)
  t = await tool('save_spool', { name: 'Red', material: 'PLA', color: '#FF0000', printer: 'K1' }); const sp = t.v.id; await tool('save_spool', { id: sp, name: 'Red', material: 'PLA', used_g: 100 }); t = await tool('list_spools'); ok(t.v[0].used_g === 100 && t.v[0].color === '#FF0000' && t.v[0].printer, 'spool: change one thing, keep the rest', t.v); ok(!(await tool('delete_spool', { id: sp })).bad, 'delete a spool')
  t = await tool('change_printer_settings', { ...P, watts: 95, power: { kind: 'tasmota', address: '127.0.0.1:1', secret: 'hidden-key' } }); let c = (await tool('get_printer_settings', P)).v; ok(!t.bad && c.watts === 95 && c.address === '127.0.0.1:17125' && c.power.kind === 'tasmota' && c.power.has_secret && !JSON.stringify(c).includes('hidden-key'), 'change printer settings, saved keys stay hidden', c)
  t = await tool('add_printer', { name: 'Octo', kind: 'octoprint', address: '127.0.0.1:15000', secret: 'k' }); ok(t.v.id, 'add a printer', t.v); t = await tool('remove_printer', { printer: 'Octo' }); ok(!t.bad && (await tool('list_printers')).v.length === 1, 'remove it', t.v)
  for (const x of ['get_temperatures', 'list_printer_files', 'list_settings_copies']) { t = await tool(x, P); ok(!t.bad, x, t.v) } for (const x of ['print_history', 'insights', 'list_timelapses', 'maintenance', 'health', 'slicing_jobs']) { t = await tool(x); ok(!t.bad, x, t.v) }
  t = await tool('slicer_profiles'); ok(t.bad && t.v.length > 5, 'slicing without the helper explained', t.v)
  t = await tool('delete_file', { file: f }); ok(!t.bad, 'delete a file', t.v); t = await tool('delete_file', { file: '1/../../users/1' }); ok(t.bad && /whole number/.test(t.v), 'an id cannot be a path', t.v); r = await modern('tools/call', { name: 'users', arguments: {} }); ok(r.s === 400 && r.j.error.code === -32602, 'unknown tool', r)
  t = await tool('activity'); ok(t.v.some(a => a.who === 'Agent Helper' && /"do":"jog"/.test(a.action)), 'all of it in the activity log, by name', t.v)
  // ---- accounts, keys, alerts ----
  t = await tool('list_accounts'); ok(t.bad && /switched off/.test(t.v), 'accounts are off until switched on', t.v)
  await api('PUT', '/api/agents', { on: true, open: true, admin: true, home: '192.168.1.0/24' })
  t = await tool('list_accounts'); ok(t.v[0].name === 'owner' && t.v[0].access === 'full' && t.v[0].devices.length === 1, 'accounts', t.v)
  const mine = cookie; t = await tool('invite', { view_only: true }); cookie = ''; r = await api('POST', '/api/enrol', { code: t.v.code, name: 'guest', password: 'correct horse battery' }); const gs = r.j.secret; await api('POST', '/api/enrol/finish', { code: t.v.code, totp: totp(gs) }); const theirs = cookie; cookie = mine
  ok((await tool('list_accounts')).v.some(a => a.name === 'guest' && a.access === 'view'), 'invite works'); t = await tool('set_access', { account: 'guest', access: 'full' }); ok(!t.bad && (await tool('list_accounts')).v[1].access === 'full', 'change access', t.v)
  t = await tool('set_password', { account: 'guest', password: 'short' }); ok(t.bad, 'short password refused', t.v); t = await tool('set_password', { account: 'guest', password: 'a brand new password' }); cookie = theirs; r = await api('GET', '/api/files'); ok(!t.bad && r.s === 401, 'new password signs the old devices out', [t.v, r.s])
  await nap(200); r = await api('POST', '/api/login', { name: 'guest', password: 'a brand new password', totp: '000000' }); const r2 = r.j.error; cookie = mine; ok(r.s === 400 && !/Too many/.test(r2), 'the 6-digit code is still needed', r2)
  t = await tool('upload_key', { account: 'owner' }); const k1 = t.v.key; t = await tool('upload_key', { account: 'owner', renew: true }); ok(k1 && t.v.key && k1 !== t.v.key && (await api('GET', '/api/account')).j.api_key === t.v.key, 'read and renew the upload key')
  t = await tool('remove_account', { account: 'guest' }); ok(!t.bad && (await tool('list_accounts')).v.length === 1, 'remove an account', t.v); t = await tool('remove_account', { account: 'owner' }); ok(t.bad && /last account/.test(t.v), 'but never the last one', t.v); t = await tool('set_access', { account: 'owner', access: 'view' }); ok(t.bad && /last account/.test(t.v), 'nor its access', t.v)
  t = await tool('make_agent_key', { name: 'Second' }); ok(/^pb_/.test(t.v.key) && (await raw(hi, { h: { authorization: 'Bearer ' + t.v.key } })).s === 200, 'make a key for another agent', t.v); const k2 = (await tool('list_agent_keys')).v.find(k => k.name === 'Second').id; t = await tool('remove_agent_key', { id: k2 }); ok(!t.bad && (await tool('list_agent_keys')).v.length === 1, 'and remove it', t.v)
  t = await tool('change_alert_settings', { offline: true, channels: [{ kind: 'gotify', on: false, url: 'http://127.0.0.1:1', token: 'secret-token' }] }); t = await tool('get_alert_settings'); ok(t.v.offline && t.v.finished && t.v.channels[0].has_token && !JSON.stringify(t.v).includes('secret-token'), 'alerts: change some, keep the rest, hide tokens', t.v)
  await tool('change_alert_settings', { daily: false }); t = await tool('get_alert_settings'); ok(!t.v.daily && t.v.channels.length === 1 && t.v.channels[0].has_token, 'and saved services stay', t.v); t = await tool('test_alerts'); ok(t.bad, 'a service that does not answer says so', t.v)
  t = await tool('activity'); ok(/password of guest/.test(JSON.stringify(t.v)) && !/brand new/.test(JSON.stringify(t.v)), 'logged, without the password'); await api('PUT', '/api/agents', { on: true, open: true, admin: false, home: '192.168.1.0/24' })
  // ---- a real agent program ----
  if (process.env.PW_CLAUDE) {
    const env = { ...process.env, CLAUDE_CONFIG_DIR: dir + '/claude', HOME: dir }, cl = (...a) => promisify(execFile)(process.env.PW_CLAUDE, a, { env, cwd: dir, timeout: 40000 }).then(x => x.stdout + x.stderr, e => String(e.stdout) + e.stderr + e.message)
    await cl('mcp', 'add', '--transport', 'http', '--scope', 'user', 'print-bay', U + '/mcp', '--header', 'Authorization: Bearer ' + key); const o = await cl('mcp', 'list'); ok(/print-bay.*Connected/.test(o), 'Claude Code connects', o)
  }
  // ---- taking it back ----
  for (let i = 0; i < 25; i++) r = await raw(hi, { h: { authorization: 'Bearer guess' + i } }); ok(r.s === 429, 'guessing keys gets locked out', r.s); r = await api('POST', '/api/login', { name: 'owner', password: 'wrong', totp: '1' }); ok(!/Too many/.test(r.j.error), 'without locking the owner out', r.j)
  await api('DELETE', '/api/agents/1'); r = await raw(hi, { from: '127.0.0.3', h: auth() }); ok(r.s === 401, 'a removed key stops working', r.s)
  await api('PUT', '/api/agents', { on: false, open: true, home: '' }); ok((await raw(hi, ts)).s === 404, 'switched off again')
  ok(readdirSync(dir + '/tmp').length === 0, 'no leftovers', readdirSync(dir + '/tmp'))
} catch (e) { bad++; console.log('CRASH', e) }
finally { kids.forEach(k => k.kill('SIGKILL')); rmSync(dir, { recursive: true, force: true }); console.log(`\n${n - bad}/${n} passed`); if (bad) console.log(log.split('\n').slice(-15).join('\n')); process.exit(bad ? 1 : 0) }
