import { expect, test } from '@playwright/test';
import { installSourceEncodeFixture } from './helpers/source-encode-fixture';

function job(id: string, overrides: Record<string, unknown> = {}) {
  return {
    id,
    state: 'running',
    request: { inputPath: '/media/movie.mp4', outputPath: '/media/movie.mkv', streamIndices: [0] },
    progressSeconds: 0,
    durationSeconds: 12,
    logStartSequence: 0,
    logs: [] as string[],
    error: null,
    recovery: null,
    logPath: `/logs/${id}.log`,
    ...overrides,
  };
}

// The footer says "the log has the details", so a job's own lines and its
// final error must reach the Log pane, without replaying older history.
test('job lines and the final error reach the Log pane', async ({ page }) => {
  await page.addInitScript(
    (history) => {
      sessionStorage.setItem('test-initial-jobs', JSON.stringify([history]));
    },
    job('older', {
      state: 'failed',
      logs: ['Old failure line.'],
      error: { code: 'OLD', message: 'Old failure line.', path: null },
    }),
  );
  await installSourceEncodeFixture(page);
  const log = page.getByRole('log', { name: 'Recent activity' });
  await page.evaluate(
    (current) => {
      const host = globalThis as any;
      host.__testJobs = [current, ...host.__testJobs];
      host.__emitJobs();
    },
    job('current', { logs: ['Inspecting selected streams and encoder capabilities.'] }),
  );
  await expect(log).toContainText('Inspecting selected streams and encoder capabilities.');
  await page.evaluate(() => {
    const host = globalThis as any;
    const current = host.__testJobs.find((entry: any) => entry.id === 'current');
    const message = 'The output duration differs from the selected source tracks.';
    current.logs = [
      ...current.logs,
      '[consumer] Encoding:   12/50 Frames @ 3.00 fps | 88.14 kb/s',
      'Muxing encoded video and applying selected audio settings.',
      message,
    ];
    current.state = 'failed';
    current.error = { code: 'OUTPUT_VALIDATION_FAILED', message, path: null };
    host.__emitJobs();
  });
  await expect(log).toContainText('Muxing encoded video and applying selected audio settings.');
  await expect(log.locator('.log-error')).toHaveText([
    'The output duration differs from the selected source tracks.',
    'Did not finish (OUTPUT_VALIDATION_FAILED). Job log: /logs/current.log',
  ]);
  await expect(log).not.toContainText('Frames @');
  await expect(log).not.toContainText('Old failure line.');
  // A later snapshot of the finished job adds nothing.
  await page.evaluate(() => (globalThis as any).__emitJobs());
  await expect(log.locator('.log-error')).toHaveCount(2);
});

test('activity preserves distinct occurrences across duplicate lines and log rollover', async ({
  page,
}) => {
  await installSourceEncodeFixture(page);
  const log = page.getByRole('log', { name: 'Recent activity' });
  const repeated = 'Warning: duplicate diagnostic.';
  await page.evaluate(
    (current) => {
      const host = globalThis as any;
      host.__testJobs = [current];
      host.__emitJobs();
    },
    job('rolling', { logStartSequence: 25, logs: [repeated] }),
  );
  await expect(log.getByText(repeated, { exact: true })).toHaveCount(1);
  await page.evaluate((line) => {
    const host = globalThis as any;
    host.__testJobs[0].logs.push('Error: retained between identical diagnostics.', line);
    host.__emitJobs();
  }, repeated);
  await expect(log.locator('.log-error')).toHaveText(
    'Error: retained between identical diagnostics.',
  );
  await expect(log.getByText(repeated, { exact: true })).toHaveCount(2);

  await page.evaluate((line) => {
    const host = globalThis as any;
    const current = host.__testJobs[0];
    current.logStartSequence += 2;
    current.logs = [
      line,
      'Muxing output.',
      'Could not find codec parameters for stream 2 (Attachment: none)',
    ];
    host.__emitJobs();
  }, repeated);
  await expect(log.getByText('Muxing output.', { exact: true })).toHaveCount(1);
  await page.evaluate(() => {
    const host = globalThis as any;
    host.__testJobs[0].logs.push(
      "Consider increasing the value for the 'analyzeduration'",
      '[consumer] Encoding: 16/50 Frames @ 3.00 fps',
      'Checking the output.',
    );
    host.__emitJobs();
  });
  await expect(log.getByText('Checking the output.', { exact: true })).toHaveCount(1);
  await expect(log.getByText(repeated, { exact: true })).toHaveCount(2);
  await expect(log).not.toContainText('codec parameters');
  await expect(log).not.toContainText('analyzeduration');
  await expect(log).not.toContainText('Frames @');
});
