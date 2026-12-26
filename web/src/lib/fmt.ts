// SPDX-License-Identifier: AGPL-3.0-or-later
import type { State, Status } from './types'
export const dur = (s: number | null | undefined) => { if (s == null || !isFinite(s)) return '--'; const m = Math.max(0, Math.round(s / 60)); return m < 1 ? '<1m' : m < 60 ? m + 'm' : m < 1440 ? `${Math.floor(m / 60)}h ${m % 60}m` : `${Math.floor(m / 1440)}d ${Math.floor(m % 1440 / 60)}h` }
export const size = (b: number) => b < 1e6 ? Math.max(1, Math.round(b / 1e3)) + ' KB' : b < 1e9 ? (b / 1e6).toFixed(1) + ' MB' : (b / 1e9).toFixed(2) + ' GB'
export const grams = (g: number | null | undefined) => !g ? '' : g < 1000 ? g.toFixed(g < 10 ? 1 : 0) + ' g' : (g / 1000).toFixed(2) + ' kg'
export const money = (v: number, c: string) => { const n = v.toFixed(v < 100 ? 2 : 0); return !c ? n : /^[a-z]/i.test(c) || c.length > 1 ? `${n} ${c}` : c + n }
const same = (a: Date, b: Date) => a.toDateString() === b.toDateString()
export const clock = (t: number) => new Date(t * 1000).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })
export const when = (t: number) => { const d = new Date(t * 1000), n = new Date(), y = new Date(n); y.setDate(n.getDate() - 1); const m = new Date(n); m.setDate(n.getDate() + 1)
  return `${same(d, n) ? 'Today' : same(d, y) ? 'Yesterday' : same(d, m) ? 'Tomorrow' : d.toLocaleDateString([], { month: 'short', day: 'numeric', ...(d.getFullYear() !== n.getFullYear() ? { year: 'numeric' } : {}) })} ${clock(t)}` }
export const ago = (t: number) => { const s = Date.now() / 1000 - t; return s < 60 ? 'just now' : `${dur(s)} ago` }
export const eta = (s: number | null) => s == null ? '--' : when(Date.now() / 1000 + s)
export const pct = (f: number) => Math.floor(f * 100 + 1e-6) + '%'
const words: Record<Status, string> = { offline: 'Offline', idle: 'Ready', busy: 'Busy', printing: 'Printing', paused: 'Paused', complete: 'Finished', cancelled: 'Cancelled', error: 'Stopped' }
export const word = (s: State) => words[s.status]
export const tone = (s: Status) => s === 'error' ? 'bad' : s === 'paused' ? 'warn' : s === 'complete' ? 'ok' : s === 'offline' ? 'dim' : ''
export const base = (f: string) => f.split('/').pop()!.replace(/(\.gcode)?\.(gcode|3mf|gco|g)$/i, '')
export const active = (s: State) => s.status === 'printing' || s.status === 'paused'
export const ready = (s: State) => ['idle', 'complete', 'cancelled'].includes(s.status)
