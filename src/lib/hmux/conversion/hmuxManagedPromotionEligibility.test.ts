import { describe, expect, it } from "vitest";
import {
  hmuxManagedPromotionAvailability,
  hmuxSessionsConvertHere,
  type HmuxManagedPromotionCandidate,
} from "@/lib/hmux/conversion/hmuxManagedPromotionEligibility";
import { sessionRuntimeDisplayState } from "@/lib/sessions/runtime/sessionRuntimeDisplayState";
import type { Project } from "@/types";

const project = {
  id: "project-1",
  name: "HebbianIDE",
  path: "/repo",
  kind: "local",
  isRepo: true,
} satisfies Project;

const candidate = {
  kind: "term",
  runtime: "hmux_standalone_v1",
  provider: "codex",
  displayState: "waiting",
  cwd: "/repo/.worktrees/agent-a",
} satisfies HmuxManagedPromotionCandidate;

it("converts no session on Windows yet", () => {
  expect(hmuxSessionsConvertHere("windows")).toBe(false);
  expect(hmuxSessionsConvertHere("macos")).toBe(true);
  expect(hmuxSessionsConvertHere("linux")).toBe(true);
});

describe("hmuxManagedPromotionAvailability", () => {
  it("offers only an idle local standalone supported pane with one owning project", () => {
    expect(hmuxManagedPromotionAvailability(candidate, [project])).toBe(
      "eligible",
    );
    expect(
      hmuxManagedPromotionAvailability(
        {
          ...candidate,
          runtime: "hmux_managed_v1",
          workspaceId: "dure-local-shells-v1",
        } as HmuxManagedPromotionCandidate,
        [project],
      ),
    ).toBe("eligible");
    expect(
      hmuxManagedPromotionAvailability(
        {
          ...candidate,
          runtime: "hmux_managed_v1",
          workspaceId: "managed-agent-workspace",
        } as HmuxManagedPromotionCandidate,
        [project],
      ),
    ).toBe("hidden");
    expect(
      hmuxManagedPromotionAvailability(
        { ...candidate, hostId: "ssh-1" },
        [project],
      ),
    ).toBe("hidden");
  });

  it("defers working, attention, and not-yet-observed sessions without mutation", () => {
    expect(
      hmuxManagedPromotionAvailability(
        { ...candidate, displayState: "working" },
        [project],
      ),
    ).toBe("working");
    expect(
      hmuxManagedPromotionAvailability(
        { ...candidate, displayState: "blocked" },
        [project],
      ),
    ).toBe("attention_required");
    expect(
      hmuxManagedPromotionAvailability(
        { ...candidate, displayState: undefined },
        [project],
      ),
    ).toBe("not_ready");
  });

  it("keeps a provider that waits for a person, as the Host reports it, from converting", () => {
    const running = { lifecycle: "running", activity: "waiting" } as const;
    const waits = {
      question: { ...running, attention: "input_required" },
      "sign-in": { ...running, attention: "input_required", startupGate: "login" },
      approval: { ...running, attention: "approval_required" },
      error: { ...running, attention: "error" },
    } as const;
    for (const [wait, runtime] of Object.entries(waits)) {
      expect(
        hmuxManagedPromotionAvailability(
          { ...candidate, displayState: sessionRuntimeDisplayState(runtime) },
          [project],
        ),
        wait,
      ).toBe("attention_required");
    }
    expect(
      hmuxManagedPromotionAvailability(
        {
          ...candidate,
          displayState: sessionRuntimeDisplayState({ ...running, attention: "none" }),
        },
        [project],
      ),
    ).toBe("eligible");
  });

  it("keeps a provider whose ended turn left work running from converting (#2886)", () => {
    // The turn is over and reads waiting, but converting would stop the
    // shell, subagent or scheduled prompt it left.
    const left = {
      lifecycle: "running",
      activity: "working",
      attention: "none",
      backgroundWork: true,
    } as const;
    for (const runtime of [left, { ...left, scheduledOnly: true }]) {
      expect(sessionRuntimeDisplayState(runtime)).toBe("waiting");
      expect(
        hmuxManagedPromotionAvailability(
          {
            ...candidate,
            displayState: sessionRuntimeDisplayState(runtime),
            busy: runtime.activity === "working",
          },
          [project],
        ),
      ).toBe("working");
    }
  });

  it("shares reviewed provider support and explains unsupported providers", () => {
    expect(
      hmuxManagedPromotionAvailability(
        { ...candidate, provider: "claude" },
        [project],
      ),
    ).toBe("eligible");
    expect(
      hmuxManagedPromotionAvailability(
        { ...candidate, provider: "kimi" },
        [project],
      ),
    ).toBe("hidden");
  });

  it("rejects ambiguous project ownership", () => {
    expect(
      hmuxManagedPromotionAvailability(candidate, [
        project,
        { ...project, id: "project-2", name: "duplicate" },
      ]),
    ).toBe("project_ambiguous");
    expect(hmuxManagedPromotionAvailability(candidate, [])).toBe(
      "project_not_found",
    );
  });
});
