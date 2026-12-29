// Standalone Rust builds consume the checked-in data, including providers
// without a native launch adapter. Keep translated copy out of the contract.
import { writeFileSync } from "node:fs";
import { PROVIDERS } from "../cli/lib/contracts/provider-catalog.mjs";

const shutdowns = {};
for (const [id, { label, shutdownDate: date }] of Object.entries(PROVIDERS)) {
  if (!date) continue;
  if (new Date(date).toISOString().slice(0, 10) !== date) throw new Error("Invalid shutdown date for " + id);
  shutdowns[id] = { label, date };
}
const output = new URL("../src/contracts/generated/providerShutdowns.json", import.meta.url);
writeFileSync(output, JSON.stringify(shutdowns, null, 2) + "\n");
