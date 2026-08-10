import { lazy } from 'react';

const MODULE_LOAD_PATTERNS = [
  'importing a module script failed',
  'failed to fetch dynamically imported module',
  'chunkloaderror',
  'loading chunk',
];

export function isModuleLoadError(error) {
  const message = String(error?.message || error || '').toLowerCase();
  return MODULE_LOAD_PATTERNS.some((pattern) => message.includes(pattern));
}

export function lazyWithRetry(importer, key) {
  return lazy(async () => {
    const storageKey = `lazy-reload:${key}`;
    try {
      const module = await importer();
      sessionStorage.removeItem(storageKey);
      return module;
    } catch (error) {
      if (isModuleLoadError(error) && sessionStorage.getItem(storageKey) !== '1') {
        sessionStorage.setItem(storageKey, '1');
        window.location.reload();
        return new Promise(() => {});
      }
      throw error;
    }
  });
}
