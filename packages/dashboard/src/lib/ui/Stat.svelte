<script lang="ts">
  let { label, value, detail }: { label: string; value: string; detail: string } = $props();
</script>

<div class="cm-surface cm:px-4 cm:py-3.5">
  <div class="cm:text-[0.8125rem] cm:text-muted">{label}</div>
  <div class="cm:mt-1 cm:text-2xl cm:font-semibold cm:tracking-tight cm:tabular-nums">{value}</div>
  <div class="cm:mt-0.5 cm:text-xs cm:text-muted">{detail}</div>
</div>
