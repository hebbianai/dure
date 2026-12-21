#!/usr/bin/env node
// Documentation check: the pnpm commands the contributor guides name are
// scripts of their package, CONTRIBUTING.md's repository map names each
// directory's main check, and its checks table says which job of the public
// checks runs each suite (lib/checks-table.mjs). Public docs must reference
// assets the site publishes. Node built-ins only, so the documentation job
// runs it without installing dependencies.
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";
import {
  HOSTED_MACOS_JOBS,
  LINUX_LINTED_JOBS,
  PARTLY_MACOS_JOBS,
  RUST_JOB_SCOPES,
} from "./public-ci.mjs";
import { checksTableProblems } from "./lib/checks-table.mjs";
import { contributorDocProblems } from "./lib/contributor-docs.mjs";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import { publicDocAssetProblems } from "./lib/public-doc-assets.mjs";
import { PUSH_GATE_SCRIPTS, scriptForPushGateScope } from "./lib/push-gate-contract.mjs";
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
const workflowDirectory = ".github/workflows";
const publicDocs = join(root, "docs/public");

const read = (path) => readFileSync(join(root, path), "utf8");
const packageScripts = Object.fromEntries(
  Object.entries(packageManifests).map(([directory, manifest]) => [
    directory,
    JSON.parse(read(manifest)).scripts,
  ]),
);
const workflows = Object.fromEntries(
  readdirSync(join(root, workflowDirectory))
    .filter((name) => /\.ya?ml$/.test(name))
    .map((name) => [`${workflowDirectory}/${name}`, read(`${workflowDirectory}/${name}`)]),
);
const problems = contributorDocProblems({
  documents: Object.fromEntries(documentPaths.map((path) => [path, read(path)])),
  mapDocument: "CONTRIBUTING.md",
  packageScripts,
  trackedPaths: execFileSync("git", ["ls-files", "-z"], {
    cwd: root,
    encoding: "utf8",
    env: withoutLocalGitOverrides(),
    maxBuffer: 64 * 1024 * 1024,
  })
    .split("\0")
    .filter(Boolean),
  classify: classifyChangedPaths,
}).concat(
  publicDocAssetProblems({
    files: readdirSync(publicDocs, { recursive: true, withFileTypes: true })
      .filter((entry) => entry.isFile())
      .map((entry) => relative(publicDocs, join(entry.parentPath, entry.name)).split(sep).join("/")),
    read: (file) => read(`docs/public/${file}`),
  }),
  checksTableProblems({
    file: "CONTRIBUTING.md",
    markdown: read("CONTRIBUTING.md"),
    suiteScripts: PUSH_GATE_SCRIPTS,
    everyScopeScripts: Object.fromEntries(
      Object.keys(PUSH_GATE_SCRIPTS).map((scope) => [scope, scriptForPushGateScope(scope, true)]),
    ),
    packageScripts: packageScripts["."],
    plan: {
      rustJobScopes: RUST_JOB_SCOPES,
      hostedMacosJobs: HOSTED_MACOS_JOBS,
      partlyMacosJobs: PARTLY_MACOS_JOBS,
      linuxLintedJobs: LINUX_LINTED_JOBS,
    },
    publicWorkflow: workflows[`${workflowDirectory}/public-repository.yml`],
    workflows,
    readFile: (path) => (existsSync(join(root, path)) ? read(path) : null),
  }),
);

if (problems.length > 0) {
  for (const problem of problems) console.error(problem);
  process.exitCode = 1;
} else {
  console.log(
    `The contributor guides match the repository (${documentPaths.length} documents), the checks table matches the public checks, and public docs assets are available.`,
  );
}
