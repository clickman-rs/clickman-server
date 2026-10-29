<script lang="ts">
  import { Panel } from '../ui/index';
  import {
    number,
    overallRetention,
    rate,
    share,
    shortDay,
    type Cohort,
    type ReturnDay,
  } from '../reports';
  let { cohorts }: { cohorts: Cohort[] } = $props();
  const returnDays: ReturnDay[] = ['d1', 'd7', 'd30'];
  const newestFirst = $derived([...cohorts].reverse());
  const people = $derived(cohorts.reduce((sum, cohort) => sum + cohort.size, 0));
  // Low rates are the common case; the square root keeps their shades apart.
  const shade = (ratio: number | null) =>
    ratio === null
      ? undefined
      : `color-mix(in srgb, var(--cm-color-brand) ${Math.round(4 + Math.sqrt(ratio) * 30)}%, white)`;
</script>

{#snippet cell(ratio: number | null)}<td class="cm:py-1"
    ><span
      class="cm:block cm:rounded-md cm:px-2 cm:py-0.5 cm:text-center {ratio === null
        ? 'cm:text-muted'
        : ''}"
      style:background={shade(ratio)}>{share(ratio)}</span
    ></td
  >{/snippet}

<Panel
  title="Cohort retention"
  note="People who came back exactly 1, 7 and 30 days after their first active day (UTC)."
>
  {#if cohorts.length}<div class="cm-flush">
      <table>
        <thead
          ><tr
            ><th>First active day</th><th class="cm:text-right">Users</th
            >{#each ['Day 1', 'Day 7', 'Day 30'] as day (day)}<th class="cm:w-24 cm:text-center"
                >{day}</th
              >{/each}</tr
          ></thead
        ><tbody
          ><tr class="cm:font-medium"
            ><td>All cohorts</td><td class="cm:text-right">{number(people)}</td
            >{#each returnDays as day (day)}{@render cell(
                overallRetention(cohorts, day),
              )}{/each}</tr
          >{#each newestFirst as cohort (cohort.day)}<tr
              ><td>{shortDay(cohort.day)}</td><td class="cm:text-right">{number(cohort.size)}</td
              >{#each returnDays as day (day)}{@render cell(
                  rate(cohort[day], cohort.size),
                )}{/each}</tr
            >{/each}</tbody
        >
      </table>
    </div>{:else}<p class="cm-empty cm:border-t cm:border-line">
      Retention appears after identified users start sending events.
    </p>{/if}
</Panel>
