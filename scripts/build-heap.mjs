#!/usr/bin/env node
// `pnpm typecheck` and `pnpm build:frontend`: tsc or vite with their own heap
// limit, reporting in the step summary how much of it they needed
// (lib/build-heap.mjs). Usage: build-heap.mjs typecheck|frontend [arguments...]
import { BUILDS, runBuildWithHeap } from "./lib/build-heap.mjs";

const [name, ...extraArguments] = process.argv.slice(2);
if (!Object.hasOwn(BUILDS, name)) {
  console.error(`usage: build-heap.mjs ${Object.keys(BUILDS).join("|")} [arguments...]`);
  process.exit(2);
}
process.exitCode = runBuildWithHeap({ build: BUILDS[name], extraArguments });
