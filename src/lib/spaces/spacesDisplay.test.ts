import { describe, expect, it } from "vitest";
import { resolveAgentState } from "@/lib/agents/agentStateModel";
import { compareUnopenedAgents, latestAgentActivity } from "@/lib/spaces/spacesDisplay";
import { SPACES_STATUS_RANK } from "@/lib/spaces/spacesViewOptions";

describe("resolveAgentState", () => {
  it("prefers hmux semantic state over heuristic", () => {
    expect(
      resolveAgentState({
        heuristic: "waiting",
        hmux: { lifecycle: "running", activity: "waiting", attention: "approval_required" },
      }),
    ).toBe("blocked");
  });

  it("uses presentation lifecycle while no Host projection exists", () => {
    expect(
      resolveAgentState({
        heuristic: "working",
      }),
    ).toBe("working");
  });
});

describe("compareUnopenedAgents", () => {
  const base = { name: "a" };
  it("puts what asks something of the person first: a wait, then a result nobody read", () => {
    const unreadWaiting = { ...base, unread: true, state: "waiting" as const };
    const readWorking = { ...base, unread: false, state: "working" as const };
    // A result nobody read goes above an agent that asks nothing, whatever
    // its rank.
    expect(compareUnopenedAgents(unreadWaiting, readWorking)).toBeLessThan(0);
    // A wait is open until it is answered: it stands above the result.
    for (const state of ["blocked", "input", "error", "signedOut"] as const) {
      const waits = { ...base, unread: false, state, name: "b" };
      expect(compareUnopenedAgents(waits, unreadWaiting), state).toBeLessThan(0);
    }
  });

  it("ranks attention above working", () => {
    expect(SPACES_STATUS_RANK.blocked).toBeLessThan(SPACES_STATUS_RANK.input);
    expect(SPACES_STATUS_RANK.signedOut).toBeLessThan(SPACES_STATUS_RANK.input);
    expect(SPACES_STATUS_RANK.input).toBeLessThan(SPACES_STATUS_RANK.working);
    expect(SPACES_STATUS_RANK.exited).toBeLessThan(SPACES_STATUS_RANK.unknown);
    const blocked = { ...base, unread: false, state: "blocked" as const };
    const working = { ...base, unread: false, state: "working" as const, name: "b" };
    expect(compareUnopenedAgents(blocked, working)).toBeLessThan(0);
  });

  // The checkpoint tiebreak retired with the feature (2026-08-27): ties fall
  // through to the stable name order.
  it("breaks ties by name", () => {
    const first = { unread: false, state: "waiting" as const, name: "a" };
    const second = { unread: false, state: "waiting" as const, name: "b" };
    expect(compareUnopenedAgents(first, second)).toBeLessThan(0);
  });
});

describe("unopened agent activity presentation", () => {
  it("keeps the activity text aligned with its timestamp", () => {
    const prompt = { text: "prompt", at: 20 };

    expect(latestAgentActivity(undefined)).toBeUndefined();
    expect(latestAgentActivity(prompt)).toBe(prompt);
  });
});
