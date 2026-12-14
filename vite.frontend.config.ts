// SPDX-License-Identifier: Apache-2.0

import { defineConfig, mergeConfig } from "vite";
import { createTauriStandInPlugin } from "./scripts/lib/vite-tauri-stand-in.mjs";
import appConfig from "./vite.config";

// `pnpm dev:frontend`: the app's own Vite config in a plain browser, on any
// OS and with no native build. A canned Tauri backend answers in place of the
// desktop app, and the server keeps off the desktop app's fixed port.
export default defineConfig(async (env) =>
	mergeConfig(await appConfig(env), {
		plugins: [createTauriStandInPlugin()],
		// The app's page only: the mobile client and QA fixture pages in the
		// same tree have dependencies of their own.
		optimizeDeps: { entries: ["index.html"] },
		server: { port: 5173, strictPort: false },
	}),
);
