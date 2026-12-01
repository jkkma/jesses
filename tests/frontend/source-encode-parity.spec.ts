import { test, expect } from '@playwright/test';
import { source, installSourceEncodeFixture } from './helpers/source-encode-fixture';

test.beforeEach(async ({ page }) => {
  await installSourceEncodeFixture(page);
});

test('source tabs, defaults and conditional options follow each encoding view', async ({
  page,
}) => {
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const quick = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await expect(quick.getByRole('tab')).toHaveText([
    'Video',
    'Audio',
    'Subtitles',
    'Metadata',
    'Advanced',
  ]);
  await expect(quick.getByLabel('Codec', { exact: true })).toHaveValue('svtAv1Hdr');
  await expect(quick.getByLabel('Container')).toHaveValue('mp4');
  await expect(quick.getByLabel('Quality Mode')).toHaveValue('quality');
  await quick.getByRole('tab', { name: 'Audio', exact: true }).click();
  await expect(quick.getByLabel('Codec', { exact: true })).toHaveValue('opus');
  await expect(quick.getByLabel('Bitrate (Kbps)')).toHaveValue('128');
  await expect(quick.getByLabel('Channels')).toHaveValue('preserve');
  await quick.getByLabel('Configuration').selectOption('perTrack');
  await expect(quick.getByLabel('Configuration')).toHaveValue('same');
  await expect(quick.getByRole('alert')).toContainText('requires a loaded audio track');
  await page.getByRole('button', { name: 'AV1AN', exact: true }).click();
  const av1an = page.getByRole('region', { name: 'AV1AN', exact: true });
  await expect(av1an.getByRole('tab')).toHaveText([
    'Video',
    'Audio & Tracks',
    'AV1AN Options',
    'Advanced',
  ]);
  await av1an.getByRole('tab', { name: 'AV1AN Options' }).click();
  await expect(av1an.getByLabel('Split Method')).toHaveValue('sceneDetection');
});

test('global Run emits typed default source settings and selected tracks', async ({ page }) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const quick = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await quick.getByLabel('Output Path', { exact: true }).fill('/media/output');
  await page.getByRole('button', { name: 'Run: Encode', exact: true }).click();
  await expect
    .poll(async () =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some((call: any) => call.command === 'mock_start_encode'),
      ),
    )
    .toBe(true);
  const calls = await page.evaluate(() => (globalThis as any).__sourceCalls);
  const request = calls.find((call: any) => call.command === 'mock_start_encode')?.payload.request;
  expect(request.source).toMatchObject({
    inputPath: '/media/input.mkv',
    outputPath: '/media/output.mp4',
    streamIndices: [0, 1, 2],
  });
  expect(request.settings).toMatchObject({
    backend: 'standalone',
    encoder: 'svtAv1Hdr',
    crf: 20,
    svtCrfQuarterSteps: 80,
    audio: [{ streamIndex: 1, codec: 'opus', bitrateKbps: 128, channels: 'preserve' }],
  });
});

test('image codec uses full-source image request and source quality', async ({ page }) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const quick = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await quick.getByLabel('Codec', { exact: true }).selectOption('gif');
  await expect(quick.getByLabel('Container')).toHaveCount(0);
  await expect(quick.getByLabel('Quality', { exact: true })).toHaveValue('128');
  await quick.getByLabel('Output Path', { exact: true }).fill('/media/output');
  await page.getByRole('button', { name: 'Run: Encode', exact: true }).click();
  await expect
    .poll(async () =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some((c: any) => c.command === 'mock_image_execution'),
      ),
    )
    .toBe(true);
  const calls = await page.evaluate(() => (globalThis as any).__sourceCalls);
  const request = calls.find((c: any) => c.command === 'mock_image_execution').payload.request;
  expect(request).toMatchObject({
    operation: 'export',
    inputPath: '/media/input.mkv',
    streamIndex: 0,
    fullSource: true,
    format: 'gif',
    outputPath: '/media/output.gif',
    quality: 128,
  });
});

test('source output box is a stem; format switches and collisions resolve to the written target', async ({
  page,
}) => {
  await page.evaluate(() => {
    (globalThis as any).__occupied = [
      '/media/input.mp4',
      '/media/chosen.mkv',
      '/media/chosen.gif',
      '/media/chosen',
    ];
  });
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await expect(q.getByLabel('Output Path', { exact: true })).toHaveValue('/media/input (1)');
  await q.getByLabel('Output Path', { exact: true }).fill('/media/chosen');
  await q.getByLabel('Container').selectOption('matroska');
  await expect(q.getByLabel('Output Path', { exact: true })).toHaveValue('/media/chosen (1)');
  await q.getByLabel('Output Path', { exact: true }).fill('/media/chosen');
  await q.getByLabel('Codec', { exact: true }).selectOption('gif');
  await expect(q.getByLabel('Output Path', { exact: true })).toHaveValue('/media/chosen (1)');
  await q.getByLabel('Output Path', { exact: true }).fill('/media/chosen');
  await q.getByLabel('Codec', { exact: true }).selectOption('png');
  await expect(q.getByLabel('Output Path', { exact: true })).toHaveValue('/media/chosen (1)');
  await q.getByLabel('Output Path', { exact: true }).fill('/media/chosen');
  await page.getByRole('button', { name: 'Run: Encode', exact: true }).click();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.find((c: any) => c.command === 'mock_image_execution')
            ?.payload.request.outputPath,
      ),
    )
    .toBe('/media/chosen (1)');
});

test('an image-sequence source suggests the original dotted folder name', async ({ page }) => {
  const sequence = {
    ...source,
    id: 'sequence',
    path: '/cache/materialized.mkv',
    name: 'Frames.v1',
    source: {
      kind: 'imageSequence',
      directoryPath: '/pictures/Frames.v1',
      frameRate: { numerator: 30, denominator: 1 },
      extension: 'png',
      frameCount: 3,
      sequenceFingerprint: 'test',
    },
  };
  await page.evaluate((media) => {
    const host = globalThis as any;
    host.__setSourceMedia(media);
    host.__mediaByPath[media.path] = media;
  }, sequence);
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await expect(q.getByLabel('Output Path', { exact: true })).toHaveValue('/pictures/Frames.v1');
});

test('browse strips known Quick extensions but keeps dotted names, and AV1AN strips the final extension', async ({
  page,
}) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await page.evaluate(() => {
    (globalThis as any).__savePath = '/media/My.Movie.2020';
  });
  await q.getByRole('button', { name: 'Browse output path' }).click();
  await expect(q.getByLabel('Output Path', { exact: true })).toHaveValue('/media/My.Movie.2020');
  await page.evaluate(() => {
    (globalThis as any).__savePath = '/media/My.Movie.MP4';
  });
  await q.getByRole('button', { name: 'Browse output path' }).click();
  await expect(q.getByLabel('Output Path', { exact: true })).toHaveValue('/media/My.Movie');
  await page.evaluate(() => {
    (globalThis as any).__savePath = null;
  });
  await q.getByRole('button', { name: 'Browse output path' }).click();
  await expect(q.getByLabel('Output Path', { exact: true })).toHaveValue('/media/My.Movie');
  await page.getByRole('button', { name: 'AV1AN', exact: true }).click();
  const a = page.getByRole('region', { name: 'AV1AN', exact: true });
  await page.evaluate(() => {
    (globalThis as any).__savePath = '/media/My.Movie.2020';
  });
  await a.getByRole('button', { name: 'Browse output path' }).click();
  await expect(a.getByLabel('Output Path', { exact: true })).toHaveValue('/media/My.Movie');
});

test('a delayed name check cannot overwrite a newer edit, and resolution failures prevent a run', async ({
  page,
}) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await expect(q.getByLabel('Output Path', { exact: true })).toHaveValue('/media/input');
  await page.evaluate(() => {
    const host = globalThis as any;
    host.__holdResolution = new Promise((resolve) => (host.__releaseResolution = resolve));
  });
  await q.getByLabel('Container').selectOption('mp4');
  await q.getByLabel('Output Path', { exact: true }).fill('/media/newer.name');
  await page.evaluate(() => {
    const host = globalThis as any;
    host.__releaseResolution();
    host.__holdResolution = null;
  });
  await expect(q.getByLabel('Output Path', { exact: true })).toHaveValue('/media/newer.name');
  await page.evaluate(() => {
    (globalThis as any).__resolutionFailure = 'Destination cannot be read';
  });
  await page.getByRole('button', { name: 'Run: Encode', exact: true }).click();
  await expect(q.getByRole('alert')).toContainText('Destination cannot be read');
  expect(
    await page.evaluate(() =>
      (globalThis as any).__sourceCalls.some((c: any) => c.command === 'mock_start_encode'),
    ),
  ).toBe(false);
});

test('AV1AN applies the selected container to the output stem when starting', async ({ page }) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'AV1AN', exact: true }).click();
  const a = page.getByRole('region', { name: 'AV1AN', exact: true });
  await a.getByLabel('Container').selectOption('webm');
  await a.getByLabel('Output Path', { exact: true }).fill('/media/edit.with.dots');
  await page.getByRole('button', { name: 'Run: AV1AN encode', exact: true }).click();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.find((c: any) => c.command === 'mock_start_encode')
            ?.payload.request.source.outputPath,
      ),
    )
    .toBe('/media/edit.with.dots.webm');
});

test('a new source uses the saved default folder and falls back beside source when it is missing', async ({
  page,
}) => {
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings' });
  const input = settings.getByPlaceholder('Leave empty to save next to the source file');
  await input.fill('/exports');
  await input.blur();
  await expect
    .poll(async () =>
      page.evaluate(() => (globalThis as any).__preferences.general.defaultOutputDirectory),
    )
    .toBe('/exports');
  await page.getByRole('button', { name: 'File List', exact: true }).click();
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await expect(q.getByLabel('Output Path', { exact: true })).toHaveValue('/exports/input');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await input.fill('/missing');
  await input.blur();
  await expect
    .poll(async () =>
      page.evaluate(() => (globalThis as any).__preferences.general.defaultOutputDirectory),
    )
    .toBe('/missing');
  await page.getByRole('button', { name: 'File List', exact: true }).click();
  await page.getByRole('option', { name: /input.mkv/ }).click();
  await page.getByRole('button', { name: 'Remove', exact: true }).click();
  const second = { ...source, id: 'source-2', path: '/media/second.mkv', name: 'second.mkv' };
  await page.evaluate((media) => (globalThis as any).__setSourceMedia(media), second);
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  await expect(q.getByLabel('Output Path', { exact: true })).toHaveValue('/media/second');
});

test('changing format while the default lookup is pending retains its configured folder', async ({
  page,
}) => {
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const input = page.getByPlaceholder('Leave empty to save next to the source file');
  await input.fill('/exports');
  await input.blur();
  await expect
    .poll(async () =>
      page.evaluate(() => (globalThis as any).__preferences.general.defaultOutputDirectory),
    )
    .toBe('/exports');
  await page.getByRole('button', { name: 'File List', exact: true }).click();
  await page.evaluate(() => {
    const host = globalThis as any;
    host.__holdResolution = new Promise((resolve) => (host.__releaseResolution = resolve));
  });
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByLabel('Container').selectOption('mp4');
  await expect(page.getByRole('button', { name: 'Run: Encode', exact: true })).toBeDisabled();
  await page.evaluate(() => {
    const host = globalThis as any;
    host.__releaseResolution();
    host.__holdResolution = null;
  });
  await expect(q.getByLabel('Output Path', { exact: true })).toHaveValue('/exports/input');
  await expect(page.getByRole('button', { name: 'Run: Encode', exact: true })).toBeEnabled();
});

test('an encode snapshots its output, format and settings before awaiting name resolution', async ({
  page,
}) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByLabel('Output Path', { exact: true }).fill('/media/original');
  await page.evaluate(() => {
    const host = globalThis as any;
    host.__holdResolution = new Promise((resolve) => (host.__releaseResolution = resolve));
  });
  await page.getByRole('button', { name: 'Run: Encode', exact: true }).click();
  await q.getByLabel('Output Path', { exact: true }).fill('/media/newer');
  await q.getByLabel('Quality', { exact: true }).fill('42');
  await page.evaluate(() => {
    const host = globalThis as any;
    host.__releaseResolution();
    host.__holdResolution = null;
  });
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.find((c: any) => c.command === 'mock_start_encode')
            ?.payload.request,
      ),
    )
    .toMatchObject({ source: { outputPath: '/media/original.mp4' }, settings: { crf: 20 } });
  await expect(q.getByLabel('Output Path', { exact: true })).toHaveValue('/media/newer');
});

for (const [codec, format] of [
  ['gif', 'gif'],
  ['png', 'pngSequence'],
  ['jpg', 'jpegSequence'],
] as const) {
  test(`${format} burns the ${codec === 'gif' ? 'checked' : 'unchecked'} selected subtitle`, async ({
    page,
  }) => {
    await page.getByRole('button', { name: 'Add Files…' }).click();
    await page.getByRole('button', { name: 'Load Tracks' }).click();
    if (codec !== 'gif') await page.getByRole('checkbox', { name: /Include .*Subtitle/ }).uncheck();
    await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
    const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
    await q.getByLabel('Codec', { exact: true }).selectOption(codec);
    await q.getByRole('tab', { name: 'Subtitles' }).click();
    await q.getByLabel('Burn In').selectOption('2');
    await q.getByLabel('Output Path', { exact: true }).fill('/media/captions');
    await page.getByRole('button', { name: 'Run: Encode', exact: true }).click();
    await expect
      .poll(async () =>
        page.evaluate(
          () =>
            (globalThis as any).__sourceCalls.find((c: any) => c.command === 'mock_image_execution')
              ?.payload.request,
        ),
      )
      .toMatchObject({
        format,
        processing: { subtitleBurnIn: { source: 'primary', streamIndex: 2 } },
      });
  });
}

test('disabled image subtitle burn emits no subtitle source', async ({ page }) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByLabel('Codec', { exact: true }).selectOption('gif');
  await q.getByLabel('Output Path', { exact: true }).fill('/media/no-caption');
  await page.getByRole('button', { name: 'Run: Encode', exact: true }).click();
  await expect
    .poll(async () =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some((c: any) => c.command === 'mock_image_execution'),
      ),
    )
    .toBe(true);
  const request = await page.evaluate(
    () =>
      (globalThis as any).__sourceCalls.find((c: any) => c.command === 'mock_image_execution')
        .payload.request,
  );
  expect(request.processing).not.toHaveProperty('subtitleBurnIn');
});

for (const checked of [true, false])
  test(`image export uses the ${checked ? 'checked' : 'unchecked'} loaded subtitle when another file supplies video`, async ({
    page,
  }) => {
    const main = {
      id: 'subtitle-source',
      path: '/media/subtitles.mkv',
      name: 'subtitles.mkv',
      sizeBytes: '500',
      durationSeconds: 12,
      format: 'matroska',
      streams: [
        {
          index: 2,
          kind: 'subtitle',
          codec: 'subrip',
          width: null,
          height: null,
          frameRate: null,
          sampleRate: null,
          channels: null,
          language: 'eng',
          title: 'Main subtitle',
        },
      ],
    };
    const video = {
      id: 'video-source',
      path: '/media/video.mkv',
      name: 'video.mkv',
      sizeBytes: '1000',
      durationSeconds: 12,
      format: 'matroska',
      streams: [
        {
          index: 0,
          kind: 'video',
          codec: 'h264',
          width: 1920,
          height: 1080,
          frameRate: '24/1',
          fieldOrder: 'tt',
          sampleRate: null,
          channels: null,
          language: null,
          title: null,
        },
      ],
    };
    await page.evaluate((media) => (globalThis as any).__setSourceMedia(media), main);
    await page.getByRole('button', { name: 'Add Files…' }).click();
    await page.getByRole('button', { name: 'Load Tracks' }).click();
    await page.getByRole('button', { name: 'File List', exact: true }).click();
    await page.evaluate((media) => (globalThis as any).__setSourceMedia(media), video);
    await page.getByRole('button', { name: 'Add Files…' }).click();
    await page.getByRole('button', { name: 'Add to file list' }).click();
    await page.getByRole('option', { name: /video.mkv/ }).click();
    await page.getByRole('button', { name: 'Load Tracks' }).click();
    if (!checked) await page.getByRole('checkbox', { name: /Include .*Main subtitle/ }).uncheck();
    await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
    const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
    await q.getByLabel('Codec', { exact: true }).selectOption('gif');
    await q.getByRole('tab', { name: 'Subtitles' }).click();
    await q.getByLabel('Burn In').selectOption('2');
    await q.getByLabel('Output Path', { exact: true }).fill('/media/captions');
    await page.getByRole('button', { name: 'Run: Encode', exact: true }).click();
    await expect
      .poll(async () =>
        page.evaluate(
          () =>
            (globalThis as any).__sourceCalls.find((c: any) => c.command === 'mock_image_execution')
              ?.payload.request,
        ),
      )
      .toMatchObject({
        inputPath: '/media/video.mkv',
        processing: {
          subtitleBurnIn: { source: 'external', inputPath: '/media/subtitles.mkv', streamIndex: 2 },
        },
      });
  });

test('image batch freezes naming and applies subtitle ordinal to each source', async ({ page }) => {
  const second = {
    ...source,
    id: 'source-2',
    path: '/other/second.mkv',
    name: 'second.mkv',
    streams: source.streams.map((stream) =>
      stream.kind === 'subtitle' ? { ...stream, index: 7 } : stream,
    ),
  };
  await page.evaluate(
    ({ first, second }) => {
      const host = globalThis as any;
      host.__pickerPaths = [first.path, second.path];
      host.__mediaByPath = { [first.path]: first, [second.path]: second };
      host.__batchOutputPaths = ['/media/reserved (1).gif', '/other/reserved.gif'];
    },
    { first: source, second },
  );
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('combobox', { name: 'Mode', exact: true }).selectOption('batch');
  await page.getByLabel('Output Names').fill('{name}_{index}_{codec}_{quality}_{width}');
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByLabel('Codec', { exact: true }).selectOption('gif');
  await q.getByRole('tab', { name: 'Subtitles' }).click();
  await q.getByLabel('Burn In').selectOption('2');
  await expect(q.getByLabel('Output Path', { exact: true })).toHaveCount(0);
  await expect(q.getByRole('region', { name: 'Batch output' })).toContainText(
    '/media/reserved (1).gif',
  );
  const baseline = await page.evaluate(() => {
    const host = globalThis as any;
    host.__holdBatchResolution = new Promise(
      (resolve) => (host.__releaseBatchResolution = resolve),
    );
    return host.__sourceCalls.filter((c: any) => c.command === 'resolve_batch_output_paths').length;
  });
  await page.getByRole('button', { name: 'Run Batch: Encode' }).click();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.filter(
            (c: any) => c.command === 'resolve_batch_output_paths',
          ).length,
      ),
    )
    .toBeGreaterThan(baseline);
  await q.getByRole('tab', { name: 'Video', exact: true }).click();
  await q.getByLabel('Quality', { exact: true }).fill('64');
  await page.evaluate(() => (globalThis as any).__releaseBatchResolution());
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.filter((c: any) => c.command === 'mock_image_execution')
            .length,
      ),
    )
    .toBe(2);
  const calls = await page.evaluate(() => (globalThis as any).__sourceCalls);
  const naming = calls.filter((c: any) => c.command === 'resolve_batch_output_paths')[baseline]
    .payload.request;
  expect(naming).toMatchObject({
    target: { kind: 'image', format: 'gif' },
    naming: { codec: 'gif', quality: '128', preset: '' },
    outputNameTemplate: '{name}_{index}_{codec}_{quality}_{width}',
    defaultOutputDirectory: '',
    inputs: [
      { inputPath: '/media/input.mkv', width: 1920, height: 1080 },
      { inputPath: '/other/second.mkv', width: 1920, height: 1080 },
    ],
  });
  const images = calls
    .filter((c: any) => c.command === 'mock_image_execution')
    .map((c: any) => c.payload.request);
  expect(images).toMatchObject([
    {
      outputPath: '/media/reserved (1).gif',
      quality: 128,
      processing: { subtitleBurnIn: { source: 'primary', streamIndex: 2 } },
    },
    {
      outputPath: '/other/reserved.gif',
      quality: 128,
      processing: { subtitleBurnIn: { source: 'primary', streamIndex: 7 } },
    },
  ]);
});

test('an image batch reports a name resolution failure for one source and continues', async ({
  page,
}) => {
  const second = { ...source, id: 'source-2', path: '/other/second.mkv', name: 'second.mkv' };
  await page.evaluate(
    ({ first, second }) => {
      const host = globalThis as any;
      host.__pickerPaths = [first.path, second.path];
      host.__mediaByPath = { [first.path]: first, [second.path]: second };
      host.__batchItemError = 0;
    },
    { first: source, second },
  );
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('combobox', { name: 'Mode', exact: true }).selectOption('batch');
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByLabel('Codec', { exact: true }).selectOption('gif');
  await page.getByRole('button', { name: 'Run Batch: Encode' }).click();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.filter((c: any) => c.command === 'mock_image_execution')
            .length,
      ),
    )
    .toBe(1);
  await page.getByRole('button', { name: 'File List', exact: true }).click();
  await expect(page.getByRole('option', { name: /input.mkv/ })).toContainText('Failed');
  await expect(page.getByRole('option', { name: /second.mkv/ })).toContainText('Done');
  const calls = await page.evaluate(() => (globalThis as any).__sourceCalls);
  expect(
    calls.find((c: any) => c.command === 'mock_image_execution').payload.request.inputPath,
  ).toBe('/other/second.mkv');
});

test('encode batch sends source naming and per-file subtitle ordinal with native destinations', async ({
  page,
}) => {
  const second = {
    ...source,
    id: 'source-2',
    path: '/other/second.mkv',
    name: 'second.mkv',
    streams: source.streams.map((stream) =>
      stream.kind === 'subtitle' ? { ...stream, index: 7 } : stream,
    ),
  };
  await page.evaluate(
    ({ first, second }) => {
      const host = globalThis as any;
      host.__pickerPaths = [first.path, second.path];
      host.__mediaByPath = { [first.path]: first, [second.path]: second };
      host.__batchOutputPaths = ['/media/first (1).mp4', '/other/second (1).mp4'];
    },
    { first: source, second },
  );
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('combobox', { name: 'Mode', exact: true }).selectOption('batch');
  await page.getByLabel('Output Names').fill('{name}_{codec}_{preset}');
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await expect(q.getByLabel('Output Path', { exact: true })).toHaveCount(0);
  await q.getByRole('tab', { name: 'Subtitles' }).click();
  await q.getByLabel('Burn In').selectOption('2');
  await page.getByRole('button', { name: 'Run Batch: Encode' }).click();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.filter((c: any) => c.command === 'mock_start_encode')
            .length,
      ),
    )
    .toBe(2);
  const calls = await page.evaluate(() => (globalThis as any).__sourceCalls);
  const preview = calls.find((c: any) => c.command === 'preview_encode_batch').payload.request;
  expect(preview).toMatchObject({
    outputDirectory: '',
    outputContainer: 'mp4',
    outputNameTemplate: '{name}_{codec}_{preset}',
    sourceNaming: { codec: 'av1', quality: '20', preset: '4' },
  });
  expect(preview.inputs.map((input: any) => input.subtitles)).toEqual([
    [{ streamIndex: 2, mode: 'copy', burnIn: true }],
    [{ streamIndex: 7, mode: 'copy', burnIn: true }],
  ]);
  expect(
    calls
      .filter((c: any) => c.command === 'mock_start_encode')
      .map((c: any) => c.payload.request.source.outputPath),
  ).toEqual(['/media/first (1).mp4', '/other/second (1).mp4']);
});

test('source YADIF selection resolves into typed deinterlace settings', async ({ page }) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const quick = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await quick.getByLabel('Deinterlace').selectOption('yadif');
  await quick.getByRole('checkbox', { name: 'One frame per field' }).check();
  await quick.getByLabel('Output Path', { exact: true }).fill('/media/output');
  await page.getByRole('button', { name: 'Run: Encode', exact: true }).click();
  await expect
    .poll(async () =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some((c: any) => c.command === 'mock_start_encode'),
      ),
    )
    .toBe(true);
  const calls = await page.evaluate(() => (globalThis as any).__sourceCalls);
  const request = calls.find((c: any) => c.command === 'mock_start_encode').payload.request;
  expect(request.settings.temporal.deinterlace).toEqual({
    engine: 'yadif',
    mode: 'bob',
    fieldOrder: 'topFirst',
  });
});

test('source codec menu runs the SVT-AV1-HDR build with 10-bit output', async ({ page }) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const quick = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await quick.getByLabel('Codec', { exact: true }).selectOption('x264');
  await expect(quick.getByLabel('Color Format')).toHaveValue('yuv420p');
  await quick.getByLabel('Codec', { exact: true }).selectOption('svtAv1Hdr');
  await expect(quick.getByLabel('Color Format')).toHaveValue('yuv420p10le');
  await quick.getByLabel('Output Path', { exact: true }).fill('/media/output');
  await page.getByRole('button', { name: 'Run: Encode', exact: true }).click();
  await expect
    .poll(async () =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some((c: any) => c.command === 'mock_start_encode'),
      ),
    )
    .toBe(true);
  const calls = await page.evaluate(() => (globalThis as any).__sourceCalls);
  const request = calls.find((c: any) => c.command === 'mock_start_encode').payload.request;
  expect(request.settings).toMatchObject({
    encoder: 'svtAv1Hdr',
    outputPixelFormat: 'yuv420p10le',
    hdrTune: 'visualQuality',
  });
});

test('source menus and codec-dependent options match the CPU-only user scope', async ({ page }) => {
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await expect(q.getByLabel('Codec', { exact: true })).toBeVisible();
  const options = async (label: string) =>
    q.getByLabel(label, { exact: true }).locator('option').allTextContents();
  expect(await options('Codec')).toEqual([
    'Copy Video Without Re-Encoding',
    'Disable (Strip Video)',
    'H.264 / AVC (x264)',
    'H.265 / HEVC (x265)',
    'VP9 (VPX)',
    'AV1 (SVT-AV1)',
    'AV1 (SVT-AV1-HDR)',
    'AV1 (AOM)',
    'GIF [Animated GIF]',
    'PNG [Image Sequence]',
    'JPEG [Image Sequence]',
  ]);
  expect(await options('Container')).toEqual(['MP4', 'MKV', 'WEBM', 'MOV', 'M4A', 'OGG']);
  expect(await options('Quality Mode')).toEqual([
    'CRF',
    'Target Bitrate (Kbps)',
    'Target Filesize (MB)',
  ]);
  expect(await options('Preset / Effort')).toEqual(Array.from({ length: 13 }, (_, i) => String(i)));
  expect(await options('Color Format')).toEqual(['YUV - 4:2:0 - 8 bit', 'YUV - 4:2:0 - 10 bit']);
  const cases = [
    {
      codec: 'x264',
      quality: '20',
      preset: '5',
      presets: [
        'veryslow',
        'slower',
        'slow',
        'medium',
        'fast',
        'faster',
        'veryfast',
        'superfast',
        'ultrafast',
      ],
      colors: [
        'YUV - 4:2:0 - 8 bit',
        'YUV - 4:2:2 - 8 bit',
        'YUV - 4:4:4 - 8 bit',
        'YUV - 4:2:0 - 10 bit',
        'YUV - 4:2:2 - 10 bit',
        'YUV - 4:4:4 - 10 bit',
      ],
    },
    {
      codec: 'x265Standalone',
      quality: '22',
      preset: '5',
      presets: [
        'veryslow',
        'slower',
        'slow',
        'medium',
        'fast',
        'faster',
        'veryfast',
        'superfast',
        'ultrafast',
      ],
      colors: [
        'YUV - 4:2:0 - 8 bit',
        'YUV - 4:2:2 - 8 bit',
        'YUV - 4:4:4 - 8 bit',
        'YUV - 4:2:0 - 10 bit',
        'YUV - 4:2:2 - 10 bit',
        'YUV - 4:4:4 - 10 bit',
      ],
    },
    {
      codec: 'vpxStandalone',
      quality: '30',
      preset: '3',
      presets: Array.from({ length: 9 }, (_, i) => String(i)),
      colors: [
        'YUV - 4:2:0 - 8 bit',
        'YUV - 4:4:4 - 8 bit',
        'YUV - 4:2:0 - 10 bit',
        'YUV - 4:4:4 - 10 bit',
      ],
    },
    {
      codec: 'svtAv1Hdr',
      quality: '20',
      preset: '4',
      presets: Array.from({ length: 13 }, (_, i) => String(i)),
      colors: ['YUV - 4:2:0 - 8 bit', 'YUV - 4:2:0 - 10 bit'],
    },
    {
      codec: 'aomAv1',
      quality: '30',
      preset: '6',
      presets: Array.from({ length: 9 }, (_, i) => String(i)),
      colors: [
        'YUV - 4:2:0 - 8 bit',
        'YUV - 4:2:2 - 8 bit',
        'YUV - 4:4:4 - 8 bit',
        'YUV - 4:2:0 - 10 bit',
        'YUV - 4:2:2 - 10 bit',
        'YUV - 4:4:4 - 10 bit',
      ],
    },
  ];
  for (const row of cases) {
    await q.getByLabel('Codec', { exact: true }).selectOption(row.codec);
    await expect(q.getByLabel('Quality', { exact: true })).toHaveValue(row.quality);
    await expect(q.getByLabel('Preset / Effort')).toHaveValue(row.preset);
    expect(await options('Preset / Effort')).toEqual(row.presets);
    expect(await options('Color Format')).toEqual(row.colors);
  }
  await q.getByLabel('Codec', { exact: true }).selectOption('copy');
  await expect(q.getByLabel('Quality Mode')).toBeDisabled();
  await expect(q.getByLabel('Frame Rate')).toBeDisabled();
  await expect(q.getByLabel('Crop')).toBeDisabled();
  await expect(q.getByLabel('Resize')).toBeDisabled();
  await expect(q.getByLabel('Borders')).toBeDisabled();
  await q.getByRole('tab', { name: 'Audio', exact: true }).click();
  expect(await options('Codec')).toEqual([
    'Copy Audio Without Re-Encoding',
    'Disable (Strip Audio)',
    'AAC (Advanced Audio Coding)',
    'Opus (VBR)',
    'Vorbis',
    'E-AC-3 (Dolby Digital Plus)',
    'MP3',
    'FLAC (Free Lossless Audio Coding)',
  ]);
  expect(await options('Loudness')).toEqual([
    'No normalization',
    '-14 LUFS (YouTube, Spotify)',
    '-16 LUFS (podcast, mobile)',
    '-23 LUFS (EBU R128 broadcast)',
  ]);
  await q.getByRole('tab', { name: 'Subtitles' }).click();
  expect(await options('Codec')).toEqual([
    'Copy Subtitles Without Re-Encoding',
    'Disable (Strip Subtitles)',
    'Mov_Text (3GPP Timed Text) - For MP4/MOV',
    'SRT (SubRip Text) - For MKV',
    'WebVTT (Web Video Text Tracks) - For WEBM',
  ]);
  await page.getByRole('button', { name: 'AV1AN', exact: true }).click();
  const a = page.getByRole('region', { name: 'AV1AN', exact: true });
  await expect(a.getByLabel('Container').locator('option')).toHaveText(['MKV', 'WEBM', 'MP4']);
  expect(await a.getByLabel('Encoder').locator('option').allTextContents()).toEqual([
    'AV1 (AOM)',
    'AV1 (SVT-AV1)',
    'AV1 (SVT-AV1-HDR)',
    'VP9 (VPX)',
    'H.265 / HEVC (x265)',
    'H.264 / AVC (x264)',
  ]);
  for (const [metric, value, min, max, step] of [
    ['vmaf', '95', '10', '99', '1'],
    ['ssimulacra2', '80', '30', '99', '1'],
    ['butteraugli', '4', '0.5', '10', '0.1'],
    ['xpsnrWeighted', '40', '20', '60', '0.5'],
  ]) {
    await a.getByLabel('Quality Mode').selectOption(metric);
    const quality = a.getByLabel('Quality', { exact: true });
    await expect(quality).toHaveValue(value);
    await expect(quality).toHaveAttribute('min', min);
    await expect(quality).toHaveAttribute('max', max);
    await expect(quality).toHaveAttribute('step', step);
  }
});

test('decimal target, numeric channels, normalization and retained MOV_TEXT burn map to native settings', async ({
  page,
}) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByLabel('Quality Mode').selectOption('targetSize');
  await q.getByLabel('Quality', { exact: true }).fill('50.1');
  await q.getByRole('tab', { name: 'Audio', exact: true }).click();
  await q.getByLabel('Loudness').selectOption('-16');
  await q.getByLabel('Configuration').selectOption('perTrack');
  const dialog = page.getByRole('dialog', { name: 'Configure Audio Tracks' });
  await dialog.getByLabel('Channels for track 1').fill('3');
  await dialog.getByLabel('Bitrate for track 1').fill('192');
  await dialog.getByRole('button', { name: 'OK' }).click();
  await q.getByRole('button', { name: 'Configure…' }).click();
  await expect(dialog.getByLabel('Channels for track 1')).toHaveValue('3');
  await dialog.getByLabel('Channels for track 1').fill('7');
  await dialog.getByRole('button', { name: 'Close' }).click();
  await q.getByRole('button', { name: 'Configure…' }).click();
  await expect(dialog.getByLabel('Channels for track 1')).toHaveValue('3');
  await dialog.getByRole('button', { name: 'Close' }).click();
  await q.getByRole('tab', { name: 'Subtitles' }).click();
  expect(await q.getByLabel('Burn In').locator('option').allTextContents()).toEqual([
    'Disabled',
    '#01 - ENG - Subtitles (SRT)',
  ]);
  await q.getByLabel('Codec', { exact: true }).selectOption('movText');
  await q.getByLabel('Burn In').selectOption('2');
  await q.getByLabel('Output Path', { exact: true }).fill('/media/output');
  await page.getByRole('button', { name: 'Run: Encode', exact: true }).click();
  await expect
    .poll(async () =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some((c: any) => c.command === 'mock_start_encode'),
      ),
    )
    .toBe(true);
  const calls = await page.evaluate(() => (globalThis as any).__sourceCalls);
  const request = calls.find((c: any) => c.command === 'mock_start_encode').payload.request;
  expect(request.settings.rateControl).toEqual({
    mode: 'targetSizeDecimal',
    targetSizeTenthsMb: 501,
  });
  expect(request.settings.audio).toEqual([
    {
      streamIndex: 1,
      codec: 'opus',
      channels: { explicit: { count: 3, layout: 'ffmpegDefault' } },
      bitrateKbps: 192,
      normalization: { target: 'lufs16' },
    },
  ]);
  expect(request.settings.subtitles).toEqual([{ streamIndex: 2, mode: 'movText', burnIn: true }]);
});

test('AV1AN source-specific codec defaults, options and fixed-image controls', async ({ page }) => {
  await page.getByRole('button', { name: 'AV1AN', exact: true }).click();
  const a = page.getByRole('region', { name: 'AV1AN', exact: true });
  await expect(a.getByLabel('Quality Mode', { exact: true })).toBeVisible();
  const list = async (label: string) =>
    a.getByLabel(label, { exact: true }).locator('option').allTextContents();
  expect(await list('Quality Mode')).toEqual([
    'CRF',
    'Target VMAF',
    'Target SSIMULACRA2',
    'Target Butteraugli',
    'Target XPSNR',
  ]);
  const yuv = [
    'YUV - 4:2:0 - 8 bit',
    'YUV - 4:2:2 - 8 bit',
    'YUV - 4:4:4 - 8 bit',
    'YUV - 4:2:0 - 10 bit',
    'YUV - 4:2:2 - 10 bit',
    'YUV - 4:4:4 - 10 bit',
  ];
  const rows = [
    {
      encoder: 'aomAv1',
      q: '30',
      max: '63',
      p: '6',
      poptions: Array.from({ length: 7 }, (_, i) => String(i)),
      colors: yuv,
      format: 'yuv420p10le',
    },
    {
      encoder: 'svtAv1',
      q: '35',
      max: '63',
      p: '4',
      poptions: Array.from({ length: 13 }, (_, i) => String(i)),
      colors: [yuv[0], yuv[3]],
      format: 'yuv420p10le',
    },
    {
      encoder: 'vpxStandalone',
      q: '30',
      max: '50',
      p: '3',
      poptions: Array.from({ length: 7 }, (_, i) => String(i)),
      colors: [yuv[0], yuv[2], yuv[3], yuv[5]],
      format: 'yuv420p10le',
    },
    {
      encoder: 'x265Standalone',
      q: '22',
      max: '51',
      p: '5',
      poptions: ['veryslow', 'slower', 'slow', 'medium', 'fast', 'faster', 'veryfast', 'superfast'],
      colors: yuv,
      format: 'yuv420p',
    },
    {
      encoder: 'x264',
      q: '20',
      max: '51',
      p: '5',
      poptions: [
        'veryslow',
        'slower',
        'slow',
        'medium',
        'fast',
        'faster',
        'veryfast',
        'superfast',
        'ultrafast',
      ],
      colors: yuv,
      format: 'yuv420p',
    },
  ];
  for (const row of rows) {
    await a.getByLabel('Encoder').selectOption(row.encoder);
    await expect(a.getByLabel('Quality', { exact: true })).toHaveValue(row.q);
    await expect(a.getByLabel('Quality', { exact: true })).toHaveAttribute('min', '0');
    await expect(a.getByLabel('Quality', { exact: true })).toHaveAttribute('max', row.max);
    await expect(a.getByLabel('Preset / Effort')).toHaveValue(row.p);
    expect(await list('Preset / Effort')).toEqual(row.poptions);
    expect(await list('Color Format')).toEqual(row.colors);
    await expect(a.getByLabel('Color Format')).toHaveValue(row.format);
  }
  await a.getByRole('tab', { name: 'Audio & Tracks' }).click();
  expect(await list('Channels')).toEqual([
    '0 (Keep original)',
    '2 (Stereo)',
    '6 (5.1 Surround)',
    '8 (7.1 Surround)',
  ]);
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  for (const [codec, quality, formats] of [
    ['gif', '128', []],
    ['png', '0', ['RGB - 8 bit', 'RGBA - 8 bit', 'RGB - 16 bit', 'RGBA - 16 bit']],
    ['jpg', '3', ['YUV - 4:2:0 - 8 bit', 'YUV - 4:2:2 - 8 bit', 'YUV - 4:4:4 - 8 bit']],
  ] as const) {
    await q.getByLabel('Codec', { exact: true }).selectOption(codec);
    await expect(q.getByLabel('Container')).toHaveCount(0);
    await expect(q.getByLabel('Quality Mode')).toBeDisabled();
    await expect(q.getByLabel('Quality', { exact: true })).toHaveValue(quality);
    expect(await q.getByLabel('Color Format').locator('option').allTextContents()).toEqual(formats);
    expect(await q.getByLabel('Preset / Effort').locator('option').count()).toBe(0);
  }
});

test('codec switches retain source quality mode without leaking burn into copied video', async ({
  page,
}) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByRole('tab', { name: 'Subtitles' }).click();
  await q.getByLabel('Burn In').selectOption('2');
  await q.getByRole('tab', { name: 'Video', exact: true }).click();
  await q.getByLabel('Quality Mode').selectOption('bitrate');
  await q.getByLabel('Quality', { exact: true }).fill('1500');
  await q.getByLabel('Codec', { exact: true }).selectOption('copy');
  await expect(q.getByLabel('Quality', { exact: true })).toBeDisabled();
  await q.getByLabel('Output Path', { exact: true }).fill('/media/copied');
  await page.getByRole('button', { name: 'Run: Encode', exact: true }).click();
  await expect
    .poll(async () =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some((c: any) => c.command === 'mock_start_encode'),
      ),
    )
    .toBe(true);
  const calls = await page.evaluate(() => (globalThis as any).__sourceCalls);
  const request = calls.find((c: any) => c.command === 'mock_start_encode').payload.request;
  expect(request.settings.videoMode).toBe('copy');
  expect(request.settings.subtitles ?? []).toEqual([]);
});

test('Advanced custom filters use only the editable source grid', async ({ page }) => {
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByRole('tab', { name: 'Advanced' }).click();
  await expect(q.getByLabel('Filter', { exact: true })).toHaveCount(0);
  await q.getByRole('button', { name: 'Add', exact: true }).click();
  await q.getByLabel('Filter 1').fill('hflip');
  await q.getByRole('button', { name: 'Add', exact: true }).click();
  await q.getByLabel('Filter 2').fill('vflip');
  await q.getByLabel('Filter 1').focus();
  await q.getByRole('button', { name: 'Remove', exact: true }).click();
  await expect(q.getByLabel('Filter 1')).toHaveValue('vflip');
});

test('an unchecked selected burn stays in the source request as render-only', async ({ page }) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('checkbox', { name: /Include .*Subtitle/ }).uncheck();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByRole('tab', { name: 'Subtitles' }).click();
  await q.getByLabel('Burn In').selectOption('2');
  await q.getByLabel('Output Path', { exact: true }).fill('/media/output');
  await page.getByRole('button', { name: 'Run: Encode', exact: true }).click();
  await expect
    .poll(async () =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some((c: any) => c.command === 'mock_start_encode'),
      ),
    )
    .toBe(true);
  const calls = await page.evaluate(() => (globalThis as any).__sourceCalls);
  const request = calls.find((c: any) => c.command === 'mock_start_encode').payload.request;
  expect(request.source.streamIndices).toContain(2);
  expect(request.settings.subtitles).toEqual([{ streamIndex: 2, mode: 'burnIn' }]);
  expect(request.settings.trackOrder).toContainEqual({ streamIndex: 2 });
});

test('checked external main-source subtitle burns while retaining its selected output mode', async ({
  page,
}) => {
  const main = {
    id: 'subtitle-source',
    path: '/media/subtitles.mkv',
    name: 'subtitles.mkv',
    sizeBytes: '500',
    durationSeconds: 12,
    format: 'matroska',
    streams: [
      {
        index: 2,
        kind: 'subtitle',
        codec: 'subrip',
        width: null,
        height: null,
        frameRate: null,
        sampleRate: null,
        channels: null,
        language: 'eng',
        title: 'Main subtitle',
      },
    ],
  };
  const video = {
    id: 'video-source',
    path: '/media/video.mkv',
    name: 'video.mkv',
    sizeBytes: '1000',
    durationSeconds: 12,
    format: 'matroska',
    streams: [
      {
        index: 0,
        kind: 'video',
        codec: 'h264',
        width: 1920,
        height: 1080,
        frameRate: '24/1',
        fieldOrder: 'tt',
        sampleRate: null,
        channels: null,
        language: null,
        title: null,
      },
    ],
  };
  await page.evaluate((media) => (globalThis as any).__setSourceMedia(media), main);
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'File List', exact: true }).click();
  await page.evaluate((media) => (globalThis as any).__setSourceMedia(media), video);
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Add to file list' }).click();
  await expect(page.getByRole('option', { name: /video.mkv/ })).toBeVisible();
  await page.getByRole('option', { name: /video.mkv/ }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByRole('tab', { name: 'Subtitles' }).click();
  await q.getByLabel('Codec', { exact: true }).selectOption('movText');
  await q.getByLabel('Burn In').selectOption('2');
  await q.getByLabel('Output Path', { exact: true }).fill('/media/output');
  await page.getByRole('button', { name: 'Run: Encode', exact: true }).click();
  await expect
    .poll(async () =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some((c: any) => c.command === 'mock_start_encode'),
      ),
    )
    .toBe(true);
  const calls = await page.evaluate(() => (globalThis as any).__sourceCalls);
  const request = calls.find((c: any) => c.command === 'mock_start_encode').payload.request;
  expect(request.source.inputPath).toBe('/media/video.mkv');
  expect(request.settings.externalTracks).toContainEqual(
    expect.objectContaining({
      inputPath: '/media/subtitles.mkv',
      streamIndex: 2,
      subtitleMode: 'movText',
      subtitleBurnIn: true,
    }),
  );
});

test('unchecked external main-source subtitle is included for render only', async ({ page }) => {
  const main = {
    id: 'subtitle-source',
    path: '/media/subtitles.mkv',
    name: 'subtitles.mkv',
    sizeBytes: '500',
    durationSeconds: 12,
    format: 'matroska',
    streams: [
      {
        index: 2,
        kind: 'subtitle',
        codec: 'subrip',
        width: null,
        height: null,
        frameRate: null,
        sampleRate: null,
        channels: null,
        language: 'eng',
        title: 'Main subtitle',
      },
    ],
  };
  const video = {
    id: 'video-source',
    path: '/media/video.mkv',
    name: 'video.mkv',
    sizeBytes: '1000',
    durationSeconds: 12,
    format: 'matroska',
    streams: [
      {
        index: 0,
        kind: 'video',
        codec: 'h264',
        width: 1920,
        height: 1080,
        frameRate: '24/1',
        fieldOrder: 'tt',
        sampleRate: null,
        channels: null,
        language: null,
        title: null,
      },
    ],
  };
  await page.evaluate((media) => (globalThis as any).__setSourceMedia(media), main);
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'File List', exact: true }).click();
  await page.evaluate((media) => (globalThis as any).__setSourceMedia(media), video);
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Add to file list' }).click();
  await expect(page.getByRole('option', { name: /video.mkv/ })).toBeVisible();
  await page.getByRole('option', { name: /video.mkv/ }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('checkbox', { name: /Include .*Main subtitle/ }).uncheck();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByRole('tab', { name: 'Subtitles' }).click();
  await q.getByLabel('Codec', { exact: true }).selectOption('movText');
  await q.getByLabel('Burn In').selectOption('2');
  await q.getByLabel('Output Path', { exact: true }).fill('/media/output');
  await page.getByRole('button', { name: 'Run: Encode', exact: true }).click();
  await expect
    .poll(async () =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some((c: any) => c.command === 'mock_start_encode'),
      ),
    )
    .toBe(true);
  const calls = await page.evaluate(() => (globalThis as any).__sourceCalls);
  const request = calls.find((c: any) => c.command === 'mock_start_encode').payload.request;
  expect(request.source.inputPath).toBe('/media/video.mkv');
  expect(request.settings.externalTracks).toContainEqual(
    expect.objectContaining({
      inputPath: '/media/subtitles.mkv',
      streamIndex: 2,
      subtitleMode: 'burnIn',
    }),
  );
});

test('advanced help, overwrite confirmation and managed grain table precedence', async ({
  page,
}) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByLabel('Codec', { exact: true }).selectOption('svtAv1');
  await q.getByLabel('Grain Synthesis').selectOption('encoder');
  await q.getByRole('tab', { name: 'Advanced' }).click();
  const row = q.getByLabel('rc value');
  await row.fill('vbr');
  await q.getByRole('cell', { name: /-rc/ }).click({ button: 'right' });
  await expect(page.getByRole('dialog', { name: 'Argument Details' })).toBeVisible();
  await page
    .getByRole('dialog', { name: 'Argument Details' })
    .getByRole('button', { name: 'Close' })
    .first()
    .click();
  await q.getByRole('button', { name: 'Details for --tune' }).click();
  const help = page.getByRole('dialog', { name: 'Argument Details' });
  await expect(help.getByText('EXAMPLES')).toBeVisible();
  await expect(help.getByText(/quality model the encoder optimises/)).toBeVisible();
  await help.getByRole('button', { name: 'Close' }).first().click();
  await q.getByRole('button', { name: 'Clear', exact: true }).click();
  const warning = page.getByRole('dialog', { name: 'Replace the arguments already set?' });
  await expect(warning).toBeVisible();
  await warning.getByRole('button', { name: 'No' }).click();
  await expect(row).toHaveValue('vbr');
  await q.getByRole('button', { name: 'Clear', exact: true }).click();
  await warning.getByRole('button', { name: 'Yes' }).click();
  await q.getByRole('tab', { name: 'Film Grain & Noise' }).click();
  const table = q.getByLabel('fgs-table value');
  await table.fill('/media/grain.tbl');
  await table.blur();
  await expect(
    q.getByText('The Advanced grain table takes precedence over grain analysis.'),
  ).toBeVisible();
  await q.getByLabel('Output Path', { exact: true }).fill('/media/output');
  await page.getByRole('button', { name: 'Run: Encode', exact: true }).click();
  await expect
    .poll(async () =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some((c: any) => c.command === 'mock_start_encode'),
      ),
    )
    .toBe(true);
  const calls = await page.evaluate(() => (globalThis as any).__sourceCalls);
  const settings = calls.find((c: any) => c.command === 'mock_start_encode').payload.request
    .settings;
  expect(settings.filmGrain).toBe(0);
  expect(settings.av1anGrain.table).toBe('filmgrn1\nE 0 120000000 1 2 1\n');
  expect(settings.av1anGrain.table).not.toContain('/media/');
});

test('crop and trim keep edits transactional and preserve trim mode on reset', async ({ page }) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByLabel('Crop').selectOption('manual');
  await expect(page.getByRole('dialog', { name: 'Configure Crop' })).toHaveCount(0);
  await q.getByRole('button', { name: 'Configure…' }).nth(1).click();
  const crop = page.getByRole('dialog', { name: 'Configure Crop' });
  await crop.getByLabel('Left').fill('17');
  await expect(crop).toContainText(
    '1902x1080 at X 18, Y 0 (source is 1920x1080) · rounded to even, which is the only size 4:2:0 video has',
  );
  await crop.getByRole('button', { name: 'OK' }).click();
  await q.getByRole('button', { name: 'Configure…' }).nth(1).click();
  await expect(crop.getByLabel('Left')).toHaveValue('17');
  await crop.getByLabel('Left').fill('44');
  await crop.getByRole('button', { name: 'Close' }).click();
  await q.getByRole('button', { name: 'Configure…' }).nth(1).click();
  await expect(crop.getByLabel('Left')).toHaveValue('17');
  await crop.getByRole('button', { name: 'Close' }).click();
  await q.getByRole('button', { name: 'Configure…' }).first().click();
  const cut = page.getByRole('dialog', { name: 'Configure Trim' });
  await cut.getByLabel('Mode').selectOption('frames');
  await cut.getByRole('button', { name: 'Reset' }).click();
  await expect(cut.getByLabel('Mode')).toHaveValue('frames');
  await cut.getByRole('button', { name: 'Close' }).click();
});

test('AV1AN restores audio, track choices and the encoder worker baseline', async ({ page }) => {
  await page.getByRole('button', { name: 'AV1AN', exact: true }).click();
  let a = page.getByRole('region', { name: 'AV1AN', exact: true });
  await a.getByRole('tab', { name: 'Audio & Tracks' }).click();
  await a.getByLabel('Codec', { exact: true }).selectOption('aac');
  await a.getByLabel('Bitrate (Kbps)').fill('224');
  await a.getByLabel('Subtitles', { exact: true }).uncheck();
  await a.getByLabel('Data Tracks', { exact: true }).check();
  await a.getByRole('tab', { name: 'AV1AN Options' }).click();
  await a.getByLabel('Workers', { exact: true }).fill('4');
  await a.getByRole('tab', { name: 'Video', exact: true }).click();
  await a.getByLabel('Encoder').selectOption('x264');
  await a.getByRole('tab', { name: 'AV1AN Options' }).click();
  await expect(a.getByLabel('Workers', { exact: true })).toHaveValue('6');
  await page.reload();
  await page.getByRole('button', { name: 'AV1AN', exact: true }).click();
  a = page.getByRole('region', { name: 'AV1AN', exact: true });
  await a.getByRole('tab', { name: 'Audio & Tracks' }).click();
  await expect(a.getByLabel('Codec', { exact: true })).toHaveValue('aac');
  await expect(a.getByLabel('Bitrate (Kbps)')).toHaveValue('224');
  await expect(a.getByLabel('Subtitles', { exact: true })).not.toBeChecked();
  await expect(a.getByLabel('Data Tracks', { exact: true })).toBeChecked();
  await a.getByRole('tab', { name: 'AV1AN Options' }).click();
  await expect(a.getByLabel('Workers', { exact: true })).toHaveValue('4');
});

test('custom resize opens on configure with source dimensions and closes transactionally', async ({
  page,
}) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByLabel('Resize').selectOption('custom');
  await expect(page.getByRole('dialog', { name: 'Configure Resize' })).toHaveCount(0);
  await q.getByRole('button', { name: 'Configure…' }).nth(1).click();
  const dialog = page.getByRole('dialog', { name: 'Configure Resize' });
  await expect(dialog.getByLabel('Width', { exact: true })).toHaveValue('1920');
  await expect(dialog.getByLabel('Height', { exact: true })).toHaveValue('1080');
  await expect(dialog.getByLabel('Correct non-square pixels')).toBeDisabled();
  await dialog.getByLabel('Width', { exact: true }).fill('800');
  await dialog.getByRole('button', { name: 'Close' }).click();
  await q.getByRole('button', { name: 'Configure…' }).nth(1).click();
  await expect(dialog.getByLabel('Width', { exact: true })).toHaveValue('1920');
});

function recovery(id: string, path: string, bytes = '1024') {
  return {
    job: {
      id,
      state: 'stopped',
      request: { inputPath: path, outputPath: `${path}.out.mkv`, streamIndices: [0, 1] },
      encodeSettings: null,
      recovery: {
        workspace: `/tmp/${id}`,
        phase: 'encoding',
        completedFrames: 10,
        totalFrames: 100,
      },
      progressSeconds: 0,
      durationSeconds: 12,
      logs: [],
      error: null,
      logPath: null,
    },
    encodedBytes: bytes,
    chunkCount: 2,
    createdAt: null,
    lastRunAt: null,
  };
}

test('AV1AN recovery actions use the selected item and freeze confirmed clear IDs', async ({
  page,
}) => {
  const entries = [recovery('one', '/media/a.mkv'), recovery('two', '/media/b.mkv', '2048')];
  await page.evaluate((entries) => ((globalThis as any).__recoveries = entries), entries);
  await page.getByRole('button', { name: 'AV1AN', exact: true }).click();
  const av = page.getByRole('region', { name: 'AV1AN', exact: true });
  await av.getByRole('button', { name: 'Resume…' }).click();
  const dialog = page.getByRole('dialog', { name: 'Resume AV1AN Encode' });
  await expect(dialog.getByRole('option')).toHaveCount(2);
  await page.screenshot({ path: '/tmp/jesses-av1an-recovery.png' });
  await expect(dialog.getByRole('option').first()).toContainText(
    '2 Chunks - 1 KB - Created: ??? - Last Run: ???',
  );
  await expect(dialog.getByRole('option').first()).toHaveAttribute('aria-selected', 'true');
  await dialog.getByRole('option').nth(1).click();
  await dialog.getByRole('button', { name: 'Delete Chunks' }).click();
  const confirmChunks = page.getByRole('dialog', { name: 'Delete encoded AV1AN chunks?' });
  await expect(confirmChunks.getByRole('button', { name: 'Keep saved work' })).toBeFocused();
  await confirmChunks.getByRole('button', { name: 'Keep saved work' }).click();
  expect(
    await page.evaluate(() =>
      (globalThis as any).__sourceCalls.some((c: any) => c.command === 'av1an_recovery_action'),
    ),
  ).toBe(false);
  await dialog.getByRole('button', { name: 'Delete Chunks' }).click();
  await confirmChunks.getByRole('button', { name: 'Delete Chunks', exact: true }).click();
  await expect
    .poll(async () =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some(
          (c: any) =>
            c.command === 'av1an_recovery_action' &&
            c.payload.request.action === 'deleteChunks' &&
            c.payload.request.id === 'two',
        ),
      ),
    )
    .toBe(true);
  // If the targeted recovery disappears while confirmation is open, Confirm must
  // not delete a different item that becomes selected underneath.
  await page.evaluate(
    (entries) => {
      const host = globalThis as any;
      host.__recoveries = entries;
      host.__sourceCalls.length = 0;
    },
    [recovery('one', '/media/a.mkv'), recovery('two', '/media/b.mkv', '2048')],
  );
  await dialog.getByRole('button', { name: 'Close' }).click();
  await av.getByRole('button', { name: 'Resume…' }).click();
  for (const [buttonName, dialogTitle] of [
    ['Delete Chunks', 'Delete encoded AV1AN chunks?'],
    ['Delete Encode', 'Delete unfinished AV1AN encode?'],
  ] as const) {
    await expect(dialog.getByRole('option')).toHaveCount(2);
    await dialog.getByRole('option').first().click();
    await dialog.getByRole('button', { name: buttonName }).click();
    const confirmTarget = page.getByRole('dialog', { name: dialogTitle });
    await expect(confirmTarget.getByRole('button', { name: 'Keep saved work' })).toBeFocused();
    await page.evaluate(
      (entry) => {
        const host = globalThis as any;
        host.__recoveries = [entry];
        host.__emitJobs();
      },
      recovery('two', '/media/b.mkv', '2048'),
    );
    await expect(dialog.getByRole('option')).toHaveCount(1);
    await confirmTarget.getByRole('button', { name: buttonName, exact: true }).click();
    await expect(dialog.getByRole('alert')).toContainText('no longer available');
    expect(
      await page.evaluate(() =>
        (globalThis as any).__sourceCalls.filter((c: any) => c.command === 'av1an_recovery_action'),
      ),
    ).toHaveLength(0);
    await expect(dialog.getByRole('option')).toHaveCount(1);
    await page.evaluate(
      (entries) => {
        const host = globalThis as any;
        host.__recoveries = entries;
        host.__emitJobs();
      },
      [recovery('one', '/media/a.mkv'), recovery('two', '/media/b.mkv', '2048')],
    );
  }
  await dialog.getByRole('button', { name: 'Close' }).click();
  await av.getByRole('button', { name: 'Clear Temp…' }).click();
  const confirm = page.getByRole('dialog', { name: 'Clear all av1an temp files?' });
  await expect(confirm).toContainText('2 unfinished encodes');
  await page.evaluate(
    (entry) => (globalThis as any).__recoveries.push(entry),
    recovery('three', '/media/c.mkv'),
  );
  await confirm.getByRole('button', { name: 'Yes' }).click();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.find(
            (c: any) =>
              c.command === 'av1an_recovery_action' && c.payload.request.action === 'clearAll',
          )?.payload.request.ids,
      ),
    )
    .toEqual(['one', 'two']);
  await expect
    .poll(async () =>
      page.evaluate(() => (globalThis as any).__recoveries.map((entry: any) => entry.job.id)),
    )
    .toEqual(['three']);
});

test('resume with new settings activates the saved source and snapshots current AV1AN settings', async ({
  page,
}) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  const other = { ...source, id: 'source-2', path: '/media/other.mkv', name: 'other.mkv' };
  await page.evaluate(
    ({ entry, other }) => {
      const host = globalThis as any;
      host.__recoveries = [entry];
      host.__mediaByPath[other.path] = other;
    },
    { entry: recovery('one', other.path), other },
  );
  await page.getByRole('button', { name: 'AV1AN', exact: true }).click();
  const av = page.getByRole('region', { name: 'AV1AN', exact: true });
  await av.getByLabel('Quality', { exact: true }).fill('27');
  await av.getByRole('button', { name: 'Resume…' }).click();
  await page
    .getByRole('dialog', { name: 'Resume AV1AN Encode' })
    .getByRole('button', { name: 'Resume (New Settings)' })
    .click();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.find(
            (c: any) =>
              c.command === 'prepare_command_edit' && c.payload.request.kind === 'resumeNew',
          )?.payload.request,
      ),
    )
    .toMatchObject({ id: 'one', settings: { backend: 'av1an', encoder: 'svtAv1Hdr', crf: 27 } });
  const calls = await page.evaluate(() => (globalThis as any).__sourceCalls);
  expect(
    calls.some((c: any) => c.command === 'probe_media' && c.payload.path === '/media/other.mkv'),
  ).toBe(true);
  await page.getByRole('button', { name: 'File List', exact: true }).click();
  await expect(page.getByRole('option', { name: /other.mkv/ })).toBeVisible();
});

test('canceling command review during Resume (New Settings) preserves draft edits and concurrency', async ({
  page,
}) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  const other = { ...source, id: 'source-2', path: '/media/other.mkv', name: 'other.mkv' };
  await page.evaluate(
    ({ entry, other }) => {
      const host = globalThis as any;
      host.__recoveries = [entry];
      host.__mediaByPath[other.path] = other;
    },
    { entry: recovery('one', other.path), other },
  );
  await page.getByRole('button', { name: 'AV1AN', exact: true }).click();
  const av = page.getByRole('region', { name: 'AV1AN', exact: true });
  await av.getByLabel('Quality', { exact: true }).fill('27');
  await av.getByRole('button', { name: 'Configure…', exact: true }).first().click();
  const trimDialog = page.getByRole('dialog', { name: 'Configure Trim' });
  await trimDialog.getByLabel('End', { exact: true }).fill('00:00:05.000');
  await trimDialog.getByRole('button', { name: 'OK', exact: true }).click();
  await av.getByRole('button', { name: 'Resume…' }).click();
  await page
    .getByRole('dialog', { name: 'Resume AV1AN Encode' })
    .getByRole('button', { name: 'Resume (New Settings)' })
    .click({ modifiers: ['Shift'] });
  const editor = page.getByRole('dialog', { name: 'Edit av1an Arguments' });
  await expect(editor).toBeVisible();
  await expect(editor.getByText('Per-stage native arguments')).toHaveCount(0);
  await editor.getByRole('button', { name: 'Cancel', exact: true }).click();
  await expect(av.getByLabel('Trim range')).toContainText('00:00:00–00:00:05');
  await page.getByRole('button', { name: 'File List', exact: true }).click();
  await expect(page.getByRole('option', { name: /input.mkv/ })).toBeVisible();
  await expect(page.getByRole('option', { name: /other.mkv/ })).toHaveCount(0);

  // Hold prepare_command_edit pending, change workspace Mode, and reject preparation:
  // failure must not clobber the newer workspace mode.
  await page.getByRole('button', { name: 'AV1AN', exact: true }).click();
  await page.evaluate(() => {
    const host = globalThis as any;
    host.__holdPrepareReply = new Promise((_, reject) => {
      host.__rejectPrepare = reject;
    });
  });
  await av.getByRole('button', { name: 'Resume…' }).click();
  await page
    .getByRole('dialog', { name: 'Resume AV1AN Encode' })
    .getByRole('button', { name: 'Resume (New Settings)' })
    .click();
  await expect
    .poll(() =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some(
          (c: any) =>
            c.command === 'prepare_command_edit' && c.payload.request.kind === 'resumeNew',
        ),
      ),
    )
    .toBe(true);
  await page.getByRole('button', { name: 'File List', exact: true }).click();
  await page.getByRole('combobox', { name: 'Mode', exact: true }).selectOption('batch');
  await page.evaluate(() => (globalThis as any).__rejectPrepare(new Error('Prep failed')));
  await expect(page.getByRole('log', { name: 'Recent activity' })).toContainText(
    'AV1AN recovery failed: Prep failed',
  );
  await expect(page.getByRole('combobox', { name: 'Mode', exact: true })).toHaveValue('batch');
  await page.getByRole('button', { name: 'AV1AN', exact: true }).click();
  await expect(
    page.getByRole('dialog', { name: 'Resume AV1AN Encode' }).getByRole('alert'),
  ).toContainText('Prep failed');
  await page
    .getByRole('dialog', { name: 'Resume AV1AN Encode' })
    .getByRole('button', { name: 'Close' })
    .click();
});

test('Review command returns focus on Cancel and batch command cancel marks row Canceled', async ({
  page,
}) => {
  const second = { ...source, id: 'source-2', path: '/media/second.mkv', name: 'second.mkv' };
  await page.evaluate(
    ({ first, second }) => {
      const host = globalThis as any;
      host.__pickerPaths = [first.path, second.path];
      host.__mediaByPath = { [first.path]: first, [second.path]: second };
    },
    { first: source, second },
  );
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('option', { name: /input.mkv/ }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const reviewBtn = page.getByRole('button', { name: 'Review command…', exact: true });
  await reviewBtn.focus();
  await reviewBtn.click();
  const editor = page.getByRole('dialog', { name: 'Edit ffmpeg Arguments' });
  await editor.getByRole('button', { name: 'Copy command', exact: true }).click();
  await expect(editor.getByRole('button', { name: 'Copied', exact: true })).toBeVisible();
  await editor.getByRole('button', { name: 'Cancel', exact: true }).click();
  await expect(reviewBtn).toBeFocused();
  await expect(page.getByRole('log', { name: 'Recent activity' })).toContainText(
    'Canceled in the command editor.',
  );

  // Batch command review cancel marks the canceled row as Canceled, not Failed.
  await page.getByRole('button', { name: 'File List', exact: true }).click();
  await page.getByRole('combobox', { name: 'Mode', exact: true }).selectOption('batch');
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  await reviewBtn.click();
  await expect(editor).toBeVisible();
  await editor.getByRole('button', { name: 'Cancel', exact: true }).click();
  await expect(editor).toBeVisible();
  await editor.getByRole('button', { name: 'Run', exact: true }).click();
  await page.getByRole('button', { name: 'File List', exact: true }).click();
  await expect(page.getByRole('option', { name: /input.mkv/ })).toContainText('Canceled');
  await expect(page.getByRole('option', { name: /second.mkv/ })).toContainText('Done');
});

test('image batch reports failures per file and continues', async ({ page }) => {
  const second = { ...source, id: 'source-2', path: '/media/second.mkv', name: 'second.mkv' };
  await page.evaluate(
    ({ first, second }) => {
      const host = globalThis as any;
      host.__pickerPaths = [first.path, second.path];
      host.__mediaByPath = { [first.path]: first, [second.path]: second };
      host.__imageFailurePath = first.path;
    },
    { first: source, second },
  );
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('combobox', { name: 'Mode', exact: true }).selectOption('batch');
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByLabel('Codec', { exact: true }).selectOption('gif');
  await page.getByRole('button', { name: 'Run Batch: Encode' }).click();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.filter((c: any) => c.command === 'mock_image_execution')
            .length,
      ),
    )
    .toBe(2);
  await page.getByRole('button', { name: 'File List', exact: true }).click();
  await expect(page.getByRole('option', { name: /input.mkv/ })).toContainText('Failed');
  await expect(page.getByRole('option', { name: /second.mkv/ })).toContainText('Done');
  await expect(page.getByLabel('Current action')).toHaveText(
    'Batch done - 1/2 finished, 1 failed.',
  );
});

test('recovery failures remain visible and saved resume uses native action', async ({ page }) => {
  await page.evaluate(
    (entry) => {
      const host = globalThis as any;
      host.__recoveries = [entry];
      host.__recoveryFailure = 'Workspace is in use';
    },
    recovery('saved', '/media/a.mkv'),
  );
  await page.getByRole('button', { name: 'AV1AN', exact: true }).click();
  const av = page.getByRole('region', { name: 'AV1AN', exact: true });
  await av.getByRole('button', { name: 'Resume…' }).click();
  const dialog = page.getByRole('dialog', { name: 'Resume AV1AN Encode' });
  await dialog.getByRole('button', { name: 'Delete Encode' }).click();
  const confirmEncode = page.getByRole('dialog', { name: 'Delete unfinished AV1AN encode?' });
  await confirmEncode.getByRole('button', { name: 'Delete Encode', exact: true }).click();
  await expect(dialog.getByRole('alert')).toContainText('Workspace is in use');
  await expect(dialog.getByRole('option')).toHaveCount(1);
  await page.evaluate(() => ((globalThis as any).__recoveryFailure = null));
  await dialog.getByRole('button', { name: 'Resume (Saved Settings)' }).click();
  await expect(dialog).toHaveCount(0);
  await expect
    .poll(async () =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some(
          (c: any) =>
            c.command === 'prepare_command_edit' &&
            c.payload.request.kind === 'resumeSaved' &&
            c.payload.request.id === 'saved',
        ),
      ),
    )
    .toBe(true);
});

test('stopping image batch marks its current file canceled and remaining files skipped', async ({
  page,
}) => {
  const second = { ...source, id: 'source-2', path: '/media/second.mkv', name: 'second.mkv' };
  await page.evaluate(
    ({ first, second }) => {
      const host = globalThis as any;
      host.__pickerPaths = [first.path, second.path];
      host.__mediaByPath = { [first.path]: first, [second.path]: second };
      host.__holdImage = new Promise((resolve) => (host.__releaseImage = resolve));
    },
    { first: source, second },
  );
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('combobox', { name: 'Mode', exact: true }).selectOption('batch');
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByLabel('Codec', { exact: true }).selectOption('gif');
  await page.getByRole('button', { name: 'Run Batch: Encode' }).click();
  await expect
    .poll(async () =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some((c: any) => c.command === 'mock_image_execution'),
      ),
    )
    .toBe(true);
  await page.getByRole('button', { name: 'Stop', exact: true }).click();
  await page.evaluate(() => (globalThis as any).__releaseImage());
  await page.getByRole('button', { name: 'File List', exact: true }).click();
  await expect(page.getByRole('option', { name: /input.mkv/ })).toContainText('Canceled');
  await expect(page.getByRole('option', { name: /second.mkv/ })).toContainText('Skipped');
  expect(
    await page.evaluate(
      () =>
        (globalThis as any).__sourceCalls.filter((c: any) => c.command === 'mock_image_execution')
          .length,
    ),
  ).toBe(1);
});

test('late image completion cannot update a removed and reimported file', async ({ page }) => {
  const second = { ...source, id: 'source-2', path: '/media/second.mkv', name: 'second.mkv' };
  await page.evaluate(
    ({ first, second }) => {
      const host = globalThis as any;
      host.__pickerPaths = [first.path, second.path];
      host.__mediaByPath = { [first.path]: first, [second.path]: second };
      host.__holdImage = new Promise((resolve) => (host.__releaseImage = resolve));
    },
    { first: source, second },
  );
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('combobox', { name: 'Mode', exact: true }).selectOption('batch');
  await page.getByLabel('Output Names').fill('{name}_out');
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByLabel('Codec', { exact: true }).selectOption('gif');
  await expect(q.getByRole('region', { name: 'Batch output' })).toContainText('{name}_out');
  await page.getByRole('button', { name: 'Run Batch: Encode' }).click();
  await expect
    .poll(async () =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some((c: any) => c.command === 'mock_image_execution'),
      ),
    )
    .toBe(true);
  await page.getByRole('button', { name: 'File List', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeVisible();
  await expect(page.getByLabel('Current action')).toContainText('File 1/2 (input.mkv)');
  await page.getByRole('option', { name: /input.mkv/ }).click();
  await page.getByRole('button', { name: 'Remove', exact: true }).click();
  await page.evaluate(() => ((globalThis as any).__pickerPaths = ['/media/input.mkv']));
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page
    .getByRole('dialog', { name: 'Import 1 File' })
    .getByRole('button', { name: 'Add to file list' })
    .click();
  await expect(page.getByRole('option', { name: /input.mkv/ })).toBeVisible();
  await page.evaluate(() => (globalThis as any).__releaseImage());
  await expect(page.getByRole('option', { name: /second.mkv/ })).toContainText('Done');
  await expect(page.getByRole('option', { name: /input.mkv/ })).not.toContainText('Done');
});

test('crop, resize and borders show source dimensions and actual padding', async ({ page }) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await expect(q.getByLabel('Output dimensions')).toHaveText(
    'The source is encoded at its own resolution.',
  );
  await expect(q.getByLabel('Padding outcome')).toHaveText(
    'The frame keeps whatever shape it has.',
  );
  await q.getByLabel('Borders', { exact: true }).selectOption('16:9');
  await expect(q.getByLabel('Padding outcome')).toHaveText(
    '1920x1080 · already 16:9, so no bars are added',
  );
  await q.getByLabel('Borders', { exact: true }).selectOption('');
  await q.getByLabel('Crop', { exact: true }).selectOption('manual');
  await q.getByRole('button', { name: 'Configure…' }).nth(1).click();
  const crop = page.getByRole('dialog', { name: 'Configure Crop' });
  await crop.getByLabel('Top').fill('140');
  await crop.getByLabel('Bottom').fill('140');
  await crop.getByRole('button', { name: 'OK' }).click();
  await q.getByLabel('Resize', { exact: true }).selectOption('custom');
  await q.getByRole('button', { name: 'Configure…' }).nth(2).click();
  const resizeDialog = page.getByRole('dialog', { name: 'Configure Resize' });
  await expect(
    resizeDialog.getByText('1920x800 — 2.39:1 (Anamorphic scope)', { exact: false }),
  ).toHaveCount(2);
  await resizeDialog.getByRole('button', { name: 'Close' }).click();
  await expect(q.getByLabel('Resize', { exact: true }).locator('option[value="720p"]')).toHaveText(
    '720p (HD) — 1280x534',
  );
  await q.getByLabel('Resize', { exact: true }).selectOption('720p');
  await expect(q.getByLabel('Output dimensions')).toContainText('1280x534');
  await q.getByLabel('Borders', { exact: true }).selectOption('16:9');
  await expect(q.getByLabel('Padding outcome')).toHaveText(
    '1280x720 · 16:9 · 92px and 94px black bars along the top and bottom, around an unscaled 1280x534 picture',
  );
  await q.getByLabel('Crop', { exact: true }).selectOption('automatic');
  await expect(q.getByLabel('Output dimensions')).toContainText('before autocrop');
  await expect(q.getByLabel('Padding outcome')).toContainText('before autocrop');
});

test('resize descriptions account for non-square pixels and unknown files', async ({ page }) => {
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  let q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await expect(q.getByLabel('Resize', { exact: true }).locator('option[value="720p"]')).toHaveText(
    '720p (HD) — fits 1280x720',
  );
  await q.getByLabel('Resize', { exact: true }).selectOption('720p');
  await expect(q.getByLabel('Output dimensions')).toContainText('size is worked out per file');
  const anamorphic = {
    ...source,
    streams: source.streams.map((stream) =>
      stream.index === 0 ? { ...stream, sampleAspectRatio: '4:3' } : stream,
    ),
  };
  await page.evaluate((media) => (globalThis as any).__setSourceMedia(media), anamorphic);
  await page.getByRole('button', { name: 'File List', exact: true }).click();
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await expect(q.getByLabel('Resize', { exact: true }).locator('option[value="720p"]')).toHaveText(
    '720p (HD) — 1280x540',
  );
  await q.getByLabel('Resize', { exact: true }).selectOption('none');
  await expect(q.getByLabel('Output dimensions')).toContainText(
    'kept as it is, with its 4:3 pixel shape',
  );
  await q.getByLabel('Borders', { exact: true }).selectOption('16:9');
  await expect(q.getByLabel('Padding outcome')).toContainText('1920x1440 · 4:3 · 180px black bars');
  await page.getByRole('button', { name: 'AV1AN', exact: true }).click();
  const av = page.getByRole('region', { name: 'AV1AN', exact: true });
  await expect(av.getByLabel('Output dimensions')).toContainText('2560x1080');
  await expect(av.getByLabel('Output dimensions')).toContainText('de-squeezed');
  await av.getByLabel('Borders', { exact: true }).selectOption('16:9');
  await expect(av.getByLabel('Padding outcome')).toContainText(
    '2560x1440 · 16:9 · 180px black bars',
  );
});

test('recovery list supports arrow selection and Enter resumes saved settings', async ({
  page,
}) => {
  await page.evaluate(
    (entries) => ((globalThis as any).__recoveries = entries),
    [recovery('one', '/media/a.mkv'), recovery('two', '/media/b.mkv')],
  );
  await page.getByRole('button', { name: 'AV1AN', exact: true }).click();
  await page
    .getByRole('region', { name: 'AV1AN', exact: true })
    .getByRole('button', { name: 'Resume…' })
    .click();
  const list = page.getByRole('listbox', { name: 'Unfinished AV1AN encodes' });
  await expect(list).toBeFocused();
  await list.press('ArrowDown');
  await expect(list.getByRole('option').nth(1)).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('Enter');
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.find((c: any) => c.command === 'prepare_command_edit')
            ?.payload.request,
      ),
    )
    .toEqual({ kind: 'resumeSaved', id: 'two' });
});

test('readouts describe a loaded input without video and no-op bars', async ({ page }) => {
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByLabel('Resize', { exact: true }).selectOption('720p');
  await q.getByLabel('Borders', { exact: true }).selectOption('16:9');
  await expect(q.getByLabel('Padding outcome')).toContainText('bars are worked out per file');
  const audioOnly = {
    ...source,
    streams: source.streams.filter((stream) => stream.kind === 'audio'),
  };
  await page.evaluate((media) => (globalThis as any).__setSourceMedia(media), audioOnly);
  await page.getByRole('button', { name: 'File List', exact: true }).click();
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  await expect(q.getByLabel('Output dimensions')).toHaveText(
    'No video track - the resize will be skipped.',
  );
  await expect(q.getByLabel('Padding outcome')).toHaveText(
    'No video track - no bars will be added.',
  );
});

test('resolution presets allow upscaling and send the same dimensions they display', async ({
  page,
}) => {
  const small = {
    ...source,
    streams: source.streams.map((stream) =>
      stream.index === 0 ? { ...stream, width: 320, height: 180 } : stream,
    ),
  };
  await page.evaluate((media) => (globalThis as any).__setSourceMedia(media), small);
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await expect(q.getByLabel('Resize', { exact: true }).locator('option[value="720p"]')).toHaveText(
    '720p (HD) — 1280x720',
  );
  await q.getByLabel('Resize', { exact: true }).selectOption('720p');
  await expect(q.getByLabel('Output dimensions')).toContainText('1280x720');
  await expect(q.getByLabel('Output dimensions')).toContainText('upscaling');
  await q.getByLabel('Output Path', { exact: true }).fill('/media/output');
  await page.getByRole('button', { name: 'Run: Encode' }).click();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.find(
            (call: any) => call.command === 'mock_start_encode',
          )?.payload.request.settings.framing.resize,
      ),
    )
    .toMatchObject({ mode: 'fit', width: 1280, height: 720, allowUpscale: true });
});

for (const scenario of [
  { mode: 'fit', width: 320, height: 240, result: '320x240' },
  { mode: 'height', height: 240, result: '320x240' },
  { mode: 'width', width: 320, result: '320x240' },
  { mode: 'percent', percent: 50, result: '320x240' },
  { mode: 'exact', width: 320, height: 180, fill: 'pad', result: '320x180' },
  { mode: 'exact', width: 320, height: 180, fill: 'crop', result: '320x180' },
  { mode: 'exact', width: 320, height: 180, fill: 'stretch', result: '320x180' },
] as const) {
  test(`custom resize ${scenario.mode}${'fill' in scenario ? ` ${scenario.fill}` : ''} preserves SAR and request values`, async ({
    page,
  }) => {
    const media = {
      ...source,
      streams: source.streams.map((stream) =>
        stream.index === 0
          ? { ...stream, width: 720, height: 480, sampleAspectRatio: '8:9' }
          : stream,
      ),
    };
    await page.evaluate((media) => (globalThis as any).__setSourceMedia(media), media);
    await page.getByRole('button', { name: 'Add Files…' }).click();
    await page.getByRole('button', { name: 'Load Tracks' }).click();
    await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
    const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
    await q.getByLabel('Resize').selectOption('custom');
    await q.getByRole('button', { name: 'Configure…' }).nth(1).click();
    const d = page.getByRole('dialog', { name: 'Configure Resize' });
    await expect(d.getByText('720x480 stored, shown as 640x480', { exact: false })).toBeVisible();
    await d.getByLabel('Mode').selectOption(scenario.mode);
    if ('width' in scenario)
      await d.getByLabel('Width', { exact: true }).fill(String(scenario.width));
    if ('height' in scenario)
      await d.getByLabel('Height', { exact: true }).fill(String(scenario.height));
    if ('percent' in scenario) await d.getByLabel('Percentage').fill(String(scenario.percent));
    if ('fill' in scenario) await d.getByLabel("If it doesn't fit").selectOption(scenario.fill!);
    await expect(d.locator('p').last()).toContainText(scenario.result);
    await d.getByRole('button', { name: 'OK' }).click();
    await q.getByLabel('Output Path', { exact: true }).fill('/media/resize');
    await page.getByRole('button', { name: 'Run: Encode', exact: true }).click();
    await expect
      .poll(async () =>
        page.evaluate(
          () =>
            (globalThis as any).__sourceCalls.find((c: any) => c.command === 'mock_start_encode')
              ?.payload.request.settings.framing.resize,
        ),
      )
      .toMatchObject({
        mode: scenario.mode,
        correctAspect: true,
        ...('width' in scenario ? { width: scenario.width } : {}),
        ...('height' in scenario ? { height: scenario.height } : {}),
        ...('percent' in scenario ? { percent: scenario.percent } : {}),
        ...('fill' in scenario ? { fill: scenario.fill } : {}),
      });
  });
}

test('resize reset uses the cropped source display size and retains rollback on cancel', async ({
  page,
}) => {
  const media = {
    ...source,
    streams: source.streams.map((stream) =>
      stream.index === 0
        ? { ...stream, width: 720, height: 480, sampleAspectRatio: '8:9' }
        : stream,
    ),
  };
  await page.evaluate((media) => (globalThis as any).__setSourceMedia(media), media);
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByLabel('Crop').selectOption('manual');
  await q.getByRole('button', { name: 'Configure…' }).nth(1).click();
  const crop = page.getByRole('dialog', { name: 'Configure Crop' });
  await crop.getByLabel('Left').fill('72');
  await crop.getByRole('button', { name: 'OK' }).click();
  await q.getByLabel('Resize').selectOption('custom');
  await q.getByRole('button', { name: 'Configure…' }).nth(2).click();
  const d = page.getByRole('dialog', { name: 'Configure Resize' });
  await expect(d.getByText('648x480 stored, shown as 576x480', { exact: false })).toBeVisible();
  await d.getByLabel('Resampler').selectOption('lanczos');
  await d.getByRole('button', { name: 'Reset' }).click();
  await expect(d.getByLabel('Width', { exact: true })).toHaveValue('576');
  await expect(d.getByLabel('Height', { exact: true })).toHaveValue('480');
  await expect(d.getByLabel('Resampler')).toHaveValue('bicubic');
  await d.getByRole('button', { name: 'OK' }).click();
  await q.getByRole('button', { name: 'Configure…' }).nth(2).click();
  await d.getByLabel('Width', { exact: true }).fill('300');
  await d.getByRole('button', { name: 'Close' }).click();
  await q.getByRole('button', { name: 'Configure…' }).nth(2).click();
  await expect(d.getByLabel('Width', { exact: true })).toHaveValue('576');
});

test('resize can drop non-square pixel correction and uses the chosen alignment and resampler', async ({
  page,
}) => {
  const media = {
    ...source,
    streams: source.streams.map((stream) =>
      stream.index === 0
        ? { ...stream, width: 720, height: 480, sampleAspectRatio: '8:9' }
        : stream,
    ),
  };
  await page.evaluate((media) => (globalThis as any).__setSourceMedia(media), media);
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByLabel('Resize').selectOption('custom');
  await q.getByRole('button', { name: 'Configure…' }).nth(1).click();
  const d = page.getByRole('dialog', { name: 'Configure Resize' });
  await d.getByLabel('Mode').selectOption('width');
  await d.getByLabel('Width', { exact: true }).fill('320');
  await d.getByLabel('Correct non-square pixels').uncheck();
  await d.getByLabel('Round sizes to').selectOption('4');
  await d.getByLabel('Resampler').selectOption('lanczos');
  await expect(d.locator('p').last()).toContainText('320x212');
  await expect(d.locator('p').last()).toContainText('pixel shape is dropped');
  await d.getByRole('button', { name: 'OK' }).click();
  await q.getByLabel('Output Path', { exact: true }).fill('/media/resize');
  await page.getByRole('button', { name: 'Run: Encode', exact: true }).click();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.find((c: any) => c.command === 'mock_start_encode')
            ?.payload.request.settings,
      ),
    )
    .toMatchObject({
      framing: { resize: { mode: 'width', width: 320, correctAspect: false, modulus: 4 } },
      temporal: { resizeFilter: 'lanczos' },
    });
});

test('trim frame mode shows frame duration and reopens at the saved start', async ({ page }) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByRole('button', { name: 'Configure…' }).first().click();
  const d = page.getByRole('dialog', { name: 'Configure Trim' });
  await d.getByLabel('Mode').selectOption('frames');
  await d.getByLabel('Start', { exact: true }).fill('24');
  await d.getByLabel('End', { exact: true }).fill('72');
  await expect(d.getByLabel('Duration')).toHaveValue('48');
  await d.getByRole('button', { name: 'OK' }).click();
  await q.getByRole('button', { name: 'Configure…' }).first().click();
  await expect(d.getByLabel('Start', { exact: true })).toHaveValue('24');
  await expect(d.getByLabel('Position')).toHaveValue('1');
  await d.getByRole('button', { name: 'OK' }).click();
  await q.getByLabel('Output Path', { exact: true }).fill('/media/trim');
  await page.getByRole('button', { name: 'Run: Encode', exact: true }).click();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.find((c: any) => c.command === 'mock_start_encode')
            ?.payload.request.settings.trim,
      ),
    )
    .toMatchObject({ startFrame: 24, endFrameExclusive: 72 });
});

test('trim preview ignores an older frame response after the playhead moves', async ({ page }) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  await page.evaluate(() => {
    (globalThis as any).__holdPreviews = true;
  });
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByRole('button', { name: 'Configure…' }).first().click();
  const d = page.getByRole('dialog', { name: 'Configure Trim' });
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__pendingPreviews?.some(
            (p: any) => p.request.positionSeconds === 0,
          ) ?? false,
      ),
    )
    .toBe(true);
  await d.getByLabel('Position').fill('4');
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__pendingPreviews?.some(
            (p: any) => p.request.positionSeconds === 4,
          ) ?? false,
      ),
    )
    .toBe(true);
  await page.evaluate(() => {
    const host = globalThis as any;
    const result = (suffix: string) => ({
      imageDataUrl: `data:image/png;base64,aQ==#${suffix}`,
      width: 1,
      height: 1,
      sourceWidth: 1,
      sourceHeight: 1,
      positionSeconds: 0,
      sourceFingerprint: 'test',
    });
    host.__pendingPreviews.find((p: any) => p.request.positionSeconds === 4).resolve(result('new'));
    host.__pendingPreviews.find((p: any) => p.request.positionSeconds === 0).resolve(result('old'));
  });
  await expect(d.getByAltText('Video preview')).toHaveAttribute(
    'src',
    'data:image/png;base64,aQ==#new',
  );
});

test('a stale keyframe probe cannot replace a newer start or surface an old error', async ({
  page,
}) => {
  await page.evaluate(() => {
    (globalThis as any).__holdSnaps = true;
  });
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByLabel('Codec', { exact: true }).selectOption('copy');
  await q.getByRole('button', { name: 'Configure…' }).first().click();
  const d = page.getByRole('dialog', { name: 'Configure Trim' });
  const start = d.getByLabel('Start', { exact: true });
  await start.fill('00:00:04');
  await start.blur();
  await expect
    .poll(async () => page.evaluate(() => (globalThis as any).__pendingSnaps?.length ?? 0))
    .toBe(1);
  await start.fill('00:00:07');
  await start.blur();
  await expect
    .poll(async () => page.evaluate(() => (globalThis as any).__pendingSnaps?.length ?? 0))
    .toBe(2);
  await page.evaluate(() => {
    const host = globalThis as any;
    host.__pendingSnaps[0].reject(new Error('stale probe failed'));
    host.__pendingSnaps[1].resolve({ positionSeconds: 6, sourceFingerprint: 'test' });
  });
  await expect(start).toHaveValue('00:00:06');
  await expect(d.getByRole('alert')).toHaveCount(0);
});

test('closing trim while confirmation is probing never applies the stale result', async ({
  page,
}) => {
  await page.evaluate(() => {
    (globalThis as any).__holdSnaps = true;
  });
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByLabel('Codec', { exact: true }).selectOption('copy');
  await q.getByRole('button', { name: 'Configure…' }).first().click();
  const d = page.getByRole('dialog', { name: 'Configure Trim' });
  await d.getByLabel('Start', { exact: true }).fill('00:00:04');
  await d.getByLabel('End', { exact: true }).fill('00:00:10');
  await d.getByRole('button', { name: 'OK' }).click();
  await expect
    .poll(async () => page.evaluate(() => (globalThis as any).__pendingSnaps?.length ?? 0))
    .toBeGreaterThan(0);
  await d.getByRole('button', { name: 'Close' }).click();
  // Reopening immediately before the stale snap resolves must leave snap controls enabled.
  await q.getByRole('button', { name: 'Configure…' }).first().click();
  await expect(d.getByRole('button', { name: 'Set start' })).toBeEnabled();
  await expect(d.getByRole('button', { name: 'Set end' })).toBeEnabled();
  await expect(d.getByRole('button', { name: 'OK' })).toBeEnabled();
  await d.getByRole('button', { name: 'Close' }).click();
  await page.evaluate(() => {
    const host = globalThis as any;
    for (const pending of host.__pendingSnaps)
      pending.resolve({ positionSeconds: 2, sourceFingerprint: 'test' });
    host.__holdSnaps = false;
  });
  await q.getByRole('button', { name: 'Configure…' }).first().click();
  await expect(d.getByLabel('Start', { exact: true })).toHaveValue('00:00:00');
  await expect(d.getByRole('alert')).toHaveCount(0);
});

test('Shift at preparation opens the source command editor and sends the edited pipeline', async ({
  page,
}) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByLabel('Output Path', { exact: true }).fill('/media/review');
  await page.keyboard.down('Shift');
  await page.getByRole('button', { name: 'Run: Encode', exact: true }).click();
  const d = page.getByRole('dialog', { name: 'Edit ffmpeg Arguments' });
  await expect(d).toBeVisible();
  const box = await d.boundingBox();
  expect(box?.width).toBe(900);
  expect(box?.height).toBeGreaterThanOrEqual(360);
  expect(box?.height).toBeLessThanOrEqual(400);
  if (process.env.JESSES_MIGRATION_SCREENSHOTS)
    await page.screenshot({
      path: `${process.env.JESSES_MIGRATION_SCREENSHOTS}/jesses-edit-arguments.png`,
    });
  await expect(
    d.getByText(
      'Review or edit the command line before it runs. Clearing the box cancels the task.',
    ),
  ).toBeVisible();
  await expect(d.getByLabel('Command line')).toHaveValue(
    '-i "input file" | encoder --value 4 && mux',
  );
  await d.getByText('Per-stage native arguments').click();
  await expect(
    d.getByText(
      'Shows the native per-stage arguments for the prepared settings before edits above.',
    ),
  ).toBeVisible();
  await expect(d.getByRole('button', { name: 'Preview command plan' })).toBeVisible();
  await d.getByRole('button', { name: 'Preview command plan' }).click();
  await d.getByText('1. Encode').click();
  await expect(d.getByRole('button', { name: 'Copy arguments' })).toBeVisible();
  await d.getByLabel('Command line').fill('-i "input file" | encoder --value 8 && mux');
  await page.keyboard.up('Shift');
  await d.getByRole('button', { name: 'Run', exact: true }).click();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.find((c: any) => c.command === 'confirm_command_edit')
            ?.payload.request.arguments,
      ),
    )
    .toBe('-i "input file" | encoder --value 8 && mux');
  await expect(d).toHaveCount(0);
});

test('clearing AV1AN arguments cancels the held review without confirming it', async ({ page }) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'AV1AN', exact: true }).click();
  await page.keyboard.down('Shift');
  await page.getByRole('button', { name: 'Run: AV1AN encode', exact: true }).click();
  const d = page.getByRole('dialog', { name: 'Edit av1an Arguments' });
  await expect(d).toBeVisible();
  await d.getByLabel('Command line').fill('   ');
  await page.keyboard.up('Shift');
  await d.getByRole('button', { name: 'Run', exact: true }).click();
  await expect
    .poll(async () =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some((c: any) => c.command === 'cancel_command_edit'),
      ),
    )
    .toBe(true);
  expect(
    await page.evaluate(() =>
      (globalThis as any).__sourceCalls.some((c: any) => c.command === 'confirm_command_edit'),
    ),
  ).toBe(false);
  await expect(page.getByLabel('Current action')).not.toHaveText('Done.');
});

test('Shift on AV1AN saved recovery reviews the actual saved command before resume', async ({
  page,
}) => {
  await page.evaluate(
    (entry) => {
      (globalThis as any).__recoveries = [entry];
    },
    recovery('saved', '/media/a.mkv'),
  );
  await page.getByRole('button', { name: 'AV1AN', exact: true }).click();
  await page
    .getByRole('region', { name: 'AV1AN', exact: true })
    .getByRole('button', { name: 'Resume…' })
    .click();
  await page.keyboard.down('Shift');
  await page
    .getByRole('dialog', { name: 'Resume AV1AN Encode' })
    .getByRole('button', { name: 'Resume (Saved Settings)' })
    .click();
  const d = page.getByRole('dialog', { name: 'Edit av1an Arguments' });
  await expect(d).toBeVisible();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.find((c: any) => c.command === 'prepare_command_edit')
            ?.payload.request,
      ),
    )
    .toEqual({ kind: 'resumeSaved', id: 'saved' });
  await d.getByLabel('Command line').fill('--resume --edited');
  await page.keyboard.up('Shift');
  await d.getByRole('button', { name: 'Run', exact: true }).click();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.find((c: any) => c.command === 'confirm_command_edit')
            ?.payload.request.arguments,
      ),
    )
    .toBe('--resume --edited');
});

test('Shift pressed after starting image preparation opens the editor at the held command', async ({
  page,
}) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByLabel('Codec', { exact: true }).selectOption('gif');
  await page.evaluate(() => {
    const h = globalThis as any;
    h.__holdPrepare = new Promise((resolve) => (h.__releasePrepare = resolve));
  });
  await page.getByRole('button', { name: 'Run: Encode', exact: true }).click();
  await expect
    .poll(async () =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some((c: any) => c.command === 'prepare_command_edit'),
      ),
    )
    .toBe(true);
  await page.keyboard.down('Shift');
  await page.evaluate(() => (globalThis as any).__releasePrepare());
  const d = page.getByRole('dialog', { name: 'Edit ffmpeg Arguments' });
  await expect(d).toBeVisible();
  await page.keyboard.up('Shift');
  await page.keyboard.press('Escape');
  await expect
    .poll(async () =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some((c: any) => c.command === 'cancel_command_edit'),
      ),
    )
    .toBe(true);
  expect(
    await page.evaluate(() =>
      (globalThis as any).__sourceCalls.some((c: any) => c.command === 'mock_image_execution'),
    ),
  ).toBe(false);
});

test('batch samples live Shift per file and continues after a canceled review', async ({
  page,
}) => {
  const second = { ...source, id: 'source-2', path: '/other/second.mkv', name: 'second.mkv' };
  await page.evaluate(
    ({ first, second }) => {
      const h = globalThis as any;
      h.__pickerPaths = [first.path, second.path];
      h.__mediaByPath = { [first.path]: first, [second.path]: second };
      h.__holdTerminal = true;
    },
    { first: source, second },
  );
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('combobox', { name: 'Mode', exact: true }).selectOption('batch');
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  await page.getByRole('button', { name: 'Run Batch: Encode' }).click();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.filter((c: any) => c.command === 'confirm_command_edit')
            .length,
      ),
    )
    .toBe(1);
  await page.evaluate(() => {
    const h = globalThis as any;
    h.__testJobs = h.__testJobs.map((job: any) => ({ ...job, state: 'paused' }));
    h.__emitJobs();
  });
  await expect(page.getByRole('button', { name: 'Resume', exact: true })).toBeEnabled();
  await page.getByRole('button', { name: 'Resume', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Pause', exact: true })).toBeEnabled();
  await page.keyboard.down('Shift');
  await page.evaluate(() => {
    const h = globalThis as any;
    h.__testJobs = h.__testJobs.map((job: any) => ({ ...job, state: 'succeeded' }));
    h.__emitJobs();
  });
  const d = page.getByRole('dialog', { name: 'Edit ffmpeg Arguments' });
  await expect(d).toBeVisible();
  await page.keyboard.up('Shift');
  await d.getByRole('button', { name: 'Close' }).click();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.filter((c: any) => c.command === 'cancel_command_edit')
            .length,
      ),
    )
    .toBe(1);
  expect(
    await page.evaluate(
      () =>
        (globalThis as any).__sourceCalls.filter((c: any) => c.command === 'confirm_command_edit')
          .length,
    ),
  ).toBe(1);
  expect(
    await page.evaluate(
      () =>
        (globalThis as any).__sourceCalls.filter((c: any) => c.command === 'subscribe_jobs').length,
    ),
  ).toBe(1);
  await page.getByRole('button', { name: 'File List', exact: true }).click();
  await expect(page.getByRole('option', { name: /input.mkv/ })).toContainText('Done');
  await expect(page.getByRole('option', { name: /second.mkv/ })).toContainText('Canceled');
});

test('stopping a running batch file keeps its progress and proceeds to the next file', async ({
  page,
}) => {
  const second = { ...source, id: 'source-2', path: '/other/second.mkv', name: 'second.mkv' };
  await page.evaluate(
    ({ first, second }) => {
      const h = globalThis as any;
      h.__pickerPaths = [first.path, second.path];
      h.__mediaByPath = { [first.path]: first, [second.path]: second };
      h.__holdTerminal = true;
    },
    { first: source, second },
  );
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('combobox', { name: 'Mode', exact: true }).selectOption('batch');
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  await page.getByRole('button', { name: 'Run Batch: Encode' }).click();
  await expect
    .poll(async () =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some((c: any) => c.command === 'confirm_command_edit'),
      ),
    )
    .toBe(true);
  await page.evaluate(() => {
    const h = globalThis as any;
    h.__testJobs.push({
      id: 'unrelated',
      state: 'queued',
      request: {
        inputPath: '/other/unrelated.mkv',
        outputPath: '/other/result.mkv',
        streamIndices: [0],
      },
      encodeSettings: null,
      progressSeconds: 0,
      durationSeconds: 1,
      logs: [],
      error: null,
      recovery: null,
      logPath: null,
    });
    h.__emitJobs();
  });
  await page.getByRole('button', { name: 'Stop', exact: true }).click();
  await expect
    .poll(async () =>
      page.evaluate(() => {
        const calls = (globalThis as any).__sourceCalls;
        const id = calls.find((c: any) => c.command === 'confirm_command_edit')?.payload.request.id;
        const touched = new Set(
          calls
            .filter((c: any) => c.command === 'stop_job' || c.command === 'cancel_job')
            .map((c: any) => c.payload.id),
        );
        // Stop keeps the current file's progress (stop_job first); the queued
        // unrelated job is not touched.
        return (
          calls.some((c: any) => c.command === 'stop_job' && c.payload.id === id) &&
          [...touched].join(',') === id
        );
      }),
    )
    .toBe(true);
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.filter((c: any) => c.command === 'prepare_command_edit')
            .length,
      ),
    )
    .toBe(2);
  await page.getByRole('button', { name: 'File List', exact: true }).click();
  await expect(page.getByRole('option', { name: /input.mkv/ })).toContainText('Stopped');
  await expect(page.getByRole('option', { name: /second.mkv/ })).toContainText('Running…');
});

test('stopping a batch during preparation cannot open a late dialog or start another file', async ({
  page,
}) => {
  const second = { ...source, id: 'source-2', path: '/other/second.mkv', name: 'second.mkv' };
  await page.evaluate(
    ({ first, second }) => {
      const h = globalThis as any;
      h.__pickerPaths = [first.path, second.path];
      h.__mediaByPath = { [first.path]: first, [second.path]: second };
      h.__holdPrepare = new Promise((resolve) => (h.__releasePrepare = resolve));
    },
    { first: source, second },
  );
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('combobox', { name: 'Mode', exact: true }).selectOption('batch');
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  await page.keyboard.down('Shift');
  await page.getByRole('button', { name: 'Run Batch: Encode' }).click();
  await expect
    .poll(async () =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some((c: any) => c.command === 'prepare_command_edit'),
      ),
    )
    .toBe(true);
  await page.getByRole('button', { name: 'Stop', exact: true }).click();
  await page.keyboard.up('Shift');
  await page.evaluate(() => (globalThis as any).__releasePrepare());
  await expect
    .poll(async () =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some((c: any) => c.command === 'cancel_media_analysis'),
      ),
    )
    .toBe(true);
  await expect(page.getByRole('dialog', { name: 'Edit ffmpeg Arguments' })).toHaveCount(0);
  expect(
    await page.evaluate(
      () =>
        (globalThis as any).__sourceCalls.filter((c: any) => c.command === 'prepare_command_edit')
          .length,
    ),
  ).toBe(1);
  expect(
    await page.evaluate(() =>
      (globalThis as any).__sourceCalls.some((c: any) => c.command === 'confirm_command_edit'),
    ),
  ).toBe(false);
});

test('stopping during a held review cancels that session and runs the next file', async ({
  page,
}) => {
  const second = { ...source, id: 'source-2', path: '/other/second.mkv', name: 'second.mkv' };
  await page.evaluate(
    ({ first, second }) => {
      const h = globalThis as any;
      h.__pickerPaths = [first.path, second.path];
      h.__mediaByPath = { [first.path]: first, [second.path]: second };
    },
    { first: source, second },
  );
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('combobox', { name: 'Mode', exact: true }).selectOption('batch');
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  await page.keyboard.down('Shift');
  await page.getByRole('button', { name: 'Run Batch: Encode' }).click();
  const dialog = page.getByRole('dialog', { name: 'Edit ffmpeg Arguments' });
  await expect(dialog).toBeVisible();
  await page.keyboard.up('Shift');
  await page.evaluate(() => {
    const button = [...document.querySelectorAll('button')].find(
      (item) => item.textContent?.trim() === 'Stop',
    );
    button?.click();
  });
  await expect(dialog).toHaveCount(0);
  await expect
    .poll(async () =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some((c: any) => c.command === 'cancel_command_edit'),
      ),
    )
    .toBe(true);
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.filter((c: any) => c.command === 'prepare_command_edit')
            .length,
      ),
    )
    .toBe(2);
  await page.getByRole('button', { name: 'File List', exact: true }).click();
  await expect(page.getByRole('option', { name: /input.mkv/ })).toContainText('Stopped');
  await expect(page.getByRole('option', { name: /second.mkv/ })).toContainText('Done');
  expect(
    await page.evaluate(
      () =>
        (globalThis as any).__sourceCalls.filter(
          (call: any) => call.command === 'confirm_command_edit',
        ).length,
    ),
  ).toBe(1);
});

test('batch crop preparation failure is isolated to that file and preserves naming positions', async ({
  page,
}) => {
  const second = { ...source, id: 'source-2', path: '/other/second.mkv', name: 'second.mkv' };
  await page.evaluate(
    ({ first, second }) => {
      const h = globalThis as any;
      h.__pickerPaths = [first.path, second.path];
      h.__mediaByPath = { [first.path]: first, [second.path]: second };
      h.__cropFailurePath = first.path;
    },
    { first: source, second },
  );
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('combobox', { name: 'Mode', exact: true }).selectOption('batch');
  await page.getByLabel('Output Names').fill('{index}_{name}');
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByLabel('Crop').selectOption('automatic');
  await page.getByRole('button', { name: 'Run Batch: Encode' }).click();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.filter((c: any) => c.command === 'mock_start_encode')
            .length,
      ),
    )
    .toBe(1);
  const calls = await page.evaluate(() => (globalThis as any).__sourceCalls);
  const preview = calls.find((c: any) => c.command === 'preview_encode_batch').payload.request;
  expect(preview.inputs.map((input: any) => input.inputPath)).toEqual([
    '/media/input.mkv',
    '/other/second.mkv',
  ]);
  expect(
    calls.find((c: any) => c.command === 'mock_start_encode').payload.request.source.inputPath,
  ).toBe('/other/second.mkv');
  await page.getByRole('button', { name: 'File List', exact: true }).click();
  await expect(page.getByRole('option', { name: /input.mkv/ })).toContainText('Failed');
  await expect(page.getByRole('option', { name: /second.mkv/ })).toContainText('Done');
});

test('closing trim before analysis registration returns cancels the ticket without starting a preview', async ({
  page,
}) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  await page.evaluate(() => {
    const h = globalThis as any;
    h.__sourceCalls.length = 0;
    h.__holdAnalysis = new Promise((resolve) => (h.__releaseAnalysis = resolve));
  });
  const q = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await q.getByRole('button', { name: 'Configure…' }).first().click();
  const d = page.getByRole('dialog', { name: 'Configure Trim' });
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.filter((c: any) => c.command === 'begin_media_analysis')
            .length,
      ),
    )
    .toBeGreaterThan(0);
  await d.getByRole('button', { name: 'Close' }).click();
  await page.evaluate(() => (globalThis as any).__releaseAnalysis());
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.filter(
            (c: any) => c.command === 'cancel_media_analysis',
          ).length,
      ),
    )
    .toBeGreaterThan(0);
  expect(
    await page.evaluate(() =>
      (globalThis as any).__sourceCalls.some((c: any) => c.command === 'preview_frame'),
    ),
  ).toBe(false);
});

test('delayed successful AV1AN recovery opens visible command editor without clobbering a newer workspace', async ({
  page,
}) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  const other = { ...source, id: 'source-2', path: '/media/other.mkv', name: 'other.mkv' };
  const third = { ...source, id: 'source-3', path: '/media/third.mkv', name: 'third.mkv' };
  await page.evaluate(
    ({ entry, other, third }) => {
      const host = globalThis as any;
      host.__recoveries = [entry];
      host.__mediaByPath[other.path] = other;
      host.__mediaByPath[third.path] = third;
      host.__holdPrepareReply = new Promise((resolve) => {
        host.__resolvePrepare = resolve;
      });
    },
    { entry: recovery('one', other.path), other, third },
  );
  await page.getByRole('button', { name: 'AV1AN', exact: true }).click();
  const av = page.getByRole('region', { name: 'AV1AN', exact: true });
  await av.getByRole('button', { name: 'Resume…' }).click();
  await page
    .getByRole('dialog', { name: 'Resume AV1AN Encode' })
    .getByRole('button', { name: 'Resume (New Settings)' })
    .click({ modifiers: ['Shift'] });
  await expect
    .poll(() =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some(
          (c: any) =>
            c.command === 'prepare_command_edit' && c.payload.request.kind === 'resumeNew',
        ),
      ),
    )
    .toBe(true);
  await page.getByRole('button', { name: 'File List', exact: true }).click();
  await page.evaluate((path) => ((globalThis as any).__pickerPaths = [path]), third.path);
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page
    .getByRole('dialog', { name: 'Import 1 File' })
    .getByRole('button', { name: 'Replace file list' })
    .click();
  await expect(page.getByRole('option', { name: /third\.mkv/ })).toBeVisible();
  await page.evaluate(() => {
    const host = globalThis as any;
    host.__holdPrepareReply = null;
    host.__resolvePrepare();
  });
  const editor = page.getByRole('dialog', { name: 'Edit av1an Arguments' });
  await expect(editor).toBeVisible();
  const box = await editor.boundingBox();
  expect(box?.width ?? 0).toBeGreaterThan(200);
  expect(box?.height ?? 0).toBeGreaterThan(100);
  await editor.getByRole('button', { name: 'Run', exact: true }).click();
  await expect
    .poll(() =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some((c: any) => c.command === 'confirm_command_edit'),
      ),
    )
    .toBe(true);
  await expect(page.getByRole('option', { name: /third\.mkv/ })).toBeVisible();
  await expect(page.getByRole('option', { name: /other\.mkv/ })).toHaveCount(0);
});

test('isolated AV1AN recovery preserves saved streams only and keeps disabled crop cleared', async ({
  page,
}) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  const audio = source.streams.find((s) => s.kind === 'audio')!;
  const other = {
    ...source,
    id: 'source-multi-audio',
    path: '/media/multi-audio.mkv',
    name: 'multi-audio.mkv',
    streams: [
      ...source.streams.filter((s) => s.kind === 'video'),
      { ...audio, index: 1, title: 'Keep' },
      { ...audio, index: 2, title: 'Drop' },
    ],
  };
  const savedEntry = recovery('subset', other.path);
  savedEntry.job.request.streamIndices = [0, 1];
  savedEntry.job.encodeSettings = { videoStreamIndex: 0 } as any;
  await page.evaluate(
    ({ entry, other }) => {
      const host = globalThis as any;
      host.__recoveries = [entry];
      host.__mediaByPath[other.path] = other;
    },
    { entry: savedEntry, other },
  );
  await page.getByRole('button', { name: 'AV1AN', exact: true }).click();
  const av = page.getByRole('region', { name: 'AV1AN', exact: true });
  await av.getByLabel('Crop').selectOption('manual');
  await av.getByRole('button', { name: 'Configure…', exact: true }).nth(1).click();
  const crop = page.getByRole('dialog', { name: 'Configure Crop' });
  await crop.getByLabel('Left').fill('8');
  await crop.getByRole('button', { name: 'OK' }).click();
  await av.getByLabel('Crop').selectOption('disabled');
  await av.getByRole('button', { name: 'Resume…' }).click();
  await page
    .getByRole('dialog', { name: 'Resume AV1AN Encode' })
    .getByRole('button', { name: 'Resume (New Settings)' })
    .click();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.find(
            (c: any) =>
              c.command === 'prepare_command_edit' && c.payload.request.kind === 'resumeNew',
          )?.payload.request.settings,
      ),
    )
    .toMatchObject({
      videoStreamIndex: 0,
      framing: { crop: { left: 0, right: 0, top: 0, bottom: 0 } },
    });
  const req = await page.evaluate(
    () =>
      (globalThis as any).__sourceCalls.find(
        (c: any) => c.command === 'prepare_command_edit' && c.payload.request.kind === 'resumeNew',
      )?.payload.request,
  );
  expect(req.settings.audio.map((track: any) => track.streamIndex)).toEqual([1]);
});

test('delayed successful AV1AN recovery preserves Track List edits made during preparation', async ({
  page,
}) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  const other = { ...source, id: 'source-2', path: '/media/other.mkv', name: 'other.mkv' };
  await page.evaluate(
    ({ entry, other }) => {
      const host = globalThis as any;
      host.__recoveries = [entry];
      host.__mediaByPath[other.path] = other;
      host.__holdPrepareReply = new Promise((resolve) => {
        host.__resolvePrepare = resolve;
      });
    },
    { entry: recovery('one', other.path), other },
  );
  await page.getByRole('button', { name: 'AV1AN', exact: true }).click();
  const av = page.getByRole('region', { name: 'AV1AN', exact: true });
  await av.getByRole('button', { name: 'Resume…' }).click();
  await page
    .getByRole('dialog', { name: 'Resume AV1AN Encode' })
    .getByRole('button', { name: 'Resume (New Settings)' })
    .click({ modifiers: ['Shift'] });
  await expect
    .poll(() =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some(
          (c: any) =>
            c.command === 'prepare_command_edit' && c.payload.request.kind === 'resumeNew',
        ),
      ),
    )
    .toBe(true);

  await page.getByRole('button', { name: 'Track List', exact: true }).click();
  await page.getByRole('checkbox', { name: /Include .*Audio/ }).uncheck();
  await page.getByLabel('Default Subtitles').selectOption('');

  await page.evaluate(() => {
    const host = globalThis as any;
    host.__holdPrepareReply = null;
    host.__resolvePrepare();
  });
  const editor = page.getByRole('dialog', { name: 'Edit av1an Arguments' });
  await expect(editor).toBeVisible();
  await editor.getByRole('button', { name: 'Run', exact: true }).click();
  await expect
    .poll(() =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some((c: any) => c.command === 'confirm_command_edit'),
      ),
    )
    .toBe(true);

  await expect(page.getByRole('checkbox', { name: /Include .*Audio/ })).not.toBeChecked();
  await expect(page.getByLabel('Default Subtitles')).toHaveValue('');
});

test('same-source and batch-mode AV1AN Resume (New Settings) enforce saved stream subset cleanly', async ({
  page,
}) => {
  const audio = source.streams.find((s) => s.kind === 'audio')!;
  const multiAudio = {
    ...source,
    id: 'same-multi',
    path: '/media/same-multi.mkv',
    name: 'same-multi.mkv',
    streams: [
      ...source.streams.filter((s) => s.kind === 'video'),
      { ...audio, index: 1, channels: 2, title: 'Stereo Kept' },
      { ...audio, index: 2, channels: 1, title: 'Mono Excluded' },
    ],
  };
  await page.evaluate((media) => (globalThis as any).__setSourceMedia(media), multiAudio);
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  // Explicitly check stream 2 (Mono Excluded) in live Track List while saved job only had [0, 1].
  await page.getByRole('checkbox', { name: /Include .*Mono Excluded/ }).check();
  await expect(page.getByRole('checkbox', { name: /Include .*Mono Excluded/ })).toBeChecked();
  const sameSaved = recovery('same-subset', multiAudio.path);
  sameSaved.job.request.streamIndices = [0, 1];
  sameSaved.job.encodeSettings = { videoStreamIndex: 0 } as any;
  await page.evaluate((entry) => ((globalThis as any).__recoveries = [entry]), sameSaved);

  await page.getByRole('button', { name: 'AV1AN', exact: true }).click();
  const av = page.getByRole('region', { name: 'AV1AN', exact: true });
  await av.getByRole('button', { name: 'Resume…' }).click();
  await page
    .getByRole('dialog', { name: 'Resume AV1AN Encode' })
    .getByRole('button', { name: 'Resume (New Settings)' })
    .click();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.find(
            (c: any) =>
              c.command === 'prepare_command_edit' && c.payload.request.kind === 'resumeNew',
          )?.payload.request.settings,
      ),
    )
    .toBeTruthy();
  const sameReq = await page.evaluate(
    () =>
      (globalThis as any).__sourceCalls.find(
        (c: any) => c.command === 'prepare_command_edit' && c.payload.request.kind === 'resumeNew',
      )?.payload.request,
  );
  expect(sameReq.settings.audio.map((track: any) => track.streamIndex)).toEqual([1]);

  // Now switch workspace to Batch mode + 8 kbps audio and resume cross-source saved subset [0, 1]:
  // excluded mono stream 2 (which scales to 4 kbps) must NOT block cross-source recovery.
  const cross = {
    ...multiAudio,
    id: 'cross-multi',
    path: '/media/cross-multi.mkv',
    name: 'cross-multi.mkv',
  };
  const crossSaved = recovery('cross-subset', cross.path);
  crossSaved.job.request.streamIndices = [0, 1];
  crossSaved.job.encodeSettings = { videoStreamIndex: 0 } as any;
  await page.evaluate(
    ({ entry, cross }) => {
      const host = globalThis as any;
      host.__sourceCalls.length = 0;
      host.__testJobs = [];
      host.__emitJobs();
      host.__recoveries = [entry];
      host.__mediaByPath[cross.path] = cross;
    },
    { entry: crossSaved, cross },
  );
  await av.getByRole('tab', { name: 'Audio & Tracks', exact: true }).click();
  await av.getByLabel('Codec', { exact: true }).selectOption('opus');
  await av.getByLabel('Bitrate (Kbps)', { exact: true }).fill('8');
  await page.getByRole('button', { name: 'File List', exact: true }).click();
  await page.getByRole('combobox', { name: 'Mode', exact: true }).selectOption('batch');
  await page.getByRole('button', { name: 'AV1AN', exact: true }).click();
  await av.getByRole('button', { name: 'Resume…' }).click();
  await page
    .getByRole('dialog', { name: 'Resume AV1AN Encode' })
    .getByRole('button', { name: 'Resume (New Settings)' })
    .click();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.find(
            (c: any) =>
              c.command === 'prepare_command_edit' && c.payload.request.kind === 'resumeNew',
          )?.payload.request.settings,
      ),
    )
    .toBeTruthy();
  const crossReq = await page.evaluate(
    () =>
      (globalThis as any).__sourceCalls.find(
        (c: any) => c.command === 'prepare_command_edit' && c.payload.request.kind === 'resumeNew',
      )?.payload.request,
  );
  expect(
    crossReq.settings.audio.map((track: any) => [track.streamIndex, track.bitrateKbps]),
  ).toEqual([[1, 8]]);
});

test('AV1AN Resume (New Settings) preserves saved external tracks, donors, unchecked cover, and explicit track order', async ({
  page,
}) => {
  const video = source.streams.find((s) => s.kind === 'video')!;
  const audio = source.streams.find((s) => s.kind === 'audio')!;
  const extAudio = {
    ...source,
    id: 'ext-audio',
    path: '/media/ext-audio.mka',
    name: 'ext-audio.mka',
    streams: [{ ...audio, index: 0, title: 'External' }],
  };
  const primaryMkv = {
    ...source,
    id: 'mkv-cover',
    path: '/media/covered.mkv',
    name: 'covered.mkv',
    streams: [
      video,
      { ...audio, index: 1, title: 'Main Audio' },
      { ...audio, index: 2, title: 'Secondary Audio' },
      { ...video, index: 5, codec: 'mjpeg', title: 'Cover', attachedPic: true },
    ],
  };
  const savedEntry = recovery('ext-cover-order', primaryMkv.path);
  savedEntry.job.request.streamIndices = [0, 1, 2];
  savedEntry.job.encodeSettings = {
    backend: 'av1an',
    encoder: 'svtAv1Hdr',
    videoStreamIndex: 0,
    coverStreamIndex: undefined,
    externalTracks: [{ inputPath: extAudio.path, streamIndex: 0 }],
    metadataSourcePath: extAudio.path,
    chaptersSourcePath: extAudio.path,
    trackOrder: [
      { streamIndex: 0 },
      { streamIndex: 2 },
      { streamIndex: 1 },
      { inputPath: extAudio.path, streamIndex: 0 },
    ],
  } as any;
  await page.evaluate(
    ({ primaryMkv, extAudio, savedEntry }) => {
      const host = globalThis as any;
      host.__pickerPaths = [primaryMkv.path, extAudio.path];
      host.__mediaByPath = { [primaryMkv.path]: primaryMkv, [extAudio.path]: extAudio };
      host.__recoveries = [savedEntry];
    },
    { primaryMkv, extAudio, savedEntry },
  );
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('option', { name: /covered\.mkv/ }).click();
  await page.getByRole('option', { name: /ext-audio\.mka/ }).click({ modifiers: ['Control'] });
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  await page.getByRole('button', { name: 'AV1AN', exact: true }).click();
  const av = page.getByRole('region', { name: 'AV1AN', exact: true });
  await av.getByLabel('Container', { exact: true }).selectOption('matroska');
  await av.getByRole('button', { name: 'Resume…' }).click();
  await page
    .getByRole('dialog', { name: 'Resume AV1AN Encode' })
    .getByRole('button', { name: 'Resume (New Settings)' })
    .click();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          (globalThis as any).__sourceCalls.find(
            (c: any) =>
              c.command === 'prepare_command_edit' && c.payload.request.kind === 'resumeNew',
          )?.payload.request.settings,
      ),
    )
    .toBeTruthy();
  const settings = await page.evaluate(
    () =>
      (globalThis as any).__sourceCalls.find(
        (c: any) => c.command === 'prepare_command_edit' && c.payload.request.kind === 'resumeNew',
      )?.payload.request.settings,
  );
  expect(settings.coverStreamIndex).toBeUndefined();
  expect(settings.externalTracks).toEqual([{ inputPath: '/media/ext-audio.mka', streamIndex: 0 }]);
  expect(settings.metadataSourcePath).toBe('/media/ext-audio.mka');
  expect(settings.chaptersSourcePath).toBe('/media/ext-audio.mka');
  expect(settings.trackOrder).toEqual([
    { streamIndex: 0 },
    { streamIndex: 2 },
    { streamIndex: 1 },
    { inputPath: '/media/ext-audio.mka', streamIndex: 0 },
  ]);
});

test('delayed successful AV1AN recovery preserves Quick Convert trim edit made during preparation', async ({
  page,
}) => {
  await page.getByRole('button', { name: 'Add Files…' }).click();
  await page.getByRole('button', { name: 'Load Tracks' }).click();
  const other = { ...source, id: 'source-2', path: '/media/other.mkv', name: 'other.mkv' };
  await page.evaluate(
    ({ entry, other }) => {
      const host = globalThis as any;
      host.__recoveries = [entry];
      host.__mediaByPath[other.path] = other;
      host.__holdPrepareReply = new Promise((resolve) => {
        host.__resolvePrepare = resolve;
      });
    },
    { entry: recovery('one', other.path), other },
  );
  await page.getByRole('button', { name: 'AV1AN', exact: true }).click();
  const av = page.getByRole('region', { name: 'AV1AN', exact: true });
  await av.getByRole('button', { name: 'Resume…' }).click();
  await page
    .getByRole('dialog', { name: 'Resume AV1AN Encode' })
    .getByRole('button', { name: 'Resume (New Settings)' })
    .click({ modifiers: ['Shift'] });
  await expect
    .poll(() =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some(
          (c: any) =>
            c.command === 'prepare_command_edit' && c.payload.request.kind === 'resumeNew',
        ),
      ),
    )
    .toBe(true);

  // Switch to Quick Convert while AV1AN recovery prepares and edit Trim on input.mkv.
  await page.getByRole('button', { name: 'Quick Convert', exact: true }).click();
  const quick = page.getByRole('region', { name: 'Quick Convert', exact: true });
  await quick.getByRole('button', { name: 'Configure…', exact: true }).first().click();
  const trimDialog = page.getByRole('dialog', { name: 'Configure Trim' });
  await trimDialog.getByLabel('End', { exact: true }).fill('00:00:05.000');
  await trimDialog.getByRole('button', { name: 'OK', exact: true }).click();

  await page.evaluate(() => {
    const host = globalThis as any;
    host.__holdPrepareReply = null;
    host.__resolvePrepare();
  });
  const editor = page.getByRole('dialog', { name: 'Edit av1an Arguments' });
  await expect(editor).toBeVisible();
  await editor.getByRole('button', { name: 'Run', exact: true }).click();
  await expect
    .poll(() =>
      page.evaluate(() =>
        (globalThis as any).__sourceCalls.some((c: any) => c.command === 'confirm_command_edit'),
      ),
    )
    .toBe(true);

  await expect(quick).toContainText('Source: input.mkv');
  await expect(quick.getByLabel('Trim range')).toContainText('00:00:00–00:00:05');
});
