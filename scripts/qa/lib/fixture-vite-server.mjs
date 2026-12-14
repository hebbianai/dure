import { resolve } from "node:path";
import { createServer } from "vite";

/**
 * A Vite dev server for browser fixtures: the checkout at `root` served with
 * its own vite.config.ts on a free loopback port, without HMR. `entries`
 * names the pages a run loads, so the dependency scan skips the other pages
 * in the tree (the mobile client has dependencies of its own). `plugins` are
 * added after the config's own.
 */
export async function startFixtureViteServer({ root, cacheDir, entries, plugins = [] }) {
  const server = await createServer({
    root,
    cacheDir,
    configFile: resolve(root, "vite.config.ts"),
    logLevel: "warn",
    plugins,
    optimizeDeps: { entries },
    server: { host: "127.0.0.1", port: 0, strictPort: false, hmr: false },
  });
  try {
    await server.listen();
    const address = server.httpServer?.address();
    if (!address || typeof address === "string") {
      throw new Error("isolated Vite server did not expose a TCP port");
    }
    return { server, origin: `http://127.0.0.1:${address.port}` };
  } catch (error) {
    await server.close();
    throw error;
  }
}
