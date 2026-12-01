import { useEffect } from '@collector/runtime';

// Where to put the page back to. `restoring` is true when Back, Forward or a
// reload is putting a page back as it was; it is false when a new place was
// asked for (a link or a button), so a page may then bring a named row into
// view instead.
export type ScrollTarget = { scroll: number; focus?: string; restoring?: boolean };
export type BrowseRestore = { current: ScrollTarget | null };

export function useBrowseScrollRestore(
  restore: BrowseRestore,
  ready: boolean,
  revision: number,
  focusRow: boolean,
) {
  useEffect(() => {
    const target = restore.current;
    if (!ready || !target) return;
    const frame = requestAnimationFrame(() => {
      if (restore.current !== target) return;
      if (focusRow && target.focus) {
        document
          .querySelector<HTMLElement>(`[data-item-id="${CSS.escape(target.focus)}"]`)
          ?.focus({ preventScroll: true });
      }
      window.scrollTo(0, target.scroll);
      restore.current = null;
    });
    return () => cancelAnimationFrame(frame);
  }, [restore, ready, revision, focusRow]);
}
