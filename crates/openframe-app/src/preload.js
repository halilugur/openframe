(() => {
  if (window.openframe) return;

  const HELD_MAX = 1000;
  let held = [];
  const listeners = new Set();
  const filePaths = new WeakMap();

  const hand = (payload) => {
    for (const listener of [...listeners]) {
      try {
        listener(payload);
      } catch (err) {
        setTimeout(() => {
          throw err;
        });
      }
    }
  };

  // Called directly from Rust via WebviewWindow::eval for guaranteed delivery without plugin shim drift
  window.__openframeDispatch = (payload) => {
    if (!held) return hand(payload);
    held.push(payload);
    if (held.length > HELD_MAX) held.shift();
  };

  // Track dropped file paths from Tauri drag-drop if available
  try {
    const internals = window.__TAURI_INTERNALS__;
    if (internals && typeof internals.invoke === "function" && typeof internals.transformCallback === "function") {
      const handler = internals.transformCallback((ev) => {
        const paths = ev && ev.payload && ev.payload.paths;
        if (Array.isArray(paths) && paths.length) {
          window.__openframeLastDropPaths = paths;
        }
      }, false);
      internals.invoke("plugin:event|listen", {
        event: "tauri://drag-drop",
        target: { kind: "Any" },
        handler,
      }).catch(() => {});
    }
  } catch (_) {}

  window.openframe = {
    locale: () => navigator.languages,
    pathForFile: (file) => {
      if (!file) return "";
      if (typeof file === "string") return file;
      if (file.path) return file.path;
      if (filePaths.has(file)) return filePaths.get(file);
      const dropped = window.__openframeLastDropPaths;
      if (Array.isArray(dropped)) {
        const found = dropped.find((p) => p.endsWith("/" + file.name) || p.endsWith("\\" + file.name));
        if (found) return found;
      }
      return "";
    },
    invoke: (channel, ...args) => {
      const internals = window.__TAURI_INTERNALS__;
      if (!internals || typeof internals.invoke !== "function") {
        return Promise.reject(new Error("Tauri internals unavailable"));
      }
      return internals.invoke("openframe_invoke", { channel, args });
    },
    onEvent: (listener) => {
      listeners.add(listener);
      if (held && listeners.size === 1) {
        setTimeout(() => {
          const before = held;
          held = null;
          for (const payload of before ?? []) hand(payload);
        });
      }
      return () => void listeners.delete(listener);
    },
  };
})();
