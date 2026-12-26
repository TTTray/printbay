<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import Last from './Last.svelte'
  import { ago } from './fmt'
  let { id, rotate = 0 }: { id: string; rotate?: number } = $props()
  let canvas: HTMLCanvasElement | undefined = $state(), video: HTMLVideoElement | undefined = $state()
  let mode = $state<'wait' | 'jpeg' | 'h264' | 'error'>('wait'), note = $state(''), ratio = $state(16 / 9), hidden = $state(document.hidden), seen = $state(0), miss = $state(0)
  const side = $derived(rotate === 90 || rotate === 270)
  $effect(() => { const f = () => hidden = document.hidden; document.addEventListener('visibilitychange', f); return () => document.removeEventListener('visibilitychange', f) })
  $effect(() => {
    // Nobody is looking: close it, so the printer's camera can rest too.
    if (hidden || !canvas || !video) return
    const cv = canvas, vd = video
    let ws: WebSocket, stop = false, t = 0, clean = () => {}
    const open = () => {
      ws = new WebSocket(`${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/ws/cam/${id}`)
      ws.binaryType = 'blob'
      let play: ((b: Blob) => void) | null = null
      ws.onmessage = async e => {
        if (typeof e.data === 'string') {
          const m = JSON.parse(e.data)
          if (m.kind === 'error') { mode = 'error'; miss++; note = m.text || 'The camera is not answering.'; return }
          clean(); clean = () => {}
          if (m.kind === 'h264') { play = h264(m.codec) } else play = null
          return
        }
        if (play) { play(e.data); return }
        try {
          const b = await createImageBitmap(e.data)
          if (cv.width !== b.width || cv.height !== b.height) { cv.width = b.width; cv.height = b.height; ratio = b.width / b.height }
          cv.getContext('2d')!.drawImage(b, 0, 0); b.close(); mode = 'jpeg'; seen = Date.now() / 1000
        } catch { }
        if (ws.readyState === 1) ws.send('n')
      }
      ws.onclose = () => { if (stop) return; if (mode !== 'error') { mode = 'wait'; note = '' } t = window.setTimeout(open, 3000) }
    }
    const h264 = (codec: string) => {
      const w = window as any, MS = w.ManagedMediaSource ?? w.MediaSource, type = `video/mp4; codecs="${codec}"`
      if (!MS?.isTypeSupported(type)) { mode = 'error'; note = 'This browser cannot play the camera video.'; return () => {} }
      const ms: MediaSource = new MS(), url = URL.createObjectURL(ms), q: ArrayBuffer[] = []
      let sb: SourceBuffer | null = null
      vd.disableRemotePlayback = true; vd.src = url
      const next = () => {
        if (!sb || sb.updating || ms.readyState !== 'open') return
        const b = vd.buffered
        if (b.length) {
          const end = b.end(b.length - 1)
          if (end - vd.currentTime > 2 || vd.currentTime < b.start(0)) vd.currentTime = Math.max(b.start(0), end - .2)
          if (vd.currentTime - b.start(0) > 20) { sb.remove(0, vd.currentTime - 5); return }
        }
        if (q.length) try { sb.appendBuffer(q.shift()!) } catch { q.length = 0; ws.close() }
      }
      ms.addEventListener('sourceopen', () => { sb = ms.addSourceBuffer(type); sb.mode = 'segments'; sb.addEventListener('updateend', next); next() }, { once: true })
      vd.onresize = () => { if (vd.videoWidth) ratio = vd.videoWidth / vd.videoHeight }
      vd.onplaying = () => mode = 'h264'
      clean = () => { sb = null; vd.removeAttribute('src'); vd.load(); URL.revokeObjectURL(url) }
      vd.play().catch(() => {})
      let line = Promise.resolve()
      return (b: Blob) => { line = line.then(async () => { q.push(await b.arrayBuffer()); if (q.length > 200) { q.length = 0; ws.close(); return } next(); if (vd.paused) vd.play().catch(() => {}) }) }
    }
    open()
    return () => { stop = true; clearTimeout(t); ws?.close(); clean(); mode = 'wait' }
  })
</script>
<div class="cam" class:hatch={(mode === 'wait' && !seen) || (mode === 'error' && !seen && !miss)} style:aspect-ratio={side ? 1 / ratio : ratio} style:max-width={side ? `calc(70dvh * ${1 / ratio})` : null}>
  <canvas bind:this={canvas} class:show={mode === 'jpeg' || (seen > 0 && mode !== 'h264')} class:old={mode !== 'jpeg'} style:transform="translate(-50%,-50%) rotate({rotate}deg)" style:width={side ? ratio * 100 + '%' : '100%'}></canvas>
  <video bind:this={video} class:show={mode === 'h264'} muted autoplay playsinline style:transform="translate(-50%,-50%) rotate({rotate}deg)" style:width={side ? ratio * 100 + '%' : '100%'}></video>
  {#if mode === 'error' && !seen && miss}<div class="full"><Last {id} {rotate} fresh={miss} link over /></div><span class="note top">{note} Trying again.</span>
  {:else if mode === 'error'}<span class="note top">{seen ? `Picture from ${ago(seen)}. ` : ''}{note} Trying again.</span>
  {:else if mode === 'wait'}{#if seen}<span class="note top">Picture from {ago(seen)}. Reconnecting.</span>{:else}<span class="cap">Opening camera</span>{/if}{/if}
</div>
<style>
  .cam { position: relative; overflow: hidden; width: 100%; margin: 0 auto; display: grid; place-items: center; border: 1px solid #fff; } .cam.hatch { border: 1px dashed var(--rule); }
  canvas, video { position: absolute; left: 50%; top: 50%; visibility: hidden; } .show { visibility: visible; }
  .old { filter: grayscale(.6) brightness(.8); } .full { position: absolute; inset: 0; } .note.top { position: absolute; inset: 0 0 auto; max-width: none; text-align: left; padding: 8px 12px; background: var(--solid); border-bottom: 1px solid var(--rule); font-size: 13px; z-index: 1; }
  .note { padding: 16px; text-align: center; max-width: 44ch; color: var(--t2); }
</style>
