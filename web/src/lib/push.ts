// SPDX-License-Identifier: AGPL-3.0-or-later
import { api, get, post } from './api'
const raw = (s: string) => Uint8Array.from(atob(s.replace(/-/g, '+').replace(/_/g, '/')), c => c.charCodeAt(0))
const reg = () => navigator.serviceWorker.getRegistration('/')
/** Why this device cannot get notifications, '' when it can. */
export async function pushState(): Promise<{ why: string; on: boolean }> {
  const i = await get('push')
  if (!i.on) return { on: false, why: 'This turns on once Print Bay has its public https address. Phones do not allow it before that. Until then, use one of the services below.' }
  if (!('PushManager' in window)) return { on: false, why: /iPhone|iPad/.test(navigator.userAgent) ? 'On an iPhone, first add Print Bay to your Home Screen, then open it from there and come back to this page.' : 'This browser does not support notifications.' }
  if (Notification.permission === 'denied') return { on: false, why: 'Notifications are blocked for this site. Allow them in your browser settings, then come back.' }
  return { why: '', on: !!await (await reg())?.pushManager.getSubscription() }
}
export async function pushOn(label: string) {
  if (await Notification.requestPermission() !== 'granted') throw new Error('Notifications were not allowed.')
  await navigator.serviceWorker.register('/sw.js'); const r = await navigator.serviceWorker.ready
  const sub = await r.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: raw((await get('push')).key) }), j = sub.toJSON()
  await post('push', { sub: { endpoint: j.endpoint, keys: j.keys }, label })
}
export async function pushOff() { const s = await (await reg())?.pushManager.getSubscription(); if (s) { await api('DELETE', 'push', { endpoint: s.endpoint }); await s.unsubscribe() } }
