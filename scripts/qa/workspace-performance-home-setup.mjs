import {
  chmodSync,
  copyFileSync,
  lstatSync,
  mkdirSync,
  realpathSync,
  writeFileSync,
} from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { workspacePerformanceProviderNames } from "./lib/workspace-performance-providers.mjs";

const required = (name) => {
  const value = process.env[name]?.trim();
  if (!value) throw new Error(`${name} is required`);
  return value;
};

const stateRoot = realpathSync(required("DURE_QA_STATE_ROOT"));
const home = realpathSync(required("HOME"));
if (home !== realpathSync(path.join(stateRoot, "home"))) {
  throw new Error("workspace performance HOME escaped its isolated root");
}

const sourceRoot = realpathSync(
  path.join(path.dirname(fileURLToPath(import.meta.url)), "fake-provider"),
);
const destinationRoot = path.join(home, ".local", "bin");
mkdirSync(destinationRoot, { mode: 0o700, recursive: true });
chmodSync(destinationRoot, 0o700);

const installed = [
  ...workspacePerformanceProviderNames,
  "dure-qa-fake-provider-common.sh",
];
for (const name of installed) {
  const source = path.join(sourceRoot, name);
  const metadata = lstatSync(source);
  if (!metadata.isFile() || metadata.isSymbolicLink()) {
    throw new Error(`fake provider source must be a regular file: ${name}`);
  }
  const destination = path.join(destinationRoot, name);
  copyFileSync(source, destination, 0);
  chmodSync(destination, name === "dure-qa-fake-provider-common.sh" ? 0o600 : 0o700);
}

const pathProfile = 'PATH="$HOME/.local/bin:$PATH"\nexport PATH\n';
for (const name of [".profile", ".bash_profile", ".zprofile"]) {
  writeFileSync(path.join(home, name), pathProfile, {
    encoding: "utf8",
    flag: "wx",
    mode: 0o600,
  });
}

// Renderer-only workloads: managed shells exec the same normal/alternate fake
// TUIs without pretending to implement a native provider protocol. The energy
// phases keep every TUI redrawing its working line.
const spin = "DURE_QA_PROVIDER_ACTIVITY=spin ";
const fakeTuiEnvironment = { retention: "", observers: spin, hidden_spaces: spin, background_panes: spin };
const phase = process.env.DURE_QA_PERFORMANCE_PHASE ?? "";
const tuiEnvironment = Object.hasOwn(fakeTuiEnvironment, phase) ? fakeTuiEnvironment[phase] : undefined;
if (tuiEnvironment !== undefined) {
  writeFileSync(path.join(home, ".zshrc"),
    `case "\${HMUX_SESSION_ID:-}" in dure-perf-claude-*) ${tuiEnvironment}exec "$HOME/.local/bin/claude" ;; dure-perf-codex-*) ${tuiEnvironment}exec "$HOME/.local/bin/codex" ;; esac\n`,
    { encoding: "utf8", flag: "wx", mode: 0o600 });
}

writeFileSync(
  path.join(stateRoot, "workspace-performance-home-setup.json"),
  `${JSON.stringify({ installed, schema: 1 })}\n`,
  { encoding: "utf8", flag: "wx", mode: 0o600 },
);
