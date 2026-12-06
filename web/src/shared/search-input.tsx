import React, { useId, useRef } from '@collector/runtime';

export type SearchInputProps = Omit<
  React.InputHTMLAttributes<HTMLInputElement>,
  'type' | 'value' | 'onChange'
> & {
  label?: React.ReactNode;
  className?: string;
  value: string;
  onChange: React.ChangeEventHandler<HTMLInputElement>;
  onClear: () => void;
  clearLabel?: string;
};

/**
 * Search field with a consistent clear (×) button whenever it has text.
 * Keeps `<label htmlFor>` outside the clear button so the button never
 * pollutes the label's accessible name or nests interactive elements in `<label>`.
 */
export function SearchInput({
  id,
  label,
  className,
  value,
  onChange,
  onClear,
  clearLabel = 'Clear search',
  disabled,
  ...rest
}: SearchInputProps) {
  const generatedId = useId();
  const inputId = id ?? generatedId;
  const inputRef = useRef<HTMLInputElement>(null);
  const field = (
    <span className="search-field">
      <input
        {...rest}
        id={inputId}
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
          <span aria-hidden="true">×</span>
        </button>
      )}
    </span>
  );
  if (!label) {
    return field;
  }
  return (
    <div className={className ? `search-control ${className}` : 'search-control'}>
      <label htmlFor={inputId}>{label}</label>
      {field}
    </div>
  );
}
