<script lang="ts">
  import { onMount } from 'svelte';
  import { getCachebay } from 'cachebay/svelte';
  import { Button } from '../ui/index';
  import { dataOrThrow, errorMessage } from '../graphql/errors';
  import {
    AnalyticsRefreshDocument,
    RequestAnalyticsRefreshDocument,
    type AnalyticsRefreshQuery,
    type AnalyticsRefreshQueryVariables,
    type RequestAnalyticsRefreshMutation,
    type RequestAnalyticsRefreshMutationVariables,
    type RefreshStatus,
  } from '../graphql/generated';

  let {
    projectId,
    reportTime,
    oncomplete,
  }: { projectId: string; reportTime?: string; oncomplete: () => Promise<void> } = $props();
  const client = getCachebay();
  let jobId = $state('');
  let status = $state<RefreshStatus>();
  let message = $state('');
  let busy = $state(false);
  let mounted = false;
  let timer: ReturnType<typeof setTimeout>;
  const active = $derived(status === 'PENDING' || status === 'RUNNING');
  const key = $derived(`clickman.analyticsRefresh.${projectId}`);

  function remember(id: string) {
    jobId = id;
    try {
      if (id) sessionStorage.setItem(key, id);
      else sessionStorage.removeItem(key);
    } catch {
      // Some embedding hosts disable browser storage. Poll this request in memory.
    }
  }

  function schedule() {
    clearTimeout(timer);
    if (mounted && document.visibilityState === 'visible') timer = setTimeout(check, 1500);
  }

  async function received(job: RequestAnalyticsRefreshMutation['requestAnalyticsRefresh']) {
    if (!mounted) return;
    status = job.status;
    remember(job.id);
    if (job.status === 'COMPLETED') {
      await oncomplete();
      if (mounted) remember('');
    } else if (job.status === 'FAILED') {
      message = job.error || 'Report refresh failed.';
    } else {
      schedule();
    }
  }

  async function check() {
    if (!mounted || busy || !jobId) return;
    busy = true;
    message = '';
    try {
      const { analyticsRefresh: job } = dataOrThrow<AnalyticsRefreshQuery>(
        await client.executeQuery<AnalyticsRefreshQuery, AnalyticsRefreshQueryVariables>({
          query: AnalyticsRefreshDocument,
          variables: { projectId, id: jobId },
          cachePolicy: 'network-only',
        }),
      );
      if (!mounted) return;
      if (job) await received(job);
      else {
        remember('');
        status = 'FAILED';
        message = 'This refresh is no longer available.';
      }
    } catch (cause) {
      if (mounted) message = errorMessage(cause);
    } finally {
      busy = false;
    }
  }

  async function request() {
    if (busy) return;
    if (message && jobId && status !== 'FAILED') {
      await check();
      return;
    }
    busy = true;
    message = '';
    try {
      const data = dataOrThrow<RequestAnalyticsRefreshMutation>(
        await client.executeMutation<
          RequestAnalyticsRefreshMutation,
          RequestAnalyticsRefreshMutationVariables
        >({
          query: RequestAnalyticsRefreshDocument,
          variables: { projectId },
        }),
      );
      await received(data.requestAnalyticsRefresh);
    } catch (cause) {
      if (mounted) message = errorMessage(cause);
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    mounted = true;
    try {
      jobId = sessionStorage.getItem(key) ?? '';
    } catch {
      // Polling also works without persistence.
    }
    const resume = () => {
      clearTimeout(timer);
      if (document.visibilityState === 'visible' && jobId && !message && status !== 'FAILED')
        void check();
    };
    resume();
    document.addEventListener('visibilitychange', resume);
    return () => {
      mounted = false;
      clearTimeout(timer);
      document.removeEventListener('visibilitychange', resume);
    };
  });
</script>

{#if message}
  <span role="alert" class="cm-error cm:text-xs">{message}</span>
{:else}
  <span
    role={status ? 'status' : undefined}
    aria-label={status ? 'Report refresh' : undefined}
    class="cm:text-xs cm:text-muted"
  >
    {status === 'PENDING'
      ? 'Refresh queued'
      : status === 'RUNNING'
        ? 'Refreshing reports…'
        : reportTime
          ? `Reports updated at ${reportTime}`
          : status === 'COMPLETED'
            ? 'Reports updated'
            : 'Waiting for the first report'}
  </span>
{/if}
<Button variant="secondary" size="sm" disabled={busy || (active && !message)} onclick={request}>
  {status === 'FAILED'
    ? 'Retry refresh'
    : message && jobId
      ? 'Check refresh status'
      : 'Refresh reports'}
</Button>
