#!/usr/bin/env node
// Documentation check: the pnpm commands the contributor guides name are
// scripts of their package, and CONTRIBUTING.md's repository map names each
// directory's main check. Node built-ins only, so the documentation job runs it
// without installing dependencies.
import { execFileSync } from "node:child_process";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { contributorDocProblems } from "./lib/contributor-docs.mjs";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import { classifyChangedPaths } from "./lib/push-gate-scope.mjs";

const root = fileURLToPath(new URL("..", import.meta.url));
const documentPaths = [
  "AGENTS.md",
  "CONTRIBUTING.md",
  "README.md",
  ".github/PULL_REQUEST_TEMPLATE.md",
  "scripts/qa/README.md",
  ...readdirSync(join(root, "docs/readme"))
    .filter((name) => name.endsWith(".md"))
    .map((name) => `docs/readme/${name}`),
];
const packageManifests = { ".": "package.json", mobile: "mobile/package.json" };

const read = (path) => readFileSync(join(root, path), "utf8");
const problems = contributorDocProblems({
  documents: Object.fromEntries(documentPaths.map((path) => [path, read(path)])),
  mapDocument: "CONTRIBUTING.md",
  packageScripts: Object.fromEntries(
    Object.entries(packageManifests).map(([directory, manifest]) => [
      directory,
      JSON.parse(read(manifest)).scripts,
    ]),
  ),
  trackedPaths: execFileSync("git", ["ls-files", "-z"], {
    cwd: root,
    encoding: "utf8",
    env: withoutLocalGitOverrides(),
    maxBuffer: 64 * 1024 * 1024,
  })
    .split("\0")
    .filter(Boolean),
  classify: classifyChangedPaths,
});

if (problems.length > 0) {
  for (const problem of problems) console.error(problem);
  process.exitCode = 1;
} else {
  console.log(`The contributor guides match the repository (${documentPaths.length} documents).`);
}
