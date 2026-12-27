import { describe, expect, test } from "vitest";
import { changedLines, providerVersions, readTable, reportComment } from "./switch-acceptance-report.mjs";

const RUN = "https://github.com/hebbianai/dure/actions/runs/123";
const results = (outcomes, dure = "0.2.153+abc123") => ({ schemaVersion: 1, dure,
  providers: { claude: "2.1.353 (Claude Code)", codex: "codex-cli 0.179.0" },
  cases: Object.entries(outcomes).map(([name, outcome]) => ({ name, outcome, detail: `${name} detail` })) });
const providers = providerVersions(results({}), null);
const comment = (current, previous) => reportComment({ release: "v0.2.153", ended: "failure", runUrl: RUN,
  current: current && readTable(current), previous: previous && readTable(previous), providers });

describe("the account-switch acceptance report", () => {
  test("takes only known cases and outcomes, each text one bounded line", () => {
    const table = readTable({ dure: "0.2.153+abc123", cases: [
      { name: "claude-chat", outcome: "passed", detail: "line one\n```\n@someone" },
      { name: "claude-chat", outcome: "failed", detail: "twice" },
      { name: "rm -rf", outcome: "passed", detail: "x" },
      { name: "codex-chat", outcome: "great", detail: "x" },
      { name: "codex-terminal", outcome: "failed", detail: "y".repeat(400) },
    ] });
    expect(table.cases.map(({ name, outcome }) => [name, outcome])).toEqual([["claude-chat", "passed"], ["codex-terminal", "failed"]]);
    expect(table.cases[0].detail).toBe("line one ''' @someone");
    expect(table.cases[1].detail).toHaveLength(300);
    expect(readTable({ dure: "$(whoami)", cases: [{ name: "claude-chat", outcome: "passed" }] }).dure).toBe("unknown");
    expect(readTable({ cases: [{ name: "nope", outcome: "passed" }] })).toBeNull();
    expect(readTable(null)).toBeNull();
  });

  test("names provider versions from the run, else from what npm installed, else unknown", () => {
    expect(providers).toEqual({ claude: "2.1.353 (Claude Code)", codex: "codex-cli 0.179.0" });
    expect(providerVersions(null, { claude: "2.1.353", codex: "0.179.0" })).toEqual({ claude: "2.1.353", codex: "0.179.0" });
    expect(providerVersions({ providers: { claude: "`x` <b>", codex: 7 } }, null)).toEqual({ claude: "unknown", codex: "unknown" });
    expect(providerVersions({ providers: { claude: "unknown", codex: "codex-cli 0.179.0" } }, { claude: "2.1.353", codex: "0.180.0" }))
      .toEqual({ claude: "2.1.353", codex: "codex-cli 0.179.0" });
  });

  test("lists the lines whose outcome changed, and the ones only one run has", () => {
    expect(changedLines(readTable(results({ "codex-chat": "failed", "claude-chat": "passed" })),
      readTable(results({ "codex-chat": "passed", "claude-chat": "passed", "claude-chat-limit": "failed" })))).toEqual([
      { name: "codex-chat", before: "failed", after: "passed" },
      { name: "claude-chat-limit", before: null, after: "failed" },
    ]);
  });

  test("comments when a line changed, with the release, both versions and the table in a code block", () => {
    const text = comment(results({ "claude-chat": "passed", "codex-chat": "passed" }),
      results({ "codex-chat": "failed", "claude-chat": "passed" }, "0.2.152+def456"));
    expect(text).toBe("**Account-switch acceptance, v0.2.153** (`claude 2.1.353 (Claude Code)`, `codex codex-cli 0.179.0`), " +
      "Dure 0.2.153+abc123: changed since the last run (0.2.152+def456):\n- `codex-chat`: FAILED → PASSED\n\n```\n" +
      "claude-chat            PASSED        claude-chat detail\ncodex-chat             PASSED        codex-chat detail\n```\n\n" +
      `Run: ${RUN}\n`);
  });

  test("says nothing when every line is as it was", () => {
    expect(comment(results({ "codex-chat": "failed" }), results({ "codex-chat": "failed" }, "0.2.152+def456"))).toBeNull();
  });

  test("always comments on the first run, after a run without a table, and when there is no table", () => {
    const first = reportComment({ release: "v0.2.153", ended: "success", runUrl: RUN,
      current: readTable(results({ "codex-chat": "failed" })), previous: undefined, providers });
    expect(first).toContain("the first table of this check.");
    expect(comment(results({ "codex-chat": "failed" }), {})).toContain("the last run left no table.");
    expect(reportComment({ release: "v0.2.153", ended: "cancelled", runUrl: RUN, current: null, previous: undefined,
      providers: providerVersions(null, null) })).toBe("**Account-switch acceptance, v0.2.153** (`claude unknown`, " +
      "`codex unknown`): **no table.** The case job was cancelled or ran out of time before it wrote one." +
      `\n\nRun: ${RUN}\n`);
  });

  test("names no release or run it can't vouch for", () => {
    const text = reportComment({ release: "v1; rm", ended: "odd", runUrl: "https://example.test/x", current: null,
      previous: null, providers });
    expect(text).toBe("**Account-switch acceptance, a release this run could not name** (`claude 2.1.353 (Claude Code)`, " +
      "`codex codex-cli 0.179.0`): **no table.** The case job ended before it wrote one.\n");
    expect(reportComment({ release: "", releaseRun: "50553074299", ended: "failure", runUrl: RUN, current: null,
      previous: null, providers })).toMatch(/^\*\*Account-switch acceptance, the release of run 50553074299\*\* /u);
    expect(reportComment({ release: "", releaseRun: "1 2", ended: "failure", runUrl: RUN, current: null, previous: null,
      providers })).toContain("a release this run could not name");
  });
});
