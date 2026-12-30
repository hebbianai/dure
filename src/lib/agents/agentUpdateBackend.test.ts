import { beforeEach, describe, expect, it, vi } from "vitest";
import {
	agentBackgroundProcesses,
	agentUpdateBackend,
} from "@/lib/agents/agentUpdateBackend";
import { agentRuntimeHibernateBody } from "../../../cli/lib/contracts/agent-runtime.mjs";
import { t } from "@/lib/i18n";
import {
	DureAgentRuntimeSourceActiveError,
	type DureAgentRuntimeProjectionInspectResultV1,
} from "@/lib/ipc/dureAgentRuntime";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { ManagedAgentInputError } from "@/lib/sessions/managed/managedAgentInputError";
import { PaneCommandError } from "@/lib/workspace/pane/paneCommandError";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";

const mocks = vi.hoisted(() => ({
	inspect: vi.fn(),
	hibernate: vi.fn(),
	backgroundProcesses: vi.fn(),
	wake: vi.fn(),
	route: vi.fn(),
	follow: vi.fn(),
	resume: vi.fn(),
	transition: vi.fn(),
	send: vi.fn(),
}));
vi.mock("@/lib/ipc/dureAgentRuntime", async (original) => ({
	...(await original<object>()),
	createDureAgentRuntimeClient: () => ({
		inspect: mocks.inspect,
		hibernate: mocks.hibernate,
		backgroundProcesses: mocks.backgroundProcesses,
		wake: mocks.wake,
	}),
}));
vi.mock("@/lib/agents/agentRuntimeProfileSwitch", async (original) => ({
	...(await original<object>()),
	agentRuntimeTransitionRoute: mocks.route,
}));
vi.mock("@/lib/agents/agentRuntimeStoreProjector", () => ({
	projectAgentRuntimeTransition: mocks.follow,
}));
vi.mock("@/lib/sessions/managed/managedAgentInput", async (original) => ({
	...(await original<object>()),
	sendHmuxAgentCommandInput: mocks.send,
}));
vi.mock("@/lib/agents/agentRuntimeTransitionAction", async (original) => ({
	...(await original<object>()),
	transitionAgentRuntime: mocks.transition,
	refreshAgentRuntimeRepair: vi.fn(async () => {}),
	resumeAgentRuntimeRepair: mocks.resume,
}));

const AGENT = "agent-1";
const candidate = {
	agentId: AGENT,
	sessionId: "session-1",
	name: "docs",
	profileId: "local",
	fromVersion: "0.2.142",
	toVersion: "0.2.150",
};
const routeAuthority = { profileId: "local" };

const observed = (patch: Record<string, unknown>) =>
	({
		agentId: AGENT,
		routeAuthority,
		...patch,
	}) as unknown as DureAgentRuntimeProjectionInspectResultV1;
const stable = (selectionRevision: number, interactionProfile = "native_cli") =>
	observed({ state: "stable", selectionRevision, interactionProfile });
const parked = (failureKind: string) =>
	observed({
		state: "repair_required",
		operationId: "operation-1",
		failureKind,
		providerCode: "exit_1",
		targetExecutionProfile: { kind: "provider_default" },
	});
const busy = (reasonCode: string) =>
	new DureAgentRuntimeSourceActiveError(
		new DureBackendRequestError(
			"agent_runtime_source_busy",
			"The agent is busy.",
			{ kind: "operation", disposition: "retry_same" },
			{ reasonCode },
		),
	);

const { update, startAgain } = agentUpdateBackend;

beforeEach(() => {
	vi.resetAllMocks();
	mocks.route.mockReturnValue({ backendProfileId: "local" });
	useStore.setState({
		agents: [managedAgentFixture({ id: AGENT, sessionId: "session-1" })],
	});
});

describe("an agent's restart", () => {
	it("waits instead of sending a second restart while one is applying", async () => {
		mocks.inspect.mockResolvedValueOnce({ ...stable(4), pendingNativeRehost: { state: "applying", operationId: "held-1" } });
		// The dialog derives the line from the current operation. The run
		// must not keep saying Restarting until its next retry after it clears.
		await expect(update(candidate)).resolves.toMatchObject({ kind: "waiting", message: "" });
		expect(mocks.hibernate).not.toHaveBeenCalled();
	});

	it("still updates a healthy agent when another record broke the journal", async () => {
		mocks.inspect.mockResolvedValueOnce({ ...stable(4), pendingNativeRehost: { state: "unavailable" } });
		mocks.hibernate.mockResolvedValueOnce(stable(5));
		await expect(update(candidate)).resolves.toEqual({ kind: "updated" });
		expect(mocks.hibernate).toHaveBeenCalledOnce();
	});

	it("shows an applying restart immediately after its request fails", async () => {
		const pendingNativeRehost = { state: "applying", operationId: "held-1" };
		mocks.inspect.mockResolvedValueOnce(stable(4)).mockResolvedValueOnce({
			...stable(4), pendingNativeRehost, sessionId: "session-1", workspaceId: "workspace-1",
			launchSelection: { model: null, effort: null, permissionMode: "default" },
		});
		mocks.hibernate.mockRejectedValueOnce(new Error("lost reply"));
		await expect(update(candidate)).resolves.toMatchObject({ kind: "waiting" });
		expect(mocks.inspect).toHaveBeenCalledTimes(2);
		expect(useStore.getState().agentRuntimeLaunchPresentation[AGENT]?.pendingNativeRehost).toEqual(pendingNativeRehost);
	});

	it("follows the committed runtime when the restart answers that it runs", async () => {
		mocks.inspect.mockResolvedValueOnce(stable(4));
		const resumed = {
			...stable(5),
			providerConversationRef: "long-conversation",
			sessionId: "replacement",
			stopFence: { terminalEpoch: "new" },
		};
		mocks.hibernate.mockResolvedValueOnce(resumed);

		await expect(update(candidate)).resolves.toEqual({
			kind: "updated",
			resumed: { sessionId: "replacement", terminalEpoch: "new" },
		});
		expect(mocks.hibernate).toHaveBeenCalledWith({
			agentId: AGENT,
			expectedSourceRevision: 4,
			routeAuthority,
			wakeAfterStop: true,
			scheduledWorkHolds: false,
		});
		expect(mocks.follow).toHaveBeenCalledWith(AGENT, resumed);
	});

	it("asks the automatic run's restart to wait for the agent's scheduled tasks", async () => {
		mocks.inspect.mockResolvedValueOnce(stable(4));
		mocks.hibernate.mockRejectedValueOnce(
			new DureAgentRuntimeSourceActiveError(
				new DureBackendRequestError(
					"agent_runtime_source_busy",
					"The agent is busy.",
					{ kind: "operation", disposition: "retry_same" },
					{
						reasonCode: "agent_background_work",
						backgroundWork: { items: [], scheduled: [], scheduledOnly: true },
					},
				),
			),
		);

		await expect(
			update({ ...candidate, scheduledWorkHolds: true }),
		).resolves.toEqual({
			kind: "waiting",
			reason: "scheduled_tasks",
			message: "",
		});
		expect(mocks.hibernate).toHaveBeenCalledWith(
			expect.objectContaining({
				wakeAfterStop: true,
				scheduledWorkHolds: true,
			}),
		);
	});

	it("passes stopBackgroundWork when explicitly restarting over background work, and enforces the wire contract", async () => {
		mocks.inspect.mockResolvedValueOnce(stable(4));
		mocks.hibernate.mockResolvedValueOnce(stable(5));

		await expect(
			update({ ...candidate, stopBackgroundWork: true }),
		).resolves.toEqual({ kind: "updated" });
		expect(mocks.hibernate).toHaveBeenCalledWith({
			agentId: AGENT,
			expectedSourceRevision: 4,
			routeAuthority,
			wakeAfterStop: true,
			scheduledWorkHolds: false,
			stopBackgroundWork: true,
		});
		expect(
			agentRuntimeHibernateBody({
				agentId: AGENT,
				expectedSourceRevision: 4,
				wakeAfterStop: true,
				stopBackgroundWork: true,
			}),
		).toEqual({
			schemaVersion: 1,
			agentId: AGENT,
			expectedSourceRevision: 4,
			wakeAfterStop: true,
			stopBackgroundWork: true,
		});
		expect(
			agentRuntimeHibernateBody({
				agentId: AGENT,
				expectedSourceRevision: 4,
				wakeAfterStop: false,
				stopBackgroundWork: true,
			}),
		).toBeUndefined();
		expect(
			agentRuntimeHibernateBody({
				agentId: AGENT,
				expectedSourceRevision: 4,
				wakeAfterStop: true,
				scheduledWorkHolds: true,
				stopBackgroundWork: true,
			}),
		).toBeUndefined();
	});

	it("sends the processes the person agreed to lose by ID and start time, only with that restart (#4681)", async () => {
		const process = { processId: 4242, startTime: "17", program: "node" };
		const agreed = {
			stopped: [{ processId: 4242, program: "node" }],
			stillRunning: [],
			notice: "told",
		};
		mocks.inspect.mockResolvedValueOnce(stable(4));
		mocks.hibernate.mockResolvedValueOnce({
			...stable(5),
			agreedProcesses: agreed,
		});
		await expect(
			update({
				...candidate,
				stopBackgroundWork: true,
				stopProcesses: [process],
			}),
		).resolves.toEqual({ kind: "updated", agreed });
		expect(mocks.hibernate).toHaveBeenCalledWith(
			expect.objectContaining({ stopProcesses: [process] }),
		);
		expect(mocks.follow).toHaveBeenCalledWith(AGENT, stable(5));

		// No list, no field: a backend that named none may be an older one.
		mocks.inspect.mockResolvedValueOnce(stable(5));
		mocks.hibernate.mockResolvedValueOnce(stable(6));
		await update({ ...candidate, stopBackgroundWork: true, stopProcesses: [] });
		expect(mocks.hibernate.mock.lastCall?.[0]).not.toHaveProperty(
			"stopProcesses",
		);

		const body = {
			agentId: AGENT,
			expectedSourceRevision: 4,
			wakeAfterStop: true,
			stopBackgroundWork: true,
			stopProcesses: [process],
		};
		expect(agentRuntimeHibernateBody(body)).toEqual({
			schemaVersion: 1,
			...body,
			stopProcesses: [{ processId: 4242, startTime: "17" }],
		});
		for (const invalid of [
			{ stopBackgroundWork: false },
			{ stopProcesses: [] },
			{ stopProcesses: [{ processId: 1, startTime: "17" }] },
			{ stopProcesses: [{ processId: 4242, startTime: "x" }] },
		]) {
			expect(agentRuntimeHibernateBody({ ...body, ...invalid })).toBeUndefined();
		}
	});

	it("names no process where the backend can't be read (#4681)", async () => {
		const process = { processId: 4242, startTime: "17", program: "node" };
		const read = { backgroundProcesses: [process], moreBackgroundProcesses: 0 };
		mocks.backgroundProcesses.mockResolvedValueOnce(read);
		await expect(agentBackgroundProcesses(AGENT)).resolves.toEqual(read);
		mocks.backgroundProcesses.mockRejectedValueOnce(new Error("unsupported"));
		await expect(agentBackgroundProcesses(AGENT)).resolves.toBeNull();
		mocks.route.mockReturnValue(undefined);
		await expect(agentBackgroundProcesses(AGENT)).resolves.toBeNull();
	});

	it("says how an ended session goes on only by itself, and never leaves out that there is no conversation", () => {
		const ended = {
			agentId: AGENT,
			expectedSourceRevision: 4,
			wakeAfterStop: true,
			endedConversation: { id: null },
		};
		expect(agentRuntimeHibernateBody(ended)).toEqual({
			schemaVersion: 1,
			...ended,
		});
		for (const invalid of [
			{ wakeAfterStop: false },
			{ scheduledWorkHolds: true },
			{ stopBackgroundWork: true },
			{ endedConversation: {} as never },
			{ endedConversation: { id: " " } },
		]) {
			expect(agentRuntimeHibernateBody({ ...ended, ...invalid })).toBeUndefined();
		}
	});

	it("waits on an agent the backend reads as busy, with its reason, and asks nothing more", async () => {
		mocks.inspect.mockResolvedValueOnce(stable(4));
		mocks.hibernate.mockRejectedValueOnce(busy("agent_provider_limit"));

		await expect(update(candidate)).resolves.toEqual({
			kind: "waiting",
			reason: "agent_provider_limit",
			message: "",
		});
		expect(mocks.inspect).toHaveBeenCalledTimes(1);
	});

	it("says why in the app's words when the backend can't tell which conversation the agent runs, and shows no code", async () => {
		mocks.inspect
			.mockResolvedValueOnce(stable(4))
			.mockResolvedValueOnce(stable(4));
		mocks.hibernate.mockRejectedValueOnce(
			new DureBackendRequestError(
				"agent_runtime_provider_conversation_unavailable",
				"agent_runtime_provider_conversation_unavailable",
				{ kind: "operation", disposition: "retry_same" },
			),
		);

		await expect(update(candidate)).resolves.toEqual({
			kind: "refused",
			message: t("agents.update.state.conversationUnknown"),
		});
	});

	it("waits on a busy reason it has no sentence for without the backend's text, and logs the reason", async () => {
		mocks.inspect.mockResolvedValueOnce(stable(4));
		mocks.hibernate.mockRejectedValueOnce(busy("agent_new_reason"));
		const warn = vi.spyOn(console, "warn").mockImplementation(() => {});

		await expect(update(candidate)).resolves.toEqual({
			kind: "waiting",
			reason: null,
			message: "",
		});
		expect(warn).toHaveBeenCalledWith(
			"[agent update] no sentence for this answer",
			expect.objectContaining({
				agentId: AGENT,
				code: "agent_runtime_source_busy",
				reason: "agent_new_reason",
			}),
		);
		warn.mockRestore();
	});

	it("reads an agent the restart stopped without starting as not running", async () => {
		mocks.inspect
			.mockResolvedValueOnce(stable(4))
			.mockResolvedValueOnce(observed({ state: "dormant" }));
		mocks.hibernate.mockResolvedValueOnce(observed({ state: "dormant" }));

		await expect(update(candidate)).resolves.toEqual({
			kind: "start_failed",
			cause: null,
		});
		expect(mocks.follow).not.toHaveBeenCalled();
	});

	describe("after an error that isn't a busy refusal, what the agent reads as decides", () => {
		beforeEach(() => {
			mocks.inspect.mockResolvedValueOnce(stable(4));
			mocks.hibernate.mockRejectedValueOnce(new Error("request timed out"));
		});

		it("still on the runtime it was asked to leave: not updated, and the error goes to the log, not the row", async () => {
			mocks.inspect.mockResolvedValueOnce(stable(4));
			const warn = vi.spyOn(console, "warn").mockImplementation(() => {});

			await expect(update(candidate)).resolves.toEqual({
				kind: "refused",
				message: "",
			});
			expect(warn).toHaveBeenCalledWith(
				"[agent update] no sentence for this answer",
				expect.objectContaining({
					agentId: AGENT,
					message: "request timed out",
				}),
			);
			warn.mockRestore();
			expect(mocks.follow).not.toHaveBeenCalled();
		});

		it("on a new runtime: updated, and followed", async () => {
			mocks.inspect.mockResolvedValueOnce(stable(5));

			await expect(update(candidate)).resolves.toEqual({ kind: "updated" });
			expect(mocks.follow).toHaveBeenCalledWith(AGENT, stable(5));
		});

		it("parked: not running, with the cause its pane shows", async () => {
			mocks.inspect.mockResolvedValueOnce(parked("credential_stale"));

			await expect(update(candidate)).resolves.toEqual({
				kind: "start_failed",
				cause: "sign_in",
			});
		});

		it("still changing, or not readable: not known yet", async () => {
			vi.spyOn(console, "warn").mockImplementation(() => {});
			mocks.inspect.mockResolvedValueOnce(observed({ state: "transitioning" }));
			await expect(update(candidate)).resolves.toEqual({
				kind: "checking",
				sourceRevision: 4,
				message: "",
			});

			mocks.inspect
				.mockResolvedValueOnce(stable(4))
				.mockRejectedValueOnce(new Error("backend_unreachable"));
			mocks.hibernate.mockRejectedValueOnce(new Error("request timed out"));
			await expect(update(candidate)).resolves.toEqual({
				kind: "checking",
				sourceRevision: 4,
				message: "",
			});
			vi.mocked(console.warn).mockRestore();
		});
	});

	it("waits for an account switch or a move to Chat the person queued", async () => {
		useStore.setState({
			agents: [
				managedAgentFixture({
					id: AGENT,
					sessionId: "session-1",
					pendingCredentialSwitch: {} as never,
				}),
			],
		});
		await expect(update(candidate)).resolves.toEqual({
			kind: "waiting",
			reason: "account_switch_pending",
			message: "",
		});
		expect(agentUpdateBackend.host(AGENT).resting).toMatchObject({
			reason: "account_switch_pending",
		});

		useStore.setState({
			agents: [
				managedAgentFixture({
					id: AGENT,
					sessionId: "session-1",
					atRest: {
						changeId: "change-1",
						askedRevision: 7,
						choice: { interactionProfile: "structured_protocol" },
						askedAtMs: 1,
						deadlineMs: 2,
					},
				}),
			],
		});
		await expect(update(candidate)).resolves.toMatchObject({
			reason: "chat_move_pending",
		});
		expect(mocks.inspect).not.toHaveBeenCalled();
	});

	it("doesn't restart an agent that moved to a new session since it was counted", async () => {
		useStore.setState({
			agents: [managedAgentFixture({ id: AGENT, sessionId: "session-2" })],
		});

		await expect(update(candidate)).resolves.toEqual({ kind: "updated" });
		expect(mocks.inspect).not.toHaveBeenCalled();
	});

	it("asks nothing of an agent that is changing, parked or can't be restarted", async () => {
		mocks.inspect.mockResolvedValueOnce(observed({ state: "transitioning" }));
		await expect(update(candidate)).resolves.toEqual({
			kind: "waiting",
			reason: null,
			message: t("agents.update.changing"),
		});

		mocks.inspect.mockResolvedValueOnce(parked("launch_failed"));
		await expect(update(candidate)).resolves.toEqual({
			kind: "start_failed",
			cause: "start",
		});

		mocks.inspect.mockResolvedValueOnce(stable(4, "structured_protocol"));
		await expect(update(candidate)).resolves.toEqual({
			kind: "refused",
			message: t("agents.update.cannotRestart"),
		});

		mocks.route.mockReturnValueOnce(undefined);
		await expect(update(candidate)).resolves.toEqual({
			kind: "start_failed",
			cause: "cannot_restart",
		});
		expect(mocks.hibernate).not.toHaveBeenCalled();
	});
});

describe("Start again", () => {
	it("wakes a stopped agent and reads it as updated once it runs", async () => {
		const dormant = observed({ state: "dormant" });
		mocks.inspect
			.mockResolvedValueOnce(dormant)
			.mockResolvedValueOnce(stable(5));
		mocks.wake.mockResolvedValueOnce(stable(5));

		await expect(startAgain(AGENT)).resolves.toEqual({ kind: "updated" });
		expect(mocks.wake).toHaveBeenCalledWith(dormant);
		expect(mocks.follow).toHaveBeenCalledWith(AGENT, stable(5));
	});

	it("resumes a parked agent as its pane does, and keeps the cause while it still doesn't run", async () => {
		mocks.inspect
			.mockResolvedValueOnce(parked("launch_failed"))
			.mockResolvedValueOnce(parked("launch_failed"));
		mocks.resume.mockRejectedValueOnce(new Error("launch failed"));

		await expect(startAgain(AGENT)).resolves.toEqual({
			kind: "start_failed",
			cause: "start",
		});
		expect(mocks.resume).toHaveBeenCalledWith(AGENT, {
			operationId: "operation-1",
			failureKind: "launch_failed",
			providerCode: "exit_1",
			// On the provider's own login (#2662).
			account: null,
			routeAuthority,
		});
	});
});

describe("a message to an agent", () => {
	const { message, host, asks, setAsk } = agentUpdateBackend;

	const failed = (
		deliveryState: ManagedAgentInputError["deliveryState"],
		code = "code",
	) =>
		Object.assign(new ManagedAgentInputError(code, "text"), { deliveryState });

	it("goes to the session it is for, guarded, without waiting for the person's text", async () => {
		mocks.send.mockResolvedValue({});
		await expect(message(AGENT, "session-1", "hello")).resolves.toBe("sent");
		expect(mocks.send).toHaveBeenCalledWith(
			useStore.getState().agents[0],
			"hello",
			true,
			0,
		);
		await expect(message(AGENT, "session-0", "hello")).resolves.toBe(
			"not_sent",
		);
		await expect(message("gone", "session-1", "hello")).resolves.toBe(
			"not_sent",
		);
		expect(mocks.send).toHaveBeenCalledTimes(1);
	});

	it("counts as sent unless nothing was written, and tells unsent text apart", async () => {
		const outcomes = [
			[failed("not_written"), "not_sent"],
			[failed("not_written", "hmux_input_draft_pending"), "unsent_text"],
			[new PaneCommandError("pane_changed", "moved"), "not_sent"],
			[failed("unknown"), "sent"],
			[failed("body_written_submit_unknown"), "sent"],
		] as const;
		for (const [error, outcome] of outcomes) {
			mocks.send.mockRejectedValueOnce(error);
			await expect(message(AGENT, "session-1", "hello")).resolves.toBe(outcome);
		}
	});

	const reportedBy = (
		source: HmuxAgentRuntimeState["source"],
		programStatus?: HmuxAgentRuntimeState["programStatus"],
	) =>
		useStore.setState({
			sessionAgentRuntimeState: {
				"session-1": {
					terminalEpoch: "epoch-1",
					revision: "1",
					observedThroughOutputSeq: "1",
					lifecycle: "running",
					activity: "waiting",
					attention: "none",
					source,
					programStatus,
				},
			},
		});

	it("reads whether the agent itself reported in its session, by its hooks or by its status line at rest", () => {
		reportedBy("process_lifecycle");
		expect(host(AGENT).reported).toBe(false);
		for (const state of ["working", "blocked", "error"] as const) {
			reportedBy("process_lifecycle", { state, app: "claude-code" });
			expect(host(AGENT).reported).toBe(false);
		}
		for (const state of ["idle", "done"] as const) {
			reportedBy("process_lifecycle", { state, app: "claude-code" });
			expect(host(AGENT).reported).toBe(true);
		}
		reportedBy("provider_event");
		expect(host(AGENT).reported).toBe(true);
	});

	it("names no session for a Chat or a removed agent", () => {
		expect(host(AGENT).session).toBe("session-1");
		expect(host("gone").session).toBeUndefined();
		useStore.setState({
			agents: [
				managedAgentFixture({
					id: AGENT,
					sessionId: "session-1",
					interactionProfile: {
						schemaVersion: 1,
						kind: "structured_protocol",
						backendProfileId: "local",
						interactionSessionId: "interaction-1",
					},
				}),
			],
		});
		expect(host(AGENT).session).toBeUndefined();
	});

	it("keeps what each agent was asked until it is forgotten", () => {
		const ask = { sessionId: "session-1", version: "0.2.150" };
		setAsk(AGENT, ask);
		setAsk("agent-2", ask);
		expect(asks()).toEqual({ [AGENT]: ask, "agent-2": ask });
		setAsk(AGENT, null);
		expect(useStore.getState().uiPrefs.agentUpdateAsks).toEqual({
			"agent-2": ask,
		});
		setAsk("agent-2", null);
		expect(asks()).toEqual({});
	});
});

describe("a Chat's restart", () => {
	const chat = (providerConversationRef: string | null) =>
		observed({
			state: "stable",
			selectionRevision: 4,
			interactionProfile: "structured_protocol",
			providerConversationRef,
		});

	it("sends the same guarded request when the person asks, and never for an update", async () => {
		mocks.inspect.mockResolvedValue(chat("thread-1"));
		mocks.hibernate.mockResolvedValueOnce(stable(5, "structured_protocol"));
		await expect(update(candidate)).resolves.toEqual({
			kind: "refused",
			message: t("agents.update.cannotRestart"),
		});
		expect(mocks.hibernate).not.toHaveBeenCalled();

		await expect(update({ ...candidate, restart: true })).resolves.toEqual({
			kind: "updated",
		});
		expect(mocks.hibernate).toHaveBeenCalledExactlyOnceWith({
			agentId: AGENT,
			expectedSourceRevision: 4,
			routeAuthority,
			wakeAfterStop: true,
			scheduledWorkHolds: false,
		});
	});

	const stopped = observed({
		state: "closed",
		stage: "stopped",
		closedBy: "runtime_stop",
		providerConversationRef: "thread-1",
		source: { selectionRevision: 4, interactionProfile: "structured_protocol" },
	});

	it("leaves a Chat stopped that the person stopped while its restart waited", async () => {
		mocks.inspect.mockResolvedValue(stopped);
		await expect(update({ ...candidate, restart: true })).resolves.toEqual({
			kind: "start_failed",
			cause: "cannot_restart",
		});
		expect(mocks.transition).not.toHaveBeenCalled();
		expect(mocks.hibernate).not.toHaveBeenCalled();
	});

	it("starts a kept Chat again through the same transition as Resume", async () => {
		mocks.inspect.mockResolvedValue(stopped);
		mocks.transition.mockImplementationOnce(async () => {
			mocks.inspect.mockResolvedValue(stable(5, "structured_protocol"));
		});
		await expect(startAgain(AGENT)).resolves.toEqual({ kind: "updated" });
		expect(mocks.transition).toHaveBeenCalledExactlyOnceWith({
			agentId: AGENT,
			backendProfileId: "local",
			targetInteractionProfile: "preserve",
			expectedSourceRevision: 4,
			expectedRouteAuthority: routeAuthority,
		});
	});

	it.each([
		["cloud_not_resumable", "agents.restart.cloudNoThread"],
		["cloud_runtime_unsupported", "agents.restart.cloud"],
	] as const)("explains why a stopped cloud Chat stayed stopped (%s)", async (code, text) => {
		mocks.inspect.mockResolvedValue(stopped);
		mocks.transition.mockRejectedValueOnce(
			new DureBackendRequestError(code, "cloud", {
				kind: "operation",
				disposition: "terminal",
			}),
		);
		await expect(startAgain(AGENT)).resolves.toEqual({
			kind: "refused",
			message: t(text),
		});
	});

	it("explains a missing conversation or a refused live cloud restart", async () => {
		mocks.inspect.mockResolvedValueOnce(chat(null));
		await expect(update({ ...candidate, restart: true })).resolves.toEqual({
			kind: "refused",
			message: t("agents.restart.noConversation"),
		});
		expect(mocks.hibernate).not.toHaveBeenCalled();

		mocks.inspect.mockResolvedValue(chat("thread-1"));
		mocks.hibernate.mockRejectedValueOnce(
			new DureBackendRequestError("cloud_runtime_unsupported", "cloud", {
				kind: "operation",
				disposition: "terminal",
			}),
		);
		await expect(update({ ...candidate, restart: true })).resolves.toEqual({
			kind: "refused",
			message: t("agents.restart.cloud"),
		});
	});
});

describe("what a Chat's restart waits for", () => {
	it("reads the Chat from its backend's reading, and wakes when that moves", () => {
		const reading = (activity: "working" | "waiting") => ({
			local: {
				[AGENT]: {
					agentId: AGENT,
					interactionSessionId: "interaction-1",
					lifecycle: "running" as const,
					activity,
					attention: "none" as const,
					timelineEpoch: "1",
					turnCompletedSequence: "3",
				},
			},
		});
		useStore.setState({
			agents: [
				managedAgentFixture({
					id: AGENT,
					sessionId: "session-1",
					interactionProfile: {
						schemaVersion: 1,
						kind: "structured_protocol",
						backendProfileId: "local",
						interactionSessionId: "interaction-1",
					},
				}),
			],
			structuredAgentRuntimeTiers: reading("working"),
		});
		const { host } = agentUpdateBackend;
		const busy = host(AGENT);
		expect(busy.resting).toMatchObject({ reason: "agent_working" });

		const wake = vi.fn();
		const stop = agentUpdateBackend.watchHosts(wake);
		useStore.setState({ structuredAgentRuntimeTiers: reading("waiting") });
		stop();
		expect(wake).toHaveBeenCalledOnce();
		expect(host(AGENT).resting).toEqual({ kind: "ready", scheduled: false });
		expect(host(AGENT).revision).not.toBe(busy.revision);
		useStore.setState({ structuredAgentRuntimeTiers: {} });
	});
});
