import React, { useEffect, useRef } from '../shared/runtime';
import { SearchInput } from '../shared/search-input';
import type { components } from '../generated/api';
import type { Place } from './browse-navigation';
import { runningLabel, type RunningWork } from './running-work';

// The app sidebar: the collection picker, the five places, the running-work
// line and the account. Owned by the navigation shell. It knows nothing about
// pages; the router passes what to show and what each control does.

type Collection = components['schemas']['PresentedCollection'];

const placeTitles: Record<Place, string> = {
  library: 'Library',
  lists: 'Lists',
  imports: 'Add',
  metadata: 'Review',
  settings: 'Settings',
};

function NavigationIcon({ name }: { name: Place }) {
  const paths: Record<Place, string> = {
    library: 'M4 4h6v16H4z M14 4h6v16h-6z M4 8h6 M14 8h6',
    lists: 'M9 6h11 M9 12h11 M9 18h11 M4 6h.01 M4 12h.01 M4 18h.01',
    imports: 'M12 3v12 m-4-4 4 4 4-4 M4 15v5h16v-5',
    metadata: 'M4 4h16v16H4z M7 8h10 M7 12h6 M7 16h8',
    settings:
      'M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8 M12 2v3 M12 19v3 M4.9 4.9l2.1 2.1 M17 17l2.1 2.1 M2 12h3 M19 12h3 M4.9 19.1 7 17 M17 7l2.1-2.1',
  };
  return (
    <svg className="navigation-icon" aria-hidden="true" viewBox="0 0 24 24">
      <path d={paths[name]} />
    </svg>
  );
}

export type CollectionChoices = {
  collections: Collection[];
  selected?: Collection;
  selectedId: string;
  search: string;
  onSearch: (value: string) => void;
  loading: boolean;
  ready: boolean;
  error: string;
  more: boolean;
  onRetry: () => void;
  onMore: () => void;
};

function appVersion(): string {
  if (typeof document === 'undefined') return '';
  return (
    document.querySelector('meta[name="collector-version"]')?.getAttribute('content')?.trim() || ''
  );
}

export default function Sidebar({
  place,
  curate,
  reviewCount,
  running,
  accountName,
  menuOpen,
  choices,
  onMenu,
  onPlace,
  onCollection,
  onRunning,
  onSignOut,
}: {
  place: Place;
  curate: boolean;
  reviewCount: number;
  running?: RunningWork;
  accountName: string;
  menuOpen: boolean;
  choices: CollectionChoices;
  onMenu: (open: boolean) => void;
  onPlace: (place: Place) => void;
  onCollection: (id: string) => void;
  onRunning: () => void;
  onSignOut: () => void;
}) {
  const picker = useRef<HTMLDetailsElement>(null);
  const toggle = useRef<HTMLButtonElement>(null);
  const version = appVersion();
  const { collections, selected, selectedId } = choices;
  // Escape closes the collection picker, then the phone menu. Clicking
  // outside the picker closes it.
  useEffect(() => {
    function onEscape(event: KeyboardEvent) {
      if (event.key !== 'Escape' || document.querySelector('[role="dialog"], :popover-open'))
        return;
      if (picker.current?.open) {
        picker.current.open = false;
        picker.current.querySelector('summary')?.focus();
        event.stopPropagation();
        return;
      }
      if (menuOpen) {
        onMenu(false);
        toggle.current?.focus();
        event.stopPropagation();
      }
    }
    function outside(event: PointerEvent) {
      const current = picker.current;
      if (current?.open && event.target instanceof Node && !current.contains(event.target))
        current.open = false;
    }
    document.addEventListener('keydown', onEscape);
    document.addEventListener('pointerdown', outside);
    return () => {
      document.removeEventListener('keydown', onEscape);
      document.removeEventListener('pointerdown', outside);
    };
  }, [menuOpen]);
  // Leaving the phone menu returns focus to its toggle rather than the page body.
  function leaveMenu() {
    if (menuOpen) toggle.current?.focus();
    onMenu(false);
  }
  function choose(id: string) {
    if (picker.current) picker.current.open = false;
    picker.current?.querySelector('summary')?.focus();
    onMenu(false);
    onCollection(id);
  }
  function go(target: Place) {
    leaveMenu();
    onPlace(target);
  }
  function destination(target: Place) {
    return (
      <button
        type="button"
        aria-label={placeTitles[target]}
        aria-current={place === target ? 'page' : undefined}
        className={`nav-destination ${place === target ? 'active' : ''}`}
        onClick={() => go(target)}
      >
        <NavigationIcon name={target} />
        <span>
          <strong>{placeTitles[target]}</strong>
        </span>
        {target === 'metadata' && reviewCount > 0 && (
          <span className="nav-badge" aria-label={`${reviewCount} need you`}>
            {reviewCount}
          </span>
        )}
      </button>
    );
  }
  return (
    <aside className={`sidebar ${menuOpen ? 'menu-open' : ''}`} aria-label="App sidebar">
      <header className="sidebar-header">
        <a className="brand" href="/">
          <NavigationIcon name="library" />
          <span>Junk Collector</span>
        </a>
        <button
          className="menu-toggle"
          ref={toggle}
          type="button"
          aria-expanded={menuOpen}
          aria-controls="app-navigation"
          onClick={() => onMenu(!menuOpen)}
        >
          {menuOpen ? 'Close menu' : 'Menu'}
        </button>
      </header>
      <details className="collection-scope" ref={picker}>
        <summary>
          <span>Collection</span>
          <strong>
            {selected?.name || (selectedId ? 'Selected collection' : 'All collections')}
          </strong>
          <svg aria-hidden="true" viewBox="0 0 24 24">
            <path d="m7 10 5 5 5-5" />
          </svg>
        </summary>
        <div className="collection-options">
          <nav aria-label="Collections">
            <SearchInput
              className="collection-search"
              label="Find a collection"
              maxLength={256}
              value={choices.search}
              onChange={(event) => choices.onSearch(event.target.value)}
              onClear={() => choices.onSearch('')}
            />
            <button aria-pressed={!selectedId} onClick={() => choose('')}>
              All collections
            </button>
            {selected && !collections.some((value) => value.id === selected.id) && (
              <button aria-pressed="true" onClick={() => choose(selected.id)}>
                {selected.name}
              </button>
            )}
            {collections.map((c) => (
              <button key={c.id} aria-pressed={selectedId === c.id} onClick={() => choose(c.id)}>
                {c.name}
              </button>
            ))}
            {choices.loading && <span role="status">Loading collections…</span>}
            {choices.error && (
              <span role="alert">
                {choices.error} <button onClick={choices.onRetry}>Retry collections</button>
              </span>
            )}
            {choices.ready && !collections.length && choices.search && (
              <p className="muted">No matching collections.</p>
            )}
            {choices.more && (
              <button disabled={choices.loading} onClick={choices.onMore}>
                More collections
              </button>
            )}
          </nav>
        </div>
      </details>
      <div className="sidebar-content" id="app-navigation">
        {/* Five places. Everything else is part of one of them or of an entry's page. */}
        <nav className="task-navigation" aria-label="Places">
          <section className="nav-group">
            {destination('library')}
            {destination('lists')}
          </section>
          {curate && (
            <section className="nav-group">
              {destination('imports')}
              {destination('metadata')}
            </section>
          )}
          <section className="nav-group">{destination('settings')}</section>
        </nav>
        <nav className="account-navigation" aria-label="Your account">
          {running && (
            <button
              type="button"
              className="running-work"
              onClick={() => {
                leaveMenu();
                onRunning();
              }}
            >
              <span className="running-dot" aria-hidden="true" />
              {runningLabel(running)}
            </button>
          )}
          {accountName && <p className="sidebar-account-name">{accountName}</p>}
          <button className="sign-out" onClick={onSignOut}>
            Sign out
          </button>
        </nav>
        {version && <p className="sidebar-version">{`v${version}`}</p>}
      </div>
    </aside>
  );
}
