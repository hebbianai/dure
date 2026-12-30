import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { agentRestartEntries } from "@/lib/agents/agentRestartMenu";
import type { AgentUpdateWaitReason } from "@/lib/agents/agentUpdate";
import { currentLang, setLang, t } from "@/lib/i18n";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";

const lang = currentLang();
beforeAll(() => setLang("en"));
afterAll(() => setLang(lang));

const local = { immediate: "refresh", run: true, state: "waiting" } as const;
const restart = { way: "run", label: "Restart" };
const after = { way: "run", label: "Restart after this turn" };
const cancel = { way: "cancel", label: "Cancel restart" };
const now = {
	way: "refresh",
	label: "Restart now",
	override: true,
	detail: "Stops the current turn.",
};
const update = { way: "update", label: "Update to Dure 0.3.111" };
const waiting = (reason: AgentUpdateWaitReason) =>
	({
		restart: true,
		state: { kind: "waiting", reason, message: "" },
	}) as const;
const runtime = (
	overrides: Partial<HmuxAgentRuntimeState>,
): HmuxAgentRuntimeState => ({
	lifecycle: "running",
	activity: "waiting",
	attention: "none",
	source: "provider_event",
	terminalEpoch: "1",
	revision: "1",
	observedThroughOutputSeq: "0",
	...overrides,
});

describe("restart menu", () => {
	it.each(["refresh", "rehost"] as const)(
		"protects drafts unseen by %s and offers it explicitly during a turn",
		(immediate) => {
			const pane = { ...local, immediate };
			expect(agentRestartEntries(pane)).toEqual([restart]);
			expect(agentRestartEntries({ ...pane, run: false })).toEqual([
				{ way: immediate, label: "Restart" },
			]);
			expect(agentRestartEntries({ ...pane, state: "working" })).toEqual([
				after,
				{ ...now, way: immediate },
			]);
			expect(
				agentRestartEntries({ ...pane, held: waiting("agent_working") }),
			).toEqual([cancel, { ...now, way: immediate }]);
		},
	);

	it("has only the run on a Chat or an unmounted row", () => {
		expect(agentRestartEntries({ run: true, state: "waiting" })).toEqual([
			restart,
		]);
		expect(agentRestartEntries({ run: true, state: "working" })).toEqual([
			after,
		]);
		expect(agentRestartEntries({ held: waiting("agent_working") })).toEqual([
			cancel,
		]);
	});

	it.each([
		[
			"agent_background_work",
			runtime({ activity: "working", backgroundWork: true }),
			"Stops its background work.",
		],
		[
			"controller_input_pending",
			runtime({ heldPrompts: { count: 1, sinceUnixMs: 1 } }),
			"Its unsent text is lost.",
		],
		[
			"agent_attention_required",
			runtime({ attention: "input_required" }),
			"Drops the question that waits for you.",
		],
	] as const)(
		"waits for %s, then explains an override even if only the backend sees it",
		(reason, report, detail) => {
			expect(agentRestartEntries({ ...local, runtime: report })).toEqual([
				restart,
			]);
			for (const observed of [report, undefined]) {
				expect(
					agentRestartEntries({
						...local,
						runtime: observed,
						held: waiting(reason),
					}),
				).toEqual([cancel, { ...now, detail }]);
			}
		},
	);

	it("keeps an immediate way while the run stops at another agent", () => {
		const detail = "Any unsent text is lost.";
		const ready = { kind: "ready", scheduled: false } as const;
		expect(
			agentRestartEntries({ ...local, held: { restart: true, state: ready } }),
		).toEqual([cancel, { ...now, detail }]);
		expect(
			agentRestartEntries({
				...local,
				version: "0.3.111",
				held: { state: ready },
			}),
		).toEqual([{ ...now, detail: `${detail} Starts with Dure 0.3.111.` }]);
	});

	it("orders overlapping losses by turn, background work, draft and question", () => {
		const held = waiting("controller_input_pending");
		const input = runtime({ attention: "input_required" });
		const background = runtime({ activity: "working", backgroundWork: true });
		expect(agentRestartEntries({ ...local, state: "working", held })).toEqual([
			cancel,
			now,
		]);
		expect(
			agentRestartEntries({ ...local, runtime: background, held }),
		).toEqual([cancel, { ...now, detail: "Stops its background work." }]);
		expect(agentRestartEntries({ ...local, runtime: input, held })).toEqual([
			cancel,
			{ ...now, detail: "Its unsent text is lost." },
		]);
	});

	it.each(["unknown", "connecting", "blocked", "input", undefined] as const)(
		"treats %s as a possible active turn",
		(state) => {
			expect(agentRestartEntries({ ...local, state })).toEqual([after, now]);
		},
	);

	it("recognizes a turn even with a question on screen", () => {
		const report = runtime({
			activity: "working",
			attention: "input_required",
		});
		expect(
			agentRestartEntries({ ...local, state: "input", runtime: report }),
		).toEqual([after, now]);
	});

	it.each(["refresh", "rehost"] as const)(
		"names the new release once and explains %s during work",
		(immediate) => {
			const older = { ...local, immediate, version: "0.3.111" };
			expect(agentRestartEntries(older)).toEqual([update]);
			expect(agentRestartEntries({ ...older, state: "working" })).toEqual([
				update,
				{
					...now,
					way: immediate,
					detail: "Stops the current turn. Starts with Dure 0.3.111.",
				},
			]);
		},
	);

	it("keeps the reason on the disabled immediate entry and disables both during a rehost", () => {
		// The backend starts an agent without a conversation fresh.
		expect(agentRestartEntries({ ...local, missingId: true })).toEqual([
			restart,
		]);
		expect(
			agentRestartEntries({ ...local, run: false, missingId: true }),
		).toEqual([
			{
				way: "refresh",
				label: "Restart",
				disabled: true,
				detail: "Conversation ID is not available yet",
			},
		]);
		const working = { ...local, state: "working" } as const;
		expect(agentRestartEntries({ ...working, missingId: true })).toEqual([
			after,
			{
				...now,
				disabled: true,
				detail: "Conversation ID is not available yet",
			},
		]);
		expect(agentRestartEntries({ ...working, busy: true })).toEqual([
			{ ...after, disabled: true },
			{ ...now, disabled: true },
		]);
	});

	it("keeps uncertain and scheduled waits distinct from an idle prompt", () => {
		expect(
			agentRestartEntries({ ...local, held: waiting("agent_starting") }),
		).toEqual([cancel, now]);
		expect(
			agentRestartEntries({
				...local,
				held: waiting("scheduled_beside_unknown"),
			}),
		).toEqual([cancel, { ...now, detail: "Stops its background work." }]);
		expect(
			agentRestartEntries({
				...local,
				runtime: runtime({ attention: "approval_required" }),
			}),
		).toEqual([after, now]);
	});

	it("leaves a hanging restart to its own action and deadline", () => {
		expect(agentRestartEntries({ ...local, finish: { busy: false } })).toEqual(
			[],
		);
		expect(
			agentRestartEntries({
				...local,
				finish: { action: "Finish restart", busy: true },
			}),
		).toEqual([{ way: "finish", label: "Finish restart", disabled: true }]);
	});

	it("warns that a plain terminal's program stops", () => {
		expect(
			agentRestartEntries({ terminal: true, immediate: "rehost" }),
		).toEqual([
			{
				way: "rehost",
				label: "Restart terminal",
				detail: "Stops what runs in it.",
			},
		]);
		expect(agentRestartEntries({ terminal: true })).toEqual([]);
	});

	it("says what restarted and keeps the cause and next step on failure", () => {
		expect(t("workspace.refresh.success")).toBe(
			"Restarted. The conversation goes on.",
		);
		expect(t("workspace.rehost.success")).toBe("Terminal restarted.");
		expect(t("workspace.rehost.accountRemoved")).toContain("Nothing changed.");
		expect(t("workspace.rehost.accountRemoved")).toContain("try again.");
		expect(t("workspace.refresh.retryable", { cause: "busy" })).toContain(
			"Nothing changed. Try again.",
		);
		expect(t("workspace.refresh.failed", { error: "lost reply" })).toContain(
			"lost reply",
		);
	});
});
