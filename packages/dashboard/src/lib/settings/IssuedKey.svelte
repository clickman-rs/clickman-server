<script lang="ts">
  import { Button } from '../ui/index';
  let {
    value,
    repeatable,
    ondismiss,
  }: { value: string; repeatable: boolean; ondismiss: () => void } = $props();
  let copied = $state(false);
  let error = $state('');
  $effect(() => {
    value;
    copied = false;
    error = '';
  });
  async function copy() {
    const key = value;
    let timer: ReturnType<typeof setTimeout>;
    const deadline = new Promise<never>((_resolve, reject) => {
      timer = setTimeout(() => reject(new Error('Clipboard timed out.')), 3000);
    });
    try {
      await Promise.race([navigator.clipboard.writeText(key), deadline]);
      if (key === value) copied = true;
    } catch {
      error = 'Clipboard is unavailable. Select and copy the key below.';
    } finally {
      clearTimeout(timer!);
    }
  }
</script>

<section class="cm:rounded-xl cm:border cm:border-brand/30 cm:bg-brand-light cm:px-5 cm:py-4">
  <div class="cm:mb-3 cm:flex cm:items-start cm:justify-between cm:gap-4">
    <div>
      <h3>{value.startsWith('cmw_') ? 'Source write key' : 'Copy your new access key'}</h3>
      {#if !repeatable}<p class="cm-note">It is shown only once.</p>{/if}
    </div>
    <Button variant="ghost" size="sm" onclick={ondismiss}>Dismiss</Button>
  </div>
  <div class="cm:flex cm:gap-2">
    <input aria-label="New key" readonly {value} class="cm:font-mono" /><Button
      variant="secondary"
      onclick={copy}>{copied ? 'Copied' : 'Copy'}</Button
    >
  </div>
  {#if error}<p role="alert" class="cm:mt-3 cm:text-sm">{error}</p>{/if}
</section>
