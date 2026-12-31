// Apply the saved theme before the renderer loads and avoid a solid float-bar backdrop.
(() => {
  const root = document.documentElement;
  // Native windows use the same index URL. The label is injected before
  // document scripts, while the renderer tests may also use a query flag.
  const label = globalThis.__TAURI_INTERNALS__?.metadata?.currentWindow?.label;
  if (label === "float_bar" || location.search.includes("float_bar") || location.hash.includes("float_bar")) {
    root.classList.add("float-window");
    return;
  }
  try {
    const theme = localStorage.getItem("cc-switch-lite-theme") || "system";
    const dark = theme === "dark" ||
      (theme === "system" && matchMedia("(prefers-color-scheme: dark)").matches);
    root.classList.toggle("dark", dark);
    root.classList.toggle("light", !dark);
  } catch {
    // Storage can be disabled. The stylesheet supplies a default background.
  }
})();
