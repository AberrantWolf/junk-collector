import React, { useEffect, useRef } from '@collector/runtime';

export default function MoreButton({
  children,
  loading,
  loadingText,
  disabled,
  auto,
  className,
  onClick,
}: {
  children: string;
  loading: boolean;
  loadingText: string;
  disabled?: boolean;
  auto?: boolean;
  className?: string;
  onClick: () => void;
}) {
  const button = useRef<HTMLButtonElement>(null);
  const latest = useRef(onClick);
  latest.current = onClick;
  useEffect(() => {
    const element = button.current;
    if (!auto || !element || loading || disabled || typeof IntersectionObserver === 'undefined')
      return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) latest.current();
      },
      { rootMargin: '400px' },
    );
    observer.observe(element);
    return () => observer.disconnect();
  }, [auto, loading, disabled]);
  return (
    <button
      ref={button}
      type="button"
      className={className}
      disabled={loading || disabled}
      onClick={onClick}
    >
      {loading ? (
        <>
          <span className="page-spinner" aria-hidden="true" />
          {loadingText}
        </>
      ) : (
        children
      )}
    </button>
  );
}
