<script lang="ts">
  import Panel from './Panel.svelte';
  import { number, shortDay } from '../reports';
  let { days }: { days: { day: string; dau: number }[] } = $props();
  const gradientId = $props.id();
  const width = 1000;
  const height = 200;
  const peak = $derived(Math.max(0, ...days.map((d) => d.dau)));
  // The scale tops out at a round number: a peak of 83 is drawn against 100.
  const top = $derived(roundUp(Math.max(1, peak)));
  // The scale's labels stay short in their narrow gutter: 10K, 1M.
  const axis = new Intl.NumberFormat(undefined, { notation: 'compact' });
  const x = (i: number) => (i / Math.max(1, days.length - 1)) * 100;
  const y = (dau: number) => (1 - dau / top) * 100;
  const points = $derived(
    days.map((d, i) => `${(x(i) * width) / 100},${(y(d.dau) * height) / 100}`).join(' '),
  );
  let hovered = $state<number>();
  const point = $derived(hovered === undefined ? undefined : days[hovered]);

  function roundUp(value: number) {
    const magnitude = 10 ** Math.floor(Math.log10(value));
    return [1, 2, 5, 10].map((step) => step * magnitude).find((round) => round >= value) ?? value;
  }
  function follow(event: PointerEvent & { currentTarget: HTMLElement }) {
    if (!days.length) return;
    const box = event.currentTarget.getBoundingClientRect();
    const ratio = Math.min(1, Math.max(0, (event.clientX - box.left) / box.width));
    hovered = Math.round(ratio * (days.length - 1));
  }
</script>

<Panel title="Daily active users" note="Last 90 days · UTC">
  {#snippet actions()}<span class="cm:text-xs cm:text-muted">Peak {number(peak)}</span>{/snippet}
  <div class="cm-panel-body">
    <div class="cm:flex cm:gap-3">
      <div
        aria-hidden="true"
        class="cm:relative cm:w-8 cm:shrink-0 cm:text-right cm:text-[0.6875rem] cm:whitespace-nowrap cm:text-muted cm:tabular-nums"
      >
        <span class="cm:absolute cm:top-0 cm:right-0 cm:-translate-y-1/2">{axis.format(top)}</span>
        {#if Number.isInteger(top / 2)}<span
            class="cm:absolute cm:top-1/2 cm:right-0 cm:-translate-y-1/2"
            >{axis.format(top / 2)}</span
          >{/if}
        <span class="cm:absolute cm:right-0 cm:bottom-0 cm:translate-y-1/2">0</span>
      </div>
      <!-- The hover readout only repeats the chart for a pointer; the image label summarises it. -->
      <div
        role="presentation"
        class="cm:relative cm:h-40 cm:flex-1"
        onpointermove={follow}
        onpointerleave={() => (hovered = undefined)}
      >
        <svg
          viewBox="0 0 {width} {height}"
          role="img"
          aria-label="Daily active users over the last 90 days, at most {number(peak)} a day"
          class="cm:absolute cm:inset-0 cm:h-full cm:w-full cm:overflow-visible"
          preserveAspectRatio="none"
        >
          <defs
            ><linearGradient id={gradientId} x1="0" y1="0" x2="0" y2="1"
              ><stop offset="0%" stop-color="var(--cm-color-brand)" stop-opacity=".14" /><stop
                offset="100%"
                stop-color="var(--cm-color-brand)"
                stop-opacity=".01"
              /></linearGradient
            ></defs
          >
          {#each [0, 0.5, 1] as line}<line
              x1="0"
              x2={width}
              y1={line * height}
              y2={line * height}
              stroke="var(--cm-color-line)"
              stroke-dasharray={line === 1 ? undefined : '4 5'}
              vector-effect="non-scaling-stroke"
            />{/each}
          {#if days.length}<polygon
              points="0,{height} {points} {width},{height}"
              fill={`url(#${gradientId})`}
            /><polyline
              {points}
              fill="none"
              stroke="var(--cm-color-brand)"
              stroke-width="2"
              stroke-linejoin="round"
              vector-effect="non-scaling-stroke"
            />{/if}
        </svg>
        {#if point && hovered !== undefined}
          {@const left = x(hovered)}
          <div
            class="cm:pointer-events-none cm:absolute cm:inset-y-0 cm:w-px cm:bg-line"
            style:left="{left}%"
          ></div>
          <div
            class="cm:pointer-events-none cm:absolute cm:size-2.5 cm:-translate-1/2 cm:rounded-full cm:border-2 cm:border-white cm:bg-brand cm:shadow-sm"
            style:left="{left}%"
            style:top="{y(point.dau)}%"
          ></div>
          <div
            class="cm:pointer-events-none cm:absolute cm:top-0 cm:rounded-md cm:border cm:border-line cm:bg-white cm:px-2 cm:py-1 cm:text-xs cm:whitespace-nowrap cm:shadow-sm"
            style:left="{left}%"
            style:transform="translateX({left > 50 ? 'calc(-100% - 0.5rem)' : '0.5rem'})"
          >
            <span class="cm:text-muted">{shortDay(point.day)}</span>
            <span class="cm:font-semibold cm:tabular-nums">{number(point.dau)}</span> active
          </div>
        {/if}
      </div>
    </div>
    <div class="cm:mt-2 cm:flex cm:justify-between cm:pl-11 cm:text-xs cm:text-muted">
      <span>{days.length ? shortDay(days[0].day) : ''}</span><span
        >{days.length ? shortDay(days[days.length - 1].day) : ''}</span
      >
    </div>
  </div>
</Panel>
