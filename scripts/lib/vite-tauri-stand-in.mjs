import { readFileSync } from "node:fs";

/** Where the dev server answers with the canned backend. */
export const TAURI_STAND_IN_PATH = "/@dure/tauri-stand-in.js";

const STAND_IN_SOURCE = new URL("../qa/tauri-mock.js", import.meta.url);

/** The frontend build the app's Vite config compiles in, if it names one. */
function frontendBuildId(config) {
  try {
    const buildId = JSON.parse(config.define?.__DURE_FRONTEND_RUNTIME_OBSERVATION__)?.buildId;
    return typeof buildId === "string" ? buildId : undefined;
  } catch {
    return undefined;
  }
}

/**
 * Serves the frontend in a plain browser: every HTML page the dev server sends
 * starts with the canned Tauri backend of `scripts/qa/tauri-mock.js`, before
 * any app module runs. The stand-in is always this checkout's copy, also when
 * the server's root is another checkout, so two checkouts compared side by
 * side answer the same. It leaves a page that already has the Tauri bridge
 * alone, and a production build never contains it.
 */
export function createTauriStandInPlugin() {
  let buildId;
  return {
    name: "dure-tauri-stand-in",
    apply: "serve",
    configResolved(config) {
      buildId = frontendBuildId(config);
    },
    configureServer(server) {
      server.middlewares.use(TAURI_STAND_IN_PATH, (_request, response) => {
        response.setHeader("Cache-Control", "no-store");
        response.setHeader("Content-Type", "text/javascript; charset=utf-8");
        response.end(readFileSync(STAND_IN_SOURCE, "utf8"));
      });
    },
    transformIndexHtml: {
      order: "pre",
      handler: () => [
        {
          tag: "script",
          attrs: {
            src: TAURI_STAND_IN_PATH,
            ...(buildId === undefined ? {} : { "data-build-id": buildId }),
          },
          injectTo: "head-prepend",
        },
      ],
    },
  };
}
