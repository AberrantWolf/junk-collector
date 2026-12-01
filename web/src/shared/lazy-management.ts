import React, { useEffect, useState } from 'react';
import { requestErrorMessage } from './runtime';

// Curator and administrator screens ship as separate files that the server
// serves only where curation or administration is allowed, so app.js (served
// to every viewer) stays small. This is the single shared lazy loader (owned
// by app.js and re-exported through @collector/runtime), so every bundle shares
// one module cache and retry counter.
export type ManagementModule =
  | 'curation'
  | 'administration'
  | 'security'
  | 'collection-access'
  | 'purchase-inbox'
  | 'library-activity'
  | 'library-preparation'
  | 'library-imports'
  | 'library-metadata';

const loaded = new Map<string, Promise<Record<string, unknown>>>();
const resolved = new Map<string, Record<string, unknown>>();
const failures = new Map<string, number>();

// One load per file, shared by every caller. A failed load is forgotten so the
// next try uses a fresh URL: browsers keep a failed module import rejected for
// its original URL.
function load(name: ManagementModule) {
  let request = loaded.get(name);
  if (request) return request;
  const failed = failures.get(name) ?? 0;
  request = import(/* @vite-ignore */ `/${name}.js${failed ? `?retry=${failed}` : ''}`).then(
    (module) => {
      resolved.set(name, module);
      return module;
    },
  );
  loaded.set(name, request);
  request.catch(() => {
    loaded.delete(name);
    failures.set(name, failed + 1);
  });
  return request;
}

export default function LazyManagement({
  name,
  part = 'default',
  props,
  loadingLabel = 'Loading…',
}: {
  name: ManagementModule;
  part?: string;
  props: Record<string, unknown>;
  loadingLabel?: string;
}) {
  const target = `${name}:${part}`;
  const cached = resolved.get(name)?.[part] as
    | React.ComponentType<Record<string, unknown>>
    | undefined;
  const [state, setState] = useState<{
    target: string;
    component?: React.ComponentType<Record<string, unknown>>;
    error?: string;
  }>(() => ({ target, component: cached }));
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    if (cached) return;
    let current = true;
    setState({ target });
    load(name)
      .then((module) => {
        if (current) {
          setState({
            target,
            component: module[part] as React.ComponentType<Record<string, unknown>>,
          });
        }
      })
      .catch((e) => {
        if (current) setState({ target, error: requestErrorMessage(e) });
      });
    return () => {
      current = false;
    };
  }, [name, part, target, cached, attempt]);

  const Component = cached ?? (state.target === target ? state.component : undefined);
  const error = !cached && state.target === target ? (state.error ?? '') : '';

  if (error) {
    return React.createElement(
      'p',
      { role: 'alert', className: 'notice error' },
      error,
      ' ',
      React.createElement(
        'button',
        { type: 'button', onClick: () => setAttempt((value) => value + 1) },
        'Retry',
      ),
    );
  }
  return Component
    ? React.createElement(Component, props)
    : React.createElement('p', { role: 'status' }, loadingLabel);
}
