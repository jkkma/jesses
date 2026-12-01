const statusTimers = new WeakMap<HTMLSpanElement, ReturnType<typeof setTimeout>>();
let lastAnnouncement = '';

function copyScope(): HTMLElement {
  return (
    document.activeElement?.closest<HTMLDialogElement>('dialog:modal') ??
    document.querySelector<HTMLDialogElement>('dialog:modal') ??
    document.body
  );
}

/**
 * Copy text using the Async Clipboard API with a synchronous execCommand fallback
 * that preserves read-only semantics and restores focus without scrolling.
 */
export async function copyText(text: string): Promise<boolean> {
  if (!text) return false;
  try {
    if (navigator.clipboard) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    /* Try the synchronous selection fallback below. */
  }
  const previousFocus = document.activeElement as HTMLElement | null;
  const field = document.createElement('textarea');
  field.value = text;
  field.setAttribute('readonly', '');
  field.style.cssText =
    'position:fixed;inset:0 auto auto 0;width:1px;height:1px;opacity:0;pointer-events:none';
  copyScope().append(field);
  try {
    field.focus({ preventScroll: true });
    field.select();
    if (
      document.activeElement !== field ||
      field.selectionStart !== 0 ||
      field.selectionEnd !== field.value.length
    )
      return false;
    return document.execCommand('copy');
  } catch {
    return false;
  } finally {
    field.remove();
    previousFocus?.focus({ preventScroll: true });
  }
}

function getStatusRegion(scope: HTMLElement): HTMLSpanElement {
  const region = scope.querySelector<HTMLSpanElement>(':scope > [data-copy-status]');
  if (region) return region;
  const node = document.createElement('span');
  node.className = 'visually-hidden';
  node.setAttribute('role', 'status');
  node.setAttribute('data-copy-status', '');
  scope.append(node);
  return node;
}

/**
 * Announce copy outcome via an external status live region (never inside a
 * button whose children are presentational), avoiding duplicate-text skips.
 */
function announceCopyFeedback(
  region: HTMLSpanElement,
  ok: boolean,
  successMessage = 'Copied',
  failMessage = 'Copy failed',
): void {
  if (!region.isConnected) return;
  clearTimeout(statusTimers.get(region));
  let message = ok ? successMessage : failMessage;
  if (message === lastAnnouncement) message += '\u00A0';
  lastAnnouncement = message;
  region.textContent = '';
  region.classList.toggle('visually-hidden', ok || region.parentElement === document.body);
  requestAnimationFrame(() => {
    region.textContent = message;
  });
  statusTimers.set(
    region,
    setTimeout(() => {
      region.textContent = '';
      region.classList.add('visually-hidden');
    }, 2000),
  );
}

export async function copyTextWithFeedback(
  text: string,
  messages?: { success?: string; fail?: string },
): Promise<boolean> {
  const region = getStatusRegion(copyScope());
  const ok = await copyText(text);
  announceCopyFeedback(region, ok, messages?.success, messages?.fail);
  return ok;
}
