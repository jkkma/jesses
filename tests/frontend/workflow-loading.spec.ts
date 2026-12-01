import { expect, test } from '@playwright/test';
import { installSourceEncodeFixture } from './helpers/source-encode-fixture';

test('an idle workspace reads completion settings once', async ({ page }) => {
  await page.clock.install();
  await installSourceEncodeFixture(page);
  await page.clock.runFor(3100);
  const reads = await page.evaluate(() =>
    (globalThis as any).__sourceCalls.filter(
      (call: { command: string }) => call.command === 'get_completion_status',
    ),
  );
  expect(reads).toHaveLength(1);
});

test('encoders load on demand, preserve drafts, and reset from Settings', async ({ page }) => {
  await installSourceEncodeFixture(page);
  const quick = page.getByRole('region', {
    name: 'Quick Convert',
    exact: true,
    includeHidden: true,
  });
  const encoderPanels = page.locator(
    'main [aria-label="AV1AN"], main [aria-label="Quick Convert"]',
  );
  await expect(encoderPanels).toHaveCount(0);
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  await quick.getByLabel('Output Path', { exact: true }).fill('/media/keep-this-draft');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('button', { name: 'Reset Now' }).click();
  await expect(page.getByText('Reset selected settings in Quick Convert and AV1AN.')).toBeVisible();
  await expect(encoderPanels).toHaveCount(2);
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  await expect(quick.getByLabel('Output Path', { exact: true })).toHaveValue(
    '/media/keep-this-draft',
  );
  await page.reload();
  await expect(quick).toBeVisible();
  await expect(encoderPanels).toHaveCount(1);
});

test('source panes share decoded thumbnails until the source is reimported', async ({ page }) => {
  await installSourceEncodeFixture(page);
  const previews = () =>
    page.evaluate(
      () =>
        (globalThis as any).__sourceCalls.filter(
          (call: { command: string }) => call.command === 'preview_frame',
        ).length,
    );
  const thumbnail = page.getByRole('img', { name: /Thumbnail of/ });
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await expect(thumbnail).toBeVisible();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await expect(thumbnail).toBeVisible();
  expect(await previews()).toBe(1);
  await page.getByRole('button', { name: 'Show next thumbnail' }).click();
  await expect(page.getByText(/Showing thumbnail 2\/4/)).toBeVisible();
  expect(await previews()).toBe(2);
  await page.getByRole('button', { name: 'File List', exact: true }).click();
  await expect(thumbnail).toBeVisible();
  expect(await previews()).toBe(2);
  await page.getByRole('button', { name: 'Remove', exact: true }).click();
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await expect(thumbnail).toBeVisible();
  expect(await previews()).toBe(3);
});

test('resizing the activity log persists the final height once', async ({ page }) => {
  await installSourceEncodeFixture(page);
  const splitter = page.getByRole('separator', { name: 'Resize log' });
  const box = (await splitter.boundingBox())!;
  await page.evaluate(() => {
    const writes: string[] = [];
    (globalThis as any).__preferenceWrites = writes;
    const original = Storage.prototype.setItem;
    Storage.prototype.setItem = function (key, value) {
      writes.push(key);
      original.call(this, key, value);
    };
  });
  const x = box.x + box.width / 2;
  const y = box.y + box.height / 2;
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x, y - 32, { steps: 16 });
  await page.mouse.up();
  const writes: string[] = await page.evaluate(() => (globalThis as any).__preferenceWrites);
  expect(writes.filter((key) => key === 'jesses.log-panel-height')).toHaveLength(1);
  expect(writes).not.toContain('jesses.active-view');
  const height = await splitter.getAttribute('aria-valuenow');
  await page.reload();
  await expect(splitter).toHaveAttribute('aria-valuenow', height!);
});
