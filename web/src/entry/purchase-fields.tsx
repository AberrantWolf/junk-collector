import React, { useRef, useState } from '@collector/runtime';
import type { components } from '../generated/api';
import {
  currencyDigits,
  currencyForLanguage,
  currencyForPrice,
  parsePrice,
  priceText,
  validCurrency,
} from './copies-model';
type Purchase = components['schemas']['DigitalPurchase'];
const empty: Purchase = {
  store: null,
  source_url: null,
  date: null,
  cost: null,
  order_reference: null,
};

// The currency filled in when a price is first typed: the last one this
// person typed in this browser, else a guess from the browser's language. Only a convenience, so
// storage that is blocked or cleared just means guessing again.
const currencyKey = 'collector.purchase-currency';
function preferredCurrency(): string {
  try {
    const saved = localStorage.getItem(currencyKey);
    if (saved && validCurrency(saved)) return saved;
  } catch {
    /* storage unavailable */
  }
  return currencyForLanguage(typeof navigator === 'undefined' ? undefined : navigator.language);
}
export function rememberCurrency(code: string) {
  if (!validCurrency(code)) return;
  try {
    localStorage.setItem(currencyKey, code);
  } catch {
    /* storage unavailable */
  }
}

// Currency and Price inputs, shared by purchase details of imports and of
// physical copies. The price is read as text so 19.99 stays exactly 1999
// cents; the browser refuses a form whose price has too many decimals.
// The currency stays empty until a price is typed (`currencyForPrice`), so
// `onPrice` also gives the currency to keep with the new amount.
export function PriceInputs({
  currency,
  price,
  onCurrency,
  onPrice,
}: {
  currency: string;
  price: string;
  onCurrency: (code: string) => void;
  onPrice: (amount: string, currency: string) => void;
}) {
  // A saved price's currency, or one the person typed, is their choice.
  const chosen = useRef(!!currency && !!price.trim());
  const checked = price.trim() ? parsePrice(price, currency) : undefined;
  const message = checked && !checked.ok ? checked.message : '';
  return (
    <>
      <label>
        Currency
        <input
          pattern="[A-Za-z]{3}"
          required={price.trim() !== ''}
          maxLength={3}
          autoCapitalize="characters"
          value={currency}
          onChange={(e) => {
            chosen.current = true;
            onCurrency(e.target.value.toUpperCase());
          }}
        />
      </label>
      <label>
        Price
        <input
          type="text"
          inputMode={currencyDigits(currency) ? 'decimal' : 'numeric'}
          value={price}
          aria-invalid={!!message || undefined}
          data-unreadable-price={message ? price : undefined}
          ref={(input) => input?.setCustomValidity(message)}
          onChange={(e) =>
            onPrice(
              e.target.value,
              currencyForPrice(e.target.value, currency, chosen.current, preferredCurrency()),
            )
          }
        />
        {message && <small className="field-error">{message}</small>}
      </label>
    </>
  );
}

// Purchase details outside a form (Add's "Add purchase details to all") are
// not stopped by the browser. Before starting, ask when a typed price could
// not be read, so it is never dropped without the person knowing.
export function confirmUnreadablePrices(root: ParentNode = document): boolean {
  const unread = [...root.querySelectorAll<HTMLInputElement>('input[data-unreadable-price]')].map(
    (input) => input.value,
  );
  return (
    !unread.length ||
    window.confirm(
      `The price “${unread[0]}” can't be read, so it won't be saved. Start anyway? Choose Cancel to fix it first.`,
    )
  );
}

export default function PurchaseFields({
  value,
  onChange,
  disabled = false,
}: {
  value?: Purchase | null;
  onChange: (value: Purchase) => void;
  disabled?: boolean;
}) {
  const [currency, setCurrency] = useState(value?.cost?.currency || '');
  const [price, setPrice] = useState(priceText(value?.cost));
  const update = (patch: Partial<Purchase>) => onChange({ ...empty, ...value, ...patch });
  // An unfinished price (such as "12.") leaves the cost unset; the browser
  // stops the form from being sent while the field says what is wrong.
  const changePrice = (amount: string, code = currency) => {
    setPrice(amount);
    const parsed = parsePrice(amount, code);
    if (parsed.ok && parsed.value) rememberCurrency(parsed.value.currency);
    update({ cost: parsed.ok ? parsed.value : null });
  };
  // That typed text is still something leaving would lose, though the value
  // the form holds looks unchanged, so the fields mark themselves unsaved.
  const unreadable = !!price.trim() && !parsePrice(price, currency).ok;
  return (
    <fieldset disabled={disabled} data-unsaved={unreadable || undefined}>
      <legend>Purchase details (private)</legend>
      <div className="form-grid">
        <label>
          Store
          <input
            maxLength={4096}
            value={value?.store || ''}
            onChange={(e) => update({ store: e.target.value || null })}
          />
        </label>
        <label>
          Purchase date
          <input
            type="date"
            value={value?.date || ''}
            onChange={(e) => update({ date: e.target.value || null })}
          />
        </label>
        <label>
          Source URL
          <input
            maxLength={4096}
            value={value?.source_url || ''}
            onChange={(e) => update({ source_url: e.target.value || null })}
          />
        </label>
        <label>
          Order reference
          <input
            maxLength={4096}
            value={value?.order_reference || ''}
            onChange={(e) => update({ order_reference: e.target.value || null })}
          />
        </label>
        <PriceInputs
          currency={currency}
          price={price}
          onCurrency={(code) => {
            setCurrency(code);
            changePrice(price, code);
          }}
          onPrice={(amount, code) => {
            setCurrency(code);
            changePrice(amount, code);
          }}
        />
      </div>
    </fieldset>
  );
}
