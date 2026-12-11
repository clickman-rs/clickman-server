<script lang="ts">
  import { createQuery } from 'cachebay/svelte';
  import { Button, Panel } from '../ui/index';
  import {
    EventCatalogsDocument,
    type EventCatalogsQuery,
    type EventCatalogsQueryVariables,
  } from '../graphql/generated';
  import { errorMessage } from '../graphql/errors';
  import { number, type EventTotal } from '../reports';
  import { allowed, eventGroups, undeclaredEvents, type EventGroup } from './catalog';
  import { catalogMarkdown } from './markdown';
  let {
    projectId,
    projectName,
    observed,
  }: {
    projectId: string;
    projectName: string;
    /** The latest events report (last 30 days); absent until the first report is computed. */
    observed?: EventTotal[];
  } = $props();
  const query = createQuery<EventCatalogsQuery, EventCatalogsQueryVariables>({
    query: EventCatalogsDocument,
    variables: () => ({ id: projectId }),
  });
  const data = $derived(query.data?.project.id === projectId ? query.data : undefined);
  const groups = $derived(
    data
      ? eventGroups(
          data.standardCatalog,
          data.project.catalogs,
          data.project.confirmedEvents as Record<string, string>,
        )
      : [],
  );
  // The source filter's value for a catalog; an empty value shows every catalog.
  const key = (group: EventGroup) =>
    group.confirmed ? 'confirmed' : group.source === null ? 'standard' : `source:${group.source}`;
  let filter = $state('');
  const selected = $derived(groups.some((group) => key(group) === filter) ? filter : '');
  const shown = $derived(selected ? groups.filter((group) => key(group) === selected) : groups);
  const seen = $derived(new Map(observed?.map((total) => [total.event, total.events] as const)));
  // Without any source catalog every observed event is undeclared; the empty state says so.
  const undeclared = $derived(observed && data ? undeclaredEvents(observed, groups) : []);
  const scope = $derived(
    selected === 'confirmed'
      ? 'Confirmed events'
      : selected === 'standard'
        ? 'ClickMan standard events'
        : selected.slice('source:'.length),
  );
  let copied = $state(false);
  let notice = $state('');
  let feedback: ReturnType<typeof setTimeout> | undefined;
  $effect(() => () => clearTimeout(feedback));
  async function copy() {
    const markdown = catalogMarkdown(
      `${projectName} event catalog${scope ? `: ${scope}` : ''}`,
      shown,
    );
    notice = '';
    copied = false;
    clearTimeout(feedback);
    let timer: ReturnType<typeof setTimeout>;
    const deadline = new Promise<never>((_resolve, reject) => {
      timer = setTimeout(() => reject(new Error('Clipboard timed out.')), 3000);
    });
    try {
      await Promise.race([navigator.clipboard.writeText(markdown), deadline]);
      copied = true;
      feedback = setTimeout(() => (copied = false), 2000);
    } catch {
      notice = 'Clipboard is unavailable. Allow clipboard access for this page and try again.';
    } finally {
      clearTimeout(timer!);
    }
  }
</script>

<div class="cm:mb-4 cm:flex cm:flex-wrap cm:items-center cm:justify-between cm:gap-3">
  <p class="cm:text-muted">Events each source declares, with the properties they carry.</p>
  <div class="cm:flex cm:flex-wrap cm:items-center cm:gap-2">
    <select
      aria-label="Source"
      class="cm:h-8 cm:w-auto cm:max-w-64 cm:font-medium"
      value={selected}
      disabled={!data}
      onchange={(event) => {
        filter = event.currentTarget.value;
        copied = false;
        notice = '';
      }}
    >
      <option value="">All sources</option>
      <option value="standard">ClickMan standard events</option>
      {#if groups.some((group) => group.confirmed)}<option value="confirmed"
          >Confirmed events</option
        >{/if}
      {#each data?.project.catalogs ?? [] as catalog (catalog.source)}<option
          value="source:{catalog.source}">{catalog.source}</option
        >{/each}
    </select>
    <Button variant="secondary" size="sm" disabled={!data} onclick={copy}
      >{copied ? 'Copied' : 'Copy as Markdown'}</Button
    >
  </div>
</div>
{#if notice || query.error}<div role="alert" class="cm-error cm:mb-4">
    {notice || errorMessage(query.error)}
  </div>{/if}
{#if data}
  <div class="cm:grid cm:gap-4">
    {#if !data.project.catalogs.length && !selected}<p class="cm-surface cm-empty">
        No source catalogs yet. A project admin saves the catalog of each source with the
        <code>saveCatalog</code> GraphQL mutation.
      </p>{/if}
    {#if !selected && undeclared.length}<Panel
        title="Undeclared events"
        label="Undeclared events"
        note="Seen in the last 30 days, but no catalog of this project declares them."
      >
        <div class="cm-flush">
          <table>
            <thead
              ><tr
                ><th>Event</th><th class="cm:text-right">Events</th><th class="cm:text-right"
                  >Users</th
                ></tr
              ></thead
            ><tbody
              >{#each undeclared as total (total.event)}<tr
                  ><td class="cm:font-mono cm:text-xs">{total.event}</td><td class="cm:text-right"
                    >{number(total.events)}</td
                  ><td class="cm:text-right">{number(total.actors)}</td></tr
                >{/each}</tbody
            >
          </table>
        </div>
      </Panel>{/if}
    {#each shown as group (key(group))}
      {@const title = group.source ?? 'ClickMan standard events'}
      <Panel
        {title}
        label={title}
        note={group.confirmed
          ? 'Reported by the application server. Available as campaign triggers for actions that require confirmation.'
          : group.savedAt
            ? `Source catalog · saved ${new Date(group.savedAt).toLocaleString()}`
            : "Recorded by ClickMan's SDKs themselves. A source catalog cannot redeclare them."}
      >
        {#each group.events as event (event.name)}
          <section
            aria-label={event.name}
            class="cm-panel-body cm:grid cm:gap-3 cm:border-t cm:border-line cm:pt-4"
          >
            <div>
              <div class="cm:flex cm:flex-wrap cm:items-center cm:gap-2">
                <h3 class="cm:font-mono">{event.name}</h3>
                {#if group.source === null}<span
                    class="cm:rounded-md cm:bg-brand-light cm:px-1.5 cm:text-xs cm:font-medium cm:text-brand"
                    >ClickMan</span
                  >{/if}
                {#if observed && !group.confirmed}<span class="cm:text-xs cm:text-muted"
                    >{seen.has(event.name)
                      ? `${number(seen.get(event.name) ?? 0)} in the last 30 days`
                      : 'Not seen in the last 30 days'}</span
                  >{/if}
              </div>
              {#if event.description}<p class="cm-note">{event.description}</p>{/if}
            </div>
            {#if event.properties.length}
              <!-- svelte-ignore a11y_no_noninteractive_tabindex (The named scroll region needs keyboard focus to expose off-screen columns.) -->
              <div
                class="cm:overflow-x-auto cm:rounded-lg cm:border cm:border-line"
                role="region"
                aria-label="{event.name} properties"
                tabindex="0"
              >
                <table class="cm:min-w-[640px]">
                  <thead
                    ><tr
                      ><th class="cm:w-1/5">Property</th><th class="cm:w-24">Type</th><th
                        class="cm:w-1/5">Values</th
                      ><th class="cm:w-24">Required</th><th>Description</th></tr
                    ></thead
                  ><tbody
                    >{#each event.properties as property (property.name)}
                      {@const values = allowed(property)}<tr
                        ><td class="cm:font-mono cm:text-xs">{property.name}</td><td
                          class="cm:text-muted">{property.type}</td
                        ><td
                          >{#if Array.isArray(values)}<ul
                              class="cm:flex cm:flex-wrap cm:gap-x-2 cm:gap-y-1"
                            >
                              {#each values as value, i (i)}<li>
                                  <code
                                    class="cm:rounded-md cm:border cm:border-line cm:bg-canvas cm:px-1.5 cm:font-mono cm:text-xs"
                                    >{value}</code
                                  >
                                </li>{/each}
                            </ul>{:else}<span class="cm:text-muted">{values}</span>{/if}</td
                        ><td class={property.required ? '' : 'cm:text-muted'}
                          >{property.required ? 'required' : 'optional'}</td
                        ><td>{property.description}</td></tr
                      >{/each}</tbody
                  >
                </table>
              </div>{:else}<p class="cm:text-muted">No properties.</p>{/if}
          </section>
        {:else}<p class="cm-empty cm:border-t cm:border-line">This catalog declares no events.</p>
        {/each}
      </Panel>
    {/each}
  </div>
{:else if !query.error}<p role="status" class="cm-empty">Loading events…</p>{/if}
