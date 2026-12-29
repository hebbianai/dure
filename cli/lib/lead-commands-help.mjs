import { LEAD_MERGE_POLICIES, LEAD_SKILL_NAME } from "./lead-run-prompt.mjs";

const policy = `[--merge-policy ${LEAD_MERGE_POLICIES.join("|")}] [--json]`;

export const LEAD_COMMANDS = Object.freeze({
  command: "dure lead",
  title: "Prepare a worker Run with your GitHub CLI sign-in",
  rows: [
    {
      name: "brief",
      usage: ["dure lead brief ISSUE [--repo OWNER/REPO] [--checks TEXT]", `                [--worktree NAME] ${policy}`],
      summary: ["Print the worker's prompt for dure run."],
    },
    {
      name: "labels",
      usage: [`dure lead labels [--repo OWNER/REPO] ${policy}`],
      summary: ["Create only the missing labels."],
    },
  ],
  notes: [
    { text: "Both use the current checkout and auto by default. Review holds merges for\na person. Briefs use work-ISSUE and the project's documented checks by default." },
    { about: ["brief"], text: "  dure lead brief 123 --checks 'pnpm lint, pnpm typecheck' > brief-123.md" },
    { about: ["labels"], text: "  dure lead labels --merge-policy review" },
    { text: `Read the full guide with dure skills get ${LEAD_SKILL_NAME}.` },
  ],
});
