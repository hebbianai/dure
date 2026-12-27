#!/usr/bin/env node
// Writes each store's list of steps (store-steps.sql, #2774) from its code:
// the stores' `store_steps` tests write their lists when DURE_STORE_STEPS is
// `write`. `pnpm store:check` then compares them with main's.
import { spawnSync } from "node:child_process";
import process from "node:process";
import { fileURLToPath } from "node:url";
import { storeStepsTestArgs } from "./lib/store-steps.mjs";

const manifest = fileURLToPath(new URL("../crates/dure-app/Cargo.toml", import.meta.url));
const result = spawnSync("cargo", storeStepsTestArgs(manifest), {
  stdio: "inherit",
  env: { ...process.env, DURE_STORE_STEPS: "write" },
});
if (result.error) console.error(`cargo did not start: ${result.error.message}`);
process.exitCode = result.status ?? 1;
