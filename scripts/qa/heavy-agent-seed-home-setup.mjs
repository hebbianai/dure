import { execFileSync } from "node:child_process";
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
import { withoutLocalGitOverrides } from "../lib/git-environment.mjs";
import { SEED_PLAN_FILE, seedConfig, seedPlan } from "./lib/heavy-agent-seed-plan.mjs";

// The disposable HOME the heavy-agent seed starts its agents in, written
// before the app starts: the plan the client follows, the QA stand-in for
// Claude first on every login shell's PATH, and the plan's projects as Git
// repositories Claude records as trusted. No provider account, no real
// Claude state and nothing outside this HOME is read or written.

const required = (name) => {
  const value = process.env[name]?.trim();
  if (!value) throw new Error(`${name} is required`);
  return value;
};

const stateRoot = realpathSync(required("DURE_QA_STATE_ROOT"));
const home = realpathSync(required("HOME"));
if (home !== realpathSync(path.join(stateRoot, "home"))) {
  throw new Error("heavy agent seed HOME escaped its isolated root");
}
const config = seedConfig();
const plan = seedPlan(config);

// The backend finds `claude` on the PATH a login shell sets up with this
// HOME, and every agent's terminal starts one: the stand-in goes first.
const sourceRoot = realpathSync(path.join(path.dirname(fileURLToPath(import.meta.url)), "fake-provider"));
const bin = path.join(home, ".local", "bin");
mkdirSync(bin, { mode: 0o700, recursive: true });
for (const name of ["claude", "dure-qa-fake-provider-common.sh"]) {
  const source = path.join(sourceRoot, name);
  const metadata = lstatSync(source);
  if (!metadata.isFile() || metadata.isSymbolicLink()) {
    throw new Error(`fake provider source must be a regular file: ${name}`);
  }
  const destination = path.join(bin, name);
  copyFileSync(source, destination, 0);
  chmodSync(destination, name === "claude" ? 0o700 : 0o600);
}
const pathProfile = 'PATH="$HOME/.local/bin:$PATH"\nexport PATH\n';
for (const name of [".profile", ".bash_profile", ".zprofile"]) {
  writeFileSync(path.join(home, name), pathProfile, { encoding: "utf8", flag: "wx", mode: 0o600 });
}

// Each project is a repository with one commit, made with this HOME so
// the caller's Git configuration (hooks, signing) never applies.
const gitEnvironment = { ...withoutLocalGitOverrides(), HOME: home };
const trusted = {};
for (const project of plan.projects) {
  const directory = path.join(home, project.directory);
  mkdirSync(directory, { mode: 0o755, recursive: true });
  writeFileSync(path.join(directory, "README.md"), `# ${project.id}\n\nA heavy-agent seed project.\n`, { flag: "wx" });
  const git = (...args) => execFileSync("git",
    ["-c", "user.name=QA", "-c", "user.email=qa@example.invalid", "-c", "commit.gpgsign=false", ...args],
    { cwd: directory, env: gitEnvironment, stdio: "pipe" });
  git("init", "-q", "-b", "main");
  git("add", "README.md");
  git("commit", "-q", "-m", "Seed project");
  trusted[realpathSync(directory)] = { hasTrustDialogAccepted: true, hasCompletedProjectOnboarding: true, allowedTools: [] };
}
// Claude asks whether to trust a new folder before it reads a prompt.
const claudeState = JSON.stringify({ hasCompletedOnboarding: true, autoUpdates: false, projects: trusted });
writeFileSync(path.join(home, ".claude.json"), claudeState, { flag: "wx", mode: 0o600 });
mkdirSync(path.join(home, ".claude"), { mode: 0o700, recursive: true });
writeFileSync(path.join(home, ".claude", ".claude.json"), claudeState, { flag: "wx", mode: 0o600 });

writeFileSync(path.join(home, SEED_PLAN_FILE), `${JSON.stringify({ schema: 1, config, plan }, null, 2)}\n`,
  { encoding: "utf8", flag: "wx", mode: 0o600 });
