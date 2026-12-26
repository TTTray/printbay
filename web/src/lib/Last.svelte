<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  // The newest picture we have of a printer that is not answering, with the time it was taken.
  import { ago, when } from './fmt'
  let { id, rotate = 0, fresh = 0, link = false, over = false }: { id: string; rotate?: number; fresh?: number | null; link?: boolean; over?: boolean } = $props()
  let old = $state('')
  let src = $state(''), at = $state(0), none = $state(false)
  $effect(() => {
    fresh; let on = true, url = ''
    fetch(`/api/printers/${id}/last.jpg`).then(async r => { if (!on) return; if (r.status !== 200) { none = true; return } url = URL.createObjectURL(await r.blob()); if (!on) { URL.revokeObjectURL(url); return } src = url; at = Number(r.headers.get('x-taken')); none = false }).catch(() => {})
    return () => { on = false; if (url) URL.revokeObjectURL(url) }
  })
  $effect(() => { const f = () => old = at ? ago(at) : ''; f(); const t = setInterval(f, 30000); return () => clearInterval(t) })
</script>
<div class="last" class:hatch={!src} class:edge={!link} class:over>
  {#if src}<div class="pic"><img {src} alt="Last picture from the printer" style:transform={rotate ? `rotate(${rotate}deg)` : null}></div><span class="when"><b>Last picture</b> {when(at)}, {old}</span>
  {:else}<span class="cap">{none ? 'No picture yet' : 'Loading'}</span>{/if}
</div>
<style>
  .last { position: relative; width: 100%; display: grid; } .pic, .hatch { aspect-ratio: 16/9; overflow: hidden; display: grid; place-items: center; min-height: 0; } .last.hatch { border: 0; } .edge { border: 1px solid #fff !important; } .edge.hatch { border: 1px dashed var(--rule) !important; }
  img { width: 100%; height: 100%; object-fit: cover; display: block; filter: grayscale(.6) brightness(.8); }
  .over { height: 100%; } .over .pic { aspect-ratio: auto; height: 100%; } .over .when { position: absolute; inset: auto 0 0; } .when { background: var(--solid); border-top: 1px solid var(--rule); padding: 6px 12px; font-size: 13px; }
</style>
