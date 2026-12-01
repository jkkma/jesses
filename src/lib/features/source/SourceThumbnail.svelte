<script module lang="ts">
  import type { MediaFile, FramePreviewResult } from '$lib/ipc/generated';

  // Limit retained PNGs across the two source panes. A fresh probe creates a
  // new MediaFile even when a replaced file has the same path and size.
  const thumbnails: {
    source: MediaFile;
    streamIndex: number;
    position: number;
    frame: FramePreviewResult;
  }[] = [];
  let revision = $state(0);

  export function invalidateSourceThumbnail(path: string) {
    for (let i = thumbnails.length - 1; i >= 0; i--) {
      if (thumbnails[i].source.path === path) thumbnails.splice(i, 1);
    }
    revision++;
  }
</script>

<script lang="ts">
  import { onDestroy, untrack } from 'svelte';
  import { isDesktop, previewFrame } from '$lib/ipc/client';
  let { file }: { file: MediaFile | undefined } = $props();
  let result = $state<FramePreviewResult | null>(null);
  let busy = $state(false);
  let index = $state(0);
  let controller: AbortController | undefined;
  let generation = 0;
  const video = $derived(file?.streams.find((stream) => stream.kind === 'video'));
  async function load() {
    controller?.abort();
    const ticket = ++generation;
    const requestedRevision = revision;
    const source = file;
    if (!source || !video || !isDesktop()) {
      busy = false;
      result = null;
      return;
    }
    const streamIndex = video.index;
    const duration = video.durationSeconds ?? source.durationSeconds ?? 0;
    const positionSeconds = Math.max(0, (duration * (index + 1)) / 5);
    const cached = thumbnails.find(
      (entry) =>
        entry.source === source &&
        entry.streamIndex === streamIndex &&
        entry.position === positionSeconds,
    );
    if (cached) {
      result = cached.frame;
      busy = false;
      return;
    }
    const current = new AbortController();
    controller = current;
    busy = true;
    try {
      const next = await previewFrame(
        {
          inputPath: source.path,
          videoStreamIndex: streamIndex,
          positionSeconds,
          displayOrientation: true,
        },
        current.signal,
      );
      if (generation === ticket && requestedRevision === revision && !current.signal.aborted) {
        result = next;
        thumbnails.push({ source, streamIndex, position: positionSeconds, frame: next });
        if (thumbnails.length > 8) thumbnails.shift();
      }
    } catch {
      if (generation === ticket) result = null;
    } finally {
      if (generation === ticket) busy = false;
    }
  }
  $effect(() => {
    // Reinitialize on a new probe, including re-imports of the same path.
    void file;
    void video?.index;
    void revision;
    untrack(() => {
      index = 0;
      result = null;
      void load();
    });
  });
  onDestroy(() => {
    generation++;
    controller?.abort();
  });
</script>

<div class="source-thumbnail">
  <button
    type="button"
    class="image"
    aria-label="Show next thumbnail"
    disabled={!video || busy}
    onclick={() => {
      index = (index + 1) % 4;
      void load();
    }}
  >
    {#if result}<img src={result.imageDataUrl} alt={`Thumbnail of ${file?.name}`} />{:else}<span>
        {busy ? 'Loading thumbnail…' : 'No thumbnail'}
      </span>{/if}
  </button>
  {#if result}<small>
      Showing thumbnail {index + 1}/4 ({result.positionSeconds.toFixed(1)}s). Click for next
      thumbnail.
    </small>{/if}
</div>

<style>
  /* On short windows the cell can be lower than a 16:9 box. The picture then
     shrinks inside its cell (letterboxed) instead of spilling over the
     buttons below it. */
  .source-thumbnail {
    width: min(100%, 384px);
    max-height: 100%;
    min-height: 0;
    overflow: clip;
    display: grid;
    grid-template-rows: minmax(0, max-content) auto;
    gap: 0.2438rem;
    align-self: start;
    align-content: start;
  }
  .image {
    width: 100%;
    min-height: 0;
    max-height: 100%;
    aspect-ratio: 16 / 9;
    padding: 0;
    overflow: clip;
    border: 1px solid var(--rule);
    border-radius: var(--radius);
    background: var(--background);
    color: var(--muted-foreground);
  }
  img {
    width: 100%;
    height: 100%;
    object-fit: contain;
  }
  small {
    color: var(--muted-foreground);
  }
</style>
