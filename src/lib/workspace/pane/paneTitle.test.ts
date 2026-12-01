import { describe, expect, it } from "vitest";
import {
  agentPaneTitle,
  chosenAgentTitle,
  cwdName,
  observedTitle,
  paneTitleFromObservedTitle,
  paneTitleTooltip,
  resolveAgentPaneTitle,
  savedPaneTitle,
  terminalPaneTitle,
} from "@/lib/workspace/pane/paneTitle";

describe("pane title policy", () => {
  it("names an agent pane from its live directory without a provider prefix", () => {
    expect(agentPaneTitle("komojini-1", "/work/HebbianIDE/hmux")).toBe("hmux");
  });

  it("prefers live cwd, then worktree, then the agent name", () => {
    expect(agentPaneTitle("komojini-1", "/work/live", "/work/tree")).toBe("live");
    expect(agentPaneTitle("komojini-1", undefined, "/work/tree")).toBe("tree");
    expect(agentPaneTitle("komojini-1")).toBe("komojini-1");
  });

  it("keeps shell titles host-oriented", () => {
    expect(terminalPaneTitle("rts", "/home/rts/project")).toBe("rts · project");
    expect(cwdName("C:\\work\\project\\")).toBe("project");
  });

  it("treats blank titles and a bare conversation id as no title at all", () => {
    expect(observedTitle(undefined)).toBeUndefined();
    expect(observedTitle("   ")).toBeUndefined();
    expect(observedTitle("01a06261-93d4-7fe3", "01a06261-93d4-7fe3")).toBeUndefined();
    expect(observedTitle(" Ship auth flow ", "01a06261-93d4-7fe3")).toBe("Ship auth flow");
  });

  it("uses a human terminal title but rejects an opaque conversation identity", () => {
    expect(paneTitleFromObservedTitle(" Review auth flow ", "project")).toBe(
      "Review auth flow",
    );
    expect(paneTitleFromObservedTitle("", "project")).toBe("project");
    expect(
      paneTitleFromObservedTitle(
        "conversation-1",
        "project",
        "conversation-1",
      ),
    ).toBe("project");
  });

  it("resolves one Agent title with an explicit rename ahead of runtime evidence", () => {
    expect(
      resolveAgentPaneTitle({
        agent: { name: "agent-1", displayName: "fix-uiux" },
        runtimeTitle: "Review authentication flow",
        directoryCandidates: ["/repo/.worktrees/fix-live"],
      }),
    ).toBe("fix-uiux");
    expect(
      resolveAgentPaneTitle({
        agent: { name: "agent-1" },
        runtimeTitle: "Review authentication flow",
        directoryCandidates: ["/repo/.worktrees/fix-live"],
      }),
    ).toBe("Review authentication flow");
  });

  it("names a worker for its Run ahead of the provider's title, under a chosen name", () => {
    const runParent = { sessionId: "s-lead", workspaceId: "ws" };
    expect(chosenAgentTitle({ name: "work-552", runParent })).toBe("work-552");
    expect(chosenAgentTitle({ name: "work-552" })).toBeUndefined();
    expect(
      resolveAgentPaneTitle({
        agent: { name: "work-552", runParent },
        runtimeTitle: "Claude Code",
        directoryCandidates: ["/repo/.worktrees/work-552"],
      }),
    ).toBe("work-552");
    expect(
      resolveAgentPaneTitle({
        agent: { name: "work-552", displayName: "sidebar fix", runParent },
        runtimeTitle: "Claude Code",
      }),
    ).toBe("sidebar fix");
  });

  it("names a Run by the name it was given, wherever its runtime or folder says otherwise", () => {
    const evidence = {
      runtimeTitle: "Claude Code",
      directoryCandidates: ["/repo/dure"],
    };
    // A top-level Run started with `dure run --name`.
    expect(
      resolveAgentPaneTitle({
        agent: { name: "lead-auth", nameSupplied: true },
        ...evidence,
      }),
    ).toBe("lead-auth");
    expect(
      resolveAgentPaneTitle({
        agent: { name: "lead-auth", nameSupplied: true },
        directoryCandidates: ["/repo/dure"],
      }),
    ).toBe("lead-auth");
    // A person's rename still wins.
    expect(
      resolveAgentPaneTitle({
        agent: {
          name: "lead-auth",
          displayName: "Auth lead",
          nameSupplied: true,
        },
        ...evidence,
      }),
    ).toBe("Auth lead");
    // A name Dure made up leaves the title to the runtime, then the folder.
    expect(
      resolveAgentPaneTitle({
        agent: { name: "claude-f02f7327753c", nameSupplied: false },
        ...evidence,
      }),
    ).toBe("Claude Code");
    expect(
      resolveAgentPaneTitle({
        agent: { name: "claude-f02f7327753c", nameSupplied: false },
        directoryCandidates: ["/repo/dure"],
      }),
    ).toBe("dure");
    // An imported Agent, which no Run started, and one not read yet.
    expect(
      resolveAgentPaneTitle({ agent: { name: "claude-2" }, ...evidence }),
    ).toBe("Claude Code");
    // A worker keeps its Run name even when Dure made it up.
    expect(
      chosenAgentTitle({
        name: "claude-f02f7327753c",
        nameSupplied: false,
        runParent: { sessionId: "s-lead", workspaceId: "ws" },
      }),
    ).toBe("claude-f02f7327753c");
  });

  it("titles a saved pane by the titles that stand ahead of what its view last saved", () => {
    const savedTitle = "quant";
    // A Run's name read after its pane was last open.
    expect(
      savedPaneTitle({
        agent: { name: "infra-ops2", nameSupplied: true },
        savedTitle,
      }),
    ).toBe("infra-ops2");
    expect(
      savedPaneTitle({
        agent: { name: "infra-ops2", displayName: "Infra lead", nameSupplied: true },
        savedTitle,
      }),
    ).toBe("Infra lead");
    // A person's title for the pane stands over every Agent title.
    expect(
      savedPaneTitle({
        paneTitle: "Refit",
        agent: { name: "infra-ops2", nameSupplied: true },
        savedTitle,
      }),
    ).toBe("Refit");
    expect(savedPaneTitle({ paneTitle: "Logs", savedTitle })).toBe("Logs");
    // Without a chosen title, what the view last saved stays.
    expect(
      savedPaneTitle({
        agent: { name: "claude-f02f7327753c", nameSupplied: false },
        savedTitle,
      }),
    ).toBe("quant");
    expect(savedPaneTitle({ agent: { name: "claude-2" }, savedTitle })).toBe(
      "quant",
    );
    expect(savedPaneTitle({ savedTitle })).toBe("quant");
    expect(savedPaneTitle({})).toBeUndefined();
  });

  it("includes a differing effective title in pane diagnostics without duplication", () => {
    expect(paneTitleTooltip("Review auth", "fix-live · local · /repo")).toBe(
      "Review auth — fix-live · local · /repo",
    );
    expect(paneTitleTooltip("fix-live", "fix-live · local · /repo")).toBe(
      "fix-live · local · /repo",
    );
  });
});
