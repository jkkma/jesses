import { expect, test, type Locator, type Page } from '@playwright/test';
import { installSourceEncodeFixture } from './helpers/source-encode-fixture';

async function pixels(page: Page, element: Locator) {
  const screenshot = await element.screenshot();
  return page.evaluate(async (base64) => {
    const image = new Image();
    image.src = `data:image/png;base64,${base64}`;
    await image.decode();
    const canvas = document.createElement('canvas');
    canvas.width = image.width;
    canvas.height = image.height;
    const context = canvas.getContext('2d')!;
    context.drawImage(image, 0, 0);
    return {
      width: image.width,
      height: image.height,
      data: Array.from(context.getImageData(0, 0, image.width, image.height).data),
    };
  }, screenshot.toString('base64'));
}

function rgbAt(image: Awaited<ReturnType<typeof pixels>>, x: number, y: number) {
  const offset = (Math.floor(y) * image.width + Math.floor(x)) * 4;
  return image.data.slice(offset, offset + 3);
}

function contrast(a: number[], b: number[]) {
  const luminance = (rgb: number[]) => {
    const linear = rgb.map((c) => {
      const value = c / 255;
      return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
    });
    return 0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2];
  };
  const values = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (values[0] + 0.05) / (values[1] + 0.05);
}

async function expectPaintedLabel(page: Page, element: Locator) {
  const image = await pixels(page, element);
  const bounds = await element.evaluate((button) => {
    const walker = document.createTreeWalker(button, NodeFilter.SHOW_TEXT);
    let node: Node | null;
    while ((node = walker.nextNode())) {
      const text = node.textContent ?? '';
      const start = text.search(/\S/);
      if (start < 0) continue;
      const range = document.createRange();
      range.setStart(node, start);
      range.setEnd(node, text.trimEnd().length);
      const textBox = range.getBoundingClientRect();
      const buttonBox = button.getBoundingClientRect();
      return {
        left: textBox.left - buttonBox.left,
        top: textBox.top - buttonBox.top,
        right: textBox.right - buttonBox.left,
        bottom: textBox.bottom - buttonBox.top,
      };
    }
    throw new Error('Button has no text node');
  });
  const colors = new Map<string, number>();
  const left = Math.ceil(bounds.left + 1);
  const right = Math.floor(bounds.right - 1);
  const top = Math.ceil(bounds.top + 3);
  const bottom = Math.floor(bounds.bottom - 3);
  for (let y = top; y < bottom; y++) {
    for (let x = left; x < right; x++) {
      const key = rgbAt(image, x, y).join(',');
      colors.set(key, (colors.get(key) ?? 0) + 1);
    }
  }
  // Sample inside the text bounds: a forced-colors backplate can differ from
  // the button background even when all of its glyphs are invisible.
  const background = [...colors.entries()]
    .sort((a, b) => b[1] - a[1])[0][0]
    .split(',')
    .map(Number);
  let ink = 0;
  for (let y = top; y < bottom; y++) {
    for (let x = left; x < right; x++) {
      if (contrast(rgbAt(image, x, y), background) >= 2.5) ink++;
    }
  }
  expect(ink, 'label must paint visible glyphs inside the button').toBeGreaterThan(8);
}

async function expectVisibleProgress(page: Page, progress: Locator) {
  await progress.evaluate((element: HTMLProgressElement) => {
    element.max = 100;
    element.value = 50;
  });
  const image = await pixels(page, progress);
  const fill = rgbAt(image, image.width / 4, image.height / 2);
  const track = rgbAt(image, (3 * image.width) / 4, image.height / 2);
  expect(contrast(fill, track), `fill ${fill} and track ${track}`).toBeGreaterThanOrEqual(3);
}

test('forced colors paint selected and disabled controls, the splitter, and progress', async ({
  page,
}, testInfo) => {
  await page.setViewportSize({ width: 760, height: 600 });
  await page.emulateMedia({ forcedColors: 'active' });
  await installSourceEncodeFixture(page);
  await page.goto('/');
  const selected = page.getByRole('button', { name: 'File List', exact: true });
  const run = page.locator('.status-bar .run-button');
  await expect(run).toBeDisabled();
  await expectPaintedLabel(page, selected);
  await expectPaintedLabel(page, run);
  const splitter = await pixels(page, page.getByRole('separator', { name: 'Resize log' }));
  expect(
    contrast(rgbAt(splitter, splitter.width / 2, 0), rgbAt(splitter, splitter.width / 2, 3)),
  ).toBeGreaterThanOrEqual(3);
  await expectVisibleProgress(page, page.getByRole('progressbar', { name: 'Task progress' }));

  await page.getByRole('button', { name: 'Add Files…' }).click();
  await expect(page.getByRole('option', { name: /input.mkv/ })).toBeVisible();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  await expect(run).toBeEnabled();
  await expectPaintedLabel(page, run);
  await expectPaintedLabel(page, page.getByRole('tab', { name: 'Video', selected: true }));
  await page.screenshot({ path: testInfo.outputPath('forced-colors.png') });
});

test('enlarged text keeps video labels out of their controls at the minimum window size', async ({
  page,
}, testInfo) => {
  await page.setViewportSize({ width: 760, height: 600 });
  await installSourceEncodeFixture(page);
  await page.goto('/');
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await expect(page.getByRole('option', { name: /input.mkv/ })).toBeVisible();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  // Simulates rem-based text enlargement; it is not an OS text-scale integration test.
  await page.addStyleTag({ content: 'html { font-size: 32px !important; }' });
  const quick = page.getByRole('region', { name: 'Quick Convert', exact: true });
  for (const name of ['Container', 'Deinterlace']) {
    const control = quick.getByLabel(name, { exact: true });
    await control.scrollIntoViewIfNeeded();
    const id = await control.getAttribute('id');
    const label = quick.locator(`label[for="${id}"]`);
    const bounds = await label.evaluate((element) => {
      const range = document.createRange();
      range.selectNodeContents(element);
      const text = range.getBoundingClientRect();
      return { textRight: text.right, boxRight: element.getBoundingClientRect().right };
    });
    expect(bounds.textRight, `${name} label`).toBeLessThanOrEqual(bounds.boxRight + 1);
  }
  await page.screenshot({ path: testInfo.outputPath('enlarged-text.png') });
});
