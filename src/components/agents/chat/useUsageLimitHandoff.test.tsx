// @vitest-environment jsdom

import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { RecoveryObservation } from "@/lib/agents/accountRecoveryContract";
import { AccountSwitchFailure } from "@/lib/agents/accountSwitchFailure";
import type { LatestTurnFailure } from "@/lib/agents/chat/turnFailureCause";
import { t } from "@/lib/i18n";
import { usageRecent } from "@/lib/ipc";
import { DureAgentRuntimeSourceActiveError } from "@/lib/ipc/dureAgentRuntime";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { servedLogin } from "@/test/loginUsageFixture";
import { useUsageLimitHandoff } from "./useUsageLimitHandoff";

vi.mock("@/lib/ipc", () => ({
	usageRecent: vi.fn(async () => ({
		codexLogins: [
			{
				credentialId: "account-next",
				usage: {
					capturedAtMs: Date.now(),
					source: "check",
					fiveHour: { usedPercent: 10, resetsAtMs: null },
					weekly: { usedPercent: 20, resetsAtMs: null },
				},
			},
		],
		codexAccounts: [],
		claude: {},
		codex: {},
	})),
}));
const suggestion = vi.hoisted(() => vi.fn());
vi.mock("@/lib/ipc/dureAccountRecovery", () => ({
	createAccountRecoveryClient: () => ({ suggestion }),
}));
afterEach(cleanup);
type HandoffInput = Parameters<typeof useUsageLimitHandoff>[0];
let sequence = 0;
function input(
	performAccountSwitch = vi.fn().mockResolvedValue({
		kind: "completed",
		conversationId: "thread",
		runtime: { continuesTurnStoppedBy: "usage_limit" },
	}),
) {
	return {
		agentId: `handoff-test-${++sequence}`,
		provider: "codex" as const,
		accountMovesLocked: false,
		currentCredentialId: "account-old",
		pool: [
			{
				id: "account-next",
				provider: "codex" as const,
				name: "Next",
				dir: "/fixture/next",
			},
		],
		failure: {
			itemId: "failed-row",
			createdAtMs: Date.now() + 60_000,
			reason: "usage_limit",
		} satisfies LatestTurnFailure,
		performAccountSwitch,
	};
}

it("observes a new quota failure without executing an automatic account switch in any client", async () => {
	const props = input();
	const first = renderHook(() => useUsageLimitHandoff(props));
	renderHook(() => useUsageLimitHandoff(props));
	await waitFor(() =>
		expect(first.result.current.view.kind).not.toBe("deciding"),
	);
	expect(props.performAccountSwitch).not.toHaveBeenCalled();
});

it("switches only on an explicit request and stays handled across remount", async () => {
	const props = input();
	const first = renderHook(() => useUsageLimitHandoff(props));
	await waitFor(() => expect(first.result.current.view.kind).toBe("decided"));
	await act(async () => first.result.current.requestHandoff());
	expect(props.performAccountSwitch).toHaveBeenCalledExactlyOnceWith(
		"account-next",
	);
	expect(first.result.current.view).toEqual({ kind: "handled", answered: true });
	first.unmount();
	renderHook(() => useUsageLimitHandoff(props));
	await act(async () => {});
	expect(props.performAccountSwitch).toHaveBeenCalledOnce();
});

it("offers the account the agent's backend takes first, and the one with the lowest use where it can't say", async () => {
	const other = { id: "account-first", provider: "codex" as const, name: "First", dir: "/fixture/codex-first" };
	suggestion
		// The backend may name the login by its folder.
		.mockResolvedValueOnce({ providerId: "codex", referenceId: "codex-first", credentialGeneration: "generation-1" })
		.mockResolvedValueOnce(null)
		.mockRejectedValueOnce(new Error("capability"));
	for (const targetCredentialId of ["account-first", "account-next", "account-next"]) {
		const props = input();
		const pool = [...props.pool, other];
		const pane = renderHook(() => useUsageLimitHandoff({ ...props, pool, backendProfileId: "local" }));
		await waitFor(() =>
			expect(pane.result.current.view).toMatchObject({ kind: "decided", decision: { kind: "handoff", targetCredentialId } }),
		);
	}
	expect(suggestion).toHaveBeenCalledTimes(3);
});

it("offers an account whose full window reset since the cached reading", async () => {
	const now = Math.floor(Date.now() / 1000);
	const props = input();
	props.failure.createdAtMs = now * 1000;
	const id = "just-reset";
	vi.mocked(usageRecent).mockResolvedValueOnce({
		...(await usageRecent(5)),
		codexLogins: [servedLogin(id, {
			source: "check",
			capturedAt: now - 60,
			fiveHour: { usedPercent: 100, resetsAt: now - 10 },
			weekly: { usedPercent: 27, resetsAt: now + 86400 },
		})],
	});
	const pool = [{ ...props.pool[0]!, id }];
	const pane = renderHook(() => useUsageLimitHandoff({ ...props, pool }));
	await waitFor(() => expect(pane.result.current.view.kind).toBe("decided"));
	expect(pane.result.current.view).toMatchObject({
		decision: { kind: "handoff", targetCredentialId: id, usedPercent: 27 },
	});
});

it("doesn't offer an account that is signed out", async () => {
	const props = input();
	const pool = props.pool.map((account) => ({
		...account,
		reading: { signedIn: false, usage: null },
	}));
	const pane = renderHook(() => useUsageLimitHandoff({ ...props, pool }));
	await waitFor(() =>
		expect(pane.result.current.view).toMatchObject({
			kind: "decided",
			decision: { kind: "refused", code: "no_other_account" },
		}),
	);
});

it("doesn't go on with another provider's login that is signed out", async () => {
	const props = input();
	const signedOut = props.pool.map((account) => ({ ...account, reading: { signedIn: false, usage: null } }));
	const pane = renderHook(() =>
		useUsageLimitHandoff({ ...props, pool: signedOut, moveTo: { provider: "codex", pool: signedOut, perform: vi.fn() } }),
	);
	await waitFor(() => expect(pane.result.current.view.kind).toBe("decided"));
	expect(pane.result.current.providerMove).toBeUndefined();
});

it("leaves the failed turn open when the completed switch doesn't say it continues it", async () => {
	const props = input(
		vi.fn().mockResolvedValue({ kind: "completed", conversationId: "thread" }),
	);
	const first = renderHook(() => useUsageLimitHandoff(props));
	await waitFor(() => expect(first.result.current.view.kind).toBe("decided"));
	await act(async () => first.result.current.requestHandoff());
	expect(first.result.current.view).toEqual({
		kind: "handled",
		answered: false,
	});
});

it("retains a failed manual attempt and retries only after another explicit request", async () => {
	const props = input(
		vi
			.fn()
			.mockRejectedValueOnce(new Error("account unavailable"))
			.mockResolvedValue({ kind: "completed" }),
	);
	const first = renderHook(() => useUsageLimitHandoff(props));
	await waitFor(() => expect(first.result.current.view.kind).toBe("decided"));
	await act(async () => {
		await expect(first.result.current.requestHandoff()).rejects.toThrow(
			"account unavailable",
		);
	});
	first.unmount();
	const next = renderHook(() => useUsageLimitHandoff(props));
	await waitFor(() =>
		expect(next.result.current.view).toMatchObject({
			kind: "failed",
			decision: { kind: "handoff" },
		}),
	);
	expect(props.performAccountSwitch).toHaveBeenCalledOnce();
	await act(async () => next.result.current.requestHandoff());
	expect(props.performAccountSwitch).toHaveBeenCalledTimes(2);
});

function recovery(
	turnState: RecoveryObservation["turnState"],
): RecoveryObservation {
	return {
		attemptId: "server-attempt",
		failureItemId: "failed-row",
		createdAtMs: 100,
		target: {
			profile: {
				schemaVersion: 1,
				providerId: "codex",
				referenceId: "team",
				credentialGeneration: "generation-a",
			},
			name: "Team",
		},
		stopped: null,
		turnState,
	};
}

it.each(["prepared", "accepted", "uncertain"] as const)(
	"reads the shared %s delivery as handled, without a move of its own",
	async (turnState) => {
		const props = input();
		const first = renderHook(() =>
			useUsageLimitHandoff({ ...props, recovery: recovery(turnState) }),
		);
		expect(first.result.current.view).toEqual({
			kind: "handled",
			answered: true,
		});
		await act(async () => {});
		expect(props.performAccountSwitch).not.toHaveBeenCalled();
	},
);

it("says when the backend continues on the same account and still allows a manual move", async () => {
	const props = input();
	const waiting: RecoveryObservation = {
		...recovery(null),
		target: null,
		resumeAtMs: 1_800_000_000_000,
	};
	const view = renderHook(() =>
		useUsageLimitHandoff({ ...props, recovery: waiting }),
	);
	expect(view.result.current.view).toMatchObject({
		kind: "continues",
		atMs: 1_800_000_000_000,
	});
	await waitFor(() =>
		expect(view.result.current.view).toMatchObject({
			kind: "continues",
			decision: { kind: "handoff" },
		}),
	);
	expect(props.performAccountSwitch).not.toHaveBeenCalled();
});

it("says why recovery kept the conversation on its account instead of no account", async () => {
	const props = input();
	const exhausted = {
		...recovery(null),
		target: null,
		stopped: { kind: "exhausted" },
	} as const;
	for (const [held, error] of [
		[undefined, t("agents.recovery.exhausted")],
		[
			{ reason: "other_organization", account: "Personal" },
			t("agents.recovery.heldOtherOrganization", { account: "Personal" }),
		],
		[
			{ reason: "outside_group", account: "Account A" },
			t("agents.recovery.heldOutsideGroup", { account: "Account A" }),
		],
		[
			{
				reason: "outside_group",
				account: "Account A",
				detail:
					"Account C isn't in a group with Account A. Accounts in its group: Account B (not on the recovery list).",
			},
			"Account C isn't in a group with Account A. Accounts in its group: Account B (not on the recovery list).",
		],
		[
			{ reason: "pinned", account: "Personal" },
			t("agents.recovery.heldPinned", { account: "Personal" }),
		],
	] as const) {
		const view = renderHook(() =>
			useUsageLimitHandoff({ ...props, recovery: exhausted, held }),
		);
		expect(view.result.current.view).toMatchObject({ kind: "failed", error });
		await act(async () => {});
		view.unmount();
	}
	// A signed-out group mate causes a `failed` stop with `outside_group` held detail.
	const signedOutStop = {
		...recovery(null),
		target: null,
		stopped: { kind: "failed", code: "agent_recovery_target_signed_out" },
	} as const;
	const detail =
		"Account C isn't in a group with Account A. Accounts in its group: Account D (signed out).";
	const failedGroupView = renderHook(() =>
		useUsageLimitHandoff({
			...props,
			recovery: signedOutStop,
			held: { reason: "outside_group", account: "Account A", detail },
		}),
	);
	expect(failedGroupView.result.current.view).toMatchObject({
		kind: "failed",
		error: detail,
	});
	await act(async () => {});
	failedGroupView.unmount();
});

it("says nothing of accounts once Dure gave up on a passing fault, or the person left it stopped (#4529)", async () => {
	const props = { ...input(), failure: { itemId: "failed-row", createdAtMs: Date.now(), reason: "provider_error" } satisfies LatestTurnFailure };
	for (const stopped of [{ kind: "exhausted" }, { kind: "failed", code: "agent_recovery_left_stopped" }] as const) {
		const view = renderHook(() =>
			useUsageLimitHandoff({ ...props, recovery: { ...recovery(null), target: null, stopped } }),
		);
		expect(view.result.current.view).toEqual({ kind: "none" });
		await act(async () => {});
		view.unmount();
	}
});

it("allows manual recovery after a server failure", async () => {
	const props = input();
	const failed = {
		...recovery(null),
		stopped: { kind: "failed", code: "runtime_unavailable" },
	} as const;
	const first = renderHook(
		({ observation }) =>
			useUsageLimitHandoff({ ...props, recovery: observation }),
		{ initialProps: { observation: failed as RecoveryObservation } },
	);
	await waitFor(() =>
		expect(first.result.current.view).toMatchObject({
			kind: "failed",
			decision: { kind: "handoff" },
		}),
	);
	await act(async () => first.result.current.requestHandoff());
	expect(first.result.current.view.kind).toBe("handled");
	expect(props.performAccountSwitch).toHaveBeenCalledOnce();
});

it("offers an explicitly requested alternative without usage readings", async () => {
	vi.mocked(usageRecent).mockRejectedValueOnce(new Error("usage unavailable"));
	const props = input();
	const first = renderHook(() => useUsageLimitHandoff(props));
	await waitFor(() =>
		expect(first.result.current.view).toMatchObject({
			kind: "decided",
			decision: { kind: "handoff" },
		}),
	);
	expect(props.performAccountSwitch).not.toHaveBeenCalled();
	await act(async () => first.result.current.requestHandoff());
	expect(props.performAccountSwitch).toHaveBeenCalledOnce();
});

it("does not announce an account move while the backend transition is pending", () => {
	const props = input();
	const result = renderHook(() =>
		useUsageLimitHandoff({ ...props, recovery: recovery(null) }),
	);
	expect(result.result.current.view).toEqual({
		kind: "handled",
		answered: true,
	});
});

it.each(["failed", "uncertain"] as const)(
	"shows a current %s recovery after the original quota row is no longer latest",
	(turnState) => {
		const props = input();
		const result = renderHook(() =>
			useUsageLimitHandoff({
				...props,
				failure:
					turnState === "failed"
						? {
								...props.failure,
								itemId: "resend-failed",
								reason: "provider_error",
							}
						: undefined,
				recovery: recovery(turnState),
			}),
		);
		expect(result.result.current.view.kind).toBe(
			turnState === "failed" ? "failed" : "handled",
		);
		expect(props.performAccountSwitch).not.toHaveBeenCalled();
	},
);

/** A Claude agent whose only account is at its limit, which can go on with
 * a Codex login (#2857). */
function claudeInput(
	failureReason: LatestTurnFailure["reason"] = "usage_limit",
	perform = vi.fn().mockResolvedValue({
		kind: "completed",
		conversationId: "codex-thread",
		runtime: { continuesTurnStoppedBy: "usage_limit" },
	}),
) {
	return {
		...input(),
		provider: "claude" as const,
		currentCredentialId: "claude-only",
		pool: [
			{
				id: "claude-only",
				provider: "claude" as const,
				name: "Claude",
				dir: "/fixture/claude",
			},
		],
		failure: {
			itemId: "failed-row",
			createdAtMs: Date.now() + 60_000,
			reason: failureReason,
		} satisfies LatestTurnFailure,
		moveTo: {
			provider: "codex" as const,
			pool: [
				{
					id: "account-next",
					provider: "codex" as const,
					name: "Next",
					dir: "/fixture/next",
				},
			],
			perform,
		},
	};
}

it("names the next login for the person's press once the first one's folder can't take the agent", async () => {
	const read = await usageRecent(5);
	vi.mocked(usageRecent).mockResolvedValue({
		...read,
		codexLogins: ["account-next", "account-spare"].map((credentialId, at) => ({
			...read.codexLogins![0]!,
			credentialId,
			usage: {
				capturedAtMs: Date.now(),
				source: "check",
				fiveHour: { usedPercent: 10 + at * 40, resetsAtMs: null },
				weekly: { usedPercent: 20 + at * 40, resetsAtMs: null },
			},
		})),
	} as typeof read);
	const taken = new AccountSwitchFailure("account_switch_folder_in_use", "Next's folder already has its own plugins.");
	const busy = new DureBackendRequestError("backend_busy", "busy", { kind: "operation", disposition: "retry_same" });
	const perform = vi.fn().mockRejectedValueOnce(taken).mockRejectedValueOnce(busy).mockRejectedValue(taken);
	const props = claudeInput("usage_limit", perform);
	const spare = { ...props.moveTo.pool[0]!, id: "account-spare", name: "Spare", dir: "/fixture/spare" };
	const moveTo = { ...props.moveTo, pool: [...props.moveTo.pool, spare] };
	const pane = renderHook((current) => useUsageLimitHandoff(current), { initialProps: { ...props, moveTo } });
	const named = { targetCredentialId: "account-spare", targetName: "Spare", named: true };
	await waitFor(() => expect(pane.result.current.providerMove?.targetCredentialId).toBe("account-next"));
	expect(pane.result.current.providerMove).not.toHaveProperty("named");

	await act(async () => pane.result.current.requestProviderMove().catch(() => undefined));
	await waitFor(() => expect(pane.result.current.providerMove).toMatchObject(named));
	expect(pane.result.current.providerMoveFailure?.error).toContain("its own plugins");
	// Nothing started by itself.
	expect(perform).toHaveBeenCalledTimes(1);
	// The agent's other surfaces say the same.
	const card = renderHook(() => useUsageLimitHandoff({ ...props, moveTo }));
	await waitFor(() => expect(card.result.current.providerMove).toMatchObject(named));

	// A backend that was busy leaves the name on the button.
	await act(async () => pane.result.current.requestProviderMove().catch(() => undefined));
	expect(perform).toHaveBeenLastCalledWith("account-spare");
	expect(pane.result.current.providerMove).toMatchObject(named);

	await act(async () => pane.result.current.requestProviderMove().catch(() => undefined));
	// Neither can take it: the reason stays and no button repeats the move.
	await waitFor(() => expect(pane.result.current.providerMove).toBeUndefined());
	expect(pane.result.current.providerMoveFailure?.failed).toBe(true);

	// Its next stop asks again: the person may have cleaned the folder.
	const later = { ...props.failure, itemId: "later-row", createdAtMs: props.failure.createdAtMs + 1 };
	pane.rerender({ ...props, moveTo, failure: later });
	await waitFor(() => expect(pane.result.current.providerMove?.targetCredentialId).toBe("account-next"));
	expect(pane.result.current.providerMove).not.toHaveProperty("named");
	vi.mocked(usageRecent).mockResolvedValue(read);
});

/** Usage of the other provider's logins, by the share used. */
async function moveUsage(used: Readonly<Record<string, number>>) {
	const read = await usageRecent(5);
	vi.mocked(usageRecent).mockResolvedValue({
		...read,
		codexLogins: Object.entries(used).map(([credentialId, usedPercent]) => ({
			...read.codexLogins![0]!,
			credentialId,
			usage: {
				capturedAtMs: Date.now(),
				source: "check",
				fiveHour: { usedPercent, resetsAtMs: null },
				weekly: { usedPercent, resetsAtMs: null },
			},
		})),
	} as typeof read);
	return () => vi.mocked(usageRecent).mockResolvedValue(read);
}

const takenFolder = { check: "credential_overlay_wrong_type", names: ["plugins"], more: 0 };
it.each([
	{ why: "one with room is there", used: 50, reading: undefined, offered: "account-spare" },
	{ why: "the other has no room", used: 100, reading: undefined, offered: "account-next" },
	{ why: "the other is signed out", used: 50, reading: { signedIn: false }, offered: "account-next" },
])("passes over a login whose folder was read as taken only for another with room: $why", async ({ used, reading, offered }) => {
	const restore = await moveUsage({ "account-next": 10, "account-spare": used });
	const props = claudeInput();
	const next = props.moveTo.pool[0]!;
	const pool = [
		{ ...next, blocked: takenFolder },
		{ ...next, id: "account-spare", name: "Spare", dir: "/fixture/spare", ...(reading && { reading }) },
	] as typeof props.moveTo.pool;
	const pane = renderHook(() => useUsageLimitHandoff({ ...props, moveTo: { ...props.moveTo, pool } }));
	await waitFor(() => expect(pane.result.current.providerMove?.targetCredentialId).toBe(offered));
	restore();
});

it("offers no other login while a move to a named one is under way", async () => {
	const restore = await moveUsage({ "account-next": 10, "account-spare": 20, "account-third": 30 });
	const perform = vi
		.fn()
		.mockRejectedValueOnce(new AccountSwitchFailure("account_switch_folder_in_use", "Next's folder is taken."))
		.mockRejectedValue(new AccountSwitchFailure("account_switch_under_way", "It is under way."));
	const props = claudeInput("usage_limit", perform);
	const next = props.moveTo.pool[0]!;
	const pool = ["account-next", "account-spare", "account-third"].map((id) => ({ ...next, id, name: id }));
	const pane = renderHook(() => useUsageLimitHandoff({ ...props, moveTo: { ...props.moveTo, pool } }));
	await waitFor(() => expect(pane.result.current.providerMove?.targetCredentialId).toBe("account-next"));
	await act(async () => pane.result.current.requestProviderMove().catch(() => undefined));
	await waitFor(() => expect(pane.result.current.providerMove?.targetCredentialId).toBe("account-spare"));
	await moveUsage({ "account-spare": 90, "account-third": 5 });
	await act(async () => pane.result.current.requestProviderMove().catch(() => undefined));
	await act(async () => {});
	expect(pane.result.current.providerMove).toBeUndefined();
	restore();
});

it("offers another provider's login once no account of its own has room, and moves only on the press", async () => {
	const props = claudeInput();
	const first = renderHook(() => useUsageLimitHandoff(props));
	await waitFor(() =>
		expect(first.result.current.providerMove).toEqual({
			provider: "codex",
			targetCredentialId: "account-next",
			targetName: "Next",
		}),
	);
	expect(first.result.current.view).toMatchObject({
		kind: "decided",
		decision: { kind: "refused" },
	});
	expect(props.moveTo.perform).not.toHaveBeenCalled();
	await act(async () => first.result.current.requestProviderMove());
	expect(props.moveTo.perform).toHaveBeenCalledExactlyOnceWith("account-next");
	expect(props.performAccountSwitch).not.toHaveBeenCalled();
	// The move answered the failure, as an account move does.
	expect(first.result.current.view).toEqual({ kind: "handled", answered: true });
	expect(first.result.current.providerMove).toBeUndefined();
});

it.each([
	{
		kind: "a busy backend, which another press may get past",
		failure: { kind: "operation", disposition: "retry_same" } as const,
		offeredAgain: true,
	},
	{
		kind: "a busy agent, which another press may get past",
		failure: { kind: "operation", disposition: "retry_same" } as const,
		offeredAgain: true,
		busy: true,
	},
	// One no read answered after it comes as one Dure couldn't learn of in
	// time, below.
	{
		kind: "a lost answer after which a read answered",
		failure: { kind: "transport" } as const,
		offeredAgain: true,
	},
	{
		kind: "a refusal another press can't change",
		failure: { kind: "operation", disposition: "terminal" } as const,
		offeredAgain: false,
	},
	// The new login's refusal, worded as a switch words it, is the backend's
	// to judge: a check of its folder the person fixes, then presses again
	// (#2662).
	{
		kind: "a worded refusal of the new login, which another press may get past",
		failure: { kind: "operation", disposition: "retry_same" } as const,
		offeredAgain: true,
		worded: true,
	},
	{
		kind: "a worded refusal another press can't change",
		failure: { kind: "operation", disposition: "terminal" } as const,
		offeredAgain: false,
		worded: true,
	},
	// A switch the backend already admitted finishes by itself once its
	// check passes: another press has nothing to do.
	{
		kind: "a switch the backend already admitted, which finishes by itself",
		failure: { kind: "operation", disposition: "retry_same" } as const,
		offeredAgain: false,
		underWay: true,
	},
	// One Dure couldn't learn of in time may have gone ahead, or not: it is
	// offered again, since a press reads the agent first (#2662).
	{
		kind: "a switch Dure couldn't learn of in time, which may have gone ahead",
		failure: { kind: "operation", disposition: "retry_same" } as const,
		offeredAgain: true,
		unsure: true,
	},
])("keeps the pressed move on screen while it moves, and says why after $kind", async ({
	failure,
	offeredAgain,
	worded,
	underWay,
	unsure,
	busy,
}) => {
	let refuse: (error: Error) => void = () => {};
	const perform = vi.fn().mockImplementation(
		() =>
			new Promise((_, reject) => {
				refuse = reject;
			}),
	);
	const props = claudeInput("usage_limit", perform);
	const hook = renderHook(() => useUsageLimitHandoff(props));
	const offer = {
		provider: "codex",
		targetCredentialId: "account-next",
		targetName: "Next",
	};
	await waitFor(() => expect(hook.result.current.providerMove).toEqual(offer));
	let pressed: Promise<void> | undefined;
	act(() => {
		pressed = hook.result.current.requestProviderMove();
	});
	await waitFor(() =>
		expect(hook.result.current.providerMove).toEqual({
			...offer,
			moving: true,
		}),
	);
	expect(hook.result.current.providerMoveFailure).toBeUndefined();

	const why =
		"Work moves to another provider only between personal logins. Nothing was stopped or changed.";
	const refusal = new DureBackendRequestError(
		"agent_runtime_transition_request_invalid",
		why,
		failure,
	);
	const said = underWay
		? new AccountSwitchFailure("account_switch_under_way", why, refusal)
		: unsure
			? new AccountSwitchFailure("account_switch_unconfirmed", why, refusal)
			: worded
				? new AccountSwitchFailure(
						"account_switch_target_login_failed",
						why,
						refusal,
					)
				: busy
					? new DureAgentRuntimeSourceActiveError(refusal)
					: refusal;
	await act(async () => {
		refuse(said);
		await pressed?.catch(() => undefined);
	});
	// Only a move that can't still go ahead is said to have failed.
	expect(hook.result.current.providerMoveFailure).toEqual({
		provider: "codex",
		error: said.message,
		failed: !underWay && !unsure,
	});
	// The failure's own choices are read again either way.
	await waitFor(() =>
		expect(hook.result.current.view).toMatchObject({
			kind: "failed",
			decision: { kind: "refused" },
		}),
	);
	if (offeredAgain) {
		await waitFor(() =>
			expect(hook.result.current.providerMove).toEqual(offer),
		);
	} else {
		expect(hook.result.current.providerMove).toBeUndefined();
	}
	// Nothing moved by itself.
	expect(perform).toHaveBeenCalledOnce();
});

// A move whose request a backend that was down never answered may not have
// gone ahead: its sentence says to check, and the move is offered again. A
// press that then finds the agent there moves nothing, as its backend answers
// a request for what an agent runs on already, and that answers the failure
// (#2662).
it("offers a move Dure couldn't tell of again, and a press that finds the agent there answers the failure", async () => {
	const lost = new AccountSwitchFailure(
		"account_switch_unconfirmed",
		"Dure couldn't tell in time whether the switch to “Next” went ahead. Check the account it runs on before choosing again.",
		new DureBackendRequestError(
			"backend_transport_unavailable",
			"The Dure backend is not running.",
			{ kind: "transport" },
		),
	);
	const perform = vi
		.fn()
		.mockRejectedValueOnce(lost)
		.mockResolvedValueOnce({
			kind: "completed",
			conversationId: "codex-thread",
			runtime: {},
		});
	const props = claudeInput("usage_limit", perform);
	const hook = renderHook(() => useUsageLimitHandoff(props));
	const offer = {
		provider: "codex",
		targetCredentialId: "account-next",
		targetName: "Next",
	};
	await waitFor(() => expect(hook.result.current.providerMove).toEqual(offer));
	await act(async () => {
		await hook.result.current.requestProviderMove().catch(() => undefined);
	});
	expect(hook.result.current.providerMoveFailure).toEqual({
		provider: "codex",
		error: lost.message,
		failed: false,
	});
	await waitFor(() => expect(hook.result.current.providerMove).toEqual(offer));

	await act(async () => {
		await hook.result.current.requestProviderMove();
	});
	expect(hook.result.current.view.kind).toBe("handled");
	expect(hook.result.current.providerMove).toBeUndefined();
	expect(hook.result.current.providerMoveFailure).toBeUndefined();
	expect(perform).toHaveBeenCalledTimes(2);
	expect(perform).toHaveBeenLastCalledWith("account-next");
});

it.each([
	{
		again: "asks about the folder, for a person who said no",
		said: "account_move_asks_folder",
		code: "agent_spawn_waiting_for_folder_trust",
		disposition: "retry_same",
	},
	{
		again: "found the other login still at its limit",
		said: "account_move_at_limit",
		code: "agent_runtime_wake_at_limit",
		disposition: "terminal",
	},
] as const)("offers a move again that $again", async ({ said, code, disposition }) => {
	const kept = new AccountSwitchFailure(
		said,
		"Its sentence.",
		new DureBackendRequestError(code, "Kept.", { kind: "operation", disposition }),
	);
	const read = await usageRecent(5);
	const props = claudeInput(
		"usage_limit",
		vi.fn().mockImplementation(async () => {
			// What the press read is what the app knows from here on.
			if (said === "account_move_at_limit") {
				const full = { usedPercent: 100, resetsAtMs: Date.now() + 3_600_000 };
				vi.mocked(usageRecent).mockResolvedValue({
					...read,
					codexLogins: read.codexLogins!.map((login) => ({
						...login,
						usage: { ...(login.usage as object), capturedAtMs: Date.now(), fiveHour: full },
					})),
				} as typeof read);
			}
			throw kept;
		}),
	);
	const hook = renderHook(() => useUsageLimitHandoff(props));
	await waitFor(() => expect(hook.result.current.providerMove).toBeDefined());
	await act(async () => {
		await hook.result.current.requestProviderMove().catch(() => undefined);
	});
	await act(async () => {});
	expect(hook.result.current.providerMoveFailure).toMatchObject({ failed: false });
	await waitFor(() => expect(hook.result.current.providerMove).toMatchObject({ provider: "codex" }));
	expect(hook.result.current.providerMove?.moving).toBeUndefined();
	await act(async () => {
		await hook.result.current.requestProviderMove().catch(() => undefined);
	});
	expect(props.moveTo.perform).toHaveBeenCalledTimes(2);
	vi.mocked(usageRecent).mockResolvedValue(read);
});

// A press that may still get there leaves its failure open, and its line,
// only until the agent runs where it asked: then the move answered it, as its
// receipt would have said (#2662). So does one that failed, once the person
// takes the agent there.
it.each([
	{ kind: "under way", code: "account_switch_under_way" },
	{ kind: "not learnt of in time", code: "account_switch_unconfirmed" },
	{ kind: "that asks about the folder", code: "account_move_asks_folder" },
])("answers the failure once a move $kind gets there by itself", async ({
	code,
}) => {
	const said = new AccountSwitchFailure(code, "It may still go ahead.");
	const props = claudeInput("usage_limit", vi.fn().mockRejectedValue(said));
	const initialProps: HandoffInput = props;
	const hook = renderHook(
		(current: HandoffInput) => useUsageLimitHandoff(current),
		{ initialProps },
	);
	await waitFor(() => expect(hook.result.current.providerMove).toBeDefined());
	await act(async () => {
		await hook.result.current.requestProviderMove().catch(() => undefined);
	});
	expect(hook.result.current.providerMoveFailure).toMatchObject({
		failed: false,
	});

	// Another login of that provider isn't where it asked.
	hook.rerender({
		...props,
		provider: "codex",
		currentCredentialId: "account-other",
	});
	await act(async () => {});
	expect(hook.result.current.providerMoveFailure).toMatchObject({
		failed: false,
	});
	expect(hook.result.current.view.kind).not.toBe("handled");

	hook.rerender({
		...props,
		provider: "codex",
		currentCredentialId: "account-next",
	});
	await waitFor(() =>
		expect(hook.result.current.view).toEqual({
			kind: "handled",
			answered: false,
		}),
	);
	expect(hook.result.current.providerMoveFailure).toBeUndefined();
	expect(hook.result.current.providerMove).toBeUndefined();
	expect(props.moveTo.perform).toHaveBeenCalledOnce();
});

it.each([
	{
		kind: "under way gets there by itself",
		error: new AccountSwitchFailure(
			"account_switch_under_way",
			"It finishes by itself.",
		),
	},
	{
		kind: "that failed is taken there by hand",
		error: new Error("account unavailable"),
	},
])("answers the failure once an account switch $kind", async ({ error }) => {
	const props = input(vi.fn().mockRejectedValue(error));
	const hook = renderHook((current) => useUsageLimitHandoff(current), {
		initialProps: props,
	});
	await waitFor(() => expect(hook.result.current.view.kind).toBe("decided"));
	await act(async () => {
		await hook.result.current.requestHandoff().catch(() => undefined);
	});
	expect(hook.result.current.view).toMatchObject({
		kind: "failed",
		error: error.message,
	});
	hook.rerender({ ...props, currentCredentialId: "account-next" });
	await waitFor(() =>
		expect(hook.result.current.view).toEqual({
			kind: "handled",
			answered: false,
		}),
	);
});

it("answers the failure when the agent got there before the move's error came back", async () => {
	let refuse: (error: Error) => void = () => {};
	const perform = vi.fn().mockImplementation(
		() =>
			new Promise((_, reject) => {
				refuse = reject;
			}),
	);
	const props = claudeInput("usage_limit", perform);
	const initialProps: HandoffInput = props;
	const hook = renderHook(
		(current: HandoffInput) => useUsageLimitHandoff(current),
		{ initialProps },
	);
	await waitFor(() => expect(hook.result.current.providerMove).toBeDefined());
	let pressed: Promise<void> | undefined;
	act(() => {
		pressed = hook.result.current.requestProviderMove();
	});
	hook.rerender({
		...props,
		provider: "codex",
		currentCredentialId: "account-next",
	});
	await act(async () => {
		refuse(
			new AccountSwitchFailure(
				"account_switch_under_way",
				"It finishes by itself.",
			),
		);
		await pressed?.catch(() => undefined);
	});
	await waitFor(() =>
		expect(hook.result.current.view).toEqual({
			kind: "handled",
			answered: false,
		}),
	);
	expect(hook.result.current.providerMoveFailure).toBeUndefined();
});

it("answers the failure on a surface opened after the press, once the agent got there", async () => {
	const said = new AccountSwitchFailure(
		"account_switch_under_way",
		"It finishes by itself.",
	);
	const props = claudeInput("usage_limit", vi.fn().mockRejectedValue(said));
	const first = renderHook(() => useUsageLimitHandoff(props));
	await waitFor(() => expect(first.result.current.providerMove).toBeDefined());
	await act(async () => {
		await first.result.current.requestProviderMove().catch(() => undefined);
	});
	first.unmount();
	const arrived: HandoffInput = {
		...props,
		provider: "codex",
		currentCredentialId: "account-next",
	};
	const next = renderHook(() => useUsageLimitHandoff(arrived));
	await waitFor(() =>
		expect(next.result.current.view).toEqual({
			kind: "handled",
			answered: false,
		}),
	);
});

// The limit a failure reports is the login's it was seen on: an agent that
// then runs on another login, by a switch of any kind, doesn't mark that one
// as at its limit for the next decision (#2662).
it("keeps a limit on the login it was seen on once the agent runs on another", async () => {
	const props = input();
	const initialProps: HandoffInput = props;
	const moved = renderHook(
		(current: HandoffInput) => useUsageLimitHandoff(current),
		{ initialProps },
	);
	await waitFor(() => expect(moved.result.current.view.kind).toBe("decided"));
	moved.rerender({ ...props, currentCredentialId: "account-next" });
	await act(async () => {});
	moved.unmount();
	const other = renderHook(() => useUsageLimitHandoff(input()));
	await waitFor(() =>
		expect(other.result.current.view).toMatchObject({
			kind: "decided",
			decision: { kind: "handoff", targetCredentialId: "account-next" },
		}),
	);
});

// After a reload nothing here saw the failure on its own login, so only its
// backend can say which one that was (#4493).
it("credits a limit first seen after the move to the login its backend names", async () => {
	const props = input();
	const failure = { ...props.failure, login: { provider: "codex", credentialId: "account-old" } };
	const moved = renderHook(() =>
		useUsageLimitHandoff({ ...props, failure, currentCredentialId: "account-next" }),
	);
	await waitFor(() => expect(moved.result.current.view.kind).toBe("decided"));
	moved.unmount();
	const other = renderHook(() => useUsageLimitHandoff(input()));
	await waitFor(() =>
		expect(other.result.current.view).toMatchObject({
			kind: "decided",
			decision: { kind: "handoff", targetCredentialId: "account-next" },
		}),
	);
});

it("offers no other provider where an account of its own has room, or for a sign-in that expired", async () => {
	const roomHere = {
		...claudeInput(),
		pool: [
			...claudeInput().pool,
			{
				id: "claude-second",
				provider: "claude" as const,
				name: "Second",
				dir: "/fixture/second",
			},
		],
	};
	const withRoom = renderHook(() => useUsageLimitHandoff(roomHere));
	await waitFor(() =>
		expect(withRoom.result.current.view).toMatchObject({
			kind: "decided",
			decision: { kind: "handoff", targetCredentialId: "claude-second" },
		}),
	);
	expect(withRoom.result.current.providerMove).toBeUndefined();

	const expired = renderHook(() =>
		useUsageLimitHandoff(claudeInput("authentication_failed")),
	);
	await waitFor(() =>
		expect(expired.result.current.view).toMatchObject({
			kind: "decided",
			decision: { kind: "refused" },
		}),
	);
	expect(expired.result.current.providerMove).toBeUndefined();
});

/** agy's own sentence for a used-up quota, which speaks of the model that ran. */
const modelQuota = (): LatestTurnFailure => ({
	...input().failure,
	cause: { error: "model_quota_exhausted", status: null, words: null, requiredRuntimeVersion: null },
});

it("offers an Antigravity account by the quota group of the agent's model (#1925)", async () => {
	const at = Date.now();
	const quota = (group: string, usedPercent: number) => ({
		group,
		window: "5h",
		usedPercent,
		resetsAtMs: at + 3_600_000,
		capturedAtMs: at - 60_000,
	});
	const readings = (gemini: number) =>
		({
			antigravityLogins: [
				{
					credentialId: "agy-next",
					usage: {
						capturedAtMs: at - 60_000,
						groupWindows: [quota("Gemini Models", gemini), quota("Claude and GPT models", 10)],
						quotaGroups: ["Gemini Models", "Claude and GPT models"],
					},
				},
			],
		}) as unknown as Awaited<ReturnType<typeof usageRecent>>;
	const account = (id: string) => ({ id, provider: "antigravity" as const, name: id, dir: `/fixture/${id}` });
	const pool = [account("agy-old"), account("agy-next")];
	const decided = async (currentCredentialId: string, model: string) => {
		const props = { ...input(), failure: modelQuota(), provider: "antigravity" as const, currentCredentialId, model, pool };
		const pane = renderHook(() => useUsageLimitHandoff(props));
		await waitFor(() => expect(pane.result.current.view.kind).toBe("decided"));
		const { view } = pane.result.current;
		pane.unmount();
		return view.kind === "decided" ? view.decision : undefined;
	};
	// The other account's Gemini models are used up too, its Claude ones not.
	vi.mocked(usageRecent).mockResolvedValueOnce(readings(100));
	expect(await decided("agy-old", "gemini-4-neon")).toMatchObject({ kind: "refused", code: "no_available_account" });
	vi.mocked(usageRecent).mockResolvedValueOnce(readings(100));
	expect(await decided("agy-old", "claude-sonnet-5")).toMatchObject({ kind: "handoff", targetCredentialId: "agy-next" });
	// The first account has now met the limits of both groups, so nothing goes
	// back there: neither the same model nor another of the same group.
	for (const model of ["gemini-4-neon", "gemini-3.1-pro", "claude-sonnet-5", "gpt-6"]) {
		vi.mocked(usageRecent).mockResolvedValueOnce(readings(10));
		expect(await decided("agy-next", model), model).toMatchObject({ kind: "refused", code: "no_available_account" });
	}
});

it("offers an unread Antigravity account after a limit of its other group, and the one with most room first (#1925)", async () => {
	const at = Date.now();
	const usage = (credentialId: string, gemini: number) => ({
		credentialId,
		usage: {
			capturedAtMs: at - 60_000,
			groupWindows: ["Gemini Models", "Claude and GPT models"].map((group) => ({
				group,
				window: "5h",
				usedPercent: group === "Gemini Models" ? gemini : 0,
				resetsAtMs: at + 3_600_000,
				capturedAtMs: at - 60_000,
			})),
			quotaGroups: ["Gemini Models", "Claude and GPT models"],
		},
	});
	vi.mocked(usageRecent).mockResolvedValue({
		antigravityLogins: [usage("agy-b", 90), usage("agy-c", 10)],
	} as unknown as Awaited<ReturnType<typeof usageRecent>>);
	const account = (id: string) => ({ id, provider: "antigravity" as const, name: id, dir: `/fixture/${id}` });
	const pool = ["agy-a", "agy-b", "agy-c"].map(account);
	const base = { ...input(), failure: modelQuota(), provider: "antigravity" as const, pool };
	// The model is learned only after the agent moved on: the limit stays the
	// first account's.
	const props: HandoffInput = { ...base, currentCredentialId: "agy-a", model: null };
	const pane = renderHook((current: HandoffInput) => useUsageLimitHandoff(current), { initialProps: props });
	await waitFor(() => expect(pane.result.current.view.kind).toBe("decided"));
	pane.rerender({ ...props, currentCredentialId: "agy-b", model: "gemini-4-neon" });
	await waitFor(() =>
		expect(pane.result.current.view).toMatchObject({ decision: { kind: "handoff", targetCredentialId: "agy-c" } }),
	);
	pane.unmount();
	const next = async (currentCredentialId: string, model: string, from = pool) => {
		const other = { ...input(), failure: modelQuota(), provider: "antigravity" as const, pool: from, currentCredentialId, model };
		const shown = renderHook(() => useUsageLimitHandoff(other));
		await waitFor(() => expect(shown.result.current.view.kind).toBe("decided"));
		const { view } = shown.result.current;
		shown.unmount();
		return view.kind === "decided" ? view.decision : undefined;
	};
	// agy-b was never at its limit; agy-a, unread, was with its Gemini models.
	const two = [account("agy-a"), account("agy-b")];
	expect(await next("agy-c", "gemini-4-neon", [account("agy-c"), ...two])).toMatchObject({ targetCredentialId: "agy-b" });
	expect(await next("agy-b", "gpt-6", two)).toMatchObject({ kind: "handoff", targetCredentialId: "agy-a" });
	expect(await next("agy-b", "gemini-3.1-pro", two)).toMatchObject({ kind: "refused" });
});

it("offers no model a way back to an Antigravity account the provider stopped as a whole (#1925)", async () => {
	vi.mocked(usageRecent).mockResolvedValue({ antigravityLogins: [] } as unknown as Awaited<ReturnType<typeof usageRecent>>);
	const pool = ["agy-whole", "agy-other"].map((id) => ({ id, provider: "antigravity" as const, name: id, dir: `/fixture/${id}` }));
	const at = async (currentCredentialId: string, model: string) => {
		const props = { ...input(), provider: "antigravity" as const, pool, currentCredentialId, model };
		const pane = renderHook(() => useUsageLimitHandoff(props));
		await waitFor(() => expect(pane.result.current.view.kind).toBe("decided"));
		const { view } = pane.result.current;
		pane.unmount();
		return view.kind === "decided" ? view.decision : undefined;
	};
	expect(await at("agy-whole", "gemini-4-neon")).toMatchObject({ kind: "handoff", targetCredentialId: "agy-other" });
	expect(await at("agy-other", "claude-sonnet-5")).toMatchObject({ kind: "refused", code: "no_available_account" });
});

it("keeps an Antigravity limit to its model group once the failure's cause is read (#1925)", async () => {
	vi.mocked(usageRecent).mockResolvedValue({ antigravityLogins: [] } as unknown as Awaited<ReturnType<typeof usageRecent>>);
	const pool = ["agy-late", "agy-free"].map((id) => ({ id, provider: "antigravity" as const, name: id, dir: `/fixture/${id}` }));
	const base = { ...input(), provider: "antigravity" as const, pool };
	// The page with the failure is read before the one with its cause.
	const props: HandoffInput = { ...base, currentCredentialId: "agy-late", model: "gemini-4-neon" };
	const pane = renderHook((current: HandoffInput) => useUsageLimitHandoff(current), { initialProps: props });
	await waitFor(() => expect(pane.result.current.view.kind).toBe("decided"));
	pane.rerender({ ...props, failure: { ...modelQuota(), createdAtMs: props.failure?.createdAtMs ?? 0 } });
	await waitFor(() => expect(pane.result.current.view.kind).toBe("decided"));
	pane.unmount();
	const other = { ...base, failure: modelQuota(), currentCredentialId: "agy-free", model: "claude-sonnet-5" };
	const claude = renderHook(() => useUsageLimitHandoff(other));
	await waitFor(() =>
		expect(claude.result.current.view).toMatchObject({ decision: { kind: "handoff", targetCredentialId: "agy-late" } }),
	);
	claude.unmount();
});

it.each(["terminal", "chat"])("keeps a %s agent's limit without a cause to its model's group where the login has groups (#4621)", async (kind) => {
	const at = Date.now();
	const [full, free] = [`agy-${kind}-full`, `agy-${kind}-free`];
	// Read before the stop, so the stop outranks it for what it stopped.
	const usage = (credentialId: string, gemini: number, claude: number) => ({
		credentialId,
		usage: {
			capturedAtMs: at - 600_000,
			groupWindows: ([["Gemini Models", gemini], ["Claude and GPT models", claude]] as const).map(([group, usedPercent]) => ({
				group, window: "5h", usedPercent, resetsAtMs: at + 3_600_000, capturedAtMs: at - 600_000,
			})),
			quotaGroups: ["Gemini Models", "Claude and GPT models"],
		},
	});
	vi.mocked(usageRecent).mockResolvedValue({
		antigravityLogins: [usage(full, kind === "terminal" ? 100 : 60, 10), usage(free, 10, 100)],
	} as unknown as Awaited<ReturnType<typeof usageRecent>>);
	const pool = [full, free].map((id) => ({ id, provider: "antigravity" as const, name: id, dir: `/fixture/${id}` }));
	const failure = { itemId: `stop-${kind}`, createdAtMs: at - 60_000, reason: "usage_limit" as const };
	const at1 = { ...input(), agentId: `agent-${kind}-1`, provider: "antigravity" as const, pool, failure, currentCredentialId: full, model: "gemini-4-neon" };
	const first = renderHook(() => useUsageLimitHandoff(at1));
	await waitFor(() => expect(first.result.current.view).toMatchObject({ decision: { kind: "handoff", targetCredentialId: free } }));
	first.unmount();
	const at2 = { ...at1, agentId: `agent-${kind}-2`, currentCredentialId: free, model: "claude-opus-5.5" };
	const second = renderHook(() => useUsageLimitHandoff(at2));
	await waitFor(() => expect(second.result.current.view).toMatchObject({ decision: { kind: "handoff", targetCredentialId: full } }));
	second.unmount();
});

it("keeps the limits of two agents that stopped on one login, each to its group (#4621)", async () => {
	const at = Date.now();
	const quotaGroups = ["Gemini Models", "Claude and GPT models"];
	const usage = (credentialId: string) => ({
		credentialId,
		usage: {
			capturedAtMs: at - 600_000,
			groupWindows: quotaGroups.map((group) => ({ group, window: "5h", usedPercent: 40, resetsAtMs: at + 3_600_000, capturedAtMs: at - 600_000 })),
			quotaGroups,
		},
	});
	// The login both stopped on isn't read; another names the groups.
	vi.mocked(usageRecent).mockResolvedValue({ antigravityLogins: [usage("agy-two-other")] } as unknown as Awaited<ReturnType<typeof usageRecent>>);
	const pool = ["agy-two", "agy-two-other"].map((id) => ({ id, provider: "antigravity" as const, name: id, dir: `/fixture/${id}` }));
	const stopped = (agentId: string, model: string, createdAtMs: number, currentCredentialId = "agy-two") => ({
		...input(), agentId, model, currentCredentialId, provider: "antigravity" as const, pool,
		failure: { itemId: agentId, createdAtMs, reason: "usage_limit" as const },
	});
	const gemini = stopped("two-gemini", "gemini-4-neon", at - 60_000);
	const claude = stopped("two-claude", "claude-opus-5.5", at - 50_000);
	const both = renderHook(() => [useUsageLimitHandoff(gemini), useUsageLimitHandoff(claude)] as const);
	await waitFor(() => {
		for (const { view } of both.result.current) expect(view).toMatchObject({ decision: { kind: "handoff", targetCredentialId: "agy-two-other" } });
	});
	both.unmount();
	for (const model of ["gemini-4-neon", "claude-opus-5.5"]) {
		const next = stopped(`two-next-${model}`, model, at - 40_000, "agy-two-other");
		const shown = renderHook(() => useUsageLimitHandoff(next));
		await waitFor(() => expect(shown.result.current.view, model).toMatchObject({ decision: { kind: "refused" } }));
		shown.unmount();
	}
});

it("keeps a stop to the group it was in once the agent goes on with the other group's model (#4621)", async () => {
	const at = Date.now();
	const quotaGroups = ["Gemini Models", "Claude and GPT models"];
	const usage = (credentialId: string, gemini: number, claude: number) => ({
		credentialId,
		usage: {
			capturedAtMs: at - 600_000,
			groupWindows: quotaGroups.map((group, index) => ({
				group, window: "5h", usedPercent: index === 0 ? gemini : claude, resetsAtMs: at + 3_600_000, capturedAtMs: at - 600_000,
			})),
			quotaGroups,
		},
	});
	vi.mocked(usageRecent).mockResolvedValue({
		antigravityLogins: [usage("agy-went-on", 10, 60), usage("agy-gemini-full", 100, 10)],
	} as unknown as Awaited<ReturnType<typeof usageRecent>>);
	const pool = ["agy-went-on", "agy-gemini-full"].map((id) => ({ id, provider: "antigravity" as const, name: id, dir: `/fixture/${id}` }));
	const stopped = {
		...input(), agentId: "went-on", provider: "antigravity" as const, pool, currentCredentialId: "agy-went-on", model: "claude-opus-5.5",
		failure: {
			itemId: "went-on", createdAtMs: at - 60_000, reason: "usage_limit" as const,
			cause: { error: "model_quota_exhausted", status: null, words: null, requiredRuntimeVersion: null },
		},
	};
	const { result, rerender, unmount } = renderHook((props: typeof stopped) => useUsageLimitHandoff(props), { initialProps: stopped });
	await waitFor(() => expect(result.current.view).toMatchObject({ decision: { kind: "handoff", targetCredentialId: "agy-gemini-full" } }));
	// The same stop, once "Go on with" changed the model.
	rerender({ ...stopped, model: "gemini-4-neon" });
	await waitFor(() => expect(result.current.view).toMatchObject({ decision: { kind: "refused" } }));
	unmount();
	const other = { ...stopped, agentId: "gemini-stop", currentCredentialId: "agy-gemini-full", model: "gemini-4-neon", failure: { ...stopped.failure, itemId: "gemini-stop" } };
	const second = renderHook(() => useUsageLimitHandoff(other));
	await waitFor(() => expect(second.result.current.view).toMatchObject({ decision: { kind: "handoff", targetCredentialId: "agy-went-on" } }));
	second.unmount();
});
