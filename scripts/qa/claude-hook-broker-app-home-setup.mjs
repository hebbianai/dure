// Native QA for #1277: the project a real Claude Code works in from a managed shell,
// and the Claude state that lets it start without first-run questions,
// written into the disposable HOME before the app starts.
import { execFileSync } from "node:child_process";
import { mkdirSync, realpathSync, writeFileSync } from "node:fs";
import path from "node:path";
import { withoutLocalGitOverrides } from "../lib/git-environment.mjs";

const required = (name) => {
  const value = process.env[name]?.trim();
  if (!value) throw new Error(`${name} is required`);
  return value;
};
const home = realpathSync(required("HOME"));
if (home !== realpathSync(path.join(required("DURE_QA_STATE_ROOT"), "home"))) {
  throw new Error("QA HOME escaped its isolated root");
}
const project = path.join(home, "project");
mkdirSync(project, { recursive: true, mode: 0o700 });
writeFileSync(path.join(project, "notes.txt"), "QA notes\n");
const git = (...args) => execFileSync("git", ["-c", "user.name=QA", "-c", "user.email=qa@example.invalid", ...args],
  { cwd: project, env: withoutLocalGitOverrides(), stdio: "pipe" });
git("init", "-q", "-b", "main");
git("add", "notes.txt");
git("commit", "-q", "-m", "QA project");
const apiKey = required("ANTHROPIC_API_KEY");
const trusted = { hasTrustDialogAccepted: true, hasCompletedProjectOnboarding: true, allowedTools: [] };
const claudeState = JSON.stringify({
  hasCompletedOnboarding: true, theme: "light", autoUpdates: false,
  autoModeOptInDismissed: true, hasResetAutoModeOptInForDefaultOffer: true,
  customApiKeyResponses: { approved: [apiKey.slice(-20)], rejected: [] },
  projects: { [project]: trusted },
});
writeFileSync(path.join(home, ".claude.json"), claudeState, { mode: 0o600 });
mkdirSync(path.join(home, ".claude"), { recursive: true, mode: 0o700 });
writeFileSync(path.join(home, ".claude", ".claude.json"), claudeState, { mode: 0o600 });
// Claude asks before it runs a command: auto mode would consult a classifier
// the stand-in does not answer.
writeFileSync(path.join(home, ".claude", "settings.json"), `${JSON.stringify({ permissions: { defaultMode: "default" } })}\n`, { mode: 0o600 });
