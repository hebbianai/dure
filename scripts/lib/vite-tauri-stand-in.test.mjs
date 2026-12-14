import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createServer } from "vite";
import { afterEach, describe, expect, it } from "vitest";
import { createTauriStandInPlugin, TAURI_STAND_IN_PATH } from "./vite-tauri-stand-in.mjs";

const roots = [];

afterEach(async () => {
  await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true })));
});

/** A dev server for one page, as `pnpm dev:frontend` composes it. */
async function servePage(define) {
  const root = await mkdtemp(join(tmpdir(), "tauri-stand-in-"));
  roots.push(root);
  await writeFile(
    join(root, "index.html"),
    '<!doctype html><html><head><script type="module" src="/main.js"></script></head><body></body></html>',
  );
  await writeFile(join(root, "main.js"), "export {};\n");
  const server = await createServer({
    root,
    configFile: false,
    logLevel: "silent",
    define,
    plugins: [createTauriStandInPlugin()],
    server: { host: "127.0.0.1", port: 0, hmr: false },
  });
  await server.listen();
  const { port } = server.httpServer.address();
  return { server, origin: `http://127.0.0.1:${port}` };
}

describe("Tauri stand-in plugin", () => {
  it("runs the canned backend first on every page, named after the app's build", async () => {
    const { server, origin } = await servePage({
      __DURE_FRONTEND_RUNTIME_OBSERVATION__: JSON.stringify({ buildId: "0.2.124+abc" }),
    });
    try {
      const html = await (await fetch(`${origin}/`)).text();
      const standIn = html.indexOf(`<script src="${TAURI_STAND_IN_PATH}" data-build-id="0.2.124+abc">`);
      expect(standIn).toBeGreaterThan(-1);
      expect(standIn).toBeLessThan(html.indexOf('src="/main.js"'));

      const script = await fetch(`${origin}${TAURI_STAND_IN_PATH}`);
      expect(script.headers.get("content-type")).toMatch(/^text\/javascript/);
      expect(await script.text()).toBe(
        await readFile(new URL("../qa/tauri-mock.js", import.meta.url), "utf8"),
      );
    } finally {
      await server.close();
    }
  });

  it("leaves the build to the stand-in when the config names none", async () => {
    const { server, origin } = await servePage({});
    try {
      const html = await (await fetch(`${origin}/`)).text();
      expect(html).toContain(`<script src="${TAURI_STAND_IN_PATH}"></script>`);
    } finally {
      await server.close();
    }
  });

  it("never reaches a production build", () => {
    expect(createTauriStandInPlugin().apply).toBe("serve");
  });
});
