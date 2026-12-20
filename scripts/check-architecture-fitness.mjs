#!/usr/bin/env node

import { readFileSync } from "node:fs";
import path from "node:path";
import process from "node:process";
import {
  evaluateArchitectureFitness,
  godFileGrowthViolations,
  readArchitectureBaseline,
  scanArchitecture,
} from "./lib/architecture-fitness.mjs";
import {
  readGodFileLinesAtRevision,
  resolveArchitectureFitnessBase,
} from "./lib/architecture-fitness-base.mjs";
import { orphanModuleViolations } from "./lib/orphan-modules.mjs";
import { productMediaBoundaryViolations } from "./lib/product-media-boundary.mjs";
import { programLaunchBoundaryViolations } from "./lib/program-launch-boundary.mjs";
import { refusalGrowthViolations, refusalInventory } from "./lib/refusal-inventory.mjs";

const root = path.resolve(process.cwd());
if (process.argv.includes("--print-refusals")) {
  // An optional local ranking, one code per line or the final column of a
  // counts table. Keep counts and unmatched input out of the source report.
  const seen = process.argv.includes("--seen-first")
    ? readFileSync(0, "utf8").split(/\r?\n/)
        .flatMap((line) => line.match(/^(?:\d+\s+)*([a-z][a-z0-9_]*)\s*$/)?.[1] ?? [])
    : [];
  const report = JSON.stringify(refusalInventory(root, undefined, seen), null, 2);
  await new Promise((done) => process.stdout.write(report + "\n", done));
  process.exit(0);
}
if (process.argv.includes("--print-current")) {
  process.stdout.write(
    `${JSON.stringify({ schemaVersion: 1, ...scanArchitecture(root) }, null, 2)}\n`,
  );
  process.exit(0);
}

const current = scanArchitecture(root);
const base = resolveArchitectureFitnessBase(root);
console.log(
  base.sha
    ? `God-file growth is compared with ${base.sha.slice(0, 12)} (${base.from}).`
    : `God-file growth is not compared: ${base.reason}.`,
);
const baseGodFileLines = base.sha
  ? readGodFileLinesAtRevision(
      root,
      base.sha,
      Object.keys(current.godFileLines),
    )
  : null;
const violations = [
  ...(base.sha ? refusalGrowthViolations(root, base.sha) : []),
  ...productMediaBoundaryViolations(root),
  ...programLaunchBoundaryViolations(root),
  ...orphanModuleViolations(root),
  ...evaluateArchitectureFitness(
    root,
    readArchitectureBaseline(root),
    current,
  ),
  ...(baseGodFileLines
    ? godFileGrowthViolations(current.godFileLines, baseGodFileLines)
    : []),
];
if (violations.length > 0) {
  console.error("Architecture fitness gate failed:");
  for (const violation of violations) console.error(`- ${violation}`);
  process.exit(1);
}
console.log("Architecture fitness gate passed.");
