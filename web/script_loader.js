// Loaded in the scene's own window so its entire import graph has a fresh module map.
globalThis.importSceneScript = (url) => import(url);
