#!/usr/bin/env node
// `pnpm build:frontend`: vite with its own heap limit, reporting in the step
// summary how much of it it needed (lib/build-heap.mjs).
// Usage: build-heap.mjs frontend [arguments...]
import { BUILDS, runBuildWithHeap } from "./lib/build-heap.mjs";

const [name, ...extraArguments] = process.argv.slice(2);
if (!Object.hasOwn(BUILDS, name)) {
  console.error(`usage: build-heap.mjs ${Object.keys(BUILDS).join("|")} [arguments...]`);
  process.exit(2);
}
process.exitCode = runBuildWithHeap({ build: BUILDS[name], extraArguments });
