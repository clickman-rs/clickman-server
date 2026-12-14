<script lang="ts">
  import hljs from 'highlight.js/lib/core';
  import xml from 'highlight.js/lib/languages/xml';
  import js from 'highlight.js/lib/languages/javascript';
  const syntax = hljs.newInstance();
  syntax.registerLanguage('html', xml);
  syntax.registerLanguage('json5', js);
  let {
    value = $bindable(),
    language,
    label,
    placeholder = '',
    onedit,
    onfocus,
    disabled = false,
  }: {
    value?: string;
    language: 'html' | 'json5';
    label: string;
    placeholder?: string;
    onedit?: () => void;
    onfocus?: (field: HTMLTextAreaElement) => void;
    disabled?: boolean;
  } = $props();
  let layer: HTMLPreElement;
  const highlighted = $derived(syntax.highlight(value ?? '', { language }).value);
</script>

<div class="cm-code">
  <pre aria-hidden="true" bind:this={layer}>{@html highlighted}{'\n'}</pre>
  <textarea
    aria-label={label}
    {placeholder}
    bind:value
    {disabled}
    spellcheck="false"
    autocapitalize="off"
    rows={6}
    onscroll={(e) => {
      layer.scrollTop = e.currentTarget.scrollTop;
      layer.scrollLeft = e.currentTarget.scrollLeft;
    }}
    onfocus={(e) => onfocus?.(e.currentTarget)}
    oninput={onedit}></textarea>
</div>
