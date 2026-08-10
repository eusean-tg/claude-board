import { describe, expect, it } from 'vitest';
import { isModuleLoadError } from '../lazyWithRetry';

describe('isModuleLoadError', () => {
  it.each([
    'Importing a module script failed',
    'Failed to fetch dynamically imported module: /assets/page.js',
    'ChunkLoadError: Loading chunk 8 failed',
  ])('recognizes recoverable chunk failures: %s', (message) => {
    expect(isModuleLoadError(new Error(message))).toBe(true);
  });

  it('leaves ordinary rendering failures alone', () => {
    expect(isModuleLoadError(new Error('Cannot read properties of undefined'))).toBe(false);
  });
});
