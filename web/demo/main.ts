// SPDX-License-Identifier: AGPL-3.0-or-later
import { draw } from './backend'
const bar = document.createElement('div'); bar.id = 'demo-bar'
bar.innerHTML = '<span><b>Demo.</b> Pretend printers, 20 times faster than real. Nothing you do here leaves this page.</span> <a href="https://github.com/TTTray/printbay">Get Print Bay on GitHub</a>'
const css = document.createElement('style'); css.textContent = '#demo-bar{display:flex;flex-wrap:wrap;gap:2px 16px;justify-content:center;padding:8px 16px;background:#fff;color:#1A4B8C;font-size:14px;line-height:1.4;text-align:center}#demo-bar a{font-weight:600;padding:2px 0}#demo-bar a:hover{color:#1A4B8C}'
document.head.append(css); document.body.prepend(bar)
;(window as any).demoDraw = draw // the recorder of lapse.mp4 uses this
await import('../src/main')
// Downloads have no server to come from.
const { toast } = await import('../src/lib/store.svelte')
addEventListener('click', e => { const a = (e.target as Element).closest?.('a'); if (a && a.origin === location.origin && a.pathname.startsWith('/api/')) { e.preventDefault(); toast('There is nothing to download in the demo.') } }, true)
