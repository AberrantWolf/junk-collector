// Reaches the shared registry by a roundabout relative path; the build must refuse it.
import {knownCollectionTypes} from '../../../src/generated/../shared/collection-types';
export const count=knownCollectionTypes().length;
