<script lang="ts">
  import { onMount, type Snippet } from 'svelte';
  import Button from './Button.svelte';
  let {
    label,
    busy = false,
    showHeader = true,
    oncancel,
    children,
  }: {
    label: string;
    busy?: boolean;
    showHeader?: boolean;
    oncancel: () => void;
    children: Snippet;
  } = $props();
  let dialog: HTMLDialogElement;
  onMount(() => {
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    dialog.showModal();
    return () => {
      dialog.close();
      opener?.focus();
    };
  });
</script>

<dialog
  bind:this={dialog}
  aria-label={label}
  class="cm-editor-dialog"
  oncancel={(e) => {
    e.preventDefault();
    if (!busy) oncancel();
  }}
>
  {#if showHeader}<div class="cm-dialog-head">
      <strong>{label}</strong>
      <Button size="sm" variant="ghost" aria-label="Close dialog" disabled={busy} onclick={oncancel}
        >✕</Button
      >
    </div>{/if}
  <div class="cm-dialog-body">{@render children()}</div>
</dialog>
