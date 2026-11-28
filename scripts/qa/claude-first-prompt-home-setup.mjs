import { mkdirSync, realpathSync, writeFileSync } from "node:fs";
import path from "node:path";

// The project a real Claude Code agent starts in, the Claude state that lets
// it start without first-run questions, and the brief it is started with,
// written into the disposable HOME before the app starts.

const required = (name) => {
  const value = process.env[name]?.trim();
  if (!value) throw new Error(`${name} is required`);
  return value;
};

const home = realpathSync(required("HOME"));
if (home !== realpathSync(path.join(required("DURE_QA_STATE_ROOT"), "home"))) {
  throw new Error("Claude first prompt QA HOME escaped its isolated root");
}

const project = path.join(home, "release-tools");
mkdirSync(project, { recursive: true, mode: 0o700 });
writeFileSync(path.join(project, "README.md"), "# Release tools\n");

const apiKey = required("ANTHROPIC_API_KEY");
const claudeState = JSON.stringify({
  hasCompletedOnboarding: true,
  theme: "light",
  autoUpdates: false,
  customApiKeyResponses: { approved: [apiKey.slice(-20)], rejected: [] },
  projects: { [project]: { hasTrustDialogAccepted: true, hasCompletedProjectOnboarding: true, allowedTools: [] } },
});
writeFileSync(path.join(home, ".claude.json"), claudeState, { mode: 0o600 });
mkdirSync(path.join(home, ".claude"), { recursive: true, mode: 0o700 });
writeFileSync(path.join(home, ".claude", ".claude.json"), claudeState, { mode: 0o600 });

// Several lines, and a command a cleanup pattern would name, as worker briefs do.
const marker = required("DURE_QA_CLAUDE_FIRST_PROMPT_MARKER");
const brief = [
  `Release check ${marker}.`,
  "Run corepack pnpm exec vitest run src/release.test.ts and report what fails.",
  "Then stop.",
].join("\n");
writeFileSync(path.join(home, "claude-first-prompt-fixture.json"), JSON.stringify({ project, brief }), { mode: 0o600 });
