<script lang="ts">
  import { untrack } from 'svelte';
  import { createQuery, createMutation } from 'cachebay/svelte';
  import { Button } from './ui/index';
  import {
    ProjectsDocument,
    DashboardAccessDocument,
    AnalyticsDocument,
    RefreshAnalyticsDocument,
    type ProjectsQuery,
    type DashboardAccessQuery,
    type AnalyticsQuery,
    type AnalyticsQueryVariables,
    type RefreshAnalyticsMutation,
    type RefreshAnalyticsMutationVariables,
  } from './graphql/generated';
  import { dataOrThrow, errorMessage } from './graphql/errors';
  import { pollVisible } from './graphql/poll.svelte';
  import {
    clickmanSections,
    type ClickmanRoute,
    type ClickmanSection,
    type ClickmanWorkspaceProps,
  } from './types';
  import SegmentsScreen from './segments/SegmentsScreen.svelte';
  import type { ActiveDay, Cohort, EventTotal, FunnelReport, Settings } from './reports';
  import ProjectForm from './projects/ProjectForm.svelte';
  import OverviewScreen from './overview/OverviewScreen.svelte';
  import RetentionScreen from './retention/RetentionScreen.svelte';
  import FunnelsScreen from './funnels/FunnelsScreen.svelte';
  import EventsScreen from './events/EventsScreen.svelte';
  import SettingsScreen from './settings/SettingsScreen.svelte';

  let {
    route,
    onnavigate,
    createWebhook,
    createDestination,
    allowAccessKeys,
    maxRetentionDays,
  }: Omit<ClickmanWorkspaceProps, 'client'> = $props();
  const sectionNames: Record<ClickmanSection, string> = {
    overview: 'Overview',
    retention: 'Retention',
    funnels: 'Funnels',
    segments: 'Segments',
    events: 'Events',
    settings: 'Settings',
  };
  const projectsQuery = createQuery<ProjectsQuery>({ query: ProjectsDocument });
  // Permissions can arrive while a slow project list is still loading.
  const accessQuery = createQuery<DashboardAccessQuery>({ query: DashboardAccessDocument });
  const analytics = createQuery<AnalyticsQuery, AnalyticsQueryVariables>({
    query: AnalyticsDocument,
    variables: () => ({ id: route.projectId ?? '' }),
    enabled: () => !!route.projectId,
  });
  const refresh = createMutation<RefreshAnalyticsMutation, RefreshAnalyticsMutationVariables>({
    query: RefreshAnalyticsDocument,
  });
  let notice = $state('');
  let adding = $state(false);
  let creating = $state(false);
  let refreshing = $state(false);
  const projects = $derived(projectsQuery.data?.projects.edges.map((edge) => edge.node) ?? []);
  const canCreate = $derived(accessQuery.data?.viewer.canCreateProjects ?? false);
  // Cachebay can keep the previous response while fetching new variables.
  const project = $derived(
    analytics.data?.project.id === route.projectId ? analytics.data.project : undefined,
  );
  const current = $derived(project ?? projects.find((item) => item.id === route.projectId));
  const sections = $derived(
    clickmanSections.filter((section) => section !== 'settings' || current?.canAdmin),
  );
  const reports = $derived(project?.reports ?? []);
  const days = $derived(
    (
      reports.find((report) => report.key === 'actives')?.result as
        { days?: ActiveDay[] } | undefined
    )?.days ?? [],
  );
  const cohorts = $derived(
    (
      reports.find((report) => report.key === 'retention')?.result as
        { cohorts?: Cohort[] } | undefined
    )?.cohorts ?? [],
  );
  const events = $derived(
    (
      reports.find((report) => report.key === 'events')?.result as
        { events?: EventTotal[] } | undefined
    )?.events ?? [],
  );
  const funnels = $derived(
    reports
      .filter((report) => report.key.startsWith('funnel:'))
      .map((report) => report.result as FunnelReport),
  );
  const computed = $derived(reports[0]?.computedAt);

  async function navigate(next: ClickmanRoute) {
    notice = '';
    try {
      await onnavigate(next);
    } catch (cause) {
      notice = errorMessage(cause);
    }
  }
  $effect(() => {
    if (!route.projectId && !creating && projects.length) {
      const next = { projectId: projects[0].id, section: route.section };
      untrack(() => {
        void navigate(next);
      });
    }
  });
  pollVisible(
    analytics,
    () => !!route.projectId,
    (cause) => {
      notice = errorMessage(cause);
    },
  );

  // `creating` is the form's busy flag: it lasts until the new project is shown, so the
  // form stays mounted through this and a failed refresh keeps its error there.
  async function created(id: string) {
    await projectsQuery.refetch();
    if (projectsQuery.error) throw projectsQuery.error;
    await onnavigate({ projectId: id, section: 'overview' });
    adding = false;
  }
  async function reloadAnalytics() {
    await analytics.refetch();
    if (analytics.error) throw analytics.error;
  }
  async function updateReports() {
    if (!route.projectId || refreshing) return;
    refreshing = true;
    notice = '';
    try {
      dataOrThrow(await refresh.execute({ projectId: route.projectId }));
      await reloadAnalytics();
    } catch (cause) {
      notice = errorMessage(cause);
    } finally {
      refreshing = false;
    }
  }
</script>

{#if projectsQuery.error}<div role="alert" class="cm-error cm:mb-4">
    {errorMessage(projectsQuery.error)}
  </div>{/if}
{#if accessQuery.error && (!projectsQuery.error || errorMessage(accessQuery.error) !== errorMessage(projectsQuery.error))}<div
    role="alert"
    class="cm-error cm:mb-4"
  >
    {errorMessage(accessQuery.error)}
  </div>{/if}
{#if notice}<div role="alert" class="cm-error cm:mb-4">{notice}</div>{/if}
{#if projects.length}
  <div class="cm:mb-2 cm:flex cm:flex-wrap cm:items-center cm:gap-2">
    <select
      aria-label="Project"
      class="cm:h-8 cm:w-auto cm:max-w-64 cm:font-medium"
      value={route.projectId ?? ''}
      disabled={creating}
      onchange={(event) => {
        void navigate({ projectId: event.currentTarget.value, section: route.section });
      }}
    >
      {#if !route.projectId}<option value="" disabled>Choose a project</option>{/if}
      {#each projects as item (item.id)}<option value={item.id}>{item.name}</option>{/each}
    </select>
    {#if canCreate}<Button
        variant="ghost"
        size="sm"
        disabled={creating}
        aria-expanded={adding}
        onclick={() => (adding = !adding)}>+ New project</Button
      >{/if}
    {#if route.projectId}<div class="cm:ml-auto cm:flex cm:items-center cm:gap-3">
        <span class="cm:text-xs cm:text-muted"
          >{computed
            ? `Updated ${new Date(computed).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}`
            : 'Waiting for the first report'}</span
        >{#if current?.canAdmin}<Button
            variant="secondary"
            size="sm"
            disabled={refreshing}
            onclick={updateReports}
            ><svg
              aria-hidden="true"
              viewBox="0 0 16 16"
              fill="none"
              stroke="currentColor"
              stroke-width="1.5"
              stroke-linecap="round"
              stroke-linejoin="round"
              class="cm:size-3.5 cm:text-muted {refreshing ? 'cm:animate-spin' : ''}"
              ><path d="M13.5 8a5.5 5.5 0 1 1-1.6-3.9M13.5 2.5v2.6h-2.6" /></svg
            >{refreshing ? 'Updating…' : 'Refresh reports'}</Button
          >{/if}
      </div>{/if}
  </div>
{/if}
{#if canCreate && (adding || creating || (projectsQuery.data && !projects.length))}
  <ProjectForm
    bind:busy={creating}
    oncreated={created}
    oncancel={projects.length ? () => (adding = false) : undefined}
  />
{/if}

{#if route.projectId}
  <nav aria-label="Analytics sections" class="cm-tabs cm:mb-5">
    {#each sections as section (section)}
      <button
        type="button"
        class="cm-tab"
        class:active={route.section === section}
        aria-current={route.section === section ? 'page' : undefined}
        onclick={() => {
          void navigate({ projectId: route.projectId, section });
        }}>{sectionNames[section]}</button
      >
    {/each}
  </nav>
  {#if analytics.error}<div role="alert" class="cm-error cm:mb-4">
      {errorMessage(analytics.error)}
    </div>{/if}
  {#if !project && !analytics.error}<div role="status" class="cm-empty">Loading analytics…</div>
  {:else if project}
    {#if route.section === 'overview'}<OverviewScreen {days} {events} />
    {:else if route.section === 'retention'}<RetentionScreen {cohorts} />
    {:else if route.section === 'funnels'}{#key route.projectId}<FunnelsScreen
          projectId={route.projectId}
          canAdmin={current?.canAdmin ?? false}
          definitions={project.funnels}
          reports={funnels}
          onchanged={reloadAnalytics}
        />{/key}
    {:else if route.section === 'segments'}{#key route.projectId}<SegmentsScreen
          projectId={route.projectId}
          canAdmin={current?.canAdmin ?? false}
          funnels={project.funnels}
          {createWebhook}
        />{/key}
    {:else if route.section === 'events'}{#key route.projectId}<EventsScreen
          projectId={route.projectId}
          projectName={project.name}
          observed={reports.some((report) => report.key === 'events') ? events : undefined}
        />{/key}
    {:else if route.section === 'settings'}
      {#if current?.canAdmin}{#key route.projectId}<SettingsScreen
            projectId={route.projectId}
            settings={project.settings as Settings}
            onchanged={reloadAnalytics}
            {createDestination}
            {allowAccessKeys}
            {maxRetentionDays}
          />{/key}
      {:else}<div class="cm-surface cm-panel-head">
          <div>
            <h2>Project administrator access required.</h2>
            <p class="cm-note">You can view reports for this project.</p>
          </div>
        </div>{/if}
    {/if}
  {/if}
{:else if projectsQuery.data && !projects.length && accessQuery.data}
  {#if !canCreate}<div class="cm-empty">No accessible projects.</div>{/if}
{:else if !projectsQuery.data && !projectsQuery.error}<div role="status" class="cm-empty">
    Loading projects…
  </div>{/if}
