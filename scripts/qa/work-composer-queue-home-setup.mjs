import { mkdirSync, realpathSync, writeFileSync } from "node:fs";
import path from "node:path";

// The project a real Claude Code agent works in, and the Claude state that
// lets it start without first-run questions, written into the disposable
// HOME before the app starts.

const required = (name) => {
  const value = process.env[name]?.trim();
  if (!value) throw new Error(`${name} is required`);
  return value;
};

const home = realpathSync(required("HOME"));
if (home !== realpathSync(path.join(required("DURE_QA_STATE_ROOT"), "home"))) {
  throw new Error("Work composer queue QA HOME escaped its isolated root");
}

const project = path.join(home, "release-tools");
mkdirSync(path.join(project, "scripts"), { recursive: true, mode: 0o700 });
writeFileSync(path.join(project, "README.md"), "# Release tools\n\nReleases run `scripts/release.sh`.\n");
writeFileSync(path.join(project, "scripts", "release.sh"),
  "#!/bin/sh\nset -eu\n./scripts/build.sh\ngit tag \"v$1\"\n./scripts/upload.sh \"v$1\"\n");
writeFileSync(path.join(project, "scripts", "upload.sh"), "#!/bin/sh\nset -eu\ncurl -fsS -T dist.tar.gz \"$UPLOAD_URL/$1\"\n");
writeFileSync(path.join(project, "scripts", "build.sh"), "#!/bin/sh\nset -eu\ntar -czf dist.tar.gz src\n");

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
// Ask before each command, as a person's own settings do. Without a reachable
// classifier, auto mode would open its own dialog instead of the approval, and
// with auto mode available Claude Code offers it in a dialog at startup, where
// the brief typed after SessionStart is lost (#865). Auto mode stays off,
// except in the terminal-dialog scenario, which wants exactly the classifier's
// dialog (#882); with no default mode set there is no startup offer either.
const scenario = process.env.DURE_QA_WORK_COMPOSER_QUEUE_SCENARIO;
// The background-work scenario's one command runs without asking.
const background = {
  prompt: "Hold the release lock in the background while I read the notes.",
  tool: { name: "Bash", input: { command: "sleep 600", description: "Hold the release lock", run_in_background: true } },
  text: "Holding the release lock in the background.",
  started: "The release lock is held in the background for ten minutes.",
  followUp: "Which scripts does a release run?",
  followUpAnswer: "A release runs scripts/build.sh, tags the version and then runs scripts/upload.sh.",
  second: "What does the upload step need?",
  secondAnswer: "The upload step needs UPLOAD_URL and sends dist.tar.gz there with curl.",
};
if (scenario !== "terminal-dialog") {
  const allow = scenario === "background-work" ? [`Bash(${background.tool.input.command})`] : [];
  writeFileSync(path.join(home, ".claude", "settings.json"),
    JSON.stringify({ permissions: { defaultMode: "default", disableAutoMode: "disable", allow } }), { mode: 0o600 });
}

// What the stand-in API answers, step by step, and what the probe sends and
// looks for in the Work detail. The first turn takes the messages sent while it
// works and answers them; the second asks to run a command, which Claude Code
// asks the person to approve. A scenario runs its own part instead.
const read = (file) => ({ name: "Read", input: { file_path: path.join(project, file) } });
writeFileSync(path.join(home, "work-composer-queue-fixture.json"), JSON.stringify({
  project,
  working: {
    prompt: "Walk me through how a release runs here.",
    steps: [
      { text: "Starting with the README to find the entry point.", tool: read("README.md") },
      { text: "The README points at scripts/release.sh. Reading the build step it starts with.",
        tool: read("scripts/build.sh") },
      { text: "Reading the release script itself.", tool: read("scripts/release.sh") },
      { text: "A release builds the archive, tags it and uploads it." },
    ],
    queued: [
      "Also tell me what the upload step needs before it can run.",
      "Then say which step fails first without it.",
      "Keep it to two sentences.",
    ],
    answer: "The upload step needs `UPLOAD_URL`: it sends `dist.tar.gz` there with curl, after the tag. Without it the build and the tag still run, and the upload fails first.",
  },
  approval: {
    prompt: "Run the build script so we know it works.",
    tool: { name: "Bash", input: { command: "./scripts/build.sh", description: "Build the release archive" } },
    text: "Running the build script.",
    typed: "skip it and keep going",
    done: "The build script ran.",
  },
  // The turn-failure scenario: the first turn's connection drops, the person
  // asks again from the composer, and the agent answers.
  failure: {
    prompt: "Summarize what the README says about releases.",
    retry: "The connection is back. Try that again.",
    answer: "Releases run scripts/release.sh, which builds, tags and uploads the archive.",
  },
  // The attachments scenario: once the first turn ends, the person pastes a
  // screenshot and drops a log into the Work detail's composer and sends them
  // with a line of text; the agent's next request carries both paths (#1198).
  attachments: {
    prompt: "Say when you are ready to look at a failing test.",
    ready: "Ready when you are.",
    text: "This is what CI shows, and the run log.",
    log: "FAIL login.spec.ts > signs in\n  the Sign in button is outside the 1024x600 viewport\n",
    answer: "The screenshot and the log agree: the Sign in button is off screen at 1024x600.",
  },
  // The background-work scenario: the first turn ends with a command it
  // started still running, and the person asks twice more from the composer
  // while it runs.
  background,
  ...(scenario ? { scenario } : {}),
}), { mode: 0o600 });
