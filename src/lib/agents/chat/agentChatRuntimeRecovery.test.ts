import { assert, beforeEach, describe, expect, it, vi } from "vitest";
import {
	type AgentChatSessionPort,
	currentProviderExit,
	recoverConversationRuntime,
	resumeChoosesAccountAgain,
	resumeExitedProvider,
} from "@/lib/agents/chat/agentChatRuntimeRecovery";
import type {
	AgentChatProviderResume,
	AgentChatSessionSnapshot,
} from "@/lib/agents/chat/agentChatSessionView";
import type {
	AgentInteractionBindingV1,
	AgentTimelinePageV1,
	AgentTimelineRowV1,
} from "@/lib/agents/chat/agentConversationContract";
import { presentProviderExit } from "@/lib/agents/chat/providerExitPresentation";
import {
	applyStructuredAgentRuntimeUpdate,
	type StructuredAgentWait,
	structuredAgentWait,
} from "@/lib/agents/structuredAgentRuntime";
import { t } from "@/lib/i18n";
import type { DureAgentActivityV1 } from "@/lib/ipc/dureAgentActivity";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const runtime = vi.hoisted(() => ({ startStopped: vi.fn() }));
vi.mock("@/lib/agents/agentRuntimeStart", () => ({
	startStoppedAgentRuntime: runtime.startStopped,
}));
// The runtime behind the conversation runs, unless a case says otherwise:
// only its provider exited.
beforeEach(() => {
	runtime.startStopped.mockReset().mockResolvedValue(false);
});

const routeAuthority = testDureBackendRouteAuthority("backend", "one");

function lifecycle(
	sequence: number,
	state: "session_ready" | "session_exited",
): AgentTimelineRowV1 {
	return {
		cursor: { epoch: "timeline-1", sequence },
		item: {
			itemId: `lifecycle-${sequence}`,
			turnId: null,
			clientMessageId: null,
			providerMessageId: null,
			createdAtMs: sequence,
			body: {
				type: "lifecycle",
				state,
				detail:
					state === "session_exited" ? '{"code":143,"signal":null}' : null,
			},
		},
	};
}

function page(...rows: AgentTimelineRowV1[]): AgentTimelinePageV1 {
	return { ...chatComposerSessionFixture("claude").page!, liveText: [], rows };
}

const EXITED = page(
	lifecycle(1, "session_ready"),
	lifecycle(2, "session_exited"),
);
const RELAUNCHED: AgentInteractionBindingV1 = {
	...EXITED.binding,
	runtime: { runtimeGeneration: "runtime-2", providerEpoch: "query-2" },
	bindingRevision: 2,
};

function refusal(
	code: string,
	kind: "operation" | "authority_changed" = "operation",
	message = code,
) {
	return new DureBackendRequestError(
		code,
		message,
		kind === "operation"
			? { kind, disposition: "retry_same" }
			: { kind: "authority_changed" },
	);
}

/** A session whose conversation shows `initial`; the backend's recover runs
 * `recover`, and reading the conversation again shows `next()`. */
function resumeSession(
	recover: () => Promise<AgentInteractionBindingV1>,
	next: () => Partial<AgentChatSessionSnapshot> = () => ({}),
	initial = EXITED,
) {
	let snapshot: AgentChatSessionSnapshot = {
		phase: "ready",
		reconnecting: false,
		sending: false,
		savingGoal: false,
		retryTurnAvailable: false,
		queuedMessages: [],
		interrupting: false,
		loadingOlder: false,
		page: initial,
	};
	const states: Array<AgentChatProviderResume | undefined> = [];
	const port: AgentChatSessionPort = {
		client: { recover: vi.fn(recover) },
		snapshot: () => snapshot,
		update: (patch) => {
			snapshot = { ...snapshot, ...patch };
			states.push(patch.providerResume);
		},
		authority: () => ({ binding: snapshot.page!.binding, routeAuthority }),
		reobserve: vi.fn(async () => {
			snapshot = { ...snapshot, ...next() };
		}),
		send: vi.fn(async () => {}),
	};
	return { port, states, current: () => snapshot };
}

describe("recoverConversationRuntime", () => {
	it("returns the binding the backend answered with", async () => {
		const client = { recover: vi.fn(async () => RELAUNCHED) };
		await expect(
			recoverConversationRuntime(client, EXITED.binding, routeAuthority),
		).resolves.toEqual({ kind: "recovered", binding: RELAUNCHED });
		expect(client.recover).toHaveBeenCalledWith(EXITED.binding, routeAuthority);
	});

	it.each([
		["a conflict", refusal("agent_conversation_conflict")],
		[
			"a changed route",
			refusal("agent_conversation_request_invalid", "authority_changed"),
		],
	])("returns %s as a runtime that already moved on", async (_name, error) => {
		const client = { recover: vi.fn(async () => Promise.reject(error)) };
		await expect(
			recoverConversationRuntime(client, EXITED.binding, routeAuthority),
		).resolves.toEqual({ kind: "moved_on", refusal: error });
	});

	it("rejects with any other refusal", async () => {
		const error = refusal("agent_conversation_runtime_unavailable");
		const client = { recover: vi.fn(async () => Promise.reject(error)) };
		await expect(
			recoverConversationRuntime(client, EXITED.binding, routeAuthority),
		).rejects.toBe(error);
	});
});

describe("currentProviderExit", () => {
	const exit = { itemId: "lifecycle-2", reason: "exit 143" };
	const relaunched: AgentChatProviderResume = {
		exitItemId: "lifecycle-2",
		state: "relaunched",
		runtime: RELAUNCHED.runtime,
	};

	it("is the timeline's newest exit", () => {
		expect(currentProviderExit({ page: EXITED })).toEqual(exit);
		expect(
			currentProviderExit({
				page: page(...EXITED.rows, lifecycle(3, "session_ready")),
			}),
		).toBeUndefined();
	});

	it("is over once the conversation is bound to the runtime a Resume relaunched", () => {
		expect(
			currentProviderExit({
				page: { ...EXITED, binding: RELAUNCHED },
				providerResume: relaunched,
			}),
		).toBeUndefined();
		// Not yet read again: the page still names the runtime that exited.
		expect(
			currentProviderExit({ page: EXITED, providerResume: relaunched }),
		).toEqual(exit);
		// A later exit is a new episode.
		expect(
			currentProviderExit({
				page: {
					...page(...EXITED.rows, lifecycle(3, "session_exited")),
					binding: RELAUNCHED,
				},
				providerResume: relaunched,
			}),
		).toEqual({ itemId: "lifecycle-3", reason: "exit 143" });
	});
});

describe("a wait of the queued prompt that stands as the exit (#3475)", () => {
	const RUNNING = page(lifecycle(1, "session_ready"));
	const wait = (
		kind: string,
		code?: string,
		check?: string,
	): StructuredAgentWait => ({
		kind,
		...(code && { code }),
		...(check && { check }),
		attentionId: `wait:${code ?? kind}:message-1`,
	});
	const STALE = wait("login", "managed_provider_credential_stale");
	const RESUME = wait("resume", "claude_conversation_attach_failed");
	const exitOf = (runtimeWait: StructuredAgentWait) => ({
		itemId: runtimeWait.attentionId,
		reason: null,
		wait: runtimeWait,
	});

	it("stands for the session's own login, worded as a refused Resume reads, and never by its code", () => {
		for (const [runtimeWait, words, again] of [
			[
				STALE,
				t("agents.chat.resumeLoginChanged", {
					reason: t("agents.runtime.keptLogin.stale"),
				}),
				true,
			],
			[
				wait("login", "codex_app_server_credential_unavailable"),
				t("agents.runtime.keptLogin.signedOut"),
				false,
			],
			[
				wait(
					"login",
					"managed_provider_credential_unavailable",
					"credential_overlay_unwritable",
				),
				t("agents.runtime.keptLogin.check", {
					check: t("agents.accountCheck.unwritable"),
				}),
				false,
			],
		] as const) {
			const session = { page: RUNNING, runtimeWait };
			const exit = currentProviderExit(session);
			expect(exit).toEqual(exitOf(runtimeWait));
			const notice = presentProviderExit(exit!, undefined);
			expect(notice.ended).toEqual({
				message: t("sessions.recovery.ended"),
			});
			expect(notice.outcome).toEqual({
				message: t("agents.chat.resumeFailed", { reason: words }),
			});
			expect(notice.cause).toBeUndefined();
			expect(notice.action).toBe(t("agents.chat.resumeSession"));
			expect(JSON.stringify(notice)).not.toContain(runtimeWait.code);
			// A login added again puts the account menu on the current account.
			expect(resumeChoosesAccountAgain(session)).toBe(again);
		}
	});

	it("stands for a Resume, which its provider didn't start", () => {
		const exit = currentProviderExit({ page: RUNNING, runtimeWait: RESUME });
		expect(exit).toEqual(exitOf(RESUME));
		const notice = presentProviderExit(exit!, undefined);
		expect(notice.cause).toEqual({
			message: t("agents.chat.runtimeRepair.startCause"),
		});
		expect(notice.outcome).toBeUndefined();
		expect(JSON.stringify(notice)).not.toContain("attach_failed");
		expect(
			resumeChoosesAccountAgain({ page: RUNNING, runtimeWait: RESUME }),
		).toBe(false);
	});

	it("names a missing folder before Resume and after an older host refuses it", () => {
		const gone = wait("person", "agent_runtime_workspace_unavailable");
		const exit = exitOf(gone);
		const code = "agent_conversation_request_invalid";
		for (const answer of [undefined, {
			exitItemId: gone.attentionId,
			state: "failed" as const,
			refusal: { code, message: code },
		}]) {
			const notice = presentProviderExit(exit, answer);
			expect(notice.cause?.message).toBe(t("agents.chat.restoreFolder"));
			expect(notice.outcome).toBeUndefined();
		}
		const newer = presentProviderExit(exit, {
			exitItemId: gone.attentionId,
			state: "failed",
			refusal: { code: "agent_conversation_conflict", message: "Session changed" },
		});
		expect(newer.cause?.message).not.toBe(t("agents.chat.restoreFolder"));
		expect(newer.outcome?.message).toContain("Session changed");
	});

	it("stands for a person's fix, which a Resume then starts again", () => {
		const PERSON = wait("person", "managed_provider_request_invalid");
		const exit = currentProviderExit({ page: RUNNING, runtimeWait: PERSON });
		expect(exit).toEqual(exitOf(PERSON));
		const notice = exit && presentProviderExit(exit, undefined);
		expect(notice).toMatchObject({
			action: t("agents.chat.resumeSession"),
			pending: false,
			cause: { message: t("agents.chat.waitsForFix") },
		});
		expect(notice?.outcome).toBeUndefined();
		expect(JSON.stringify(notice)).not.toContain(PERSON.code);
		expect(
			resumeChoosesAccountAgain({ page: RUNNING, runtimeWait: PERSON }),
		).toBe(false);
	});

	it("says nothing new for a kind it doesn't know, or a login it doesn't word", () => {
		for (const runtimeWait of [
			wait("future_kind"),
			wait("login", "future_login_reason"),
			wait("login"),
		]) {
			const session = { page: RUNNING, runtimeWait };
			expect(currentProviderExit(session), runtimeWait.kind).toBeUndefined();
			expect(resumeChoosesAccountAgain(session)).toBe(false);
		}
	});

	it("gives way to an exit row, which carries the provider's words", () => {
		expect(currentProviderExit({ page: EXITED, runtimeWait: STALE })).toEqual({
			itemId: "lifecycle-2",
			reason: "exit 143",
		});
	});

	it("gives way to the answer to the person's own Resume", () => {
		const refused: AgentChatProviderResume = {
			exitItemId: STALE.attentionId,
			state: "failed",
			refusal: {
				code: "agent_conversation_provider_failed",
				message: "launch_failed: Claude needs to sign in again",
			},
		};
		const session = {
			page: RUNNING,
			runtimeWait: STALE,
			providerResume: refused,
		};
		const notice = presentProviderExit(currentProviderExit(session)!, refused);
		expect(notice.outcome).toEqual({
			message: t("agents.chat.resumeFailed", {
				reason: "launch_failed: Claude needs to sign in again",
			}),
			detail: "agent_conversation_provider_failed",
		});
		// That refusal names no login choosing the account again clears.
		expect(resumeChoosesAccountAgain(session)).toBe(false);
		// While it runs, Resume waits for it, and the wait still says why.
		const running = presentProviderExit(exitOf(STALE), {
			exitItemId: STALE.attentionId,
			state: "resuming",
		});
		expect(running.pending).toBe(true);
		expect(running.outcome?.message).toContain(
			t("agents.runtime.keptLogin.stale"),
		);
	});

	/** The Agent's tier reading while its prompt waits on `runtimeWait`, and
	 * the reading after it, which has no wait. */
	const tier = (runtimeWait: StructuredAgentWait) => {
		const agent = {
			id: "agent-1",
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId: "local",
				interactionSessionId: "interaction-1",
			},
		} as const;
		const { attentionId, ...form } = runtimeWait;
		const reading = (
			patch: Partial<DureAgentActivityV1>,
		): DureAgentActivityV1 => ({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			lifecycle: "running",
			activity: "waiting",
			attention: "none",
			timelineEpoch: "timeline-1",
			turnCompletedSequence: "0",
			...patch,
		});
		const parked = applyStructuredAgentRuntimeUpdate(undefined, {
			kind: "snapshot",
			agents: [reading({ attention: "error", attentionId, wait: form })],
		});
		const next = applyStructuredAgentRuntimeUpdate(parked, {
			kind: "changes",
			changes: [reading({ activity: "working" })],
			removed: [],
		});
		return {
			waiting: structuredAgentWait(agent, { local: parked }),
			after: structuredAgentWait(agent, { local: next }),
		};
	};

	it("ends when the login comes back: the next reading has no wait", () => {
		const { waiting, after } = tier(STALE);
		expect(waiting).toEqual(STALE);
		expect(
			currentProviderExit({ page: RUNNING, runtimeWait: waiting }),
		).toEqual(exitOf(STALE));
		expect(after).toBeUndefined();
		expect(
			currentProviderExit({ page: RUNNING, runtimeWait: after }),
		).toBeUndefined();
	});

	/** A tier reading the test changes, as the store's changes do. */
	const feed = (initial: StructuredAgentWait | undefined) => {
		let wait = initial;
		const listeners = new Set<() => void>();
		return {
			read: () => wait,
			subscribe: (listener: () => void) => {
				listeners.add(listener);
				return () => {
					listeners.delete(listener);
				};
			},
			announce(next: StructuredAgentWait | undefined) {
				wait = next;
				for (const listener of listeners) listener();
			},
			listening: () => listeners.size,
		};
	};
	const relaunched = {
		exitItemId: RESUME.attentionId,
		state: "relaunched",
		runtime: RELAUNCHED.runtime,
	} as const;

	it("ends with a Resume that works: it relaunches, and the next reading has no wait", async () => {
		const { waiting, after } = tier(RESUME);
		const tierFeed = feed(waiting);
		const { port, states, current } = resumeSession(
			async () => RELAUNCHED,
			() => ({ page: { ...RUNNING, binding: RELAUNCHED } }),
			RUNNING,
		);
		const resumed = resumeExitedProvider(port, tierFeed);
		await vi.waitFor(() => expect(tierFeed.listening()).toBe(1));
		expect(port.client.recover).toHaveBeenCalledWith(
			RUNNING.binding,
			routeAuthority,
		);
		// The feed announces the wait's end after this answer, so the reading
		// still holds it: the relaunch keeps the strip, and its Resume, away.
		expect(states).toEqual([
			{ exitItemId: RESUME.attentionId, state: "resuming" },
			relaunched,
		]);
		expect(
			currentProviderExit({ ...current(), runtimeWait: tierFeed.read() }),
		).toBeUndefined();
		tierFeed.announce(after);
		await resumed;
		expect(states[states.length - 1]).toBeUndefined();
		expect(tierFeed.listening()).toBe(0);
		expect(
			currentProviderExit({ ...current(), runtimeWait: tierFeed.read() }),
		).toBeUndefined();
		// Without the wait, the session has nothing to resume.
		const idle = resumeSession(async () => RELAUNCHED, undefined, RUNNING);
		await resumeExitedProvider(idle.port, feed(after));
		expect(idle.port.client.recover).not.toHaveBeenCalled();
	});

	it("settles at once when the wait ended before the Resume's answer", async () => {
		const { waiting, after } = tier(RESUME);
		const tierFeed = feed(waiting);
		const { port, states } = resumeSession(
			async () => {
				tierFeed.announce(after);
				return RELAUNCHED;
			},
			() => ({ page: { ...RUNNING, binding: RELAUNCHED } }),
			RUNNING,
		);
		await resumeExitedProvider(port, tierFeed);
		expect(states[states.length - 1]).toBeUndefined();
		expect(tierFeed.listening()).toBe(0);
	});

	it("shows the wait again when a Resume that relaunched didn't end it", async () => {
		vi.useFakeTimers();
		try {
			const { waiting } = tier(RESUME);
			const tierFeed = feed(waiting);
			const { port, states, current } = resumeSession(
				async () => RELAUNCHED,
				() => ({ page: { ...RUNNING, binding: RELAUNCHED } }),
				RUNNING,
			);
			const resumed = resumeExitedProvider(port, tierFeed);
			await vi.waitFor(() => expect(tierFeed.listening()).toBe(1));
			await vi.advanceTimersByTimeAsync(5_000);
			await resumed;
			expect(states[states.length - 1]).toBeUndefined();
			expect(tierFeed.listening()).toBe(0);
			expect(
				currentProviderExit({ ...current(), runtimeWait: tierFeed.read() }),
			).toEqual(exitOf(RESUME));
		} finally {
			vi.useRealTimers();
		}
	});

	it("moves a refused Resume's answer on to the wait the refusal leaves, and ends it with the wait", async () => {
		const tierFeed = feed(tier(RESUME).waiting);
		const error = refusal("agent_conversation_runtime_unavailable");
		const { port, current } = resumeSession(
			async () => {
				throw error;
			},
			undefined,
			RUNNING,
		);
		await expect(resumeExitedProvider(port, tierFeed)).rejects.toBe(error);
		expect(current().providerResume).toMatchObject({
			exitItemId: RESUME.attentionId,
			state: "failed",
		});
		// The backend keeps the prompt waiting under another code.
		const again = wait("resume", "managed_provider_stop_failed");
		tierFeed.announce(again);
		expect(current().providerResume).toMatchObject({
			exitItemId: again.attentionId,
			state: "failed",
		});
		const exit = currentProviderExit({ ...current(), runtimeWait: again });
		expect(exit?.itemId).toBe(again.attentionId);
		expect(
			exit && presentProviderExit(exit, current().providerResume).outcome,
		).toBeDefined();
		// A reading without a wait ends the answer with the wait.
		tierFeed.announce(undefined);
		expect(current().providerResume).toBeUndefined();
		expect(tierFeed.listening()).toBe(0);
		// A later wait under the same attention starts unanswered.
		tierFeed.announce(again);
		const later = currentProviderExit({ ...current(), runtimeWait: again });
		expect(
			later && presentProviderExit(later, current().providerResume),
		).toEqual(
			expect.objectContaining({
				action: t("agents.chat.resumeSession"),
				pending: false,
				cause: { message: t("agents.chat.runtimeRepair.startCause") },
			}),
		);
		expect(
			later && presentProviderExit(later, current().providerResume).outcome,
		).toBeUndefined();
	});

	it("shows a refused Resume's answer under a person's fix, the line it waits on staying above it", async () => {
		const PERSON = wait("person", "managed_provider_request_invalid");
		const tierFeed = feed(tier(PERSON).waiting);
		const error = refusal("agent_conversation_runtime_unavailable");
		const { port, current } = resumeSession(
			async () => {
				throw error;
			},
			undefined,
			RUNNING,
		);
		await expect(resumeExitedProvider(port, tierFeed)).rejects.toBe(error);
		const exit = currentProviderExit({ ...current(), runtimeWait: PERSON });
		const notice = exit && presentProviderExit(exit, current().providerResume);
		expect(notice?.cause).toEqual({ message: t("agents.chat.waitsForFix") });
		expect(notice?.outcome).toBeDefined();
		expect(notice?.action).toBe(t("agents.chat.resumeSession"));
		// A record without the wait ends the answer with it.
		tierFeed.announce(undefined);
		expect(current().providerResume).toBeUndefined();
		expect(tierFeed.listening()).toBe(0);
	});

	it("lets a later failure say its own words once the refusal's wait has been read", async () => {
		vi.useFakeTimers();
		try {
			const PERSON = wait("person", "managed_provider_request_invalid");
			const tierFeed = feed(tier(PERSON).waiting);
			const error = refusal("agent_conversation_runtime_unavailable");
			const { port, current } = resumeSession(
				async () => {
					throw error;
				},
				undefined,
				RUNNING,
			);
			await expect(resumeExitedProvider(port, tierFeed)).rejects.toBe(error);
			expect(current().providerResume).toBeDefined();
			// After the person's fix, recovery's own start fails on its login.
			await vi.advanceTimersByTimeAsync(5_000);
			tierFeed.announce(STALE);
			expect(current().providerResume).toBeUndefined();
			expect(tierFeed.listening()).toBe(0);
			const exit = currentProviderExit({ ...current(), runtimeWait: STALE });
			expect(
				exit && presentProviderExit(exit, current().providerResume).outcome,
			).toEqual({
				message: t("agents.chat.resumeFailed", {
					reason: t("agents.chat.resumeLoginChanged", {
						reason: t("agents.runtime.keptLogin.stale"),
					}),
				}),
			});
			expect(
				resumeChoosesAccountAgain({ ...current(), runtimeWait: STALE }),
			).toBe(true);
		} finally {
			vi.useRealTimers();
		}
	});

	it("moves a refused Resume's answer on to a wait that only a person's fix ends", async () => {
		const tierFeed = feed(tier(STALE).waiting);
		const error = refusal("agent_conversation_runtime_unavailable");
		const { port, current } = resumeSession(
			async () => {
				throw error;
			},
			undefined,
			RUNNING,
		);
		await expect(resumeExitedProvider(port, tierFeed)).rejects.toBe(error);
		const person = wait("person", "agent_runtime_recovery_required");
		tierFeed.announce(person);
		expect(current().providerResume).toMatchObject({
			exitItemId: person.attentionId,
			state: "failed",
		});
		const exit = currentProviderExit({ ...current(), runtimeWait: person });
		expect(exit?.itemId).toBe(person.attentionId);
		expect(
			exit && presentProviderExit(exit, current().providerResume).outcome,
		).toBeDefined();
		// A person's fix isn't a login choosing its account again clears.
		expect(
			resumeChoosesAccountAgain({ ...current(), runtimeWait: person }),
		).toBe(false);
		tierFeed.announce(undefined);
		expect(current().providerResume).toBeUndefined();
		expect(tierFeed.listening()).toBe(0);
	});

	it("reads a Resume that ended the wait without a relaunch as one that worked", async () => {
		const { waiting, after } = tier(RESUME);
		const tierFeed = feed(waiting);
		const { port, states } = resumeSession(
			async () => RUNNING.binding,
			undefined,
			RUNNING,
		);
		const resumed = resumeExitedProvider(port, tierFeed);
		await vi.waitFor(() => expect(tierFeed.listening()).toBe(1));
		tierFeed.announce(after);
		await resumed;
		expect(states).toEqual([
			{ exitItemId: RESUME.attentionId, state: "resuming" },
			undefined,
		]);
		expect(tierFeed.listening()).toBe(0);
	});

	it("says a Resume didn't restart a wait it didn't end, until the wait ends", async () => {
		vi.useFakeTimers();
		try {
			const tierFeed = feed(tier(RESUME).waiting);
			const { port, states, current } = resumeSession(
				async () => RUNNING.binding,
				undefined,
				RUNNING,
			);
			const resumed = resumeExitedProvider(port, tierFeed);
			await vi.waitFor(() => expect(tierFeed.listening()).toBe(1));
			await vi.advanceTimersByTimeAsync(5_000);
			await resumed;
			expect(states).toEqual([
				{ exitItemId: RESUME.attentionId, state: "resuming" },
				{ exitItemId: RESUME.attentionId, state: "not_restarted" },
			]);
			tierFeed.announce(undefined);
			expect(current().providerResume).toBeUndefined();
			expect(tierFeed.listening()).toBe(0);
		} finally {
			vi.useRealTimers();
		}
	});

	it("reads as today from a backend without the wait form", () => {
		expect(currentProviderExit({ page: RUNNING })).toBeUndefined();
		expect(currentProviderExit({ page: EXITED })).toEqual({
			itemId: "lifecycle-2",
			reason: "exit 143",
		});
		expect(resumeChoosesAccountAgain({ page: RUNNING })).toBe(false);
	});
});

describe("resumeExitedProvider", () => {
	it("clears once the relaunched session's start is on the timeline", async () => {
		const { port, states, current } = resumeSession(
			async () => RELAUNCHED,
			() => ({
				page: {
					...page(...EXITED.rows, lifecycle(3, "session_ready")),
					binding: RELAUNCHED,
				},
			}),
		);
		await resumeExitedProvider(port);
		expect(port.client.recover).toHaveBeenCalledWith(
			EXITED.binding,
			routeAuthority,
		);
		expect(port.reobserve).toHaveBeenCalledOnce();
		expect(states).toEqual([
			{ exitItemId: "lifecycle-2", state: "resuming" },
			{
				exitItemId: "lifecycle-2",
				state: "relaunched",
				runtime: RELAUNCHED.runtime,
			},
			undefined,
		]);
		expect(current().providerResume).toBeUndefined();
	});

	it("ends the exit from the receipt when the backend records no start yet", async () => {
		const { port, current } = resumeSession(
			async () => RELAUNCHED,
			() => ({ page: { ...EXITED, binding: RELAUNCHED } }),
		);
		await resumeExitedProvider(port);
		expect(current().providerResume).toEqual({
			exitItemId: "lifecycle-2",
			state: "relaunched",
			runtime: RELAUNCHED.runtime,
		});
		expect(currentProviderExit(current())).toBeUndefined();
	});

	it("records an unchanged runtime as not restarted without reading again", async () => {
		const { port, current } = resumeSession(async () => EXITED.binding);
		await resumeExitedProvider(port);
		expect(port.reobserve).not.toHaveBeenCalled();
		expect(current().providerResume).toEqual({
			exitItemId: "lifecycle-2",
			state: "not_restarted",
		});
	});

	it("shows a refusal that the session's own recovery tolerates, then reads again", async () => {
		const error = refusal("agent_conversation_conflict");
		const { port, current } = resumeSession(async () => Promise.reject(error));
		await resumeExitedProvider(port);
		expect(port.reobserve).toHaveBeenCalledOnce();
		expect(current().providerResume).toEqual({
			exitItemId: "lifecycle-2",
			state: "failed",
			refusal: {
				code: "agent_conversation_conflict",
				message: "agent_conversation_conflict",
			},
		});
	});

	describe("of a runtime that does not run (#3631)", () => {
		// Stopped by its person, hibernated or parked: recover starts none of
		// these, and refuses each as a runtime that moved on.
		const refused = () => Promise.reject(refusal("agent_conversation_conflict"));
		const started = () => ({
			page: {
				...page(...EXITED.rows, lifecycle(3, "session_ready")),
				binding: RELAUNCHED,
			},
		});

		it("starts it, and the conversation read after the start stands as the relaunch", async () => {
			runtime.startStopped.mockResolvedValue(true);
			const { port, states, current } = resumeSession(refused, started);
			await resumeExitedProvider(port);
			expect(port.client.recover).toHaveBeenCalledOnce();
			expect(runtime.startStopped).toHaveBeenCalledExactlyOnceWith(
				EXITED.binding.agentId,
				routeAuthority.profileId,
			);
			expect(port.reobserve).toHaveBeenCalledOnce();
			expect(states).toEqual([
				{ exitItemId: "lifecycle-2", state: "resuming" },
				{
					exitItemId: "lifecycle-2",
					state: "relaunched",
					runtime: RELAUNCHED.runtime,
				},
				undefined,
			]);
			expect(currentProviderExit(current())).toBeUndefined();
		});

		it("stands as the relaunch while the conversation it runs on cannot be read yet", async () => {
			runtime.startStopped.mockResolvedValue(true);
			const { port, current } = resumeSession(refused);
			vi.mocked(port.reobserve).mockRejectedValue(new Error("unreachable"));
			await resumeExitedProvider(port);
			expect(current().providerResume).toEqual({
				exitItemId: "lifecycle-2",
				state: "relaunched",
				runtime: EXITED.binding.runtime,
			});
			expect(currentProviderExit(current())).toBeUndefined();
		});

		it("shows the refusal of a runtime that runs, as before", async () => {
			const { port, current } = resumeSession(refused);
			await resumeExitedProvider(port);
			expect(runtime.startStopped).toHaveBeenCalledOnce();
			expect(port.reobserve).toHaveBeenCalledOnce();
			expect(current().providerResume).toEqual({
				exitItemId: "lifecycle-2",
				state: "failed",
				refusal: {
					code: "agent_conversation_conflict",
					message: "agent_conversation_conflict",
				},
			});
		});

		it("explains a missing folder on Resume without sending or starting another session", async () => {
			const code = "agent_conversation_request_invalid";
			const error = new DureBackendRequestError(
				code, code, { kind: "operation", disposition: "terminal" },
				{ reasonCode: "agent_runtime_workspace_unavailable" },
			);
			const { port, current } = resumeSession(() => Promise.reject(error));
			await expect(resumeExitedProvider(port)).rejects.toBe(error);
			const exit = currentProviderExit(current());
			assert.isDefined(exit);
			const notice = presentProviderExit(exit, current().providerResume);
			expect(notice.cause?.message).toBe(t("agents.chat.restoreFolder"));
			expect(notice.outcome).toBeUndefined();
			expect(port.send).not.toHaveBeenCalled();
			expect(port.client.recover).toHaveBeenCalledOnce();
			expect(runtime.startStopped).not.toHaveBeenCalled();
		});

		it("records a start that failed in its own words and rethrows it", async () => {
			const error = refusal("agent_runtime_repair_required");
			runtime.startStopped.mockRejectedValue(error);
			const { port, current } = resumeSession(refused);
			await expect(resumeExitedProvider(port)).rejects.toBe(error);
			expect(port.reobserve).not.toHaveBeenCalled();
			expect(current().providerResume).toEqual({
				exitItemId: "lifecycle-2",
				state: "failed",
				refusal: {
					code: "agent_runtime_repair_required",
					message: "agent_runtime_repair_required",
				},
			});
		});

		it.each([
			["relaunched", async () => RELAUNCHED],
			["left running", async () => EXITED.binding],
			[
				"refused for another reason",
				() => Promise.reject(refusal("agent_conversation_provider_failed")),
			],
		])("asks nothing of the runtime behind a provider recover %s", async (_name, recover) => {
			const { port } = resumeSession(recover, started);
			await resumeExitedProvider(port).catch(() => {});
			expect(runtime.startStopped).not.toHaveBeenCalled();
		});
	});

	it("records any other refusal as the backend said it and rethrows it", async () => {
		const error = refusal(
			"agent_conversation_provider_failed",
			"operation",
			"launch_failed: Claude needs to sign in again",
		);
		const { port, current } = resumeSession(async () => Promise.reject(error));
		await expect(resumeExitedProvider(port)).rejects.toBe(error);
		expect(port.reobserve).not.toHaveBeenCalled();
		expect(current().providerResume).toEqual({
			exitItemId: "lifecycle-2",
			state: "failed",
			refusal: {
				code: "agent_conversation_provider_failed",
				message: "launch_failed: Claude needs to sign in again",
			},
		});
	});

	describe("refused for the session's own login (#2662)", () => {
		/** A refusal with the code it always had and the runtime's own code
		 * beside it, as the backend names it since #2662. */
		const refusedFor = (code: string, reasonCode: unknown) =>
			new DureBackendRequestError(
				code,
				code,
				{ kind: "operation", disposition: "retry_same" },
				{ reasonCode },
			);
		const changed = (reason: string) =>
			t("agents.chat.resumeLoginChanged", { reason: t(reason) });
		/** Claude's Resume codes name the managed failures of the same kind. */
		const CLAUDE_AS_MANAGED: Record<string, string> = {
			claude_conversation_credential_stale: "managed_provider_credential_stale",
			claude_conversation_credential_unavailable:
				"managed_provider_credential_unavailable",
		};

		it.each([
			[
				"agent_conversation_conflict",
				"managed_provider_credential_stale",
				changed("agents.runtime.keptLogin.stale"),
				true,
			],
			[
				"agent_conversation_conflict",
				"claude_conversation_credential_stale",
				changed("agents.runtime.keptLogin.stale"),
				true,
			],
			// A switch to the account a Codex session names answers that
			// nothing changed, so the words name no switch.
			[
				"agent_conversation_conflict",
				"codex_app_server_credential_stale",
				t("agents.runtime.keptLogin.otherFolder"),
				false,
			],
			[
				"agent_conversation_runtime_unavailable",
				"managed_provider_credential_unavailable",
				t("agents.runtime.keptLogin.unavailable"),
				false,
			],
			[
				"agent_conversation_runtime_unavailable",
				"claude_conversation_credential_unavailable",
				t("agents.runtime.keptLogin.unavailable"),
				false,
			],
			[
				"agent_conversation_runtime_unavailable",
				"codex_app_server_credential_unavailable",
				t("agents.runtime.keptLogin.signedOut"),
				false,
			],
		])(
			"words %s for %s, and never resends",
			async (code, reason, words, again) => {
				const recover = vi.fn(async () =>
					Promise.reject(refusedFor(code, reason)),
				);
				const { port, current } = resumeSession(recover);
				await resumeExitedProvider(port).catch(() => {});
				expect(recover).toHaveBeenCalledOnce();
				expect(current().providerResume).toEqual({
					exitItemId: "lifecycle-2",
					state: "failed",
					refusal: {
						code,
						message: words,
						loginFailure: CLAUDE_AS_MANAGED[reason] ?? reason,
					},
				});
				expect(resumeChoosesAccountAgain(current())).toBe(again);
				// A later exit says nothing about this refusal.
				expect(
					resumeChoosesAccountAgain({
						...current(),
						page: page(
							lifecycle(1, "session_ready"),
							lifecycle(2, "session_exited"),
							lifecycle(3, "session_ready"),
							lifecycle(4, "session_exited"),
						),
					}),
				).toBe(false);
				const shown = presentProviderExit(
					{ itemId: "lifecycle-2", reason: null },
					current().providerResume,
				).outcome;
				expect(shown).toEqual({
					message: t("agents.chat.resumeFailed", { reason: words }),
					detail: code,
				});
				expect(shown?.message).not.toContain(reason);
			},
		);

		it("names the check of the account's folder that the login failed", async () => {
			const recover = vi.fn(async () =>
				Promise.reject(
					new DureBackendRequestError(
						"agent_conversation_runtime_unavailable",
						"agent_conversation_runtime_unavailable",
						{ kind: "operation", disposition: "retry_same" },
						{
							reasonCode: "managed_provider_credential_unavailable",
							reasonCheck: "credential_overlay_unwritable",
						},
					),
				),
			);
			const { port, current } = resumeSession(recover);
			await resumeExitedProvider(port).catch(() => {});
			expect(current().providerResume).toMatchObject({
				state: "failed",
				refusal: {
					message: t("agents.runtime.keptLogin.check", {
						check: t("agents.accountCheck.unwritable"),
					}),
					loginFailure: "managed_provider_credential_unavailable",
					check: "credential_overlay_unwritable",
				},
			});
			expect(resumeChoosesAccountAgain(current())).toBe(false);
		});

		it.each([
			["agent_conversation_conflict", "agents.chat.error.conflict"],
			[
				"agent_conversation_runtime_unavailable",
				"agents.chat.error.runtimeUnavailable",
			],
		])(
			"reads %s with a reason it doesn't know as the old line",
			async (code, line) => {
				for (const reason of [
					"agent_future_login_reason",
					"toString",
					7,
					undefined,
				]) {
					const { port, current } = resumeSession(async () =>
						Promise.reject(refusedFor(code, reason)),
					);
					await resumeExitedProvider(port).catch(() => {});
					const shown = presentProviderExit(
						{ itemId: "lifecycle-2", reason: null },
						current().providerResume,
					).outcome;
					expect(shown, String(reason)).toEqual({
						message: t("agents.chat.resumeFailed", { reason: t(line) }),
						detail: code,
					});
					expect(shown?.message).not.toContain("agent_future_login_reason");
				}
			},
		);
	});

	it("leaves an answer for another exit alone when it settles", async () => {
		let answer!: (binding: AgentInteractionBindingV1) => void;
		const { port, current } = resumeSession(
			() => new Promise((resolve) => (answer = resolve)),
		);
		const running = resumeExitedProvider(port);
		// While the backend answers, the session moved on to a later exit.
		const later: AgentChatProviderResume = {
			exitItemId: "lifecycle-3",
			state: "resuming",
		};
		port.update({ providerResume: later });
		answer(EXITED.binding);
		await running;
		expect(current().providerResume).toEqual(later);
	});

	it("does nothing without an exit or while the same Resume runs", async () => {
		for (const state of ["resuming", "relaunched"] as const) {
			const running = resumeSession(async () => EXITED.binding);
			running.port.update({
				providerResume:
					state === "resuming"
						? { exitItemId: "lifecycle-2", state }
						: { exitItemId: "lifecycle-2", state, runtime: RELAUNCHED.runtime },
			});
			await resumeExitedProvider(running.port);
			expect(running.port.client.recover).not.toHaveBeenCalled();
		}
		const live = resumeSession(
			async () => EXITED.binding,
			undefined,
			page(lifecycle(1, "session_ready")),
		);
		await resumeExitedProvider(live.port);
		expect(live.port.client.recover).not.toHaveBeenCalled();
	});
});
