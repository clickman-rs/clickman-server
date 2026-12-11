import { readFileSync } from 'node:fs';
import { execFileSync, spawn, type ChildProcess } from 'node:child_process';
import { once } from 'node:events';
import { test, expect, type APIRequestContext, type Page } from '@playwright/test';
const root = process.env.CLICKMAN_TEST_ADMIN_TOKEN ?? 'clickman-ui-test-root-token-32-bytes-long';
/** The project the workspace shows: the one its picker has selected. */
const shownProject = (page: Page) =>
  page.getByLabel('Project', { exact: true }).locator('option:checked');

let worker: ChildProcess | undefined;
function startWorker() {
  const binary = process.env.CLICKMAN_TEST_REFRESH_WORKER;
  if (binary) worker = spawn(binary, [], { stdio: 'inherit' });
}
async function stopWorker() {
  if (!worker || worker.exitCode !== null || worker.signalCode) return;
  const stopped = once(worker, 'exit');
  worker.kill('SIGTERM');
  const timer = setTimeout(() => worker?.kill('SIGKILL'), 8000);
  try {
    await stopped;
  } finally {
    clearTimeout(timer);
  }
}
test.beforeAll(startWorker);
test.afterAll(stopWorker);

test('segments preserve paused state when edited and accept a scoped Zapier webhook', async ({
  page,
  request,
}) => {
  const id = await project(request, 'Segment browser contract');
  await page.goto(`projects/${id}/segments`);
  await page.getByLabel('Access token').fill(root);
  await page.getByRole('button', { name: 'Open dashboard' }).click();
  await page.getByRole('button', { name: '+ New segment', exact: true }).click();
  await page.getByLabel('Name', { exact: true }).fill('Checkout interest');
  await page.getByLabel('Key', { exact: true }).fill('interest');
  await page.getByLabel('Event', { exact: true }).fill('checkout_started');
  await page.getByRole('button', { name: 'Save segment', exact: true }).click();
  const row = page.getByRole('row', { name: /Checkout interest/ });
  await expect(row).toContainText('Active');
  await row.getByRole('button', { name: 'Pause', exact: true }).click();
  await expect(row).toContainText('Paused');
  await row.getByRole('button', { name: 'Edit', exact: true }).click();
  await page.getByLabel('Name', { exact: true }).fill('Checkout interest renamed');
  await page.getByRole('button', { name: 'Save segment', exact: true }).click();
  await expect(page.getByRole('row', { name: /Checkout interest renamed/ })).toContainText(
    'Paused',
  );
  await page.getByRole('button', { name: '+ New webhook' }).click();
  await page.getByRole('button', { name: /^Segment Select/ }).click();
  await page.getByRole('button', { name: 'Checkout interest renamed', exact: true }).click();
  await page.getByLabel('Webhook name').fill('Browser Zapier');
  await page.getByRole('combobox', { name: 'Receiver', exact: true }).selectOption('zapier');
  await page
    .getByLabel('Endpoint URL')
    .fill('https://hooks.zapier.com/hooks/catch/fixture/fixture/');
  await page
    .getByLabel('Signing secret environment reference')
    .fill(`CLICKMAN_${id.replaceAll('-', '').toUpperCase()}_SIGNING`);
  await page.getByRole('button', { name: 'Add webhook', exact: true }).click();
  await expect(page.getByText('Browser Zapier · zapier · Active', { exact: true })).toBeVisible();
  const result = await rootGraphql(
    request,
    'query($id:UUID!){project(id:$id){segments{enabled name} webhooks{kind config}}}',
    { id },
  );
  expect(result.project.segments[0].enabled).toBe(false);
  expect(result.project.webhooks[0].kind).toBe('zapier');
});

async function rootGraphql(request: APIRequestContext, query: string, variables = {}) {
  const response = await request.post('graphql', {
    headers: { authorization: `Bearer ${root}` },
    data: { query, variables },
  });
  expect(response.ok()).toBe(true);
  const result = await response.json();
  expect(result.errors).toBeUndefined();
  return result.data;
}

async function project(request: APIRequestContext, name: string): Promise<string> {
  const data = await rootGraphql(
    request,
    'mutation($slug:String!,$name:String!){createProject(slug:$slug,name:$name){id}}',
    { slug: `browser-${crypto.randomUUID()}`, name },
  );
  return data.createProject.id;
}

test('the embedded host processes refresh with its own worker', async ({ page, request }) => {
  test.skip(process.env.CLICKMAN_BASE_PATH !== '/analytics', 'Requires the embedded example');
  const projectId = await project(request, 'Embedded refresh');
  await page.goto(`projects/${projectId}/overview`);
  await page.getByLabel('Access token').fill(root);
  await page.getByRole('button', { name: 'Open dashboard' }).click();
  const refresh = page.getByRole('button', { name: 'Refresh reports', exact: true });
  await refresh.click();
  await expect(page.getByRole('status')).toHaveText(/^Reports updated/, { timeout: 20_000 });
  await expect(refresh).toBeEnabled();
  const { project: refreshed } = await rootGraphql(
    request,
    'query($id:UUID!){project(id:$id){reports{key}}}',
    { id: projectId },
  );
  expect(refreshed.reports.map((report: { key: string }) => report.key)).toContain('events');
});

test('queued refresh survives reopening and joins a second operator request', async ({
  page,
  request,
}) => {
  test.skip(!worker, 'Requires the isolated worker started by scripts/test-browser');
  const projectId = await project(request, 'Refresh queue');
  await page.goto(`projects/${projectId}/overview`);
  await page.getByLabel('Access token').fill(root);
  await page.getByRole('button', { name: 'Open dashboard' }).click();
  const refresh = page.getByRole('button', { name: 'Refresh reports', exact: true });
  await expect(refresh).toBeEnabled();
  await stopWorker();
  try {
    const receipt = page.waitForResponse(
      (response) =>
        response.request().method() === 'POST' &&
        response.request().postDataJSON()?.operationName === 'RequestAnalyticsRefresh',
    );
    await refresh.click();
    const { id, status } = (await (await receipt).json()).data.requestAnalyticsRefresh;
    expect(status).toBe('PENDING');
    const second = await rootGraphql(
      request,
      'mutation($projectId:UUID!){requestAnalyticsRefresh(projectId:$projectId){id status}}',
      { projectId },
    );
    expect(second.requestAnalyticsRefresh).toEqual({ id, status });
    await expect(page.getByRole('status')).toHaveText('Refresh queued');
    await page.reload();
    await expect(page.getByRole('status')).toHaveText('Refresh queued');
    await expect(refresh).toBeDisabled();
  } finally {
    startWorker();
  }
  await expect(page.getByRole('status')).toHaveText(/^Reports updated/, { timeout: 20_000 });
  await expect(refresh).toBeEnabled();
  const legacy = await rootGraphql(
    request,
    'mutation($projectId:UUID!){ready:refreshAnalytics(projectId:$projectId)}',
    { projectId },
  );
  expect(legacy.ready).toBe(true);
  const result = await rootGraphql(
    request,
    'query($projectId:UUID!){project(id:$projectId){reports{key}}}',
    { projectId },
  );
  expect(result.project.reports.map((report: { key: string }) => report.key)).toContain('events');
});

test('readers see stopped segment work and the operator can retry its batch', async ({
  page,
  request,
}) => {
  const db = process.env.CLICKMAN_CAMPAIGN_TEST_DATABASE_URL;
  test.skip(!db || !worker, 'Requires the isolated standalone database');
  if (!db || !new URL(db).pathname.startsWith('/ferment_hypr_api_test_'))
    throw Error('Expected owned database');
  const id = await project(request, 'Segment worker status');
  const batch = crypto.randomUUID();
  await stopWorker();
  try {
    execFileSync('psql', [
      db,
      '-v',
      'ON_ERROR_STOP=1',
      '-qc',
      `INSERT INTO clickman_worker_jobs(project_id,kind,lane,id,lease,lease_until,attempts,next_at,error)
       VALUES('${id}','lane','build','${batch}',gen_random_uuid(),now(),5,NULL,'Segment rebuild stopped.')`,
    ]);
    const issued = await rootGraphql(
      request,
      'mutation($id:UUID!){issueAccessKey(projectId:$id,name:"Observer",role:READER){token}}',
      { id },
    );
    const headers = { authorization: `Bearer ${issued.issueAccessKey.token}` };
    const status = await request.post('graphql', {
      headers,
      data: {
        query: 'query($id:UUID!){segmentWorkerStatus(projectId:$id){failures{id}}}',
        variables: { id },
      },
    });
    expect((await status.json()).data.segmentWorkerStatus.failures).toEqual([{ id: batch }]);
    const denied = await request.post('graphql', {
      headers,
      data: {
        query: 'mutation($id:UUID!,$batch:UUID!){retrySegmentBatch(projectId:$id,id:$batch)}',
        variables: { id, batch },
      },
    });
    expect((await denied.json()).errors[0].extensions.code).toBe('FORBIDDEN');
    await page.goto(`projects/${id}/segments`);
    await page.getByLabel('Access token').fill(root);
    await page.getByRole('button', { name: 'Open dashboard' }).click();
    const issue = page.getByRole('alert').filter({ hasText: 'Segment rebuild stopped.' });
    await expect(issue).toContainText('5 attempts');
    await page.getByRole('button', { name: 'Retry', exact: true }).click();
    await expect(issue).toHaveCount(0);
    const result = await rootGraphql(
      request,
      'query($id:UUID!){segmentWorkerStatus(projectId:$id){failures{id}}}',
      { id },
    );
    expect(result.segmentWorkerStatus.failures).toEqual([]);
  } finally {
    startWorker();
  }
});

test('segment edits preserve alternative events and missing-event property filters', async ({
  page,
  request,
}) => {
  const id = await project(request, 'Segment edit contract');
  const definition = {
    key: 'abandoned_paid',
    name: 'Paid checkout without completion',
    rule: {
      kind: 'inactive_after',
      entry: { event: ['checkout_started', 'checkout_resumed'], where: { plan: 'paid' } },
      absent: { event: ['purchase', 'subscription_started'], where: { currency: ['USD', 'EUR'] } },
      after: '24h',
      range: '30d',
    },
  };
  const saved = await rootGraphql(
    request,
    'mutation($id:UUID!,$definition:JSON!){saveSegment(projectId:$id,definition:$definition){definition}}',
    { id, definition },
  );
  await page.goto(`projects/${id}/segments`);
  await page.getByLabel('Access token').fill(root);
  await page.getByRole('button', { name: 'Open dashboard' }).click();
  await page
    .getByRole('row', { name: /Paid checkout without completion/ })
    .getByRole('button', { name: 'Edit', exact: true })
    .click();
  await page.getByLabel('Name', { exact: true }).fill('Renamed paid checkout');
  await page.getByRole('button', { name: 'Save segment', exact: true }).click();
  await expect(page.getByRole('row', { name: /Renamed paid checkout/ })).toBeVisible();
  const result = await rootGraphql(
    request,
    'query($id:UUID!){project(id:$id){segments{definition}}}',
    { id },
  );
  expect(result.project.segments[0].definition.rule).toEqual(saved.saveSegment.definition.rule);
});

test('new segment drafts do not inherit backfill or conditions from an edited segment', async ({
  page,
  request,
}) => {
  const id = await project(request, 'New segment draft contract');
  await rootGraphql(
    request,
    'mutation($id:UUID!,$definition:JSON!){saveSegment(projectId:$id,definition:$definition,fireExisting:true){id}}',
    {
      id,
      definition: {
        key: 'existing',
        name: 'Existing backfill audience',
        rule: {
          kind: 'event',
          filter: { event: 'purchase', where: { plan: 'paid' } },
          range: '30d',
        },
      },
    },
  );
  await page.goto(`projects/${id}/segments`);
  await page.getByLabel('Access token').fill(root);
  await page.getByRole('button', { name: 'Open dashboard' }).click();
  await page
    .getByRole('row', { name: /Existing backfill audience/ })
    .getByRole('button', { name: 'Edit', exact: true })
    .click();
  await expect(page.getByLabel('Emit entry events', { exact: false })).toBeChecked();
  await page.getByRole('button', { name: 'Cancel', exact: true }).click();
  await page.getByRole('button', { name: '+ New segment', exact: true }).click();
  await expect(page.getByLabel('Emit entry events', { exact: false })).not.toBeChecked();
  await expect(page.getByLabel('Event', { exact: true })).toHaveValue('');
  await expect(page.getByLabel('Property filters (JSON, optional)', { exact: true })).toHaveValue(
    '',
  );
});

test('funnel editing preserves alternatives, literal event names and property filters', async ({
  page,
  request,
}) => {
  const id = await project(request, 'Funnel editor contract');
  const definition = {
    key: 'purchase',
    name: 'Purchase before edit',
    window: '24h',
    range: '30d',
    breakdown: 'plan',
    steps: [
      { event: ['checkout_started', 'checkout_resumed'], where: { plan: ['paid', 'trial'] } },
      { event: ' purchase,completed ', where: { currency: 'USD' } },
    ],
  };
  const saved = await rootGraphql(
    request,
    'mutation($id:UUID!,$definition:JSON!){saveFunnel(projectId:$id,definition:$definition){definition}}',
    { id, definition },
  );
  await page.goto(`projects/${id}/funnels`);
  await page.getByLabel('Access token').fill(root);
  await page.getByRole('button', { name: 'Open dashboard' }).click();
  await page
    .getByRole('region', { name: 'Purchase before edit', exact: true })
    .getByRole('button', { name: 'Edit', exact: true })
    .click();
  await page.getByLabel('Name', { exact: true }).fill('Purchase after edit');
  await page.getByRole('button', { name: 'Save funnel', exact: true }).click();
  await expect(
    page.getByRole('heading', { name: 'Purchase after edit', exact: true }),
  ).toBeVisible();
  const result = await rootGraphql(
    request,
    'query($id:UUID!){project(id:$id){funnels{definition}}}',
    { id },
  );
  expect(result.project.funnels[0].definition).toEqual({
    ...saved.saveFunnel.definition,
    name: 'Purchase after edit',
  });
});

test('the events page lists standard and declared events and copies them as Markdown', async ({
  page,
  context,
  request,
}) => {
  const id = await project(request, 'Catalog browser contract');
  const { catalog } = JSON.parse(
    readFileSync(new URL('../../../protocol/fixtures/catalog.json', import.meta.url), 'utf8'),
  );
  const saved = await rootGraphql(
    request,
    'mutation($id:UUID!,$source:String!,$catalog:JSON!){saveCatalog(projectId:$id,source:$source,catalog:$catalog){source catalog}}',
    { id, source: 'desktop', catalog },
  );
  expect(saved.saveCatalog.source).toBe('desktop');
  expect(saved.saveCatalog.catalog.events).toEqual(catalog.events);
  const refused = await request.post('graphql', {
    headers: { authorization: `Bearer ${root}` },
    data: {
      query:
        'mutation($id:UUID!,$catalog:JSON!){saveCatalog(projectId:$id,source:"desktop",catalog:$catalog){source}}',
      variables: {
        id,
        catalog: {
          version: 1,
          events: [{ name: 'ExportCompleted', description: 'Done.', properties: [] }],
        },
      },
    },
  });
  expect((await refused.json()).errors?.[0]?.message).toMatch(/^invalid_name/);
  await context.grantPermissions(['clipboard-read', 'clipboard-write']);
  await page.goto(`projects/${id}/events`);
  await page.getByLabel('Access token').fill(root);
  await page.getByRole('button', { name: 'Open dashboard' }).click();
  const standard = page.getByRole('region', { name: 'ClickMan standard events', exact: true });
  const opened = standard.getByRole('region', { name: 'app_opened', exact: true });
  await expect(opened.getByRole('heading', { name: 'app_opened', exact: true })).toBeVisible();
  await expect(opened.getByText('ClickMan', { exact: true })).toBeVisible();
  const desktop = page.getByRole('region', { name: 'desktop', exact: true });
  const exported = desktop.getByRole('region', { name: 'export_completed', exact: true });
  await expect(
    exported.getByRole('heading', { name: 'export_completed', exact: true }),
  ).toBeVisible();
  const row = (name: string) =>
    exported.getByRole('row').filter({ has: page.getByRole('cell', { name, exact: true }) });
  await expect(row('title')).toContainText('free text');
  await expect(row('format')).toContainText('wav');
  await expect(desktop.getByRole('region', { name: 'project_created', exact: true })).toContainText(
    'No properties.',
  );
  const source = page.getByRole('combobox', { name: 'Source', exact: true });
  await source.selectOption({ label: 'desktop' });
  await expect(standard).toHaveCount(0);
  await expect(exported).toBeVisible();
  await page.getByRole('button', { name: 'Copy as Markdown', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Copied', exact: true })).toBeVisible();
  const markdown = await page.evaluate(() => navigator.clipboard.readText());
  expect(markdown).toMatch(/^# Catalog browser contract event catalog: desktop\n/);
  expect(markdown).toContain('\n## export_completed\n');
  expect(markdown).toContain(
    '| `title` | string | free text | optional | Title the user gave the export. |',
  );
  expect(markdown).not.toContain('## app_opened');
  await source.selectOption({ label: 'ClickMan standard events' });
  await expect(desktop).toHaveCount(0);
  await expect(opened).toBeVisible();
});

test.beforeEach(async ({ page }) => {
  const errors: string[] = [];
  page.on('pageerror', (error) => errors.push(error.message));
  (page as typeof page & { runtimeErrors: string[] }).runtimeErrors = errors;
});

test.afterEach(async ({ page }) => {
  expect((page as typeof page & { runtimeErrors: string[] }).runtimeErrors).toEqual([]);
});

test('the events page counts observed events and flags undeclared ones', async ({
  page,
  request,
}) => {
  const id = await project(request, 'Catalog observed events');
  const { catalog } = JSON.parse(
    readFileSync(new URL('../../../protocol/fixtures/catalog.json', import.meta.url), 'utf8'),
  );
  await rootGraphql(
    request,
    'mutation($id:UUID!,$catalog:JSON!){saveCatalog(projectId:$id,source:"desktop",catalog:$catalog){source}}',
    { id, catalog },
  );
  await rootGraphql(
    request,
    'mutation($id:UUID!,$settings:JSON!){updateSettings(projectId:$id,settings:$settings){id}}',
    { id, settings: { rotation_lag_seconds: 0 } },
  );
  const { issueWriteKey } = await rootGraphql(
    request,
    'mutation($id:UUID!){issueWriteKey(projectId:$id,source:"desktop"){token}}',
    { id },
  );
  const at = new Date().toISOString();
  const track = (event: string, properties: Record<string, unknown>) => ({
    type: 'track',
    messageId: crypto.randomUUID(),
    timestamp: at,
    event,
    externalId: 'catalog-user',
    properties,
  });
  const response = await request.post('v1/batch', {
    headers: { authorization: `Bearer ${issueWriteKey.token}` },
    data: {
      sentAt: at,
      batch: [
        track('export_completed', { format: 'wav', mode: 'full_mix', tracks: 1 }),
        track('export_completed', { format: 'flac', mode: 'per_track', tracks: 2 }),
        track('legacy_clicked', {}),
      ],
    },
  });
  expect(response.status()).toBe(202);
  await page.goto(`projects/${id}/events`);
  await page.getByLabel('Access token').fill(root);
  await page.getByRole('button', { name: 'Open dashboard' }).click();
  const desktop = page.getByRole('region', { name: 'desktop', exact: true });
  const exported = desktop.getByRole('region', { name: 'export_completed', exact: true });
  await expect(exported).toBeVisible();
  await expect(page.getByRole('region', { name: 'Undeclared events', exact: true })).toHaveCount(0);
  await expect(exported).not.toContainText('in the last 30 days');
  await page.getByRole('button', { name: 'Refresh reports', exact: true }).click();
  const undeclared = page.getByRole('region', { name: 'Undeclared events', exact: true });
  await expect(undeclared.getByRole('cell', { name: 'legacy_clicked', exact: true })).toBeVisible();
  await expect(undeclared.getByRole('cell', { name: 'export_completed', exact: true })).toHaveCount(
    0,
  );
  await expect(exported).toContainText('2 in the last 30 days');
  await expect(desktop.getByRole('region', { name: 'project_created', exact: true })).toContainText(
    'Not seen in the last 30 days',
  );
  await page
    .getByRole('combobox', { name: 'Source', exact: true })
    .selectOption({ label: 'desktop' });
  await expect(undeclared).toHaveCount(0);
});

test('create a project, issue a source key, ingest events and see reports', async ({
  page,
  request,
}) => {
  const name = `Browser project ${Date.now()}`;
  await page.goto('./');
  await page.getByLabel('Access token').fill(root);
  await page.getByRole('button', { name: 'Open dashboard' }).click();
  await page.getByRole('button', { name: '+ New project' }).click();
  await page.getByLabel('Project name').fill(name);
  await page.getByLabel('Project slug').fill(`browser-${Date.now()}`);
  await page.getByRole('button', { name: 'Create project', exact: true }).click();
  await expect(shownProject(page)).toHaveText(name);
  const projectId = await page.getByLabel('Project', { exact: true }).inputValue();
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByLabel('Source name').fill('browser');
  await page.getByRole('button', { name: 'Create write key' }).click();
  await expect(page.getByLabel('New key')).toHaveValue(/^cmw_/);
  const key = await page.getByLabel('New key').inputValue();
  await page.getByRole('button', { name: 'Processing', exact: true }).click();
  await page.getByLabel('Processing delay (seconds)').fill('0');
  await page.getByRole('button', { name: 'Save settings', exact: true }).click();
  await expect(page.getByRole('status')).toContainText('Project settings saved');
  const at = new Date().toISOString();
  const response = await request.post('v1/batch', {
    headers: { authorization: `Bearer ${key}` },
    data: {
      sentAt: at,
      batch: [
        {
          type: 'track',
          messageId: crypto.randomUUID(),
          timestamp: new Date(Date.now() - 1000).toISOString(),
          event: 'browser_export_started',
          externalId: 'browser-user',
          properties: { format: 'mp4' },
        },
        {
          type: 'track',
          messageId: crypto.randomUUID(),
          timestamp: at,
          event: 'browser_export',
          externalId: 'browser-user',
          properties: { format: 'mp4' },
        },
      ],
    },
  });
  expect(response.status()).toBe(202);
  await page.getByRole('button', { name: 'Overview', exact: true }).click();
  await page.getByRole('button', { name: 'Refresh reports', exact: true }).click();
  await expect(page.getByRole('cell', { name: 'browser_export', exact: true })).toBeVisible();
  expect(await page.getByLabel('Project', { exact: true }).inputValue()).toBe(projectId);
  await page.getByRole('button', { name: 'Funnels', exact: true }).click();
  await page.getByRole('button', { name: '+ New funnel' }).click();
  await page.getByLabel('Name', { exact: true }).fill('Export conversion');
  await page.getByLabel('Key', { exact: true }).fill('export');
  await page.getByLabel('Event name').nth(0).fill('browser_export_started');
  await page.getByLabel('Event name').nth(1).fill('browser_export');
  await page.getByLabel('Property filters (optional)').nth(1).fill('{"format":"mp4"}');
  await page.getByLabel('Breakdown property (optional)').fill('format');
  await page.getByRole('button', { name: 'Save funnel', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Export conversion', exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Refresh reports', exact: true }).click();
  await expect(page.getByRole('cell', { name: 'mp4', exact: true })).toBeVisible();
  await expect(page.getByText('100% of entrants', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Overview', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Overview', exact: true })).toHaveAttribute(
    'aria-current',
    'page',
  );
  await page.screenshot({ path: '../../tmp/dashboard-desktop.png', fullPage: true });
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(shownProject(page)).toHaveText(name);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(
    true,
  );
  await page.screenshot({ path: '../../tmp/dashboard-mobile.png', fullPage: true });
  await page.getByRole('button', { name: '+ New project' }).click();
  await page.getByLabel('Project name').fill(`Empty ${name}`);
  await page.getByLabel('Project slug').fill(`empty-${Date.now()}`);
  await page.getByRole('button', { name: 'Create project', exact: true }).click();
  await expect(page.getByText('No events yet.', { exact: false })).toBeVisible();
  await expect(page.getByRole('cell', { name: 'browser_export', exact: true })).toHaveCount(0);
  await page.getByLabel('Project', { exact: true }).selectOption(projectId);
  await expect(page.getByRole('cell', { name: 'browser_export', exact: true })).toBeVisible();
});

test('reader sees only their project and signing out clears the session', async ({
  page,
  request,
}) => {
  async function gql(query: string, variables: Record<string, unknown> = {}) {
    const response = await request.post('graphql', {
      headers: { authorization: `Bearer ${root}` },
      data: { query, variables },
    });
    const result = await response.json();
    expect(result.errors).toBeUndefined();
    return result.data;
  }
  const name = `Reader project ${Date.now()}`;
  const created = await gql(
    'mutation($slug:String!,$name:String!){createProject(slug:$slug,name:$name){id}}',
    { slug: `reader-${Date.now()}`, name },
  );
  const projectId = created.createProject.id;
  const issued = await gql(
    'mutation($id:UUID!){issueAccessKey(projectId:$id,name:"Browser reader",role:READER){token}}',
    { id: projectId },
  );
  await page.goto('./');
  await page.getByLabel('Access token').fill(issued.issueAccessKey.token);
  await page.getByRole('button', { name: 'Open dashboard' }).click();
  await expect(shownProject(page)).toHaveText(name);
  await expect(page.getByRole('button', { name: 'Settings', exact: true })).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Campaigns', exact: true })).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Templates', exact: true })).toHaveCount(0);
  await page.goto(`projects/${projectId}/campaigns/new`);
  await expect(
    page.getByText('Project administrator access required.', { exact: true }),
  ).toBeVisible();
  await expect(page.getByRole('button', { name: 'Save campaign', exact: true })).toHaveCount(0);
  await expect(page.getByRole('button', { name: '+ New project' })).toHaveCount(0);
  await expect(page.getByLabel('Project', { exact: true }).locator('option')).toHaveCount(1);
  await page.getByRole('button', { name: 'Sign out' }).click();
  await expect(page.getByLabel('Access token')).toBeVisible();
  expect(await page.evaluate(() => sessionStorage.getItem('clickman.token'))).toBeNull();
});

test('an invalid access token shows an authentication error', async ({ page }) => {
  await page.goto('./');
  await page.getByLabel('Access token').fill('invalid-test-token');
  await page.getByRole('button', { name: 'Open dashboard' }).click();
  await expect(page.getByRole('alert')).toContainText('This access token was rejected');
  await page.getByRole('button', { name: 'Sign out' }).click();
  await expect(page.getByLabel('Access token')).toBeVisible();
});

test('protected project deep links survive login, reload and browser history', async ({
  page,
  request,
}) => {
  const response = await request.post('graphql', {
    headers: { authorization: `Bearer ${root}` },
    data: {
      query: 'mutation($slug:String!,$name:String!){createProject(slug:$slug,name:$name){id}}',
      variables: { slug: `deep-${Date.now()}`, name: 'Deep-linked project' },
    },
  });
  const result = await response.json();
  expect(result.errors).toBeUndefined();
  const id = result.data.createProject.id;
  await page.goto(`projects/${id}/retention`);
  await page.getByLabel('Access token').fill(root);
  await page.getByRole('button', { name: 'Open dashboard' }).click();
  await expect(shownProject(page)).toHaveText('Deep-linked project');
  await expect(page.getByRole('heading', { name: 'Cohort retention', exact: true })).toBeVisible();
  await expect(page).toHaveURL(new RegExp(`/projects/${id}/retention$`));
  await page.reload();
  await expect(page.getByRole('heading', { name: 'Cohort retention', exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Overview', exact: true }).click();
  await expect(page).toHaveURL(new RegExp(`/projects/${id}/overview$`));
  await page.goBack();
  await expect(page.getByRole('heading', { name: 'Cohort retention', exact: true })).toBeVisible();
  await page.getByRole('link', { name: /clickman$/ }).click();
  await expect(page).toHaveURL(/\/projects\/[0-9a-f-]+\/overview$/);
  await page.goBack();
  await expect(page.getByRole('heading', { name: 'Cohort retention', exact: true })).toBeVisible();
});

test('a source keeps working during rotation and an admin can copy a key after reload', async ({
  page,
  request,
}) => {
  const projectId = await project(request, 'Rotation contract');
  await page.goto(`projects/${projectId}/settings`);
  await page.getByLabel('Access token').fill(root);
  await page.getByRole('button', { name: 'Open dashboard' }).click();
  await page.getByLabel('Source name').fill('desktop');
  await page.getByRole('button', { name: 'Create write key' }).click();
  const issued = page.getByLabel('New key');
  await expect(issued).toHaveValue(/^cmw_/);
  const original = await issued.inputValue();
  const section = page.getByRole('region', { name: 'desktop', exact: true });
  await section.getByRole('button', { name: 'Issue replacement' }).click();
  await expect(issued).not.toHaveValue(original);
  const replacement = await issued.inputValue();
  const {
    project: { writeKeys },
  } = await rootGraphql(request, 'query($id:UUID!){project(id:$id){writeKeys{id hasCopy}}}', {
    id: projectId,
  });
  expect(writeKeys.every((k: { hasCopy: boolean }) => k.hasCopy)).toBe(true);
  const id = writeKeys[0].id;
  await page.reload();
  const row = section
    .locator('div')
    .filter({ has: page.getByText(id.slice(0, 8), { exact: true }) })
    .last();
  await row.getByRole('button', { name: 'Show key' }).click();
  await expect(issued).toHaveValue(original);
  const batch = {
    sentAt: new Date().toISOString(),
    batch: [
      {
        type: 'track',
        event: 'rotated',
        anonymousId: 'rotate-test',
        messageId: crypto.randomUUID(),
      },
    ],
  };
  const ingest = (token: string) =>
    request.post('v1/batch', { headers: { authorization: `Bearer ${token}` }, data: batch });
  expect((await ingest(original)).ok()).toBe(true);
  await row.getByRole('button', { name: 'Revoke', exact: true }).click();
  await section.getByRole('button', { name: 'Confirm revoke' }).click();
  await expect(section.getByText('Revoked keys (1)')).toBeVisible();
  expect((await ingest(original)).ok()).toBe(false);
  expect((await ingest(replacement)).ok()).toBe(true);
  expect(
    (
      await rootGraphql(
        request,
        'mutation($p:UUID!,$id:UUID!){revealWriteKey(projectId:$p,id:$id)}',
        { p: projectId, id },
      )
    ).revealWriteKey,
  ).toBeNull();
});

test('key issuance locks its draft until the updated key list is loaded', async ({
  page,
  request,
}) => {
  const response = await request.post('graphql', {
    headers: { authorization: `Bearer ${root}` },
    data: {
      query: 'mutation($slug:String!,$name:String!){createProject(slug:$slug,name:$name){id}}',
      variables: { slug: `keys-${Date.now()}`, name: 'Key draft project' },
    },
  });
  const result = await response.json();
  expect(result.errors).toBeUndefined();
  const id = result.data.createProject.id;
  await page.goto(`projects/${id}/settings`);
  await page.getByLabel('Access token').fill(root);
  await page.getByRole('button', { name: 'Open dashboard' }).click();
  await page.getByLabel('Source name').fill('frozen-source');
  let releaseMutation!: () => void;
  let capturedMutation!: () => void;
  let releaseRefresh!: () => void;
  let capturedRefresh!: () => void;
  const mutationHeld = new Promise<void>((resolve) => {
    releaseMutation = resolve;
  });
  const mutationReady = new Promise<void>((resolve) => {
    capturedMutation = resolve;
  });
  const refreshHeld = new Promise<void>((resolve) => {
    releaseRefresh = resolve;
  });
  const refreshReady = new Promise<void>((resolve) => {
    capturedRefresh = resolve;
  });
  let refreshArmed = false;
  let refreshCaptured = false;
  await page.route('**/graphql', async (route) => {
    const body = route.request().postDataJSON();
    if (body.operationName === 'IssueWriteKey') {
      const response = await route.fetch();
      capturedMutation();
      await mutationHeld;
      await route.fulfill({ response });
    } else if (body.operationName === 'ProjectAdmin' && refreshArmed && !refreshCaptured) {
      refreshCaptured = true;
      const response = await route.fetch();
      capturedRefresh();
      await refreshHeld;
      await route.fulfill({ response });
    } else await route.continue();
  });
  try {
    await page.getByRole('button', { name: 'Create write key', exact: true }).click();
    await mutationReady;
    await expect(page.getByLabel('Source name')).toBeDisabled();
    refreshArmed = true;
    releaseMutation();
    await refreshReady;
    await expect(page.getByLabel('New key')).toHaveValue(/^cmw_/);
    await expect(page.getByLabel('Source name')).toBeDisabled();
    await expect(
      page.getByRole('button', { name: 'Create write key', exact: true }),
    ).toBeDisabled();
    releaseRefresh();
    await expect(page.getByLabel('Source name')).toBeEnabled();
  } finally {
    releaseMutation();
    releaseRefresh();
    await page.unrouteAll({ behavior: 'wait' });
  }
});

test('a project UUID in uppercase opens the same analytics report', async ({ page, request }) => {
  const id = await project(request, 'Uppercase project link');
  await page.goto(`projects/${id.toUpperCase()}/retention`);
  await page.getByLabel('Access token').fill(root);
  await page.getByRole('button', { name: 'Open dashboard' }).click();
  await expect(shownProject(page)).toHaveText('Uppercase project link');
  await expect(page.getByRole('heading', { name: 'Cohort retention', exact: true })).toBeVisible();
});

test('funnel drafts stay locked and follow-up refresh failures are visible', async ({
  page,
  request,
}) => {
  const id = await project(request, 'Funnel draft project');
  await page.goto(`projects/${id}/funnels`);
  await page.getByLabel('Access token').fill(root);
  await page.getByRole('button', { name: 'Open dashboard' }).click();
  await page.getByRole('button', { name: '+ New funnel' }).click();
  await page.getByLabel('Name', { exact: true }).fill('Locked funnel');
  await page.getByLabel('Key', { exact: true }).fill('locked_funnel');
  await page.getByLabel('Event name').nth(0).fill('started');
  await page.getByLabel('Event name').nth(1).fill('finished');
  let release!: () => void;
  let captured!: () => void;
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  const ready = new Promise<void>((resolve) => {
    captured = resolve;
  });
  let refreshArmed = false;
  await page.route('**/graphql', async (route) => {
    const body = route.request().postDataJSON();
    if (body.operationName === 'SaveFunnel') {
      const response = await route.fetch();
      refreshArmed = true;
      captured();
      await held;
      await route.fulfill({ response });
    } else if (body.operationName === 'Analytics' && refreshArmed) {
      await route.fulfill({ json: { errors: [{ message: 'Test report refresh unavailable' }] } });
    } else await route.continue();
  });
  try {
    await page.getByRole('button', { name: 'Save funnel', exact: true }).click();
    await ready;
    await expect(page.getByLabel('Name', { exact: true })).toBeDisabled();
    await expect(page.getByRole('button', { name: '← Funnels' })).toBeDisabled();
    release();
    await expect(page.getByRole('alert').first()).toContainText('Test report refresh unavailable');
    await expect(page.getByRole('button', { name: '← Funnels' })).toBeEnabled();
  } finally {
    release();
    await page.unrouteAll({ behavior: 'wait' });
  }
});

test('switching projects hides cached data and ignores a late previous-project response', async ({
  page,
  request,
}) => {
  const oldId = await project(request, 'Previous project');
  const newId = await project(request, 'Current empty project');
  await rootGraphql(
    request,
    'mutation($id:UUID!,$definition:JSON!){saveFunnel(projectId:$id,definition:$definition){id}}',
    {
      id: oldId,
      definition: {
        key: 'old',
        name: 'Previous project funnel',
        window: '7d',
        range: '90d',
        steps: [{ event: 'first' }, { event: 'last' }],
      },
    },
  );
  await page.goto(`projects/${oldId}/funnels`);
  await page.getByLabel('Access token').fill(root);
  await page.getByRole('button', { name: 'Open dashboard' }).click();
  await expect(
    page.getByRole('heading', { name: 'Previous project funnel', exact: true }),
  ).toBeVisible();
  let release!: () => void;
  let captured!: () => void;
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  const ready = new Promise<void>((resolve) => {
    captured = resolve;
  });
  let capturedOnce = false;
  await page.route('**/graphql', async (route) => {
    const body = route.request().postDataJSON();
    if (body.operationName === 'Analytics' && body.variables.id === oldId && !capturedOnce) {
      capturedOnce = true;
      const response = await route.fetch();
      captured();
      await held;
      await route.fulfill({ response });
    } else await route.continue();
  });
  try {
    await page.getByRole('button', { name: 'Refresh reports', exact: true }).click();
    await ready;
    await page.getByLabel('Project', { exact: true }).selectOption(newId);
    // The picker shows the choice at once; the address proves the workspace followed it.
    await expect(page).toHaveURL(new RegExp(`/projects/${newId}/funnels$`));
    await expect(shownProject(page)).toHaveText('Current empty project');
    await expect(page.getByText('No funnels yet.', { exact: false })).toBeVisible();
    await expect(
      page.getByRole('heading', { name: 'Previous project funnel', exact: true }),
    ).toHaveCount(0);
    release();
    await page.unrouteAll({ behavior: 'wait' });
    await expect(page.getByLabel('Project', { exact: true })).toHaveValue(newId);
    await expect(
      page.getByRole('heading', { name: 'Previous project funnel', exact: true }),
    ).toHaveCount(0);
  } finally {
    release();
    await page.unrouteAll({ behavior: 'wait' });
  }
});

test('a late administrator response cannot enter a new reader session', async ({
  page,
  request,
}) => {
  const oldId = await project(request, 'Old session project');
  const readerId = await project(request, 'New reader session project');
  const data = await rootGraphql(
    request,
    'mutation($id:UUID!){issueAccessKey(projectId:$id,name:"Session reader",role:READER){token}}',
    { id: readerId },
  );
  await page.goto(`projects/${oldId}/overview`);
  await page.getByLabel('Access token').fill(root);
  await page.getByRole('button', { name: 'Open dashboard' }).click();
  await expect(shownProject(page)).toHaveText('Old session project');
  let release!: () => void;
  let captured!: () => void;
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  const ready = new Promise<void>((resolve) => {
    captured = resolve;
  });
  let capturedOnce = false;
  await page.route('**/graphql', async (route) => {
    const body = route.request().postDataJSON();
    if (body.operationName === 'Analytics' && body.variables.id === oldId && !capturedOnce) {
      capturedOnce = true;
      const response = await route.fetch();
      captured();
      await held;
      await route.fulfill({ response });
    } else await route.continue();
  });
  try {
    await page.getByRole('button', { name: 'Refresh reports', exact: true }).click();
    await ready;
    await page.getByRole('button', { name: 'Sign out' }).click();
    await page.getByLabel('Access token').fill(data.issueAccessKey.token);
    await page.getByRole('button', { name: 'Open dashboard' }).click();
    await expect(shownProject(page)).toHaveText('New reader session project');
    release();
    await page.unrouteAll({ behavior: 'wait' });
    await expect(page.getByLabel('Project', { exact: true }).locator('option')).toHaveCount(1);
    await expect(page.getByText('Old session project', { exact: true })).toHaveCount(0);
    await page.goto(`projects/${readerId}/settings`);
    await expect(
      page.getByRole('heading', { name: 'Project administrator access required.', exact: true }),
    ).toBeVisible();
    await expect(page.getByLabel('Source name')).toHaveCount(0);
  } finally {
    release();
    await page.unrouteAll({ behavior: 'wait' });
  }
});

test('a nested funnel and a nested segment return to the field that created them', async ({
  page,
  request,
}) => {
  const id = await project(request, 'Nested resource editors');
  await page.goto(`projects/${id}/segments/new`);
  await page.getByLabel('Access token').fill(root);
  await page.getByRole('button', { name: 'Open dashboard' }).click();
  await page.getByLabel('Name', { exact: true }).fill('Converters');
  await page.getByLabel('Key', { exact: true }).fill('converters');
  await page.getByRole('combobox', { name: 'Condition', exact: true }).selectOption('funnel');
  await page.getByRole('button', { name: '+ Create funnel' }).click();
  const dialog = page.getByRole('dialog');
  await dialog.getByLabel('Name', { exact: true }).fill('Upgrade');
  await dialog.getByLabel('Key', { exact: true }).fill('upgrade');
  await dialog.getByLabel('Event name').nth(0).fill('app_opened');
  await dialog.getByLabel('Event name').nth(1).fill('paid');
  await dialog.getByRole('button', { name: 'Save funnel', exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Funnel Upgrade' })).toBeVisible();
  await expect(page.getByLabel('Name', { exact: true })).toHaveValue('Converters');
  await page.getByRole('button', { name: 'Save segment' }).click();
  await expect(page.getByRole('row', { name: /Converters/ })).toBeVisible();
  await page.getByRole('button', { name: '+ New webhook' }).click();
  const hook = page.getByRole('dialog', { name: 'New webhook', exact: true });
  await hook.getByLabel('Webhook name').fill('Keep my draft');
  await hook.getByRole('button', { name: '+ Create segment' }).click();
  const nested = page.getByRole('dialog', { name: 'Create segment', exact: true });
  await nested.getByLabel('Name', { exact: true }).fill('Visitors');
  await nested.getByLabel('Key', { exact: true }).fill('visitors');
  await nested.getByLabel('Event', { exact: true }).fill('app_opened');
  await nested.getByRole('button', { name: 'Save segment' }).click();
  await expect(nested).toHaveCount(0);
  await expect(hook.getByRole('button', { name: 'Segment Visitors' })).toBeVisible();
  await expect(hook.getByLabel('Webhook name')).toHaveValue('Keep my draft');
  await hook.getByRole('button', { name: 'Cancel', exact: true }).click();
  await expect(page.getByRole('row', { name: /Visitors/ })).toBeVisible();
});
