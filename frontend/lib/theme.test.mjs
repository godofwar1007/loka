import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import vm from "node:vm";
import ts from "typescript";

function loadTheme(context = {}) {
  const source = readFileSync(new URL("./theme.ts", import.meta.url), "utf8");
  const code = ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
  }).outputText;
  const module = { exports: {} };
  vm.runInNewContext(code, { module, exports: module.exports, ...context });
  return module.exports;
}

function boot(stored = {}, dark = true, pathname = "/app") {
  const listeners = {};
  const data = new Map(Object.entries(stored));
  const root = { dataset: {}, style: {}, classList: { toggle() {} } };
  const window = {
    addEventListener(name, listener) { listeners[name] = listener; },
    dispatchEvent() {},
    matchMedia() { return { matches: dark, addEventListener() {} }; },
  };
  const localStorage = {
    getItem(key) { return data.get(key) ?? null; },
    setItem(key, value) { data.set(key, value); },
  };
  const theme = loadTheme();
  vm.runInNewContext(theme.THEME_SCRIPT, { document: { documentElement: root }, Event: class {}, localStorage, location: { pathname }, window });
  return { data, listeners, localStorage, root, theme, window };
}

test("dark palette validation defaults to Classic", () => {
  const { validDarkPalette } = loadTheme();
  assert.equal(validDarkPalette(null), "classic");
  assert.equal(validDarkPalette("unknown"), "classic");
  assert.equal(validDarkPalette("espresso"), "espresso");
  assert.equal(validDarkPalette("pine"), "pine");
  assert.equal(validDarkPalette("classic"), "classic");
  assert.equal(validDarkPalette("ink"), "ink");
});

test("theme boot applies the saved palette before paint and responds to storage changes", () => {
  const state = boot({ "world-theme": "dark", "world-dark-palette": "espresso" });
  assert.equal(state.root.dataset.lokaPalette, "espresso");
  assert.equal(state.root.style.backgroundColor, "#12100f");
  state.data.set("world-dark-palette", "pine");
  state.listeners.storage({ key: "world-dark-palette" });
  assert.equal(state.root.dataset.lokaPalette, "pine");
  assert.equal(state.root.style.backgroundColor, "#0c1312");
  state.data.set("world-dark-palette", "ink");
  state.listeners.storage({ key: "world-dark-palette" });
  assert.equal(state.root.dataset.lokaPalette, "ink");
  assert.equal(state.root.style.backgroundColor, "#0e1118");
  state.data.set("world-dark-palette", "classic");
  state.listeners.storage({ key: "world-dark-palette" });
  assert.equal(state.root.dataset.lokaPalette, "classic");
  assert.equal(state.root.style.backgroundColor, "#262027");
});

test("switching palettes persists and reapplies the theme", () => {
  const state = boot({ "world-theme": "dark" });
  const { setDarkPalette } = loadTheme({ localStorage: state.localStorage, window: state.window });
  setDarkPalette("pine");
  assert.equal(state.data.get("world-dark-palette"), "pine");
  assert.equal(state.root.dataset.lokaPalette, "pine");
  assert.equal(state.root.style.backgroundColor, "#0c1312");
});

test("invalid or unset palettes boot with Classic while light mode stays light", () => {
  const invalid = boot({ "world-theme": "dark", "world-dark-palette": "purple" });
  assert.equal(invalid.root.dataset.lokaPalette, "classic");
  assert.equal(invalid.root.style.backgroundColor, "#262027");
  const light = boot({ "world-theme": "light", "world-dark-palette": "pine" });
  assert.equal(light.root.dataset.lokaPalette, "pine");
  assert.equal(light.root.style.backgroundColor, "#eef6fd");
});

test("storage clear reapplies the default palette", () => {
  const state = boot({ "world-theme": "dark", "world-dark-palette": "pine" });
  state.data.clear();
  state.listeners.storage({ key: null });
  assert.equal(state.root.dataset.lokaPalette, "classic");
  assert.equal(state.root.style.backgroundColor, "#262027");
});
