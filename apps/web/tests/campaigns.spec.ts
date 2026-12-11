import { expect, test } from '@playwright/test';
import { createHmac, randomUUID } from 'node:crypto';
import { createServer } from 'node:http';
import { spawn, type ChildProcess } from 'node:child_process';
import { once } from 'node:events';
import { resolve } from 'node:path';

test('a standalone operator limits signed webhook deliveries to two permanent members', async ({
  page,
  request,
}) => {
  const db = process.env.CLICKMAN_CAMPAIGN_TEST_DATABASE_URL;
  test.skip(!db, 'Needs a standalone API served from an owned campaign test database');
  if (!db || !new URL(db).pathname.startsWith('/ferment_hypr_api_test_'))
    throw Error('Expected a disposable database');
  const root = process.env.CLICKMAN_TEST_ADMIN_TOKEN ?? 'clickman-ui-test-root-token-32-bytes-long';
  const gql = async (query: string, variables = {}, token = root) => {
    const response = await request.post('graphql', {
      headers: { authorization: `Bearer ${token}` },
      data: { query, variables },
    });
    return response.json();
  };
  const project = (
    await gql('mutation($slug:String!){createProject(slug:$slug,name:"Webhook test"){id}}', {
      slug: `qa-${randomUUID()}`,
    })
  ).data.createProject.id;
  const signing = 'standalone-campaign-test-signing';
  const secretRef = 'CLICKMAN_' + project.replaceAll('-', '').toUpperCase() + '_SIGNING';
  const received = new Map<string, string>();
  const receiver = createServer(async (req, res) => {
    const chunks: Buffer[] = [];
    for await (const chunk of req) chunks.push(Buffer.from(chunk));
    const body = Buffer.concat(chunks);
    const [timestamp, signature] = String(req.headers['x-clickman-signature']).split(',');
    const mac = createHmac('sha256', signing)
      .update(timestamp.slice(2) + '.')
      .update(body)
      .digest('hex');
    const event = JSON.parse(body.toString());
    if (signature !== 'v1=' + mac || req.headers['x-clickman-event-id'] !== event.id) {
      res.writeHead(400).end();
      return;
    }
    received.set(event.id, event.externalId);
    res.writeHead(204).end();
  });
  await new Promise<void>((ok) => receiver.listen(0, '127.0.0.1', ok));
  const address = receiver.address();
  if (!address || typeof address === 'string') throw Error('Missing webhook port');
  const worker = () =>
    spawn(
      process.env.CLICKMAN_TEST_REFRESH_WORKER ?? resolve('../../target/debug/clickman-worker'),
      [],
      {
        env: {
          ...process.env,
          DATABASE_URL: db,
          CLICKMAN_ALLOW_PRIVATE_WEBHOOKS: '1',
          [secretRef]: signing,
        },
        stdio: 'ignore',
      },
    );
  let processHandle: ChildProcess | undefined;
  async function stop() {
    if (processHandle && processHandle.exitCode === null && !processHandle.signalCode) {
      const stopped = once(processHandle, 'exit');
      processHandle.kill('SIGTERM');
      await stopped;
    }
  }
  try {
    const vars = { id: project };
    expect(
      (
        await gql(
          'mutation($id:UUID!){updateSettings(projectId:$id,settings:{rotation_lag_seconds:0}){id}}',
          vars,
        )
      ).errors,
    ).toBeUndefined();
    const source = (
      await gql(
        'mutation($id:UUID!){issueWriteKey(projectId:$id,source:"campaign_qa"){token}}',
        vars,
      )
    ).data.issueWriteKey.token;
    await page.goto(`projects/${project}/campaigns/new`);
    await page.getByLabel('Access token').fill(root);
    await page.getByRole('button', { name: 'Open dashboard' }).click();
    await expect(page).toHaveURL(new RegExp('/campaigns/new$'));
    await page.goto(`projects/${project}/settings`);
    await page.getByRole('button', { name: 'Email', exact: true }).click();
    const credential = page.getByLabel('Server API token');
    await expect(credential).toBeEditable();
    await credential.fill('qa-local-mail-credential');
    await page.getByRole('button', { name: 'Save credential' }).click();
    await expect(credential).toHaveAttribute('placeholder', /Saved/);
    await expect(credential).toHaveValue('');
    await page.goto(`projects/${project}/campaigns/new`);
    await page.getByLabel('Campaign name').fill('Limited enrollment');
    await page.getByLabel('Maximum unique participants').fill('2');
    await page.getByLabel('Trigger type').selectOption('segment');
    await page.getByRole('button', { name: '+ Create segment' }).click();
    const dialog = page.getByRole('dialog');
    await dialog.getByLabel('Name', { exact: true }).fill('Started');
    await dialog.getByLabel('Key', { exact: true }).fill('started');
    await dialog.getByLabel('Event', { exact: true }).fill('start_app');
    await dialog.getByRole('button', { name: 'Save segment' }).click();
    await expect(dialog).toHaveCount(0);
    await expect(page.getByRole('button', { name: 'Segment Started' })).toBeVisible();
    await page.getByRole('button', { name: '+ Create segment' }).click();
    await page.keyboard.press('Escape');
    await expect(page.getByRole('button', { name: 'Segment Started' })).toBeVisible();
    await expect(page.getByLabel('Campaign name')).toHaveValue('Limited enrollment');
    await page.getByRole('button', { name: /Step 1 Choose an action/ }).click();
    await page.getByRole('button', { name: '+ Add action' }).click();
    await page.getByRole('button', { name: 'Show in app', exact: true }).click();
    await page.getByRole('button', { name: '+ Create template' }).click();
    await dialog.getByLabel('Template key').fill('notice');
    await dialog.getByLabel('Plain text').fill('Hello {{ externalId }}');
    await dialog.getByRole('button', { name: 'Preview message' }).click();
    await expect(dialog.locator('.cm-message-text')).toContainText('Hello ');
    await dialog.getByRole('button', { name: 'Save template' }).click();
    await expect(dialog).toHaveCount(0);
    await expect(page.getByRole('button', { name: 'Message template notice' })).toBeVisible();
    await page.getByRole('button', { name: '+ Create template' }).click();
    await dialog.getByLabel('Template key').fill('abandoned');
    await dialog.getByRole('button', { name: 'Cancel', exact: true }).click();
    await page.getByRole('button', { name: 'Message template notice' }).click();
    await page.getByRole('searchbox').fill('notic');
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('Enter');
    await expect(page.getByRole('button', { name: 'Message template notice' })).toBeVisible();
    await page.getByRole('button', { name: '+ Add action' }).click();
    await page.getByRole('button', { name: 'Webhook', exact: true }).click();
    await page.getByRole('button', { name: 'Move action up' }).last().click();
    await page.getByLabel('Run after').selectOption({ index: 1 });
    await page.getByLabel('Endpoint URL').fill(`http://127.0.0.1:${address.port}/hook`);
    await page.getByLabel('Signing secret reference').fill('wrong');
    await page.getByRole('button', { name: 'Save campaign' }).click();
    await expect(page.getByRole('alert')).toBeVisible();
    await page.getByLabel('Signing secret reference').fill(secretRef);
    await page.getByRole('button', { name: 'Save campaign' }).click();
    const panel = page.getByRole('row', { name: /Limited enrollment/ });
    await panel.getByRole('button', { name: 'Activate' }).click();
    await expect(panel).toContainText('0/2');
    await expect(panel.getByText('active', { exact: true })).toBeVisible();
    const reader = (
      await gql(
        'mutation($id:UUID!){issueAccessKey(projectId:$id,name:"Viewer",role:READER){token}}',
        vars,
      )
    ).data.issueAccessKey.token;
    expect(
      (await gql('query($id:UUID!){project(id:$id){emailSettings}}', vars, reader)).errors,
    ).toBeTruthy();
    expect(
      (
        await gql(
          'mutation($id:UUID!){saveEmailCredential(projectId:$id,adapter:"postmark",token:"unauthorized")}',
          vars,
          reader,
        )
      ).errors,
    ).toBeTruthy();
    const workspace = (await gql('query($id:UUID!){project(id:$id){campaignWorkspace}}', vars)).data
      .project.campaignWorkspace;
    const set =
      'mutation($id:UUID!,$campaign:UUID!){setCampaignState(projectId:$id,id:$campaign,state:"paused")}';
    expect(
      (await gql(set, { ...vars, campaign: workspace.campaigns[0].id }, reader)).errors,
    ).toBeTruthy();
    processHandle = worker();
    const refresh = () => gql('mutation($id:UUID!){refreshAnalytics(projectId:$id)}', vars);
    for (const person of ['alice', 'bob', 'charlie', 'alice']) {
      const now = new Date().toISOString();
      const response = await request.post('v1/batch', {
        headers: { authorization: `Bearer ${source}` },
        data: {
          sentAt: now,
          batch: [
            {
              type: 'track',
              messageId: randomUUID(),
              timestamp: now,
              event: 'start_app',
              externalId: person,
            },
          ],
        },
      });
      expect(response.ok()).toBe(true);
      expect((await refresh()).errors).toBeUndefined();
    }
    await expect
      .poll(() => [...received.values()].sort(), { timeout: 15000 })
      .toEqual(['alice', 'bob']);
    await page.reload();
    await expect(panel).toContainText('2/2');
    await panel.getByRole('button', { name: 'Limited enrollment' }).click();
    await expect(page).toHaveURL(new RegExp('/campaigns/edit/'));
    await page.reload();
    await page.getByRole('button', { name: 'Activity', exact: true }).click();
    await expect(page.getByRole('cell', { name: 'alice', exact: true })).toBeVisible();
    await expect(page.getByRole('cell', { name: 'bob', exact: true })).toBeVisible();
    await page.getByRole('button', { name: 'Action runs', exact: true }).click();
    await expect(page.getByRole('cell', { name: 'succeeded', exact: true })).toHaveCount(4);
    await page.goBack();
    await expect(panel).toBeVisible();
    const changed = {
      key: 'started',
      name: 'Started',
      rule: { kind: 'event', filter: { event: 'other_event' }, range: '30d' },
    };
    expect(
      (
        await gql(
          'mutation($id:UUID!,$def:JSON!){saveSegment(projectId:$id,definition:$def){id}}',
          { ...vars, def: changed },
        )
      ).errors,
    ).toBeUndefined();
    await refresh();
    await stop();
    processHandle = worker();
    await panel.getByRole('button', { name: 'Pause', exact: true }).click();
    await expect(panel.getByText('paused', { exact: true })).toBeVisible();
    await panel.getByRole('button', { name: 'Resume', exact: true }).click();
    await expect(panel.getByText('active', { exact: true })).toBeVisible();
    await expect(panel).toContainText('2/2');
    expect(received.size).toBe(2);

    // The same editor can subscribe directly to an observed or catalog event.
    await page.getByRole('button', { name: '+ Create campaign' }).click();
    await page.getByLabel('Campaign name').fill('Event workflow');
    const chooseEvent = async (name: string) => {
      await page.getByRole('button', { name: /^Event Select/ }).click();
      await page.getByRole('searchbox').fill(name);
      await page.getByRole('button', { name: new RegExp('^' + name + ' ') }).click();
    };
    await chooseEvent('start_app');
    await page.getByRole('button', { name: /Step 1 Choose an action/ }).click();
    const chooseTemplate = async () => {
      await page.getByRole('button', { name: '+ Add action' }).click();
      await page.getByRole('button', { name: 'Show in app', exact: true }).click();
      await page.getByRole('button', { name: /^Message template Choose a template/ }).click();
      await page.getByRole('button', { name: /^notice/ }).click();
    };
    await chooseTemplate();
    await page.getByRole('button', { name: '+ Add step', exact: true }).click();
    await page.getByLabel('Trigger type').selectOption('event');
    await chooseEvent('app_opened');
    await chooseTemplate();
    await page.getByRole('button', { name: 'Save campaign', exact: true }).click();
    const eventRow = page.getByRole('row', { name: /Event workflow/ });
    await eventRow.getByRole('button', { name: 'Activate' }).click();
    await expect(eventRow.getByText('active', { exact: true })).toBeVisible();
    for (const event of ['start_app', 'app_opened']) {
      const at = new Date().toISOString(),
        batch = [
          { type: 'track', event, externalId: 'direct', messageId: randomUUID(), timestamp: at },
        ];
      for (let attempt = 0; attempt < 2; attempt++) {
        expect(
          (
            await request.post('v1/batch', {
              headers: { authorization: 'Bearer ' + source },
              data: { sentAt: at, batch },
            })
          ).status(),
        ).toBe(202);
      }
    }
    const list = (await gql('query($id:UUID!){project(id:$id){campaignWorkspace}}', vars)).data
      .project.campaignWorkspace.campaigns;
    const selected = list.find((c: { key: string }) => c.key === 'event_workflow');
    expect(selected.entry_trigger).toBe('event:start_app');
    expect(selected.steps[1].trigger).toBe('event:app_opened');
    if (process.env.CLICKMAN_TEST_ARTIFACTS) {
      await eventRow.getByRole('button', { name: 'Event workflow', exact: true }).click();
      await page.locator('.cm-flow-card').nth(2).click();
      await expect(page.getByRole('button', { name: 'Event app_opened' })).toBeVisible();
      await page.screenshot({
        path: resolve(process.env.CLICKMAN_TEST_ARTIFACTS, 'standalone-workflow.png'),
        fullPage: true,
      });
      await page.getByRole('button', { name: '← Campaigns', exact: true }).click();
    }
    const deliveries = async () =>
      (
        await gql(
          'query($id:UUID!,$c:UUID!){project(id:$id){campaignHistory(campaignId:$c,kind:"releases")}}',
          { id: project, c: selected.id },
        )
      ).data.project.campaignHistory;
    await expect
      .poll(async () => (await deliveries()).map((r: { step: string }) => r.step).sort(), {
        timeout: 15000,
      })
      .toEqual(['step_1', 'step_2']);
    await page.reload();
    await expect(eventRow).toContainText('1/∞');
    await page.getByRole('button', { name: 'Templates', exact: true }).click();
    await page.getByRole('button', { name: 'notice', exact: true }).click();
    await expect(page).toHaveURL(new RegExp('/templates/edit/notice$'));
    await page.reload();
    await expect(page.getByLabel('Plain text')).toHaveValue('Hello {{ externalId }}');
    await page.goBack();
    await expect(page.getByRole('heading', { name: 'Templates', exact: true })).toBeVisible();
  } finally {
    await stop();
    await new Promise<void>((ok) => receiver.close(() => ok()));
  }
});
