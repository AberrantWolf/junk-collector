import React from '@collector/runtime';
import type { components } from '../generated/api';
import {
  opusBitrates,
  preparationPreset,
  type ImportPreparationChoice,
  type PreparationPreset,
} from './preparation-presets';
type S = components['schemas'];
export * from './preparation-presets';

export function PreparationFormat({
  value,
  onChange,
  disabled,
}: {
  value: PreparationPreset;
  onChange: (v: PreparationPreset) => void;
  disabled?: boolean;
}) {
  return (
    <>
      <label>
        Extra format
        <select
          aria-label="Extra format"
          disabled={disabled}
          value={value === 'flac' ? 'flac' : 'opus'}
          onChange={(e) => onChange(e.target.value === 'flac' ? 'flac' : '128')}
        >
          <option value="flac">FLAC</option>
          <option value="opus">Opus</option>
        </select>
      </label>
      {value !== 'flac' && (
        <label>
          Opus bitrate
          <select
            aria-label="Opus bitrate"
            disabled={disabled}
            value={value}
            onChange={(e) => onChange(preparationPreset(e.target.value))}
          >
            {opusBitrates.map((rate) => (
              <option key={rate} value={rate}>
                {rate} kbps VBR
              </option>
            ))}
          </select>
        </label>
      )}
    </>
  );
}
