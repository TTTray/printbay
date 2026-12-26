<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import type { Snippet } from 'svelte'
  let { title, close, children }: { title: string; close: () => void; children: Snippet } = $props()
  let d: HTMLDialogElement
  $effect(() => { d.showModal(); document.documentElement.style.overflow = 'hidden'; return () => { document.documentElement.style.overflow = '' } })
</script>
<dialog bind:this={d} aria-label={title} oncancel={e => { e.preventDefault(); close() }} onclick={e => { if (e.target === d) close() }}>
  <div class="in"><header><h2>{title}</h2><button onclick={close}>Close</button></header>{@render children()}</div>
</dialog>
<style>
  dialog { position: fixed; inset: auto 0 0; margin: 0 auto; width: 100%; max-width: 560px; max-height: calc(100dvh - 24px - var(--top)); padding: 0; background: var(--solid); color: inherit; border: 1px solid #fff; overflow-y: auto; overscroll-behavior: contain; }
  dialog::backdrop { background: rgba(8,28,58,.72); }
  .in { padding: 16px 16px calc(20px + var(--bot)); display: grid; gap: 16px; } .in > :global(*) { min-width: 0; }
  header { position: sticky; top: 0; z-index: 2; background: var(--solid); margin: -16px -16px 0; padding: 12px 16px; border-bottom: 1px solid var(--faint); display: flex; justify-content: space-between; align-items: center; gap: 12px; } h2 { overflow-wrap: anywhere; }
  @media (min-width: 640px) { dialog { inset: 0; margin: auto; height: fit-content; } .in { padding: 24px; } header { margin: -24px -24px 0; padding: 16px 24px; } }
</style>
