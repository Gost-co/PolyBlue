const { contextBridge } = require('electron');

// Minimal, frozen surface for the renderer. Expose only the version strings
// the UI might display — never the whole `process` object.
contextBridge.exposeInMainWorld('polyblueDesktop', {
  isDesktop: true,
  platform: process.platform,
  versions: Object.freeze({
    electron: process.versions.electron || null,
    chrome: process.versions.chrome || null,
    node: process.versions.node || null
  })
});
