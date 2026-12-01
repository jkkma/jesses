import { expect, test } from '@playwright/test';
import { installSourceEncodeFixture, source } from './helpers/source-encode-fixture';

test('Ctrl+O keeps a native modal open and works after it closes', async ({ page }) => {
  await installSourceEncodeFixture(page);
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const quick = page.getByRole('region', { name: 'Quick Convert', exact: true });
  const opener = quick.getByRole('button', { name: 'Configure…', exact: true }).first();
  await opener.press('Enter');
  const dialog = page.getByRole('dialog', { name: 'Configure Trim' });
  await expect(dialog).toBeVisible();
  const pickerCalls = () =>
    page.evaluate(
      () =>
        (globalThis as any).__sourceCalls.filter(
          (call: any) => call.command === 'plugin:dialog|open',
        ).length,
    );

  await page.keyboard.press('Control+o');
  await expect(dialog).toBeVisible();
  await page.keyboard.press('Tab');
  expect(
    await dialog.evaluate(
      (element) => element.matches(':modal') && element.contains(document.activeElement),
    ),
  ).toBe(true);
  expect(await pickerCalls()).toBe(0);

  await page.keyboard.press('Escape');
  await expect(opener).toBeFocused();
  await page.keyboard.press('Control+o');
  await expect.poll(pickerCalls).toBe(1);
  await expect(page.getByRole('option', { name: /input\.mkv/ })).toBeVisible();
});

test('Delete moves focus to surviving files and to Add Files when the list is empty', async ({
  page,
}) => {
  await installSourceEncodeFixture(page);
  const inputs = [
    source,
    ...['second', 'third'].map((name) => ({
      ...source,
      id: name,
      name: `${name}.mkv`,
      path: `/media/${name}.mkv`,
    })),
  ];
  await page.evaluate((files) => {
    const host = globalThis as any;
    host.__pickerPaths = files.map((file) => file.path);
    host.__mediaByPath = Object.fromEntries(files.map((file) => [file.path, file]));
  }, inputs);
  const add = page.getByRole('button', { name: 'Add Files…', exact: true });
  await add.click();
  const files = page.getByRole('listbox', { name: 'Files' });
  const first = files.getByRole('option', { name: /input\.mkv/ });
  const second = files.getByRole('option', { name: /second\.mkv/ });
  const third = files.getByRole('option', { name: /third\.mkv/ });
  await expect(third).toBeVisible();

  await second.press('Enter');
  await page.keyboard.press('Delete');
  await expect(second).toHaveCount(0);
  await expect(third).toBeFocused();
  await page.keyboard.press('ArrowUp');
  await expect(first).toBeFocused();
  await page.keyboard.press('ArrowDown');
  await expect(third).toBeFocused();
  await page.keyboard.press('Delete');
  await expect(first).toBeFocused();
  await first.press('Enter');
  await page.keyboard.press('Delete');
  await expect(files.getByRole('option')).toHaveCount(0);
  await expect(add).toBeFocused();
});

test('the activity log is reachable from its controls by keyboard', async ({ page }) => {
  await page.goto('/');
  const region = page.getByRole('region', { name: 'Activity log' });
  const log = region.getByRole('log', { name: 'Recent activity' });
  await expect(log).toHaveAttribute('tabindex', '0');
  await region.getByRole('button', { name: 'Clear', exact: true }).focus();
  await page.keyboard.press('Tab');
  await expect(log).toBeFocused();
});

test('modal copy selects the complete text and reports success and failure inside the modal', async ({
  page,
}) => {
  await installSourceEncodeFixture(page);
  await page.getByRole('button', { name: 'Add Files…', exact: true }).click();
  await page.getByRole('button', { name: 'Load Tracks', exact: true }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  await page.getByRole('button', { name: 'Review command…', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'Edit ffmpeg Arguments' });
  const command = await dialog.getByRole('textbox', { name: 'Command line' }).inputValue();
  await page.evaluate(() => {
    Object.defineProperty(navigator.clipboard, 'writeText', {
      value: () => Promise.reject(new DOMException('Permission denied', 'NotAllowedError')),
    });
    document.addEventListener('copy', () => {
      const field = document.activeElement;
      if (!(field instanceof HTMLTextAreaElement)) return;
      (globalThis as any).__copySelection = {
        text: field.value.slice(field.selectionStart, field.selectionEnd),
        insideModal: Boolean(field.closest('dialog:modal')),
        readonly: field.readOnly,
      };
    });
  });

  const copy = dialog.getByRole('button', { name: /^(Copy command|Copied)$/ });
  await copy.press('Enter');
  await expect(copy).toHaveAccessibleName('Copied');
  await expect(copy).toBeFocused();
  expect(await page.evaluate(() => (globalThis as any).__copySelection)).toEqual({
    text: command,
    insideModal: true,
    readonly: true,
  });
  await expect(dialog.getByRole('status')).toHaveText('Copied');
  expect(await dialog.ariaSnapshot()).toContain('status: Copied');
  await expect(dialog.locator('textarea[readonly]')).toHaveCount(0);

  await page.evaluate(() => {
    document.execCommand = () => false;
  });
  await copy.press('Enter');
  await expect(copy).toHaveAccessibleName('Copy command');
  await expect(copy).toBeFocused();
  await expect(dialog.getByRole('status')).toHaveText('Copy failed');
  await expect(dialog.getByRole('status')).not.toHaveClass(/visually-hidden/);
  expect(await dialog.ariaSnapshot()).toContain('status: Copy failed');

  await page.evaluate(() => {
    HTMLTextAreaElement.prototype.select = function () {
      this.setSelectionRange(0, 0);
      (globalThis as any).__collapsedCopySelection = true;
    };
    document.execCommand = () => {
      (globalThis as any).__copyAttemptedWithNoSelection = true;
      return true;
    };
  });
  await copy.press('Enter');
  await expect
    .poll(() => page.evaluate(() => (globalThis as any).__collapsedCopySelection))
    .toBe(true);
  await expect(dialog.getByRole('status')).toHaveText('Copy failed');
  expect(
    await page.evaluate(() => (globalThis as any).__copyAttemptedWithNoSelection),
  ).toBeUndefined();
  await expect(copy).toBeFocused();
});
