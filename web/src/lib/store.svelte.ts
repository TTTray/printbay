// SPDX-License-Identifier: AGPL-3.0-or-later
import { api, get, onSignedOut } from './api'
import type { Line, Printer } from './types'
// The demo is one file on a plain web server, so its pages live behind a #.
const DEMO = import.meta.env.MODE === 'demo', here = () => DEMO ? new URL(location.hash.slice(1) || '/', location.origin) : location
export const app = $state({
  loaded: false, live: false, view: false, user: null as null | { name: string; role: string }, setup: false, passkeys: false, helper: false, folder: '', version: '',
  printers: [] as Printer[], path: here().pathname, search: here().search,
  toasts: [] as { id: number; bad: boolean; mark: string; text: string }[],
  rev: { files: 0, queue: 0, history: 0, timelapses: 0, slices: 0, spools: 0, care: 0, backups: 0 } as Record<string, number>,
})
export const printer = (id: string) => app.printers.find(p => p.id === id)
const listeners = new Set<(id: string, l: Line) => void>()
export const onConsole = (f: (id: string, l: Line) => void) => { listeners.add(f); return () => { listeners.delete(f) } }

let n = 0
export function toast(text: string, bad = false, mark = 'Error') {
  if (app.toasts.some(t => t.text === text)) return
  const id = ++n
  app.toasts.push({ id, bad, mark, text })
  if (app.toasts.length > 3) app.toasts.shift()
  setTimeout(() => drop(id), bad ? 6000 : 3000)
}
export const drop = (id: number) => { app.toasts = app.toasts.filter(t => t.id !== id) }
/** Run something and show what went wrong, if anything. */
export async function run<T>(f: () => Promise<T>, done?: string): Promise<T | undefined> {
  try { const r = await f(); if (done) toast(done); return r } catch (e: any) { if (e.status !== 401) toast(e.message, true) }
}
export const cmd = (id: string, c: { do: string;[k: string]: any }, done?: string) => run(() => api('POST', `printers/${id}/cmd`, c).then(() => true), done)

export function go(to: string, replace = false) {
  history[replace ? 'replaceState' : 'pushState'](null, '', DEMO ? '#' + to : to); app.path = here().pathname; app.search = here().search; scrollTo(0, 0)
}
addEventListener('popstate', () => { app.path = here().pathname; app.search = here().search })
addEventListener('click', e => {
  const a = (e.target as Element).closest?.('a')
  if (!a || e.defaultPrevented || e.button || e.metaKey || e.ctrlKey || e.shiftKey || a.target || a.hasAttribute('download') || a.origin !== location.origin || a.pathname.startsWith('/api/')) return
  e.preventDefault(); go(a.pathname + a.search)
})

export async function load() {
  try { const s = await get('session'); Object.assign(app, { user: s.user, view: s.user?.role === 'view', setup: s.setup, passkeys: s.passkeys, helper: s.helper, folder: s.folder ?? '', version: s.version, loaded: true }); if (s.user) connect() }
  catch { setTimeout(load, 3000) }
}
/** View-only accounts see everything but get no controls. The server refuses them as well. */
const look = (s: any) => { if (app.view && s.caps) for (const k in s.caps) s.caps[k] = false; return s }
function merge(d: any, s: any) {
  for (const k in s) { const v = s[k]; if (v && typeof v === 'object' && !Array.isArray(v) && d[k] && typeof d[k] === 'object') merge(d[k], v); else d[k] = v }
}
let ws: WebSocket | null = null, wait = 500, timer = 0, seen = 0
export function connect() {
  clearTimeout(timer); ws?.close()
  if (!app.user) return
  const w = ws = new WebSocket(`${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/ws`)
  w.onmessage = e => {
    if (ws !== w) return
    seen = Date.now()
    const m = JSON.parse(e.data)
    if (m.t === 'all') { m.printers.forEach((p: Printer) => look(p.s)); app.printers = m.printers; app.live = true; wait = 500; for (const k in app.rev) app.rev[k]++ }
    else if (m.t === 'p') { const p = printer(m.id); if (p) merge(p.s, look(m.s)) }
    else if (m.t === 'console') listeners.forEach(f => f(m.id, m.line))
    else if (m.t === 'changed') app.rev[m.what] = (app.rev[m.what] ?? 0) + 1
    else if (m.t === 'toast') toast(m.text, m.bad, 'Alert')
    else if (m.t === 'resync') connect()
  }
  w.onclose = () => {
    if (ws !== w) return
    ws = null; app.live = false
    timer = window.setTimeout(async () => { try { const s = await get('session'); if (!s.user) { signedOut(); return } } catch { } connect() }, wait)
    wait = Math.min(wait * 2, 8000)
  }
}
function signedOut() { app.user = null; app.live = false; app.printers = []; const w = ws; ws = null; w?.close(); clearTimeout(timer) }
onSignedOut(() => { if (app.user) { signedOut(); toast('You have been signed out.') } })
// Phones freeze the page in the background: start clean when it comes back.
document.addEventListener('visibilitychange', () => { if (!document.hidden && app.user && (!ws || ws.readyState !== 1 || Date.now() - seen > 20000)) { wait = 500; connect() } })
addEventListener('online', () => { if (app.user) connect() })
export async function signOut() { await run(() => api('POST', 'logout')); signedOut() }
