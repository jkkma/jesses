<script lang="ts">
  import { tick } from 'svelte';
  import type { MediaFile, MediaStream } from '$lib/ipc/generated';
  import {
    firstTrackSelection,
    isFontAttachment,
    syncSubtitleFonts,
    trackKind,
    type FileListMode,
    type TrackSelection,
  } from '$lib/source-workspace';
  import SourceThumbnail from './SourceThumbnail.svelte';
  import { preferences } from '$lib/preferences.svelte';
  import { formatBytes, formatDuration, formatFrameRate } from '$lib/components/shared/format';
  import { placePopover } from '$lib/components/shared/popover-position';

  let {
    files,
    tracks,
    mainFile,
    mode,
    noDefaultSubtitles,
    onchange,
    onextract,
  }: {
    files: MediaFile[];
    tracks: TrackSelection[];
    mainFile?: MediaFile;
    mode: FileListMode;
    noDefaultSubtitles: boolean;
    onchange: (tracks: TrackSelection[], noDefaultSubtitles?: boolean) => void;
    onextract: (track: TrackSelection) => Promise<void>;
  } = $props();

  const uid = $props.id();
  const selectMenuId = `${uid}-select-menu`;
  const sortMenuId = `${uid}-sort-menu`;
  const defaultAudioId = `${uid}-default-audio`;
  const defaultSubtitlesId = `${uid}-default-subtitles`;

  let selected = $state('');
  let extracting = $state(false);
  let extractError = $state('');
  let rowsEl = $state<HTMLDivElement>();
  let selectTrigger = $state<HTMLButtonElement>();
  let sortTrigger = $state<HTMLButtonElement>();
  let selectPopover = $state<HTMLDivElement>();
  let sortPopover = $state<HTMLDivElement>();

  async function extract(row: TrackSelection) {
    extracting = true;
    extractError = '';
    try {
      await onextract(row);
    } catch (error) {
      extractError =
        error instanceof Error
          ? error.message
          : String((error as { message?: string })?.message ?? error);
    } finally {
      extracting = false;
    }
  }
  const key = (row: TrackSelection) => JSON.stringify([row.sourceId, row.streamIndex]);
  const stream = (row: TrackSelection) =>
    files
      .find((file) => file.id === row.sourceId)
      ?.streams.find((item) => item.index === row.streamIndex);
  const checked = $derived(tracks.filter((row) => row.included));
  const audio = $derived(checked.filter((row) => stream(row)?.kind === 'audio'));
  const subtitles = $derived(checked.filter((row) => stream(row)?.kind === 'subtitle'));
  const selectedIndex = $derived(tracks.findIndex((row) => key(row) === selected));
  const selectedRow = $derived(selectedIndex >= 0 ? tracks[selectedIndex] : undefined);
  const selectedStream = $derived(selectedRow ? stream(selectedRow) : undefined);
  const tabStopKey = $derived(selectedRow ? key(selectedRow) : tracks[0] ? key(tracks[0]) : '');
  const multiFile = $derived(new Set(tracks.map((row) => row.sourceId)).size > 1);

  function handleTrackKeys(event: KeyboardEvent) {
    if (!tracks.length) return;
    const target = event.target as HTMLElement | null;
    const focusedKey = target?.closest<HTMLElement>('.track-row')?.dataset.trackKey;
    const current = tracks.findIndex((row) => key(row) === (focusedKey ?? tabStopKey));
    if (event.key === ' ' && target?.classList.contains('track-option')) {
      event.preventDefault();
      if (!blocked && current >= 0) toggle(tracks[current]);
      return;
    }
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
    event.preventDefault();
    const next =
      event.key === 'Home'
        ? 0
        : event.key === 'End'
          ? tracks.length - 1
          : event.key === 'ArrowDown'
            ? Math.min(tracks.length - 1, current + 1)
            : Math.max(0, current <= 0 ? 0 : current - 1);
    selected = key(tracks[next]);
    void tick().then(() => {
      const control = blocked ? '.track-option' : '.track-check input';
      rowsEl?.querySelectorAll<HTMLElement>(control)[next]?.focus();
    });
  }

  function details(item: MediaStream, row: TrackSelection) {
    const source = files.find((file) => file.id === row.sourceId);
    const lines = [
      `Source File: ${source?.name ?? ''}`,
      item.kind === 'attachment'
        ? `Type: ${isFontAttachment(item) ? `Font (${fontType(item)})` : 'File attachment'}`
        : `Codec: ${item.codecLongName ?? item.codec ?? 'Unknown'} (${item.codec ?? 'unknown'})`,
    ];
    if (item.kind === 'video') {
      const [n, d] = (item.frameRate ?? '').split('/').map(Number);
      const fps = d ? (n / d).toFixed(3).replace(/\.?0+$/, '') : 'Unknown';
      const scan =
        item.fieldOrder === 'progressive'
          ? 'Progressive'
          : ['tt', 'tb'].includes(item.fieldOrder ?? '')
            ? 'Interlaced, Top Field First'
            : ['bb', 'bt'].includes(item.fieldOrder ?? '')
              ? 'Interlaced, Bottom Field First'
              : 'Unknown';
      lines.push(
        `Title: ${item.title?.trim() || 'None'}`,
        `Resolution and Aspect Ratio: ${item.width ?? 'Unknown'}x${item.height ?? 'Unknown'} - SAR ${item.sampleAspectRatio ?? 'Unknown'} - DAR ${item.displayAspectRatio ?? 'Unknown'}`,
        `Color Format: ${item.pixelFormat ?? 'Unknown'}${item.bitDepth ? ` (${item.bitDepth}-bit)` : ''}`,
        `Frame Rate: ${item.frameRate ?? 'Unknown'} (~${fps} FPS)`,
        `Scan Type: ${scan}`,
      );
    } else if (item.kind === 'audio') {
      lines.push(
        `Title: ${item.title?.trim() || 'None'}`,
        `Sample Rate: ${item.sampleRate && item.sampleRate > 1 ? `${item.sampleRate / 1000} kHz` : 'None'}`,
        `Channels: ${item.channels || 'Unknown'}${item.channelLayout ? ` as ${item.channelLayout}` : ''}`,
        `Language: ${item.language || 'Unknown'}`,
      );
    } else if (item.kind === 'subtitle') {
      const bitmap = ['hdmv_pgs_subtitle', 'dvd_subtitle', 'dvb_subtitle', 'xsub'].includes(
        item.codec ?? '',
      );
      lines.push(
        `Title: ${item.title?.trim() || 'None'}`,
        `Language: ${item.language || 'Unknown'}`,
        `Type: ${bitmap ? 'Bitmap-based' : 'Text-based'}`,
      );
    } else if (item.kind === 'attachment')
      lines.push(
        `Filename: ${item.attachmentFilename || 'None'}`,
        `MIME Type: ${item.attachmentMimeType || 'Unknown'}`,
      );
    return lines.join('\n');
  }
  const blocked = $derived(mode === 'batch');
  /** FFprobe names formats by demuxer ("mov,mp4,m4a,3gp,3g2,mj2"); show the file's own kind. */
  function containerName(file: MediaFile) {
    const format = file.format ?? '';
    const extension = file.name.split('.').at(-1)?.toLowerCase() ?? '';
    const byExtension: Record<string, string> = {
      mkv: 'Matroska (MKV)',
      mka: 'Matroska audio (MKA)',
      webm: 'WebM',
      mp4: 'MP4',
      m4v: 'MP4',
      m4a: 'MP4 audio (M4A)',
      mov: 'QuickTime (MOV)',
      '3gp': '3GP',
      ts: 'MPEG transport stream',
      m2ts: 'Blu-ray transport stream (M2TS)',
      mts: 'AVCHD transport stream (MTS)',
      avi: 'AVI',
    };
    if (format.includes(',') || byExtension[extension])
      return byExtension[extension] ?? format.split(',')[0];
    return format || 'Unknown';
  }
  function fontType(item: MediaStream) {
    const name = item.attachmentFilename ?? '';
    const extension = name.includes('.') ? name.split('.').at(-1)?.toUpperCase() : undefined;
    if (extension && extension.length <= 5) return extension;
    return ['ttf', 'otf'].includes(item.codec ?? '') ? item.codec!.toUpperCase() : 'font';
  }
  function codecName(codec: string | null | undefined) {
    const value = codec ?? 'unknown',
      lower = value.toLowerCase();
    if (lower.startsWith('hdmv_pgs')) return 'PGS';
    if (lower.startsWith('subrip')) return 'SRT';
    if (lower.startsWith('dvd_subtitle')) return 'DVD Subtitles';
    if (lower.startsWith('pcm') && lower !== 'pcm_bluray')
      return value.replaceAll('_', ' ').toUpperCase();
    if (lower.startsWith('binkaudio'))
      return `Bink Audio ${lower.split('_').at(-1)?.toUpperCase()}`;
    return (
      (
        {
          webvtt: 'WebVTT',
          mov_text: 'MP4 Text',
          truehd: 'TrueHD',
          opus: 'Opus',
          pcm_bluray: 'Blu-ray PCM',
          vc1: 'VC-1',
          mjpeg: 'MJPEG',
          mpeg4: 'MPEG-4',
          mpeg2video: 'MPEG-2',
          msmpeg4v3: 'MS MPEG-4 V3',
          prores: 'ProRes',
          dnxhd: 'DNxHD',
          binkvideo: 'Bink Video',
          timed_id3: 'Timed ID3',
          text: 'Text',
          rawvideo: 'Raw Video',
          msrle: 'MS RLE',
          wmav2: 'WMAV2',
          wmapro: 'WMA Pro',
          dvb_teletext: 'DVB Teletext',
          dvb_subtitle: 'DVB Subtitles',
        } as Record<string, string>
      )[lower] ?? (value.length <= 5 ? value.toUpperCase() : value)
    );
  }
  function sourceLabel(source: MediaFile): string {
    const siblings = files.filter((other) => other.id !== source.id && other.name === source.name);
    if (!siblings.length) return source.name;
    const parts = (path: string) => path.split(/[\\/]+/).filter(Boolean);
    const mine = parts(source.path);
    for (let depth = 2; depth <= mine.length; depth++) {
      const candidate = mine.slice(-depth).join('/');
      if (siblings.every((other) => parts(other.path).slice(-depth).join('/') !== candidate))
        return candidate;
    }
    return source.path || source.name;
  }
  const display = (row: TrackSelection) => {
    const item = stream(row);
    const zeroBased =
      (
        preferences.value.general as typeof preferences.value.general & {
          zeroIndexedStreams?: boolean;
        }
      ).zeroIndexedStreams ?? false;
    const number = String(row.streamIndex + (zeroBased ? 0 : 1)).padStart(2, '0');
    const font = isFontAttachment(item);
    const kind =
      item?.kind === 'subtitle'
        ? 'Subtitles'
        : trackKind(item) === 'cover'
          ? 'Cover'
          : font
            ? 'Font'
            : item?.kind
              ? item.kind[0].toUpperCase() + item.kind.slice(1)
              : 'Track';
    const parts = [
      `(${font ? fontType(item!) : item?.kind === 'attachment' ? 'File' : codecName(item?.codec)})`,
    ];
    if (item?.kind === 'video') {
      if (row.language && row.language.toLowerCase() !== 'und')
        parts.push(row.language.toUpperCase().slice(0, 7));
      if (item.width && item.height) parts.push(`${item.width}x${item.height}`);
      if (item.frameRate) parts.push(`${formatFrameRate(item.frameRate)} FPS`);
      if (row.title) parts.push(`'${row.title.slice(0, 40)}'`);
    } else if (item?.kind === 'audio' || item?.kind === 'subtitle') {
      if (row.language) parts.push(row.language.toUpperCase().slice(0, 7));
      if (item.kind === 'audio' && item.channelLayout)
        parts.push(item.channelLayout.split('(')[0].trim());
      if (row.title) parts.push(`'${row.title.slice(0, 50)}'`);
    } else if (item?.kind === 'attachment' && item.attachmentFilename)
      parts.push(item.attachmentFilename.slice(0, 50));
    const source = multiFile ? files.find((file) => file.id === row.sourceId) : undefined;
    return `[#${number}]: ${kind} ${parts.join(' - ')}${source ? ` · ${sourceLabel(source)}` : ''}`;
  };
  // Numbered like the list above, so "#02" names the same track in both.
  function defaultDisplay(row: TrackSelection, subtitle: boolean) {
    const number = row.streamIndex + (preferences.value.general.zeroIndexedStreams ? 0 : 1);
    const parts = [
      `#${String(number).padStart(2, '0')}`,
      row.language.toUpperCase().slice(0, 6),
      row.title.slice(0, subtitle ? 18 : 22),
    ].filter(Boolean);
    const source = multiFile ? files.find((file) => file.id === row.sourceId) : undefined;
    return `${parts.join(' - ')}${subtitle ? ` (${codecName(stream(row)?.codec).slice(0, 10)})` : ''}${source ? ` · ${sourceLabel(source)}` : ''}`;
  }
  function toggle(row: TrackSelection) {
    updateChecked(
      tracks.map((item) => (key(item) === key(row) ? { ...item, included: !item.included } : item)),
    );
  }
  // A Select… preset rewrites every row, so its fonts follow the new subtitle
  // choice as on a fresh load; a single click only reacts to what changed.
  function updateChecked(next: TrackSelection[], fresh = false) {
    next = syncSubtitleFonts(next, stream, fresh ? [] : tracks);
    for (const kind of ['audio', 'subtitle']) {
      if (kind === 'subtitle' && noDefaultSubtitles) continue;
      const candidates = next.filter((row) => row.included && stream(row)?.kind === kind);
      // Subtitles the source marked as not default stay off until chosen.
      if (kind === 'subtitle' && candidates.every((row) => row.defaultFlag === false)) continue;
      if (candidates.length && !candidates.some((row) => row.defaultFlag === true)) {
        const first = key(candidates[0]);
        next = next.map((row) => (key(row) === first ? { ...row, defaultFlag: true } : row));
      }
    }
    onchange(next);
  }
  function selectAll(option: string) {
    if (option === 'first') {
      updateChecked(
        firstTrackSelection(tracks, (row) => trackKind(stream(row))),
        true,
      );
      return;
    }
    const seen = new Set<string>();
    updateChecked(
      tracks.map((row) => {
        const item = stream(row);
        let included = row.included;
        if (option === 'all') included = true;
        else if (option === 'none') included = false;
        else if (option === 'invert') included = !included;
        else if (['video', 'audio', 'subtitle'].includes(option)) included = item?.kind === option;
        else {
          const group =
            option === 'firstLanguage'
              ? `${item?.kind}:${row.language.toLowerCase()}`
              : `${item?.kind}`;
          included =
            (option !== 'first' || ['video', 'audio', 'subtitle'].includes(item?.kind ?? '')) &&
            !seen.has(group);
          seen.add(group);
        }
        return { ...row, included };
      }),
      !['none', 'invert'].includes(option),
    );
  }
  function sortBy(option: string) {
    const [field, direction] = option.split(':');
    const kinds = [...new Set(tracks.map((row) => stream(row)?.kind ?? ''))];
    const next = tracks.toSorted((a, b) => {
      const group = kinds.indexOf(stream(a)?.kind ?? '') - kinds.indexOf(stream(b)?.kind ?? '');
      if (group) return group;
      const get = (row: TrackSelection) =>
        field === 'codec'
          ? (stream(row)?.codec ?? '')
          : field === 'language'
            ? row.language
            : row.title;
      return get(a).localeCompare(get(b)) * (direction === 'desc' ? -1 : 1);
    });
    onchange(next);
  }
  function move(offset: number) {
    const i = tracks.findIndex((row) => key(row) === selected);
    if (i < 0 || i + offset < 0 || i + offset >= tracks.length) return;
    const next = [...tracks];
    [next[i], next[i + offset]] = [next[i + offset], next[i]];
    onchange(next);
  }
  function setDefault(kind: 'audio' | 'subtitle', value: string) {
    onchange(
      tracks.map((row) =>
        stream(row)?.kind === kind ? { ...row, defaultFlag: key(row) === value } : row,
      ),
      kind === 'subtitle' ? value === '' : undefined,
    );
  }
</script>

<section class="track-list" aria-label="Track List">
  {#if mainFile}<p class="format-info" title={mainFile.title ?? undefined}>
      {mainFile.title && mainFile.title.trim().length > 2
        ? `Title: ${mainFile.title.length > 70 ? `${mainFile.title.slice(0, 69)}…` : mainFile.title} - `
        : ''}Format: {containerName(mainFile)} - Duration: {formatDuration(
        mainFile.durationSeconds ?? 0,
      )}{mainFile.bitRate ? ` - Bitrate: ${(Number(mainFile.bitRate) / 1000).toFixed(0)} kbps` : ''} -
      Size: {formatBytes(mainFile.sizeBytes)}
    </p>{/if}
  {#if blocked}<p>Manual track selection is not available in Batch Processing Mode.</p>{/if}
  <div class="track-body">
    <div
      class="rows"
      role="grid"
      aria-label="Tracks"
      aria-disabled={blocked}
      tabindex="-1"
      bind:this={rowsEl}
      onkeydown={handleTrackKeys}
    >
      {#each tracks as row (key(row))}
        <div
          class="track-row"
          role="row"
          data-track-key={key(row)}
          aria-selected={selected === key(row)}
          class:selected={selected === key(row)}
        >
          <span role="gridcell" class="track-check">
            <input
              type="checkbox"
              tabindex={!blocked && tabStopKey === key(row) ? 0 : -1}
              aria-label={`Include ${display(row)}`}
              checked={row.included}
              disabled={blocked}
              onchange={() => toggle(row)}
            />
          </span>
          <span role="gridcell" class="track-name">
            <button
              type="button"
              class="track-option"
              tabindex={blocked && tabStopKey === key(row) ? 0 : -1}
              onclick={() => (selected = key(row))}
            >
              {display(row)}
            </button>
          </span>
        </div>
      {:else}<p class="empty">Load tracks from the File List.</p>{/each}
    </div>
    <SourceThumbnail file={mainFile} />
  </div>
  <div class="actions">
    <button
      type="button"
      popovertarget={selectMenuId}
      style={`anchor-name: --anchor-${selectMenuId}`}
      disabled={blocked || !tracks.length}
      bind:this={selectTrigger}
    >
      Select…
    </button>
    <div
      id={selectMenuId}
      popover="auto"
      class="menu"
      style={`position-anchor: --anchor-${selectMenuId}`}
      bind:this={selectPopover}
      use:placePopover={{
        trigger: () => selectTrigger,
        placement: 'above',
        align: 'end',
        constrainToMain: true,
      }}
    >
      {#each [['all', 'Check All'], ['none', 'Check None'], ['invert', 'Invert Selection'], ['video', 'All Video Tracks'], ['audio', 'All Audio Tracks'], ['subtitle', 'All Subtitle Tracks'], ['first', 'First Track Of Each Type'], ['firstLanguage', 'First Track Of Each Language Per Type']] as [value, label]}<button
          type="button"
          disabled={blocked}
          onclick={() => {
            selectAll(value);
            selectPopover?.hidePopover();
          }}
        >
          {label}
        </button>{/each}
    </div>
    <button
      type="button"
      popovertarget={sortMenuId}
      style={`anchor-name: --anchor-${sortMenuId}`}
      disabled={blocked || !tracks.length}
      bind:this={sortTrigger}
    >
      Sort…
    </button>
    <div
      id={sortMenuId}
      popover="auto"
      class="menu"
      style={`position-anchor: --anchor-${sortMenuId}`}
      bind:this={sortPopover}
      use:placePopover={{
        trigger: () => sortTrigger,
        placement: 'above',
        align: 'end',
        constrainToMain: true,
      }}
    >
      {#each [['language:asc', 'Language (A-Z)'], ['language:desc', 'Language (Z-A)'], ['title:asc', 'Title (A-Z)'], ['title:desc', 'Title (Z-A)'], ['codec:asc', 'Codec (A-Z)'], ['codec:desc', 'Codec (Z-A)']] as [value, label]}<button
          type="button"
          disabled={blocked}
          onclick={() => {
            sortBy(value);
            sortPopover?.hidePopover();
          }}
        >
          {label}
        </button>{/each}
    </div>
    {#if selectedRow && selectedStream?.kind === 'attachment'}<button
        type="button"
        disabled={blocked || extracting}
        onclick={() => extract(selectedRow)}
      >
        Extract
      </button>{/if}
    {#if selectedRow}<button
        type="button"
        disabled={blocked || selectedIndex <= 0}
        aria-label="Move track up"
        onclick={() => move(-1)}
      >
        ▲
      </button><button
        type="button"
        disabled={blocked || selectedIndex < 0 || selectedIndex >= tracks.length - 1}
        aria-label="Move track down"
        onclick={() => move(1)}
      >
        ▼
      </button>{/if}
  </div>
  {#if extractError}<p role="alert">{extractError}</p>{/if}
  {#if selectedStream && selectedRow}<pre>{details(selectedStream, selectedRow)}</pre>{/if}
  <div class="defaults">
    <div class="default-field">
      <label for={defaultAudioId}>Default Audio</label><select
        id={defaultAudioId}
        disabled={blocked || !audio.length}
        value={audio.length ? key(audio.find((row) => row.defaultFlag === true) ?? audio[0]) : ''}
        onchange={(event) => setDefault('audio', event.currentTarget.value)}
      >
        {#if !audio.length}<option value="">None</option>{/if}{#each audio as row}<option
            value={key(row)}
          >
            {defaultDisplay(row, false)}
          </option>{/each}
      </select>
    </div>
    <div class="default-field">
      <label for={defaultSubtitlesId}>Default Subtitles</label><select
        id={defaultSubtitlesId}
        disabled={blocked || !subtitles.length}
        value={subtitles.find((row) => row.defaultFlag === true)
          ? key(subtitles.find((row) => row.defaultFlag === true)!)
          : ''}
        onchange={(event) => setDefault('subtitle', event.currentTarget.value)}
      >
        <option value="">None</option>{#each subtitles as row}<option value={key(row)}>
            {defaultDisplay(row, true)}
          </option>{/each}
      </select>
    </div>
  </div>
</section>

<style>
  /* The track rows take the space left by the other controls and scroll
     inside it. A fixed minimum height pushed the list's last rows below the
     visible workspace, where the wheel could not reach them. */
  .track-list {
    display: flex;
    flex-direction: column;
    gap: 0.4875rem;
    flex: 1;
    min-width: 0;
    min-height: 0;
  }
  .track-list > :not(.track-body) {
    flex: none;
  }
  .format-info {
    margin: 0;
    color: var(--muted-foreground);
    font-size: 0.7475rem;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .track-body {
    flex: 1 1 0;
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(200px, 384px);
    grid-template-rows: minmax(0, 1fr);
    gap: 10px;
    min-height: 5.6875rem;
  }
  .rows {
    min-height: 0;
    border: 1px solid var(--border);
    background: var(--background);
    overflow: auto;
    scrollbar-gutter: stable;
  }
  .track-row {
    display: flex;
    gap: 0.4469rem;
    align-items: center;
    padding-left: 0.5281rem;
    border-left: 4px solid transparent;
    border-bottom: 1px solid var(--rule);
  }
  .track-row:hover {
    background: var(--secondary);
  }
  .track-row.selected {
    border-left-color: var(--primary);
    background: var(--accent);
    color: var(--foreground);
  }
  .track-check {
    display: inline-flex;
    align-items: center;
  }
  .track-name {
    flex: 1;
    min-width: 0;
    display: flex;
  }
  .track-option {
    flex: 1;
    min-width: 0;
    text-align: left;
    padding: 0.3656rem 0.5281rem 0.3656rem 0.0813rem;
    border: 0;
    background: transparent;
    color: inherit;
    cursor: pointer;
  }
  .track-option:hover:not(:disabled) {
    background: transparent;
  }
  .empty,
  p {
    padding: 0.4875rem;
    color: var(--muted-foreground);
  }
  .empty {
    display: grid;
    place-items: center;
    height: 100%;
    text-align: center;
  }
  p[role='alert'] {
    color: var(--destructive);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 0.325rem;
  }
  .actions > button {
    padding: 0.3088rem 0.6094rem;
    border: 0;
    background: var(--secondary);
    color: var(--secondary-foreground);
    cursor: pointer;
  }
  .actions > button:hover:not(:disabled) {
    background: var(--accent);
    color: var(--accent-foreground);
  }
  .menu {
    margin: 0;
    box-sizing: border-box;
    overflow-y: auto;
    width: 250px;
    padding: 0.2438rem;
    background: var(--popover);
    color: var(--popover-foreground);
    border: 1px solid var(--border);
    box-shadow: 3px 3px 0 #454b3c38;
  }
  @supports not (position-area: block-end) {
    .menu {
      position: fixed;
    }
  }
  @supports (position-area: block-end) {
    .menu {
      inset: auto;
      margin: 0 0 4px 0;
      position-area: block-start span-inline-start;
      position-try-fallbacks:
        flip-block,
        flip-inline,
        flip-block flip-inline;
    }
  }
  .menu:not(:popover-open) {
    display: none;
  }
  .menu:popover-open {
    display: grid;
  }
  .menu button {
    padding: 0.3088rem 0.6094rem;
    border: 0;
    text-align: left;
    background: transparent;
    color: var(--popover-foreground);
    cursor: pointer;
  }
  .menu button:hover:not(:disabled) {
    background: var(--accent);
    color: var(--accent-foreground);
  }
  pre {
    margin: 0;
    padding: 0.4063rem;
    max-height: 110px;
    overflow: auto;
    border: 1px solid var(--rule);
    background: var(--background);
  }
  .defaults {
    display: flex;
    flex-wrap: wrap;
    gap: 1.2188rem 1.625rem;
  }
  .default-field {
    display: flex;
    align-items: center;
    gap: 0.5688rem;
  }
  select {
    min-width: 210px;
    padding: 0.325rem;
    background: var(--background);
    color: var(--foreground);
    border: 1px solid var(--border);
  }
</style>
