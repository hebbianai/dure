import { describe, expect, it } from "vitest";
import {
  DEPLOY_ACTIONS,
  DEFAULT_DEPLOY_POLICY,
  decideDevDeploy,
} from "./dev-deploy-policy.mjs";

const quiet = {
  currentHead: "aaa",
  targetHead: "bbb",
  targetAgeMs: 10 * 60_000,
  userIdleSeconds: 600,
  paneInputAgeMs: 10 * 60_000,
};

describe("decideDevDeploy", () => {
  it("does nothing at the target already, which folds a burst of landings into one deploy", () => {
    const decision = decideDevDeploy({ ...quiet, currentHead: "bbb" });
    expect(decision.action).toBe(DEPLOY_ACTIONS.SKIP);
  });

  it("does not restart even with force when there is nothing to move to", () => {
    const decision = decideDevDeploy({ ...quiet, currentHead: "bbb", force: true });
    expect(decision.action).toBe(DEPLOY_ACTIONS.SKIP);
  });

  it("does not skip a selected backend action after HEAD reaches the target", () => {
    const decision = decideDevDeploy({
      ...quiet,
      currentHead: "bbb",
      force: true,
      impact: { kind: "backend_rebuild", backendChanged: true },
    });
    expect(decision.action).toBe(DEPLOY_ACTIONS.DEPLOY);
  });

  it("deploys at a quiet boundary", () => {
    expect(decideDevDeploy(quiet).action).toBe(DEPLOY_ACTIONS.DEPLOY);
  });

  // 30분 사이 boot 11회를 만든 원인: 커밋마다 즉시 옮겼다.
  it("waits for main to settle after a landing", () => {
    const decision = decideDevDeploy({ ...quiet, targetAgeMs: 5_000, pendingCommits: 4 });
    expect(decision.action).toBe(DEPLOY_ACTIONS.DEFER);
    expect(decision.reason).toMatch(/coalesce/);
    expect(decision.reason).toMatch(/4 commit/);
  });

  it("waits when the person just typed", () => {
    const decision = decideDevDeploy({ ...quiet, userIdleSeconds: 3 });
    expect(decision.action).toBe(DEPLOY_ACTIONS.DEFER);
    expect(decision.reason).toMatch(/user active/);
  });

  it("waits after recent pane input, so a working session is not cut off", () => {
    const decision = decideDevDeploy({ ...quiet, paneInputAgeMs: 2_000 });
    expect(decision.action).toBe(DEPLOY_ACTIONS.DEFER);
    expect(decision.reason).toMatch(/pane input/);
  });

  it("a signal it cannot observe does not block a deploy (null = unsupported)", () => {
    const decision = decideDevDeploy({
      currentHead: "aaa",
      targetHead: "bbb",
      targetAgeMs: null,
      userIdleSeconds: null,
      paneInputAgeMs: null,
    });
    expect(decision.action).toBe(DEPLOY_ACTIONS.DEPLOY);
  });

  // 시간이 됐다고 남의 입력을 끊는 건 이 이슈가 고치려는 바로 그 증상이다.
  it("never forces a deploy on its own while the person is active, however far behind", () => {
    const decision = decideDevDeploy({
      ...quiet,
      userIdleSeconds: 0,
      pendingCommits: 50,
    });
    expect(decision.action).toBe(DEPLOY_ACTIONS.DEFER);
    expect(decision.reason).toMatch(/50 commit/);
  });

  it("force deploys as explicit maintenance even while the person is active", () => {
    const decision = decideDevDeploy({
      ...quiet,
      userIdleSeconds: 0,
      targetAgeMs: 0,
      force: true,
    });
    expect(decision.action).toBe(DEPLOY_ACTIONS.DEPLOY);
    expect(decision.reason).toMatch(/maintenance/);
  });

  it("lets a caller override the policy one field at a time", () => {
    const decision = decideDevDeploy(
      { ...quiet, targetAgeMs: 20_000 },
      { quietWindowMs: 10_000 },
    );
    expect(decision.action).toBe(DEPLOY_ACTIONS.DEPLOY);
  });

  it("fails instead of skipping quietly when a head is missing", () => {
    expect(() => decideDevDeploy({ currentHead: "aaa" })).toThrow(/currentHead and targetHead/);
    expect(() => decideDevDeploy({ targetHead: "bbb" })).toThrow(/currentHead and targetHead/);
  });

  it("the default policy is wide enough to cover a real burst", () => {
    // 오늘 밤 실측: 커밋이 2~3분 간격으로 연달아 들어왔다.
    expect(DEFAULT_DEPLOY_POLICY.quietWindowMs).toBeGreaterThanOrEqual(60_000);
    expect(DEFAULT_DEPLOY_POLICY.minUserIdleSeconds).toBeGreaterThanOrEqual(30);
  });
});
