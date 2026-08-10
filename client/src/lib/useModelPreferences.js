import { useCallback, useEffect, useMemo, useState } from 'react';
import { api } from './api';

export const DEFAULT_QUICK_PRESETS = [
  { id: 'quick', name: 'Quick', model: 'gpt-5.6-luna', effort: 'low', granularity: 'high-level' },
  { id: 'balanced', name: 'Balanced', model: 'gpt-5.6-terra', effort: 'medium', granularity: 'balanced' },
  { id: 'deep', name: 'Deep', model: 'gpt-5.6-sol', effort: 'high', granularity: 'detailed' },
];

const FALLBACK = {
  model_favorites: [],
  model_order: [],
  quick_presets: DEFAULT_QUICK_PRESETS,
};

let cache = null;
let inflight = null;
const subscribers = new Set();

function normalize(settings) {
  return {
    model_favorites: Array.isArray(settings?.model_favorites) ? settings.model_favorites : [],
    model_order: Array.isArray(settings?.model_order) ? settings.model_order : [],
    quick_presets: Array.isArray(settings?.quick_presets) ? settings.quick_presets : DEFAULT_QUICK_PRESETS,
  };
}

function publish(next) {
  cache = normalize(next);
  for (const subscriber of subscribers) subscriber(cache);
}

async function loadOnce() {
  if (cache) return cache;
  if (inflight) return inflight;
  if (typeof api.getAppSettings !== 'function') {
    publish(FALLBACK);
    return cache;
  }
  inflight = api
    .getAppSettings()
    .then((settings) => {
      publish(settings);
      inflight = null;
      return cache;
    })
    .catch((error) => {
      console.error('Failed to load model preferences:', error);
      publish(FALLBACK);
      inflight = null;
      return cache;
    });
  return inflight;
}

export function useModelPreferences(models = []) {
  const [preferences, setPreferences] = useState(() => cache || FALLBACK);

  useEffect(() => {
    let active = true;
    const subscriber = (next) => active && setPreferences(next);
    subscribers.add(subscriber);
    loadOnce().then(subscriber);
    return () => {
      active = false;
      subscribers.delete(subscriber);
    };
  }, []);

  const orderedModels = useMemo(() => {
    const rank = new Map(preferences.model_order.map((id, index) => [id, index]));
    return [...models].sort((a, b) => {
      const aRank = rank.get(a.value);
      const bRank = rank.get(b.value);
      if (aRank == null && bRank == null) return 0;
      if (aRank == null) return 1;
      if (bRank == null) return -1;
      return aRank - bRank;
    });
  }, [models, preferences.model_order]);

  const update = useCallback(
    async (key, value) => {
      const previous = cache || preferences;
      publish({ ...previous, [key]: value });
      if (typeof api.updateAppSettings !== 'function') return;
      try {
        const saved = await api.updateAppSettings({ [key]: value });
        publish(saved);
      } catch (error) {
        publish(previous);
        throw error;
      }
    },
    [preferences],
  );

  const toggleFavorite = useCallback(
    (modelId) => {
      const next = preferences.model_favorites.includes(modelId)
        ? preferences.model_favorites.filter((id) => id !== modelId)
        : [...preferences.model_favorites, modelId];
      return update('model_favorites', next);
    },
    [preferences.model_favorites, update],
  );

  const moveModel = useCallback(
    (modelId, direction) => {
      const order = orderedModels.map((item) => item.value);
      const index = order.indexOf(modelId);
      const target = index + direction;
      if (index < 0 || target < 0 || target >= order.length) return Promise.resolve();
      [order[index], order[target]] = [order[target], order[index]];
      return update('model_order', order);
    },
    [orderedModels, update],
  );

  return {
    favorites: preferences.model_favorites,
    presets: preferences.quick_presets,
    orderedModels,
    toggleFavorite,
    moveModel,
    savePresets: (presets) => update('quick_presets', presets),
  };
}
