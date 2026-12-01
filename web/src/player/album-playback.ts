import type { components } from '../generated/api';

// What the entry header's Play and Add to queue do for an entry, decided
// from what the server says. Kept free of React so model tests can check it.
type Item = components['schemas']['PresentedItem'];
export type HeaderPlayback = { show: boolean; refusal?: string };

// `tracks` is the server's count of tracks that can play (undefined while it
// is still counting). Nothing playable shows no buttons. An album the server
// says cannot play as a whole keeps the buttons but refuses with the
// server's own sentence and a way out.
export function headerPlayback(
  item: Pick<Item, 'deleted' | 'supports_listening' | 'album_playback'>,
  tracks: number | undefined,
): HeaderPlayback {
  if (item.deleted || !item.supports_listening || !tracks) return { show: false };
  if (item.album_playback?.status === 'needs_attention')
    return {
      show: true,
      refusal: `${item.album_playback.reason} Play single tracks from the list below for now.`,
    };
  return { show: true };
}
