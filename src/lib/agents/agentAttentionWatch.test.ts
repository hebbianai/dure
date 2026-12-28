import { describe, expect, it } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import {
  type AgentAttentionSource,
  deriveAttentionResolution,
  installAgentAttentionWatch,
} from "@/lib/agents/agentAttentionWatch";
import { useStore } from "@/store";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { agentFixture } from "@/test/agentFixtures";
import {
  type AgentDisplayState,
  SIGN_OUT_RECOVERY_GRACE_MS,
} from "@/lib/agents/agentStateModel";

const src = (
  agentId: string,
  tiers: Partial<AgentAttentionSource["tiers"]>,
): AgentAttentionSource => ({
  agentId,
  sessionId: `sess-${agentId}`,
  seatKey: `sess-${agentId}`,
  tiers: { heuristic: "waiting", ...tiers },
});

const prev = (entries: Record<string, AgentDisplayState>) => new Map(Object.entries(entries));

describe("deriveAttentionResolution", () => {
  it("baselines first observation without bumping (boot replay suppression)", () => {
    const r = deriveAttentionResolution(
      new Map(),
      [
        src("a", { heuristic: "waiting" }),
        src("b", {
          heuristic: "waiting",
          hmux: { lifecycle: "running", activity: "waiting", attention: "approval_required" },
        }),
      ],
      {},
      { baseline: true },
    );
    expect(r.displayStates.a).toBe("waiting");
    expect(r.bumps).toEqual([]);
  });

  it("bumps a session adopted mid-run that is already blocked (baseline 아님)", () => {
    const r = deriveAttentionResolution(
      new Map(),
      [
        src("a", {
          heuristic: "waiting",
          hmux: { lifecycle: "running", activity: "waiting", attention: "approval_required" },
        }),
      ],
      {},
    );
    expect(r.bumps).toEqual([{ agentId: "a", kind: "approval" }]);
  });

  it("resolves a usage-limit stop to limit with failure episode kind and does not re-bump when limitReached arrives (#4724)", () => {
    const error = {
      terminalEpoch: "epoch-1",
      lifecycle: "running",
      activity: "waiting",
      attention: "error",
      attentionId: "err-1",
    } as const;
    const direct = deriveAttentionResolution(
      prev({ a: "working" }),
      [src("a", { hmux: { ...error, turnFailure: "usage_limit" } })],
      {},
    );
    expect(direct.displayStates.a).toBe("limit");
    expect(direct.bumps).toEqual([
      { agentId: "a", kind: "failure", eventId: "hmux:sess-a:epoch-1:attention:err-1" },
    ]);
    // An unnamed error followed by a matching backend limitReached upgrades
    // the display state to limit without raising a second episode.
    const first = deriveAttentionResolution(
      prev({ b: "working" }),
      [src("b", { hmux: error })],
      {},
    );
    expect(first.displayStates.b).toBe("error");
    expect(first.bumps).toHaveLength(1);
    const upgraded = deriveAttentionResolution(
      prev({ b: first.displayStates.b }),
      [
        src("b", {
          hmux: error,
          limitReached: { terminalEpoch: "epoch-1", attentionId: "err-1" },
        }),
      ],
      {},
      { approvalSignatures: first.approvalSignatures },
    );
    expect(upgraded.displayStates.b).toBe("limit");
    expect(upgraded.bumps).toEqual([]);
  });

  /** #3928: the lists show the failure again once the backend says that the
   * agent rests; the session itself ended. */
  it("tells of nothing when a failed agent's session ends, and keeps since when it waits", () => {
    const exited = { lifecycle: "exited", activity: "waiting", attention: "none" } as const;
    const r = deriveAttentionResolution(prev({ a: "error" }), [src("a", { hmux: exited })], {}, {
      waitingSince: new Map([["a", 5]]),
      nowMs: 9,
    });
    expect(r.displayStates.a).toBe("exited");
    expect(r.bumps).toEqual([]);
    expect(r.waitingSince.get("a")).toBe(5);
    // Woken, what it asks first is a new wait.
    const asks = { lifecycle: "running", activity: "waiting", attention: "approval_required", attentionId: "b" } as const;
    const woken = deriveAttentionResolution(prev({ a: "exited" }), [src("a", { hmux: asks })], {}, {
      waitingSince: r.waitingSince,
      nowMs: 10,
    });
    expect(woken.bumps).toMatchObject([{ agentId: "a", kind: "approval" }]);
    expect(woken.waitingSince.get("a")).not.toBe(5);
  });

  it("suppresses re-notify for the same pending approval across working flaps", () => {
    const pending = {
      terminalEpoch: "terminal-a",
      lifecycle: "running",
      activity: "waiting",
      attention: "approval_required",
      attentionId: "approval-a",
    } as const;
    // 승인 #1
    const first = deriveAttentionResolution(
      prev({ a: "working" }),
      [src("a", { heuristic: "waiting", hmux: pending })],
      {},
    );
    expect(first.bumps).toHaveLength(1);
    // 출력 플랩으로 working 인터루드 → 다시 blocked: 같은 서명이라 무음
    const flap = deriveAttentionResolution(
      prev({ a: "working" }),
      [src("a", { heuristic: "waiting", hmux: pending })],
      {},
      { approvalSignatures: first.approvalSignatures },
    );
    expect(flap.bumps).toEqual([]);
    // 사용자가 입력(armed)하면 서명이 무효 — 다음 승인은 새 사건
    const afterInput = deriveAttentionResolution(
      prev({ a: "working" }),
      [src("a", { heuristic: "waiting", hmux: pending })],
      { "sess-a": true },
      { approvalSignatures: first.approvalSignatures },
    );
    expect(afterInput.bumps).toHaveLength(1);
  });

  it("drops an unconsumed arm when the session exits (유령 완료 알림 방지)", () => {
    const r = deriveAttentionResolution(
      prev({ a: "working" }),
      [src("a", { heuristic: "exited" })],
      { "sess-a": true },
    );
    expect(r.bumps).toEqual([]);
    expect(r.consumedArms).toEqual(["sess-a"]);
  });

  it.each([false, true])("opens a failure episode on a Host error (armed %s)", (armed) => {
    const r = deriveAttentionResolution(
      prev({ a: "working" }),
      [
        src("a", {
          heuristic: "waiting",
          hmux: { lifecycle: "running", activity: "waiting", attention: "error" },
        }),
      ],
      armed ? { "sess-a": true } : {},
    );
    expect(r.bumps).toEqual([{ agentId: "a", kind: "failure" }]);
    expect(r.consumedArms).toEqual([]);
  });

  it("uses the Host attention id for replay-safe blocked delivery", () => {
    const r = deriveAttentionResolution(
      prev({ a: "working" }),
      [
        src("a", {
          heuristic: "waiting",
          hmux: {
            terminalEpoch: "terminal-7",
            lifecycle: "running",
            activity: "waiting",
            attention: "approval_required",
            attentionId: "approval-3",
          },
        }),
      ],
      {},
    );
    expect(r.bumps).toEqual([
      {
        agentId: "a",
        kind: "approval",
        eventId: "hmux:sess-a:terminal-7:attention:approval-3",
      },
    ]);
  });

  it("classifies hmux input_required as its own input kind (질문이지 승인도 완료도 아니다)", () => {
    const r = deriveAttentionResolution(
      prev({ a: "working" }),
      [
        src("a", {
          heuristic: "waiting",
          hmux: { lifecycle: "running", activity: "waiting", attention: "input_required" },
        }),
      ],
      { "sess-a": true },
    );
    expect(r.displayStates.a).toBe("input");
    expect(r.bumps).toEqual([{ agentId: "a", kind: "input" }]);
    expect(r.consumedArms).toEqual(["sess-a"]);
  });

  it("names a sign-out as its own signIn kind, once per episode", () => {
    const signedOut = src("a", {
      heuristic: "waiting",
      hmux: {
        lifecycle: "running",
        activity: "waiting",
        attention: "input_required",
        attentionId: "attention-7",
        startupGate: "login",
      },
    });
    const r = deriveAttentionResolution(prev({ a: "working" }), [signedOut], { "sess-a": true });
    expect(r.displayStates.a).toBe("signedOut");
    expect(r.bumps).toEqual([
      expect.objectContaining({ agentId: "a", kind: "signIn" }),
    ]);
    const again = deriveAttentionResolution(prev({ a: "signedOut" }), [signedOut], {});
    expect(again.bumps).toEqual([]);
  });

  it("opens a sign-in episode after any other wait for a person", () => {
    for (const before of ["blocked", "input", "error"] as const) {
      const r = deriveAttentionResolution(
        prev({ a: before }),
        [
          src("a", {
            heuristic: "waiting",
            hmux: {
              lifecycle: "running",
              activity: "waiting",
              attention: "input_required",
              attentionId: "attention-9",
              startupGate: "login",
            },
          }),
        ],
        {},
      );
      expect(r.displayStates.a).toBe("signedOut");
      expect(r.bumps, before).toEqual([
        expect.objectContaining({ agentId: "a", kind: "signIn" }),
      ]);
    }
  });

  it("calls nobody for sign-outs recovery moves, however many share the login", () => {
    const signedOut = (agentId: string) =>
      src(agentId, {
        hmux: {
          terminalEpoch: "epoch-1",
          lifecycle: "running",
          activity: "waiting",
          attention: "input_required",
          attentionId: `sign-in-${agentId}`,
          startupGate: "login",
        },
        signedOutSwitch: { terminalEpoch: "epoch-1" },
      });
    const agents = ["a", "b", "c"];
    const moving = deriveAttentionResolution(
      prev({ a: "working", b: "working", c: "working" }),
      agents.map(signedOut),
      {},
      { nowMs: 1_000 },
    );
    expect(moving.bumps).toEqual([]);
    expect(moving.displayStates).toEqual({ a: "connecting", b: "connecting", c: "connecting" });
    // Their rows say why they are connecting.
    expect(moving.switchingAccount).toEqual({ a: true, b: true, c: true });
    expect(moving.waitingSince.size).toBe(0);
    // Recovery gives up on one of them: that one becomes the person's, now.
    const gaveUp = {
      ...signedOut("b"),
      tiers: {
        ...signedOut("b").tiers,
        signedOutSwitch: { terminalEpoch: "epoch-1", stoppedAttentionId: "sign-in-b" },
      },
    };
    const r = deriveAttentionResolution(
      new Map(Object.entries(moving.displayStates)),
      [signedOut("a"), gaveUp, signedOut("c")],
      {},
      { nowMs: 2_000, waitingSince: moving.waitingSince },
    );
    expect(r.bumps).toEqual([
      expect.objectContaining({ agentId: "b", kind: "signIn", observedAtMs: 2_000 }),
    ]);
    expect(r.waitingSince).toEqual(new Map([["b", 2_000]]));
    expect(r.switchingAccount).toEqual({ a: true, c: true });
  });

  /** #976 review: a listing is a promise until recovery takes the episode. */
  it("gives a sign-out recovery has not taken one grace, then calls the person", () => {
    const signedOut = (attentionId: string) =>
      src("a", {
        hmux: {
          terminalEpoch: "epoch-1",
          lifecycle: "running",
          activity: "waiting",
          attention: "input_required",
          attentionId,
          startupGate: "login",
        },
        signedOutSwitch: { terminalEpoch: "epoch-1" },
      });
    const first = deriveAttentionResolution(
      prev({ a: "working" }),
      [signedOut("sign-in-1")],
      {},
      { nowMs: 1_000 },
    );
    expect(first.displayStates.a).toBe("connecting");
    expect(first.switchingAccount).toEqual({ a: true });
    expect(first.recheckAtMs).toBe(1_000 + SIGN_OUT_RECOVERY_GRACE_MS);
    // The grace runs from when this window first saw the episode.
    const during = deriveAttentionResolution(
      new Map(Object.entries(first.displayStates)),
      [signedOut("sign-in-1")],
      {},
      { nowMs: 20_000, episodesSeen: first.episodesSeen },
    );
    expect(during.displayStates.a).toBe("connecting");
    expect(during.recheckAtMs).toBe(1_000 + SIGN_OUT_RECOVERY_GRACE_MS);
    const ended = deriveAttentionResolution(
      new Map(Object.entries(during.displayStates)),
      [signedOut("sign-in-1")],
      {},
      { nowMs: 1_000 + SIGN_OUT_RECOVERY_GRACE_MS, episodesSeen: during.episodesSeen },
    );
    expect(ended.displayStates.a).toBe("signedOut");
    expect(ended.switchingAccount).toEqual({});
    expect(ended.recheckAtMs).toBeUndefined();
    expect(ended.bumps).toEqual([
      expect.objectContaining({ agentId: "a", kind: "signIn" }),
    ]);
    // A later episode gets its own grace.
    const later = deriveAttentionResolution(
      new Map(Object.entries(ended.displayStates)),
      [signedOut("sign-in-2")],
      {},
      { nowMs: 100_000, episodesSeen: ended.episodesSeen },
    );
    expect(later.displayStates.a).toBe("connecting");
    expect(later.recheckAtMs).toBe(100_000 + SIGN_OUT_RECOVERY_GRACE_MS);
  });

  /** #4529: only its backend tells a fault that passes from one that lasts. */
  describe("a failed turn its backend may go on after", () => {
    const failed = (tiers: Partial<AgentAttentionSource["tiers"]> = {}, turnFailure = "provider_error") =>
      src("a", {
        hmux: {
          terminalEpoch: "epoch-1",
          lifecycle: "running",
          activity: "waiting",
          attention: "error",
          attentionId: "cut-1",
          turnFailure: turnFailure as "provider_error",
        },
        faultOver: null,
        ...tiers,
      });
    const over = { terminalEpoch: "epoch-1", attentionId: "cut-1", outcome: "lasts" as const };
    const look = (
      source: AgentAttentionSource,
      nowMs = 1_000,
      before?: ReturnType<typeof deriveAttentionResolution>,
    ) =>
      deriveAttentionResolution(
        before ? new Map(Object.entries(before.displayStates)) : prev({ a: "working" }),
        [source],
        {},
        { nowMs, episodesSeen: before?.episodesSeen },
      );

    it("calls nobody while it is not said, nor while the backend goes on", () => {
      const first = look(failed());
      expect(first).toMatchObject({ displayStates: { a: "waiting" }, bumps: [], faultsHeld: ["a"] });
      expect(first.recheckAtMs).toBe(6_000);
      const waits = look(failed({ continuesAtMs: 60_000 }), 1_000 + SIGN_OUT_RECOVERY_GRACE_MS, first);
      expect(waits).toMatchObject({ displayStates: { a: "waiting" }, bumps: [], faultsHeld: [] });
      const gaveUp = look(failed(), 300_000, waits);
      expect(gaveUp.displayStates.a).toBe("error");
      expect(gaveUp.bumps).toEqual([expect.objectContaining({ agentId: "a", kind: "failure" })]);
    });

    it("calls the person once the backend says it lasts, or said nothing in its time", () => {
      const first = look(failed());
      for (const after of [
        look(failed({ faultOver: over }), 2_000, first),
        look(failed(), 1_000 + SIGN_OUT_RECOVERY_GRACE_MS, first),
        // An earlier error's end says nothing of this one.
        look(failed({ faultOver: { ...over, attentionId: "cut-0" } }), 1_000 + SIGN_OUT_RECOVERY_GRACE_MS, first),
      ]) {
        expect(after).toMatchObject({ displayStates: { a: "error" }, faultsHeld: [] });
        expect(after.bumps).toHaveLength(1);
      }
      expect(look(failed({ faultOver: { ...over, attentionId: "cut-0" } })).displayStates.a).toBe("waiting");
    });

    it("shows the error the person left it stopped at, and calls nobody", () => {
      const left = look(failed({ faultOver: { ...over, outcome: "left" } }), 2_000, look(failed()));
      expect(left).toMatchObject({ displayStates: { a: "error" }, bumps: [] });
    });

    it("calls nobody again for an error that was there as the window opened", () => {
      const opened = deriveAttentionResolution(
        prev({}),
        [{ ...failed({ faultOver: undefined }), recoveryUnknown: true }],
        {},
        { baseline: true, nowMs: 1_000 },
      );
      expect(opened.displayStates.a).toBe("error");
      // Its backend answers before it looked at that error, then says it lasts.
      const answered = look(failed(), 2_000, opened);
      expect(answered).toMatchObject({ displayStates: { a: "error" }, bumps: [], faultsHeld: [] });
      expect(look(failed({ faultOver: over }), 3_000, answered).bumps).toEqual([]);
      // One it still goes on after reads as waiting, and calls once it gave up.
      const waits = look(failed({ continuesAtMs: 60_000 }), 3_000, answered);
      expect(waits.displayStates.a).toBe("waiting");
      expect(look(failed({ faultOver: over }), 90_000, waits).bumps).toHaveLength(1);
    });

    it("calls nobody from when the agent was told to go on until its turn starts", () => {
      const waits = look(failed({ continuesAtMs: 60_000 }), 60_000, look(failed()));
      const told = look(failed({ faultOver: { ...over, outcome: "went_on" } }), 61_000, waits);
      expect(told).toMatchObject({ displayStates: { a: "waiting" }, bumps: [], faultsHeld: ["a"] });
      expect(told.recheckAtMs).toBe(66_000);
      // Its backend went away meanwhile: the window ends the hold by itself.
      const silent = look(failed({ faultOver: { ...over, outcome: "went_on" } }), 136_000, told);
      expect(silent).toMatchObject({ displayStates: { a: "error" }, faultsHeld: [] });
      expect(silent.bumps).toHaveLength(1);
      expect(look(failed({ faultOver: { ...over, outcome: "went_on" } }), 137_000, silent).bumps).toEqual([]);
      // Another error of that turn is its own.
      const other = failed({ faultOver: { ...over, attentionId: "cut-0", outcome: "went_on" } }, "usage_limit");
      expect(look(other, 62_000, told).displayStates.a).toBe("limit");
    });

    it("holds an error whose backend has not answered for the agent yet", () => {
      const unknown = look({ ...failed({ faultOver: undefined }), recoveryUnknown: true });
      expect(unknown).toMatchObject({ bumps: [], heldEpisodes: ["a"] });
      const known = deriveAttentionResolution(prev({ a: "working" }), [failed()], {}, {
        nowMs: 2_000,
        episodesSeen: unknown.episodesSeen,
      });
      expect(known).toMatchObject({ displayStates: { a: "waiting" }, bumps: [] });
    });

    it("holds back no other error, nor one of a backend that repairs none", () => {
      expect(look(failed({}, "usage_limit")).displayStates.a).toBe("limit");
      expect(look(failed({ faultOver: undefined })).bumps).toHaveLength(1);
    });

    it("holds a Claude terminal_dialog episode until recovery classifies it as a limit or rules it out (#4724)", () => {
      const dialog = (tiers: Partial<AgentAttentionSource["tiers"]> = {}) =>
        src("a", {
          hmux: {
            terminalEpoch: "epoch-1",
            lifecycle: "running",
            activity: "waiting",
            attention: "input_required",
            attentionId: "dialog-1",
            inputReason: "terminal_dialog",
          },
          faultOver: null,
          ...tiers,
        });
      // While recovery has not decided, display stays amber ("input") and the
      // generic question alert is held back while recovery is polled.
      const held = look(dialog(), 1_000);
      expect(held).toMatchObject({
        displayStates: { a: "input" },
        bumps: [],
        heldEpisodes: ["a"],
        faultsHeld: ["a"],
      });
      expect(held.recheckAtMs).toBe(6_000);

      // Confirmed as a limit dialog -> resolves "limit" and emits a failure
      // episode (which the notifier routes through ownsLimit).
      const limited = deriveAttentionResolution(
        prev({ a: "working" }),
        [
          dialog({
            limitReached: {
              terminalEpoch: "epoch-1",
              attentionId: "dialog-1",
            },
          }),
        ],
        {},
        { nowMs: 2_000, episodesSeen: held.episodesSeen },
      );
      expect(limited.displayStates.a).toBe("limit");
      expect(limited.bumps).toEqual([
        expect.objectContaining({ agentId: "a", kind: "failure" }),
      ]);

      // Confirmed NOT a limit dialog (NeverALimit -> outcome: "lasts") ->
      // releases the normal input question alert at once.
      const ruledOut = deriveAttentionResolution(
        prev({ a: "working" }),
        [
          dialog({
            faultOver: {
              terminalEpoch: "epoch-1",
              attentionId: "dialog-1",
              outcome: "lasts",
            },
          }),
        ],
        {},
        { nowMs: 2_000, episodesSeen: held.episodesSeen },
      );
      expect(ruledOut.displayStates.a).toBe("input");
      expect(ruledOut.bumps).toEqual([
        expect.objectContaining({ agentId: "a", kind: "input" }),
      ]);

      // Fails open after SIGN_OUT_RECOVERY_GRACE_MS (45 s) if recovery never answers.
      const timedOut = deriveAttentionResolution(
        prev({ a: "working" }),
        [dialog()],
        {},
        { nowMs: 1_000 + SIGN_OUT_RECOVERY_GRACE_MS, episodesSeen: held.episodesSeen },
      );
      expect(timedOut.bumps).toEqual([
        expect.objectContaining({ agentId: "a", kind: "input" }),
      ]);

      // A provider whose backend does not classify Claude limit dialogs
      // (faultOver === undefined) alerts immediately.
      const otherProvider = look(dialog({ faultOver: undefined }), 1_000);
      expect(otherProvider.bumps).toEqual([
        expect.objectContaining({ agentId: "a", kind: "input" }),
      ]);
    });
  });

  /** #976 review: not known is not "no move". */
  it("holds a sign-out's episode while the agent's recovery facts are not known", () => {
    const host = {
      terminalEpoch: "epoch-1",
      lifecycle: "running" as const,
      activity: "waiting" as const,
      attention: "input_required" as const,
      attentionId: "sign-in-1",
      startupGate: "login" as const,
    };
    const held = deriveAttentionResolution(
      prev({ a: "working" }),
      [{ ...src("a", { hmux: host }), recoveryUnknown: true }],
      {},
      { nowMs: 1_000 },
    );
    expect(held.displayStates.a).toBe("signedOut");
    expect(held.bumps).toEqual([]);
    expect(held.heldEpisodes).toEqual(["a"]);
    // A first round sets baselines and holds nothing.
    const baseline = deriveAttentionResolution(
      prev({}),
      [{ ...src("a", { hmux: host }), recoveryUnknown: true }],
      {},
      { baseline: true },
    );
    expect(baseline.heldEpisodes).toEqual([]);
  });

  it("says nothing about a move for an agent that is only starting or has exited", () => {
    const move = { signedOutSwitch: { terminalEpoch: "epoch-1" } };
    const host = {
      terminalEpoch: "epoch-1",
      activity: "waiting" as const,
      attention: "input_required" as const,
      attentionId: "sign-in",
      startupGate: "login" as const,
    };
    const r = deriveAttentionResolution(
      prev({}),
      [
        src("starting", { hmux: { ...host, lifecycle: "starting" }, ...move }),
        src("exited", {
          hmux: { ...host, lifecycle: "running" },
          hmuxLiveness: "exited",
          ...move,
        }),
      ],
      {},
    );
    expect(r.displayStates).toEqual({ starting: "connecting", exited: "exited" });
    expect(r.switchingAccount).toEqual({});
  });

  it("announces a provider approval that replaces the Host's wait for a terminal dialog", () => {
    const running = { lifecycle: "running" as const, activity: "waiting" as const };
    const dialog = {
      ...running,
      attention: "input_required" as const,
      attentionId: "attention-5",
      inputReason: "terminal_dialog" as const,
    };
    const asked = { ...running, attention: "input_required" as const, attentionId: "attention-5" };
    const approval = {
      ...running,
      attention: "approval_required" as const,
      attentionId: "attention-9",
    };
    const raised = deriveAttentionResolution(
      prev({ a: "working" }),
      [src("a", { heuristic: "waiting", hmux: dialog })],
      {},
    );
    expect(raised.bumps).toEqual([{ agentId: "a", kind: "input" }]);
    const replaced = deriveAttentionResolution(
      prev({ a: "input" }),
      [src("a", { heuristic: "waiting", hmux: approval })],
      {},
      { approvalSignatures: raised.approvalSignatures },
    );
    expect(replaced.displayStates.a).toBe("blocked");
    expect(replaced.bumps).toEqual([{ agentId: "a", kind: "approval" }]);

    // A question the provider asked and then an approval stay one episode.
    const question = deriveAttentionResolution(
      prev({ a: "working" }),
      [src("a", { heuristic: "waiting", hmux: asked })],
      {},
    );
    const followed = deriveAttentionResolution(
      prev({ a: "input" }),
      [src("a", { heuristic: "waiting", hmux: approval })],
      {},
      { approvalSignatures: question.approvalSignatures },
    );
    expect(followed.bumps).toEqual([]);
  });

  it("announces a provider notice a switched Agent's new session opens on", () => {
    // An account switch or a recovery move replaces the session: a new
    // terminal epoch whose Host counts attentions from the start again.
    const notice = (terminalEpoch: string) => ({
      terminalEpoch,
      lifecycle: "running" as const,
      activity: "waiting" as const,
      attention: "input_required" as const,
      attentionId: "attention-1",
      inputReason: "terminal_dialog" as const,
    });
    const before = deriveAttentionResolution(
      prev({ a: "working" }),
      [src("a", { heuristic: "waiting", hmux: notice("terminal-old") })],
      {},
    );
    expect(before.bumps).toEqual([
      { agentId: "a", kind: "input", eventId: "hmux:sess-a:terminal-old:attention:attention-1" },
    ]);
    const moved = (tiers: Partial<AgentAttentionSource["tiers"]>) => ({
      ...src("a", tiers),
      sessionId: "sess-a-moved",
      seatKey: "sess-a-moved",
    });
    const moving = deriveAttentionResolution(
      prev({ a: "input" }),
      [
        moved({
          hmux: {
            terminalEpoch: "terminal-new",
            lifecycle: "starting",
            activity: "working",
            attention: "none",
          },
        }),
      ],
      {},
      { approvalSignatures: before.approvalSignatures },
    );
    expect(moving.displayStates.a).toBe("connecting");
    expect(moving.bumps).toEqual([]);
    const opened = deriveAttentionResolution(
      prev({ a: "connecting" }),
      [moved({ heuristic: "waiting", hmux: notice("terminal-new") })],
      {},
      { approvalSignatures: moving.approvalSignatures },
    );
    expect(opened.displayStates.a).toBe("input");
    expect(opened.bumps).toEqual([
      {
        agentId: "a",
        kind: "input",
        eventId: "hmux:sess-a-moved:terminal-new:attention:attention-1",
      },
    ]);
  });

  it("provider 사건發 input_required는 그대로 알린다 (턴 사실)", () => {
    const r = deriveAttentionResolution(
      prev({ a: "working" }),
      [
        src("a", {
          heuristic: "waiting",
          hmux: {
            lifecycle: "running",
            activity: "waiting",
            attention: "input_required",
            source: "provider_event",
          },
        }),
      ],
      {},
    );
    expect(r.displayStates.a).toBe("input");
    expect(r.bumps).toEqual([{ agentId: "a", kind: "input" }]);
  });

  it("does not infer completion from a presentation-only waiting transition", () => {
    const armed = deriveAttentionResolution(
      prev({ a: "working" }),
      [src("a", { heuristic: "waiting" })],
      { "sess-a": true },
    );
    expect(armed.bumps).toEqual([]);
    expect(armed.consumedArms).toEqual([]);
  });

  it("second approval in the same session bumps again (전이가 dedupe다)", () => {
    // 승인 #1 → 사용자가 승인 → working → 승인 #2: blocked→working→blocked.
    const again = deriveAttentionResolution(
      prev({ a: "working" }),
      [
        src("a", {
          heuristic: "waiting",
          hmux: { lifecycle: "running", activity: "waiting", attention: "approval_required" },
        }),
      ],
      {},
    );
    expect(again.bumps).toHaveLength(1);
    expect(again.bumps[0].kind).toBe("approval");
  });

  it("never bumps into exited (lifecycle 통지는 별도 경로)", () => {
    const r = deriveAttentionResolution(
      prev({ a: "working" }),
      [src("a", { heuristic: "exited" })],
      { "sess-a": true },
    );
    expect(r.displayStates.a).toBe("exited");
    expect(r.bumps).toEqual([]);
  });
});

describe("deriveAttentionResolution — host 완료 카운터(turnCompletedCount)", () => {
  const hmuxWaiting = (turnCompletedCount?: string) =>
    ({
      lifecycle: "running",
      activity: "waiting",
      attention: "none",
      ...(turnCompletedCount === undefined ? {} : { turnCompletedCount }),
    }) as const;
  const counts = (entries: Record<string, string>) =>
    new Map(Object.entries(entries));

  it("첫 관측은 기준선 — bump 없이 카운터만 기록한다", () => {
    const r = deriveAttentionResolution(
      prev({ a: "waiting" }),
      [src("a", { hmux: hmuxWaiting("2") })],
      {},
    );
    expect(r.bumps).toEqual([]);
    expect(r.turnCompletedCounts.get("a")).toBe("2");
  });

  it("카운터 증가는 armed와 무관하게 항상 done 에피소드다 (no-op 완료 포함)", () => {
    // waiting→waiting: 표시 전이가 전혀 없어도 카운터 증가로 잡힌다.
    const r = deriveAttentionResolution(
      prev({ a: "waiting" }),
      [src("a", { hmux: hmuxWaiting("3") })],
      {},
      { turnCompletedCounts: counts({ a: "2" }) },
    );
    expect(r.bumps).toEqual([{ agentId: "a", kind: "done" }]);
    expect(r.turnCompletedCounts.get("a")).toBe("3");
  });

  it("reads each agent's turn count, which the person reads through when they look", () => {
    const r = deriveAttentionResolution(
      prev({}),
      [
        src("a", { hmux: { ...hmuxWaiting("3"), terminalEpoch: "terminal-7" } }),
        // Without its generation a count says nothing to read through.
        src("b", { hmux: hmuxWaiting("2") }),
        src("c", { hmux: { ...hmuxWaiting(), terminalEpoch: "terminal-1" } }),
        src("d", { heuristic: "waiting" }),
      ],
      {},
      { baseline: true },
    );
    expect(r.turns).toEqual({ a: { terminalEpoch: "terminal-7", completed: 3 } });
    // A reading that drops out for a moment keeps the count it showed.
    const gap = deriveAttentionResolution(
      prev({ a: "waiting" }),
      [src("a", { heuristic: "waiting" })],
      {},
      { turns: r.turns },
    );
    expect(gap.turns).toEqual(r.turns);
  });

  it("Host terminal epoch와 완료 카운터로 replay-safe event id를 만든다", () => {
    const r = deriveAttentionResolution(
      prev({ a: "waiting" }),
      [
        src("a", {
          hmux: {
            ...hmuxWaiting("3"),
            terminalEpoch: "terminal-7",
          },
        }),
      ],
      {},
      { turnCompletedCounts: counts({ a: "2" }) },
    );
    expect(r.bumps).toEqual([
      {
        agentId: "a",
        kind: "done",
        eventId: "hmux:sess-a:terminal-7:turn:3",
      },
    ]);
  });

  it("증가 시 남은 arm을 소비한다", () => {
    const r = deriveAttentionResolution(
      prev({ a: "working" }),
      [src("a", { heuristic: "working", hmux: { ...hmuxWaiting("3"), activity: "working" } })],
      { "sess-a": true },
      { turnCompletedCounts: counts({ a: "2" }) },
    );
    expect(r.bumps).toEqual([{ agentId: "a", kind: "done" }]);
    expect(r.consumedArms).toEqual(["sess-a"]);
  });

  it("같은 라운드의 working→waiting(armed) 전이는 카운터 에피소드가 대표한다", () => {
    const r = deriveAttentionResolution(
      prev({ a: "working" }),
      [src("a", { hmux: hmuxWaiting("3") })],
      { "sess-a": true },
      { turnCompletedCounts: counts({ a: "2" }) },
    );
    // 이중 에피소드 금지: completion event 1건만.
    expect(r.bumps).toEqual([{ agentId: "a", kind: "done" }]);
  });

  it("같은 라운드의 blocked 전이는 별개 사건으로 함께 bump된다", () => {
    const r = deriveAttentionResolution(
      prev({ a: "working" }),
      [
        src("a", {
          hmux: { ...hmuxWaiting("3"), attention: "approval_required" },
        }),
      ],
      {},
      { turnCompletedCounts: counts({ a: "2" }) },
    );
    expect(r.bumps).toEqual([
      { agentId: "a", kind: "done" },
      { agentId: "a", kind: "approval" },
    ]);
  });

  it("변화 없음·감소(새 provider epoch)는 에피소드가 아니다 — 기준선 재설정", () => {
    const unchanged = deriveAttentionResolution(
      prev({ a: "waiting" }),
      [src("a", { hmux: hmuxWaiting("2") })],
      {},
      { turnCompletedCounts: counts({ a: "2" }) },
    );
    expect(unchanged.bumps).toEqual([]);
    const reset = deriveAttentionResolution(
      prev({ a: "waiting" }),
      [src("a", { hmux: hmuxWaiting("1") })],
      {},
      { turnCompletedCounts: counts({ a: "9" }) },
    );
    expect(reset.bumps).toEqual([]);
    expect(reset.turnCompletedCounts.get("a")).toBe("1");
  });

  it("자릿수가 다른 카운터도 10진 크기로 비교한다 (문자열 사전순 함정 방지)", () => {
    const r = deriveAttentionResolution(
      prev({ a: "waiting" }),
      [src("a", { hmux: hmuxWaiting("10") })],
      {},
      { turnCompletedCounts: counts({ a: "9" }) },
    );
    expect(r.bumps).toEqual([{ agentId: "a", kind: "done" }]);
  });

  it("exited에선 카운터가 늘어도 bump하지 않는다", () => {
    const r = deriveAttentionResolution(
      prev({ a: "working" }),
      [
        src("a", {
          heuristic: "exited",
          hmux: { ...hmuxWaiting("3"), lifecycle: "exited" },
        }),
      ],
      {},
      { turnCompletedCounts: counts({ a: "2" }) },
    );
    expect(r.bumps).toEqual([]);
  });

  it("tier가 잠시 빠져도 기준선을 유지하고, 사라진 에이전트는 정리한다", () => {
    // 관찰자 재접속 등으로 hmux tier가 한 라운드 비어도 기준선은 유지된다.
    const gap = deriveAttentionResolution(
      prev({ a: "waiting" }),
      [src("a", {})],
      {},
      { turnCompletedCounts: counts({ a: "2" }) },
    );
    expect(gap.turnCompletedCounts.get("a")).toBe("2");
    // 에이전트 자체가 사라지면 previousDisplay와 같은 수명으로 정리.
    const gone = deriveAttentionResolution(
      prev({ a: "waiting" }),
      [],
      {},
      { turnCompletedCounts: counts({ a: "2" }) },
    );
    expect(gone.turnCompletedCounts.has("a")).toBe(false);
  });

  it("baseline 라운드에선 증가처럼 보여도 bump하지 않는다", () => {
    const r = deriveAttentionResolution(
      new Map(),
      [src("a", { hmux: hmuxWaiting("3") })],
      {},
      { baseline: true, turnCompletedCounts: counts({ a: "2" }) },
    );
    expect(r.bumps).toEqual([]);
    expect(r.turnCompletedCounts.get("a")).toBe("3");
  });
});

describe("deriveAttentionResolution — observed wait and episode times", () => {
  const approval = {
    terminalEpoch: "terminal-a",
    lifecycle: "running",
    activity: "waiting",
    attention: "approval_required",
    attentionId: "approval-1",
  } as const;
  const since = (entries: Record<string, number>) => new Map(Object.entries(entries));
  const signed = (attentionId: string) =>
    new Map([["a", `hmux:terminal-a:approval_required:${attentionId}`]]);

  it("stamps a wait and its episode when it begins in front of the watcher", () => {
    const r = deriveAttentionResolution(
      prev({ a: "working" }),
      [src("a", { hmux: approval })],
      {},
      { nowMs: 1_000 },
    );
    expect(r.waitingSince.get("a")).toBe(1_000);
    expect(r.bumps).toEqual([
      expect.objectContaining({ agentId: "a", kind: "approval", observedAtMs: 1_000 }),
    ]);
  });

  it("keeps the start while the same prompt flaps through work or goes unobserved", () => {
    const waits = since({ a: 1_000 });
    const flap = deriveAttentionResolution(
      prev({ a: "blocked" }),
      [src("a", { hmux: { ...approval, activity: "working", attention: "none" } })],
      {},
      { nowMs: 2_000, waitingSince: waits, approvalSignatures: signed("approval-1") },
    );
    expect(flap.waitingSince.get("a")).toBe(1_000);
    const back = deriveAttentionResolution(
      prev({ a: "working" }),
      [src("a", { hmux: approval })],
      {},
      { nowMs: 3_000, waitingSince: flap.waitingSince, approvalSignatures: signed("approval-1") },
    );
    expect(back.bumps).toEqual([]);
    expect(back.waitingSince.get("a")).toBe(1_000);
    const unobserved = deriveAttentionResolution(
      prev({ a: "unknown" }),
      [src("a", { hmux: approval })],
      {},
      { nowMs: 4_000, waitingSince: waits, approvalSignatures: signed("approval-1") },
    );
    expect(unobserved.waitingSince.get("a")).toBe(1_000);
  });

  it("measures a new prompt afresh, and leaves one met after a gap untimed", () => {
    const answered = deriveAttentionResolution(
      prev({ a: "working" }),
      [src("a", { hmux: approval })],
      { "sess-a": true },
      { nowMs: 5_000, waitingSince: since({ a: 1_000 }), approvalSignatures: signed("approval-1") },
    );
    expect(answered.waitingSince.get("a")).toBe(5_000);
    const afterGap = deriveAttentionResolution(
      prev({ a: "unknown" }),
      [src("a", { hmux: { ...approval, attentionId: "approval-2" } })],
      {},
      { nowMs: 9_000, waitingSince: since({ a: 1_000 }), approvalSignatures: signed("approval-1") },
    );
    expect(afterGap.bumps).toHaveLength(1);
    expect(afterGap.bumps[0]).not.toHaveProperty("observedAtMs");
    expect(afterGap.waitingSince.has("a")).toBe(false);
  });

  it("never reads a wait already under way as just begun", () => {
    const boot = deriveAttentionResolution(
      new Map(),
      [src("a", { hmux: approval })],
      {},
      { baseline: true, nowMs: 1_000 },
    );
    expect(boot.waitingSince.has("a")).toBe(false);
    for (const before of [undefined, "unknown", "exited"] as const) {
      const r = deriveAttentionResolution(
        before === undefined ? new Map() : prev({ a: before }),
        [src("a", { hmux: approval })],
        {},
        { nowMs: 1_000 },
      );
      expect(r.bumps).toHaveLength(1);
      expect(r.waitingSince.has("a")).toBe(false);
    }
  });

  it("ends the wait when the agent rests, exits, restarts or disappears", () => {
    const waits = since({ a: 1_000, b: 1_000, c: 1_000, d: 1_000 });
    const r = deriveAttentionResolution(
      prev({ a: "blocked", b: "blocked", c: "blocked", d: "blocked" }),
      [
        src("a", { hmux: { ...approval, attention: "none" } }),
        src("b", { hmux: { ...approval, lifecycle: "exited" } }),
        src("c", { hmux: { ...approval, lifecycle: "starting" } }),
      ],
      {},
      { nowMs: 2_000, waitingSince: waits },
    );
    expect([...r.waitingSince.keys()]).toEqual([]);
  });

  it("times a finished turn only when the watcher saw it happen", () => {
    const counts = (count: string) => new Map([["a", count]]);
    const done = { ...approval, attention: "none", turnCompletedCount: "2" } as const;
    const live = deriveAttentionResolution(
      prev({ a: "working" }),
      [src("a", { hmux: done })],
      {},
      { nowMs: 7_000, turnCompletedCounts: counts("1") },
    );
    expect(live.bumps).toEqual([
      expect.objectContaining({ kind: "done", observedAtMs: 7_000 }),
    ]);
    const afterSleep = deriveAttentionResolution(
      prev({ a: "unknown" }),
      [src("a", { hmux: done })],
      {},
      { nowMs: 7_000, turnCompletedCounts: counts("1") },
    );
    expect(afterSleep.bumps).toHaveLength(1);
    expect(afterSleep.bumps[0]).not.toHaveProperty("observedAtMs");
  });
});

describe("installAgentAttentionWatch", () => {
  it("drops a removed Agent's attention records when it leaves the agent list", () => {
    const kept = agentFixture({ id: "agent-kept", sessionId: "session-kept" });
    const removed = agentFixture({ id: "agent-removed", sessionId: "session-removed" });
    useStore.setState({ agents: [kept, removed] });
    const stop = installAgentAttentionWatch();
    try {
      useAgentAttention.setState({
        readMarksKnown: { [kept.id]: true, [removed.id]: true },
        armedCompletions: { [kept.sessionId]: true, [removed.sessionId]: true },
      });
      useStore.setState({ agents: [kept] });
      const attention = useAgentAttention.getState();
      expect(Object.keys(attention.readMarksKnown)).toEqual([kept.id]);
      // Only the prune clears it: no recompute reads a session of no Agent.
      expect(attention.armedCompletions).not.toHaveProperty(removed.sessionId);
    } finally {
      stop();
    }
  });
});

describe("a request of an agent that another agent started goes to its lead first (#4149)", () => {
  const T0 = 1_000_000;
  const hmux = (patch: Partial<NonNullable<AgentAttentionSource["tiers"]["hmux"]>>) => ({
    terminalEpoch: "terminal-a",
    lifecycle: "running",
    activity: "waiting",
    attention: "none",
    ...patch,
  }) as NonNullable<AgentAttentionSource["tiers"]["hmux"]>;
  const asks = (attentionId: string, attentionSinceUnixMs?: number) =>
    hmux({ attention: "approval_required", attentionId, attentionSinceUnixMs });
  const working = hmux({ activity: "working" });

  /** The watcher round by round, carrying what one round hands the next. */
  function watcher(leadState: AgentDisplayState = "working", resting = false) {
    let state = leadState;
    let previous = new Map<string, AgentDisplayState>();
    let last: ReturnType<typeof deriveAttentionResolution> | undefined;
    const read = (
      worker: NonNullable<AgentAttentionSource["tiers"]["hmux"]>,
      nowMs: number,
      baseline = false,
      unseen = false,
    ) => {
      const lead = src("lead", {
        heuristic: undefined,
        ...(state === "unknown"
          ? { hmuxObserved: false }
          : {
              hmux: hmux(
                state === "exited"
                  ? { lifecycle: "exited" }
                  : state === "error"
                    ? { attention: "error", attentionId: "failure" }
                    : state === "signedOut"
                      ? { attention: "input_required", attentionId: "login", startupGate: "login" }
                      : { activity: "working" },
              ),
            }),
      });
      const r = deriveAttentionResolution(
        previous,
        [lead, { ...src("a", { heuristic: undefined, hmux: worker, ...(unseen ? { hmuxObserved: false } : {}) }), lead: { agentId: "lead", resting } }],
        {},
        { ...last, turns: undefined, baseline, nowMs },
      );
      last = r;
      previous = new Map(Object.entries(r.displayStates));
      for (const id of Object.keys(r.waitsForLead)) previous.set(id, "working");
      return { ...r, bumps: r.bumps.filter((bump) => bump.agentId === "a") };
    };
    return { read, leadIs: (next: AgentDisplayState) => (state = next) };
  }

  it("calls nobody for ten requests that are each answered after two seconds", () => {
    const { read } = watcher();
    read(working, T0, true);
    for (let turn = 0; turn < 10; turn += 1) {
      const at = T0 + turn * 3_000;
      const open = read(asks(`approval-${turn}`, at), at);
      expect(open.displayStates.a).toBe("blocked");
      expect(open.waitsForLead).toEqual({ a: true });
      expect(open.bumps).toEqual([]);
      const answered = read(working, at + 2_000);
      expect(answered.waitsForLead).toEqual({});
      expect(answered.bumps).toEqual([]);
      expect(answered.recheckAtMs).toBeUndefined();
    }
  });

  it("calls the person once, when the request has been open for 60 seconds", () => {
    const { read } = watcher();
    read(working, T0, true);
    expect(read(asks("approval-1", T0), T0).recheckAtMs).toBe(T0 + 60_000);
    const before = read(asks("approval-1", T0), T0 + 59_999);
    expect(before.waitsForLead).toEqual({ a: true });
    expect(before.bumps).toEqual([]);
    const due = read(asks("approval-1", T0), T0 + 60_000);
    expect(due.waitsForLead).toEqual({});
    expect(due.waitingSince.get("a")).toBe(T0);
    expect(due.bumps).toEqual([expect.objectContaining({ agentId: "a", kind: "approval" })]);
    expect(read(asks("approval-1", T0), T0 + 61_000).bumps).toEqual([]);
  });

  it("gives a request that follows directly its own 60 seconds", () => {
    const { read } = watcher();
    read(working, T0, true);
    read(asks("approval-1", T0), T0);
    const next = read(asks("approval-2", T0 + 50_000), T0 + 50_000);
    expect(next.recheckAtMs).toBe(T0 + 110_000);
    expect(read(asks("approval-2", T0 + 50_000), T0 + 60_000).bumps).toEqual([]);
    expect(read(asks("approval-2", T0 + 50_000), T0 + 110_000).bumps).toHaveLength(1);
  });

  it("counts from the Host's start when the window opens 40 seconds into a request", () => {
    const { read } = watcher();
    const opened = read(asks("approval-1", T0), T0 + 40_000, true);
    expect(opened.waitsForLead).toEqual({ a: true });
    expect(opened.recheckAtMs).toBe(T0 + 60_000);
    expect(read(asks("approval-1", T0), T0 + 60_000).bumps).toHaveLength(1);
  });

  it("counts from when this window saw a request begin, whatever a remote Host's clock says", () => {
    for (const since of [undefined, T0 + 3_600_000, T0 - 3_600_000]) {
      const { read } = watcher();
      read(working, T0 - 1_000, true);
      read(asks("approval-1", since), T0);
      expect(read(asks("approval-1", since), T0 + 59_000).bumps).toEqual([]);
      expect(read(asks("approval-1", since), T0 + 60_000).bumps).toHaveLength(1);
    }
  });

  it("counts a request already open from now when its Host's clock runs ahead", () => {
    const { read } = watcher();
    expect(read(asks("approval-1", T0 + 5_000), T0, true).recheckAtMs).toBe(T0 + 60_000);
  });

  it("leaves a request the person was called for with them when the lead recovers", () => {
    const { read, leadIs } = watcher("error");
    read(working, T0, true);
    expect(read(asks("approval-1", T0), T0).bumps).toHaveLength(1);
    leadIs("working");
    const after = read(asks("approval-1", T0), T0 + 5_000);
    expect(after.waitsForLead).toEqual({});
    expect(after.bumps).toEqual([]);
    // The next one goes to the lead again.
    expect(read(asks("approval-2", T0 + 6_000), T0 + 6_000).waitsForLead).toEqual({ a: true });
  });

  it("doesn't start an undated request over when its session drops out of sight", () => {
    const { read } = watcher();
    read(working, T0 - 1_000, true);
    read(asks("approval-1"), T0);
    const out = read(asks("approval-1"), T0 + 30_000, false, true);
    expect(out.displayStates.a).toBe("unknown");
    expect(read(asks("approval-1"), T0 + 31_000).recheckAtMs).toBe(T0 + 60_000);
    expect(read(asks("approval-1"), T0 + 60_000).bumps).toHaveLength(1);
    // The person was called: the next gap doesn't send it back to the lead.
    read(asks("approval-1"), T0 + 70_000, false, true);
    expect(read(asks("approval-1"), T0 + 71_000).waitsForLead).toEqual({});
  });

  it.each(["exited", "signedOut", "error"] as const)(
    "calls the person at once when the lead is %s, also while the request is open",
    (ended) => {
      const { read, leadIs } = watcher();
      read(working, T0, true);
      expect(read(asks("approval-1", T0), T0).bumps).toEqual([]);
      leadIs(ended);
      const alone = read(asks("approval-1", T0), T0 + 5_000);
      expect(alone.waitsForLead).toEqual({});
      expect(alone.bumps).toHaveLength(1);
    },
  );

  it("keeps the request with a lead that rests or that this window can't read", () => {
    for (const { read } of [watcher("exited", true), watcher("unknown")]) {
      read(working, T0, true);
      expect(read(asks("approval-1", T0), T0).waitsForLead).toEqual({ a: true });
    }
  });

  it.each([
    ["a sign-in", hmux({ attention: "input_required", attentionId: "i", startupGate: "login" })],
    ["a dialog in its terminal", hmux({ attention: "input_required", attentionId: "i", inputReason: "terminal_dialog" })],
    ["an error", hmux({ attention: "error", attentionId: "i" })],
  ])("calls the person at once for %s", (_name, wait) => {
    const { read } = watcher();
    read(working, T0, true);
    const r = read({ ...wait, attentionSinceUnixMs: T0 }, T0);
    expect(r.waitsForLead).toEqual({});
    expect(r.bumps).toHaveLength(1);
  });

  it("gives a held start its lead's time: only what the person alone resolves goes past it", () => {
    const { read } = watcher();
    read(working, T0, true);
    const held = hmux({ attention: "input_required", attentionId: "i", inputReason: "start_held" });
    expect(read(held, T0).waitsForLead).toEqual({ a: true });
    expect(read(held, T0 + 60_000).bumps).toHaveLength(1);
  });

  it("holds only while the agent that started it is told of its requests", () => {
    type Worker = Partial<ReturnType<typeof agentFixture>>;
    const held = (patch: Worker) => {
      const worker = agentFixture({
        id: "a",
        sessionId: "session-a",
        ...patch,
      });
      const lead = agentFixture({ id: "lead", sessionId: "session-lead" });
      useStore.setState({
        agents: [lead, worker],
        agentActivity: { a: "working", lead: "working" },
        sessionAgentRuntimeState: {},
      });
      const stop = installAgentAttentionWatch();
      try {
        useStore.setState({
          sessionAgentRuntimeState: {
            "session-a": {
              ...asks("approval-1", Date.now()),
              revision: "2",
              observedThroughOutputSeq: "2",
              source: "provider_event",
              turnCompletedCount: "0",
            } as HmuxAgentRuntimeState,
          },
        });
        return useAgentAttention.getState().waitsForLead;
      } finally {
        stop();
      }
    };
    const runParent = { agentId: "lead" };
    const elsewhere = { managerChoice: { topLevel: true } as const };
    expect(held({ runParent })).toEqual({ a: true });
    expect(held({ runParent: { sessionId: "s", workspaceId: "w", leadAgentId: "lead" } })).toEqual({ a: true });
    // Wherever a person put it, the agent that started it still hears of it.
    expect(held({ runParent, ...elsewhere })).toEqual({ a: true });
    expect(held({ runParent, managerChoice: runParent })).toEqual({ a: true });
    // Its Run tells its lead nothing (`--notify none`).
    expect(held({ runParent, leadNotTold: true })).toEqual({});
    // Nobody tells a coordinator of its dispatched worker's requests.
    expect(
      held({
        runParent,
        workflowDispatch: { schemaVersion: 1, taskId: "t", dispatchId: "d", generation: 1 },
      }),
    ).toEqual({});
    // The one a person put it under is told nothing, nor is one that is gone.
    const under = { managerChoice: { agentId: "lead" } };
    expect(held(under)).toEqual({});
    expect(held({ runParent: { agentId: "gone" }, ...under })).toEqual({});
    // From the person's own shell.
    expect(held({ runParent: { sessionId: "s", workspaceId: "w" } })).toEqual({});
  });

  it("shows a Chat agent's provider_error at once without holding it for terminal recovery (#4724)", () => {
    const chatAgent = agentFixture({
      id: "chat-a",
      sessionId: "session-chat-a",
      provider: "claude",
      interactionProfile: {
        schemaVersion: 1,
        kind: "structured_protocol",
        backendProfileId: "local",
        interactionSessionId: "interaction-chat-a",
      },
    });
    const baseActivity = {
      agentId: "chat-a",
      interactionSessionId: "interaction-chat-a",
      lifecycle: "running" as const,
      timelineEpoch: "timeline-1",
      turnCompletedSequence: "0",
    };
    useAgentAttention.setState({ recoveryUnknown: { "chat-a": true } });
    useStore.setState({
      agents: [chatAgent],
      agentActivity: { "chat-a": "working" },
      sessionAgentRuntimeState: {},
      structuredAgentRuntimeTiers: {
        local: {
          "chat-a": { ...baseActivity, activity: "working", attention: "none" },
        },
      },
    });
    const stop = installAgentAttentionWatch();
    try {
      useStore.setState({
        structuredAgentRuntimeTiers: {
          local: {
            "chat-a": {
              ...baseActivity,
              activity: "waiting",
              attention: "error",
              attentionId: "failed-1",
              turnFailure: { reason: "provider_error" },
            },
          },
        },
      });
      const attention = useAgentAttention.getState();
      expect(attention.displayStates["chat-a"]).toBe("error");
      expect(attention.episodeKinds["chat-a"]).toBe("failure");
    } finally {
      stop();
      useAgentAttention.setState({ recoveryUnknown: {} });
    }
  });
});
