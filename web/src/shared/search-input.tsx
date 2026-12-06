import React, { useRef } from '@collector/runtime';

export type SearchInputProps = Omit<
  React.InputHTMLAttributes<HTMLInputElement>,
  'type' | 'value' | 'onChange'
> & {
  value: string;
  onChange: React.ChangeEventHandler<HTMLInputElement>;
  onClear: () => void;
  clearLabel?: string;
};

/**
 * Search field with a consistent clear (×) button whenever it has text.
 * Hides native browser cancel buttons via `.search-field` CSS so browsers
 * never render duplicate clear controls.
 */
export function SearchInput({
  value,
  onChange,
  onClear,
  clearLabel = 'Clear search',
  disabled,
  ...rest
}: SearchInputProps) {
  const inputRef = useRef<HTMLInputElement>(null);
  return (
    <span className="search-field">
      <input
        {...rest}
        ref={inputRef}
        type="search"
        value={value}
        disabled={disabled}
        onChange={onChange}
      />
      {value.length > 0 && !disabled && (
        <button
          type="button"
          className="search-clear"
          aria-label={clearLabel}
          title={clearLabel}
          onClick={() => {
            onClear();
            inputRef.current?.focus();
          }}
        >
          ×
        </button>
      )}
    </span>
  );
}
