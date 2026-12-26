<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  // Guards against a stray tap: the second tap does it.
  import type { Snippet } from 'svelte'
  let { act, ask = 'Tap again', children, disabled = false, kind = '' }: { act: () => any; ask?: string; children: Snippet; disabled?: boolean; kind?: string } = $props()
  let armed = $state(false), t = 0
  const tap = () => { clearTimeout(t); if (armed) { armed = false; act() } else { armed = true; t = window.setTimeout(() => armed = false, 3500) } }
</script>
<button class={armed ? 'stop' : kind} {disabled} onclick={tap}>{#if armed}{ask}{:else}{@render children()}{/if}</button>
