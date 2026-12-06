import React, { useState, searchPlaceholder } from '../shared/runtime';
import { SearchInput } from '../shared/search-input';
import type { Choice, CollectionTypeParts } from '../shared/runtime';
import type { BrowseLocation } from '../shell/browse-navigation';

// The Library's one row of controls: search, Sort by and Show, and Add.
// The sort and filter choices beyond the common ones come from the selected
// collection's type. Show is about what you own and what plays; what needs
// fixing is on Review, and a row that needs you carries its own mark.
//
// On a phone the row stays one line: Sort by and Show fold behind a
// "Sort & show" button (a disclosure, so keyboards and screen readers
// reach them the same way), which opens them under the row. Wider screens
// show them in the row.
export default function LibraryFilters({
  sort,
  filter,
  search,
  sortChoices,
  filterChoices,
  types,
  canCurate,
  canAdd,
  hideSortAndFilter,
  onAdd,
  onNavigate,
}: {
  sort: string;
  filter: string;
  search: string;
  sortChoices: Choice[];
  filterChoices: Choice[];
  types: CollectionTypeParts[];
  canCurate: boolean;
  canAdd: boolean;
  hideSortAndFilter?: boolean;
  onAdd: () => void;
  onNavigate: (change: Partial<BrowseLocation>, replace?: boolean) => void;
}) {
  const [open, setOpen] = useState(false);
  const sortLabels = [
    { id: 'title', label: 'Title' },
    { id: 'recently_added', label: 'Recently added' },
    ...sortChoices,
  ];
  const filterLabels = [
    { id: 'all', label: 'All entries' },
    { id: 'wishlist', label: 'Wishlist' },
    { id: 'files_attached', label: 'Files attached' },
    ...filterChoices,
    ...(canCurate ? [{ id: 'removed', label: 'Removed entries' }] : []),
  ];
  const label = (choices: Choice[], id: string) =>
    choices.find((choice) => choice.id === id)?.label ?? id;
  // The button says what is chosen, so a narrowed list is never a surprise.
  const narrowed = filter !== 'all';
  return (
    <div className={open ? 'library-toolbar options-open' : 'library-toolbar'}>
      <div className="library-toolbar-row">
        <label className="search">
          <span aria-hidden="true">⌕</span>
          <SearchInput
            value={search}
            maxLength={256}
            onChange={(e) => onNavigate({ search: e.target.value, item: '' }, true)}
            onClear={() => onNavigate({ search: '', item: '' }, true)}
            placeholder={searchPlaceholder(types)}
            aria-label="Search collection"
          />
        </label>
        {!hideSortAndFilter && (
          <button
            type="button"
            className={narrowed ? 'options-toggle narrowed' : 'options-toggle'}
            aria-expanded={open}
            aria-controls="library-browse-options"
            aria-label={`Sort & show: ${label(sortLabels, sort)}, ${label(filterLabels, filter)}`}
            onClick={() => setOpen((value) => !value)}
          >
            <span aria-hidden="true">⇅</span>
            <span className="options-toggle-text">Sort &amp; show</span>
            {narrowed && <span className="options-dot" aria-hidden="true" />}
          </button>
        )}
        {canAdd && (
          <button type="button" className="primary" onClick={onAdd}>
            Add
          </button>
        )}
      </div>
      {!hideSortAndFilter && (
        <div className="browse-options" id="library-browse-options">
          <label>
            Sort by
            <select
              aria-label="Sort by"
              value={sort}
              onChange={(e) =>
                onNavigate({ sort: e.target.value as BrowseLocation['sort'], item: '' })
              }
            >
              {sortLabels.map((choice) => (
                <option key={choice.id} value={choice.id}>
                  {choice.label}
                </option>
              ))}
            </select>
          </label>
          <label>
            Show
            <select
              aria-label="Show"
              value={filter}
              onChange={(e) =>
                onNavigate({ filter: e.target.value as BrowseLocation['filter'], item: '' })
              }
            >
              {filterLabels.map((choice) => (
                <option key={choice.id} value={choice.id}>
                  {choice.label}
                </option>
              ))}
            </select>
          </label>
          {(search || filter !== 'all') && (
            <button
              type="button"
              onClick={() => onNavigate({ search: '', filter: 'all', item: '' })}
            >
              Clear filters
            </button>
          )}
        </div>
      )}
    </div>
  );
}
