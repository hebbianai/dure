import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import react from "@vitejs/plugin-react";
import { createServer } from "vite";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { createContentSecurityPolicyPlugin } from "./vite-content-security-policy.mjs";

const TAURI_CONFIG = fileURLToPath(new URL("../../src-tauri/tauri.conf.json", import.meta.url));
const desktopPolicy = JSON.parse(readFileSync(TAURI_CONFIG, "utf8")).app.security.csp;

let root;
let server;
let origin;
const reports = [];

function parsePolicy(header) {
  return Object.fromEntries(
    header.split(";").map((directive) => {
      const [name, ...sources] = directive.trim().split(/\s+/);
      return [name, sources];
    }),
  );
}

beforeAll(async () => {
  root = mkdtempSync(join(tmpdir(), "vite-csp-"));
  writeFileSync(
    join(root, "index.html"),
    '<!doctype html><html><head></head><body><script type="module" src="/main.js"></script></body></html>',
  );
  writeFileSync(join(root, "main.js"), "export {};\n");
  writeFileSync(join(root, ".env"), "VITE_QA_CHANNEL=http://127.0.0.1:4567/channel\n");
  server = await createServer({
    root,
    configFile: false,
    cacheDir: join(root, ".vite"),
    logLevel: "silent",
    plugins: [
      react(),
      createContentSecurityPolicyPlugin({
        tauriConfigPath: TAURI_CONFIG,
        connectVariables: ["VITE_QA_CHANNEL", "VITE_UNSET_ENDPOINT"],
        report: (line) => reports.push(line),
      }),
    ],
    server: { host: "127.0.0.1", port: 0 },
  });
  await server.listen();
  origin = new URL(server.resolvedUrls.local[0]).origin;
});

afterAll(async () => {
  await server?.close();
  if (root) rmSync(root, { recursive: true, force: true });
});

describe("dev server Content Security Policy", () => {
  it("sends the desktop policy with only the dev server's own additions", async () => {
    const response = await fetch(`${origin}/`);
    const policy = parsePolicy(response.headers.get("content-security-policy"));
    const nonce = policy["script-src"].at(-1);

    expect(nonce).toMatch(/^'nonce-[A-Za-z0-9+/]+={0,2}'$/);
    expect(policy).toEqual({
      ...desktopPolicy,
      "script-src": [...desktopPolicy["script-src"], nonce],
      "connect-src": [
        ...desktopPolicy["connect-src"],
        `ws://${new URL(origin).host}`,
        "http://127.0.0.1:4567",
      ],
      "report-uri": [`${origin}/__csp_report`],
    });
  });

  it("puts the nonce on every script it serves, React's inline preamble included", async () => {
    const response = await fetch(`${origin}/`);
    const nonce = parsePolicy(response.headers.get("content-security-policy"))["script-src"]
      .at(-1)
      .slice("'nonce-".length, -1);
    const html = await response.text();
    const scripts = html.match(/<script\b[^>]*>/g);

    expect(html).toContain("injectIntoGlobalHook");
    expect(scripts.length).toBeGreaterThanOrEqual(3);
    for (const script of scripts) expect(script).toContain(`nonce="${nonce}"`);
  });

  it("reports violations in one line each", async () => {
    const response = await fetch(`${origin}/__csp_report`, {
      method: "POST",
      headers: { "content-type": "application/csp-report" },
      body: JSON.stringify({
        "csp-report": {
          "document-uri": `${origin}/`,
          "effective-directive": "img-src",
          "blocked-uri": `https://example.invalid/${"a".repeat(300)}.png`,
          "source-file": `${origin}/main.js`,
          "line-number": 3,
        },
      }),
    });

    expect(response.status).toBe(204);
    expect(reports.at(-1)).toBe(
      `[csp-violation] img-src blocked https://example.invalid/${"a".repeat(176)}… in ${origin}/ at ${origin}/main.js:3`,
    );
  });
});
