import { expect, test, type APIRequestContext, type Page } from '@playwright/test';
import { randomUUID } from 'node:crypto';

async function createProject(request: APIRequestContext): Promise<string> {
  const res = await request.post('graphql', {
    headers: { Authorization: 'Bearer ' + process.env.CLICKMAN_TEST_ADMIN_TOKEN },
    data: {
      query: 'mutation($s:String!){createProject(slug:$s,name:"Template QA"){id}}',
      variables: { s: 'template-' + randomUUID() },
    },
  });
  return (await res.json()).data.createProject.id;
}

async function holdMutation(page: Page, name: string) {
  let resume!: () => void;
  let received!: () => void;
  const held = new Promise<void>((resolve) => {
    resume = resolve;
  });
  const submitted = new Promise<void>((resolve) => {
    received = resolve;
  });
  await page.route('**/graphql', async (route) => {
    if (route.request().postDataJSON().operationName !== name) return route.continue();
    const response = await route.fetch();
    received();
    await held;
    await route.fulfill({ response });
  });
  return {
    submitted,
    async release() {
      resume();
      await page.unrouteAll({ behavior: 'wait' });
    },
  };
}

test('an admin tests an unsaved rich template for one project recipient', async ({
  page,
  request,
}) => {
  const token = process.env.CLICKMAN_TEST_ADMIN_TOKEN!;
  const gql = async (query: string, variables = {}, bearer = token) =>
    (
      await request.post('graphql', {
        headers: { Authorization: 'Bearer ' + bearer },
        data: { query, variables },
      })
    ).json();
  const id = await createProject(request),
    other = await createProject(request);
  const email = 'tester@example.test';
  const contact = (recipient: string) =>
    gql(
      'mutation($id:UUID!,$recipient:String!,$email:String!){setEmailContact(projectId:$id,recipient:$recipient,address:$email,marketing:false)}',
      { id, recipient, email },
    );
  await contact('one');
  const mutation =
    'mutation($id:UUID!,$email:String!,$definition:JSON!,$variables:JSON!){sendTestMessageTemplate(projectId:$id,email:$email,definition:$definition,variables:$variables)}';
  const args = { id, email, definition: { type: 'in_app', text: 'Preview' }, variables: {} };
  const reader = (
    await gql(
      'mutation($id:UUID!){issueAccessKey(projectId:$id,name:"Reader",role:READER){token}}',
      { id },
    )
  ).data.issueAccessKey.token;
  expect((await gql(mutation, args, reader)).errors).toBeTruthy();
  expect((await gql(mutation, { ...args, id: other })).errors[0].message).toMatch(/no account/);
  await page.goto('projects/' + id + '/templates/new');
  await page.getByLabel('Access token').fill(token);
  await page.getByRole('button', { name: 'Open dashboard' }).click();
  await expect(page.getByRole('button', { name: 'Modal' })).toHaveAttribute('aria-pressed', 'true');
  const modal = page.getByRole('button', { name: 'Modal' });
  const notification = page.getByRole('button', { name: 'Notification' });
  const background = (element: Element) => getComputedStyle(element).backgroundColor;
  const active = await modal.evaluate(background);
  await expect.poll(() => notification.evaluate(background)).not.toEqual(active);
  await notification.click();
  await expect.poll(() => notification.evaluate(background)).toEqual(active);
  await expect.poll(() => modal.evaluate(background)).not.toEqual(active);
  await modal.click();
  await page.getByLabel('Plain text', { exact: true }).fill('Welcome {{ person }}');
  const preview = await holdMutation(page, 'PreviewMessageTemplate');
  try {
    await page.getByLabel('HTML (optional)').fill('<strong>Rich {{ person }}</strong>');
    await page.getByText('Liquid variables', { exact: true }).click();
    await page.getByLabel('Preview variables').fill("{person:'Old',}");
    await preview.submitted;
    await expect(page.getByLabel('Preview variables')).toBeEnabled();
    await page.getByLabel('Preview variables').fill("{// Sample\nperson:'Sam & Alex',}");
    await page.getByLabel('Plain text', { exact: true }).fill('Static draft');
    await page.getByLabel('HTML (optional)').fill('<b>New draft</b>');
    await expect(page.frameLocator('iframe').locator('b')).toHaveText('New draft');
  } finally {
    await preview.release();
  }
  await expect(page.frameLocator('iframe').locator('b')).toHaveText('New draft');
  await page.getByLabel('Plain text', { exact: true }).fill('Welcome {{ person }}');
  await page.getByLabel('HTML (optional)').fill('<strong>Rich {{ person }}</strong>');
  await expect(
    page.frameLocator('iframe[title="HTML in-app preview"]').locator('strong'),
  ).toHaveText('Rich Sam & Alex');
  await page.getByLabel('Preview variables').fill('{');
  await expect(page.getByRole('alert')).toContainText('last valid');
  await expect(page.frameLocator('iframe').locator('strong')).toHaveText('Rich Sam & Alex');
  await page.getByLabel('Preview variables').fill("{person:'Sam & Alex',}");
  await expect(page.getByRole('alert')).toHaveCount(0);
  const openTest = () => page.getByRole('button', { name: 'Send test', exact: true }).click();
  const submitTest = () =>
    page.getByRole('dialog').getByRole('button', { name: 'Send test', exact: true }).click();
  await openTest();
  await page.getByLabel('Test recipient email').fill('missing@example.test');
  await submitTest();
  await expect(page.getByRole('alert')).toContainText('no account');
  await page.getByLabel('Test recipient email').fill(email.toUpperCase());
  await page.getByLabel('Test recipient email').press('Enter');
  await expect(page.getByRole('status')).toContainText('queued');
  await expect(page.frameLocator('iframe').locator('strong')).toHaveText('Rich Sam & Alex');
  const workspace = async () =>
    (await gql('query($id:UUID!){project(id:$id){campaignWorkspace}}', { id })).data.project
      .campaignWorkspace;
  expect((await workspace()).templates).toEqual([]);
  await page.getByLabel('Template key').fill('qa-template');
  await page.getByRole('button', { name: 'Save template' }).click();
  await expect(page.getByRole('heading', { name: 'Templates', exact: true })).toBeVisible();
  expect((await workspace()).templates[0].definition).toMatchObject({
    presentation: 'modal',
    html: '<strong>Rich {{ person }}</strong>',
  });
  await page.goto('projects/' + id + '/templates/new');
  await page.reload();
  await openTest();
  await expect(page.getByLabel('Test recipient email')).toHaveValue(email.toUpperCase());
  await page.goto('projects/' + other + '/templates/new');
  await openTest();
  await expect(page.getByLabel('Test recipient email')).toHaveValue('');
  await page.goto('projects/' + id + '/templates/new');
  await page.getByLabel('Plain text', { exact: true }).fill('A delayed confirmation');
  await openTest();
  await page.getByLabel('Test recipient email').fill(email);
  const send = await holdMutation(page, 'SendTestMessageTemplate');
  try {
    await submitTest();
    await send.submitted;
    await page.getByLabel('Project', { exact: true }).selectOption(other, { force: true });
    await expect(page).toHaveURL(new RegExp('/projects/' + other + '/templates$'));
  } finally {
    await send.release();
  }
  await expect
    .poll(() =>
      page.evaluate(
        ([first, second]) => [
          localStorage.getItem('clickman:test-recipient:' + first),
          localStorage.getItem('clickman:test-recipient:' + second),
        ],
        [id, other],
      ),
    )
    .toEqual([email, null]);

  await contact('two');
  expect((await gql(mutation, args)).errors[0].message).toMatch(/multiple project recipients/);
});

test('saving a previous project cannot close the next template draft', async ({
  page,
  request,
}) => {
  const first = await createProject(request),
    second = await createProject(request);
  await page.goto('projects/' + first + '/templates/new');
  await page.getByLabel('Access token').fill(process.env.CLICKMAN_TEST_ADMIN_TOKEN!);
  await page.getByRole('button', { name: 'Open dashboard' }).click();
  await page.getByLabel('Template key').fill('first-draft');
  await page.getByLabel('Plain text', { exact: true }).fill('First message');
  const save = await holdMutation(page, 'SaveMessageTemplate');
  try {
    await page.getByRole('button', { name: 'Save template' }).click();
    await save.submitted;
    await page.getByLabel('Project', { exact: true }).selectOption(second);
    await page.getByRole('button', { name: '+ Create template', exact: true }).click();
    await page.getByLabel('Template key').fill('second-draft');
  } finally {
    await save.release();
  }
  await page.waitForLoadState('networkidle');
  await expect(page).toHaveURL(new RegExp('/projects/' + second + '/templates/new$'));
  await expect(page.getByLabel('Template key')).toHaveValue('second-draft');
});

test('live preview switches modes, uses the trigger catalog and reopens the exact HTML', async ({
  page,
  request,
}) => {
  const id = await createProject(request);
  await page.goto('projects/' + id + '/templates/new');
  await page.getByLabel('Access token').fill(process.env.CLICKMAN_TEST_ADMIN_TOKEN!);
  await page.getByRole('button', { name: 'Open dashboard' }).click();
  await page.getByLabel('Template key').fill('welcome');
  const text = page.getByLabel('Plain text', { exact: true });
  const code = page.getByLabel('HTML (optional)');
  await text.fill('A & B');
  await page.getByRole('button', { name: 'Create from text' }).click();
  await expect(code).toHaveValue('<p>A &amp; B</p>');
  await expect(page.frameLocator('iframe').locator('p')).toHaveText('A & B');
  await page.getByRole('button', { name: 'Notification' }).click();
  await expect(page.locator('.cm-preview-stage')).toHaveClass(/notice/);
  await page.getByLabel('Sample trigger').selectOption('segment');
  await page.getByText('Available variables', { exact: false }).first().click();
  await page.getByLabel('Search variables').fill('segment.name');
  await code.focus();
  await code.press('End');
  await page.locator('.cm-variable').first().click();
  await expect(code).toHaveValue(/{{ segment.name }}/);
  await expect(page.frameLocator('iframe').locator('body')).toContainText('Segment');
  const source = '<style>p{color:blue}</style><p>Exact source</p>';
  await code.fill(source);
  await page.getByRole('button', { name: 'Save template' }).click();
  await page.getByRole('button', { name: 'welcome', exact: true }).click();
  await expect(code).toHaveValue(source);
  await expect(page.getByLabel('Template key')).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Refresh reports' })).toHaveCount(0);
  await page.getByRole('button', { name: 'Cancel', exact: true }).click();
  await page.getByRole('button', { name: '+ Create template' }).click();
  await page.getByRole('combobox', { name: 'Channel', exact: true }).selectOption('email');
  await text.fill('Fallback');
  await code.fill('<b>Preview</b>');
  await page.getByRole('button', { name: 'Mobile' }).click();
  await expect(page.locator('.cm-email-card')).toHaveClass(/mobile/);
  await page.getByRole('button', { name: 'Plain text', exact: true }).click();
  await expect(page.locator('.cm-message-text')).toHaveText('Fallback');
  await page.setViewportSize({ width: 390, height: 830 });
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth),
  ).toBeTruthy();
});
