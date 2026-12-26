// SPDX-License-Identifier: AGPL-3.0-or-later
// Shows notifications when the page is closed. Keeps no copies of anything.
self.addEventListener('install', () => self.skipWaiting())
self.addEventListener('activate', e => e.waitUntil(clients.claim()))
self.addEventListener('push', e => { let d = {}; try { d = e.data.json() } catch { } e.waitUntil(registration.showNotification('Print Bay', { body: d.text || 'Something changed.', icon: '/icon-192.png', data: d.to || '/' })) })
self.addEventListener('notificationclick', e => { e.notification.close(); e.waitUntil(clients.matchAll({ type: 'window' }).then(l => { const c = l[0]; return c ? c.navigate(e.notification.data).then(w => w && w.focus()) : clients.openWindow(e.notification.data) })) })
