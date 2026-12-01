import React from '@collector/runtime';
import InventoryEditor from './inventory-editor';
import PurchaseDetails from './purchase-details';
import { boughtAsFiles } from './copies-model';
import type { CuratorSections } from './curation-part';

// Curator parts for the Copies tab, loaded from curation.js. Owned by chunk
// E3. The tab answers "what do I own and how did I get it?": physical
// copies first, then the purchase details of imports that are downloads.
// A rip of a disc or cartridge is not listed: its price is its copy's.
export const copiesSections: CuratorSections = {
  copies: ({ item, busy, setBusy, saved, fail, onSessionExpired }) => {
    const downloads = item.captures.filter((capture) => boughtAsFiles(item, capture));
    return (
      <>
        <InventoryEditor
          item={item}
          busy={busy}
          setBusy={setBusy}
          onSaved={(next, text) => saved(next, text || undefined)}
          onError={fail}
        />
        {downloads.length > 0 && (
          <section className="import-purchases" aria-labelledby="import-purchases-title">
            <h3 id="import-purchases-title">Bought as files</h3>
            <p className="muted">
              Where and when you bought downloaded files, such as an album from an online store.
            </p>
            <ul>
              {downloads.map((capture) => (
                <PurchaseDetails
                  key={capture.id}
                  item={item}
                  capture={capture}
                  onSaved={saved}
                  onSessionExpired={onSessionExpired}
                />
              ))}
            </ul>
          </section>
        )}
      </>
    );
  },
};
