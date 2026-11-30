// The allowed way: shared state through '@collector/runtime'.
import React,{knownCollectionTypes} from '@collector/runtime';
export const element=React.createElement('p',null,knownCollectionTypes().length);
