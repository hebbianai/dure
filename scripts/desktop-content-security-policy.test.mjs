import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

// Teammates' and agents' text reaches the desktop WebView (#1286, #1393). The
// policy Tauri sends with every bundled page is a security boundary: any
// source added here widens it, so a change must come with a reason in review.
// Removing a source (tightening) needs no edit here.
const REVIEWED_SOURCES = {
  "default-src": ["'self'"],
  "script-src": ["'self'"],
  // Theme tokens, the code editor and dialog scroll locks write <style>
  // elements at runtime, and the static HTML and mockup previews inherit this
  // policy with their own inline styles.
  "style-src": ["'self'", "'unsafe-inline'"],
  "img-src": ["'self'", "data:"],
  "font-src": ["'self'"],
  "connect-src": [
    "'self'",
    // Tauri IPC (macOS and Linux, then Windows).
    "ipc:",
    "http://ipc.localhost",
    // The feedback intake and the provider CLI version check.
    "https://dure-feedback.fly.dev",
    "https://registry.npmjs.org",
  ],
  // The presentation window streams video and PDF through dure-media.
  "media-src": ["data:", "dure-media:", "http://dure-media.localhost"],
  // A PDF shows in a frame from a blob URL or the stream (#2654). A blob:
  // frame inherits this policy, and the viewer in it is an embedded plugin,
  // so object-src keeps the same sources for engines that check it there.
  "object-src": ["blob:", "dure-media:", "http://dure-media.localhost"],
  "frame-src": ["blob:", "dure-media:", "http://dure-media.localhost"],
  "worker-src": ["'none'"],
  "form-action": ["'none'"],
};
const UNSAFE_SCRIPT_SOURCES = ["'unsafe-eval'", "'wasm-unsafe-eval'", "'unsafe-hashes'", "'unsafe-inline'"];

const tauriConfig = (name) =>
  JSON.parse(readFileSync(new URL(`../src-tauri/${name}`, import.meta.url), "utf8"));

const security = tauriConfig("tauri.conf.json").app.security;

function sources(value) {
  return typeof value === "string" ? value.split(/\s+/).filter(Boolean) : value;
}

describe("desktop Content Security Policy", () => {
  it("is a directive map Tauri sends unchanged", () => {
    expect(security.csp).toEqual(expect.any(Object));
    expect(Array.isArray(security.csp)).toBe(false);
    // Tauri would otherwise add nonces to style-src, which turns off
    // 'unsafe-inline' there, and hashes of every bundled script.
    expect(security.dangerousDisableAssetCspModification).toBe(true);
    expect(security.devCsp).toBeUndefined();
  });

  it("sets every reviewed directive, so none falls back to default-src", () => {
    expect(Object.keys(security.csp).sort()).toEqual(Object.keys(REVIEWED_SOURCES).sort());
  });

  it("allows no source beyond the reviewed ones", () => {
    for (const [directive, value] of Object.entries(security.csp)) {
      for (const source of sources(value)) {
        expect(REVIEWED_SOURCES[directive], `${directive} ${source}`).toContain(source);
      }
    }
  });

  it("runs only the app's own scripts", () => {
    expect(sources(security.csp["script-src"])).toEqual(["'self'"]);
    for (const [directive, value] of Object.entries(security.csp)) {
      if (directive === "style-src") continue;
      for (const source of UNSAFE_SCRIPT_SOURCES) {
        expect(sources(value), directive).not.toContain(source);
      }
    }
  });

  it("is the same on macOS, Windows and Linux", () => {
    for (const name of [
      "tauri.macos.conf.json",
      "tauri.windows.conf.json",
      "tauri.linux.conf.json",
      "tauri.beta.conf.json",
    ]) {
      expect(tauriConfig(name).app?.security, name).toBeUndefined();
    }
  });
});
