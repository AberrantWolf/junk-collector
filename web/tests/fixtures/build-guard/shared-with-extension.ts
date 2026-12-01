// Reaches a shared file with its extension written out; the build must refuse it.
import {uploadsRunning} from '../../../src/shared/uploads.ts';
export const running=uploadsRunning();
