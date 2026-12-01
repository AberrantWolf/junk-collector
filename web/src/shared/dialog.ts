import { useEffect, useRef } from '@collector/runtime';

// Each editor owns its draft state. Dismissal asks about all drafts in the
// dialog, including nested forms, without treating saved mutations as drafts.
export function useDialogDismiss(onClose: () => void, enabled = true) {
  const ref = useRef<HTMLElement>(null);
  const close = useRef(onClose);
  close.current = onClose;
  function dismiss() {
    const element = ref.current;
    if (!element) return false;
    if (element.querySelector('[data-uploading="true"]')) {
      if (!window.confirm('Pause this upload and close? To resume, select the same files again.'))
        return false;
    } else if (
      element.matches('[data-unsaved="true"]') ||
      element.querySelector('[data-unsaved="true"]')
    ) {
      if (!window.confirm('Discard unsaved changes and close?')) return false;
    }
    close.current();
    return true;
  }
  const latest = useRef(dismiss);
  latest.current = dismiss;
  useEffect(() => {
    if (!enabled) return;
    const previous = document.activeElement as HTMLElement | null;
    const element = ref.current;
    const overflow = document.body.style.overflow;
    document.body.style.overflow = 'hidden';
    element?.querySelector<HTMLButtonElement>('.close')?.focus();
    function keydown(event: KeyboardEvent) {
      if (element !== [...document.querySelectorAll('[role="dialog"]')].at(-1)) return;
      if (event.key === 'Escape' && document.querySelector(':popover-open')) return;
      if (
        event.key === 'Escape' &&
        (event.target as HTMLElement)
          ?.closest('.info-help')
          ?.querySelector('[aria-expanded="true"]')
      )
        return;
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopImmediatePropagation();
        latest.current();
      }
      if (event.key === 'Tab' && element) {
        // Collapsed disclosure contents can retain rectangles without being visible.
        const controls = [
          ...element.querySelectorAll<HTMLElement>(
            'button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), a[href], summary, [tabindex="0"]',
          ),
        ].filter(
          (value) => value.tabIndex >= 0 && value.checkVisibility({ visibilityProperty: true }),
        );
        const first = controls[0],
          last = controls.at(-1);
        if (event.shiftKey && document.activeElement === first) {
          event.preventDefault();
          last?.focus();
        } else if (!event.shiftKey && document.activeElement === last) {
          event.preventDefault();
          first?.focus();
        }
      }
    }
    document.addEventListener('keydown', keydown, true);
    return () => {
      document.removeEventListener('keydown', keydown, true);
      document.body.style.overflow = overflow;
      if (previous?.isConnected) previous.focus();
    };
  }, [enabled]);
  return { ref, dismiss };
}
