import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { STRUCTURED_AGENT_PANE_UNAVAILABLE } from "@/lib/agents/chat/structuredAgentPaneSurface";
import { t } from "@/lib/i18n";
import * as bridge from "@/lib/platform/tauriBridge";
import {
	type AgentSessionWindowCommandBackend,
	AgentSessionWindowClosedError,
	agentSessionWindowCredentialPort,
	agentSessionWindowProjectMovePort,
	agentSessionWindowViewPort,
	requestAgentSessionCredentialCommand,
	requestAgentSessionForkPresentation,
	subscribeAgentSessionWindowCommands,
} from "./agentSessionWindowCommand";
import {
	agentSessionWindowChatPane,
	agentSessionWindowRehost,
	agentSessionWindowLaunchSelection,
} from "./agentSessionWindowPaneMirrors";

vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getCurrentWebviewWindow: () => ({ label: "win-large-view" }),
}));

/** The app's windows as the asking window sees them, closed by hand. */
function appWindows(open = ["win-large-view", "win-workspace-2", "main"]) {
	let labels = [...open];
	const listeners = new Set<() => void>();
	return {
		labels: vi.fn(async (): Promise<readonly string[]> => [...labels]),
		listenChanged: vi.fn(async (onChange: () => void) => {
			listeners.add(onChange);
			return () => {
				listeners.delete(onChange);
			};
		}),
		listening: () => listeners.size,
		close(label: string) {
			labels = labels.filter((other) => other !== label);
			for (const listener of listeners) listener();
		},
	};
}

function transport(windows = appWindows()) {
	let commandListener: ((payload: unknown) => void) | undefined;
	let resultListener: ((payload: unknown) => void) | undefined;
	const backend: AgentSessionWindowCommandBackend = {
		currentWindowLabel: () => "win-large-view",
		openWindows: () => windows,
		listenCommand: vi.fn(async (listener) => {
			commandListener = listener;
			return vi.fn();
		}),
		listenResult: vi.fn(async (listener) => {
			resultListener = listener;
			return vi.fn();
		}),
		emitCommand: vi.fn(async (_targetWindowLabel, payload) => {
			commandListener?.(payload);
		}),
		emitResult: vi.fn(async (_targetWindowLabel, payload) => {
			resultListener?.(payload);
		}),
	};
	return backend;
}

const sourceRoute = {
	agentId: "agent-1",
	sourceWindowLabel: "win-workspace-2",
	sourcePaneOwnerId: "desktop-2:agent:agent-1",
};

/** A plan the project move contract accepts for `agent-1` into `project-new`. */
function movePlan(operationId = "operation-1") {
	return {
		schemaVersion: 1,
		operationId,
		idempotencyKey: `idempotency-${operationId}`,
		source: { agentId: "agent-1", revision: 3, providerId: "codex" },
		targetInteractionProfile: "native_cli",
		providerConversationRef: "conversation-1",
		workspaceMove: {
			sourceAgent: { agentId: "agent-1" },
			sourceWorkspace: {
				workspaceId: "workspace-old",
				projectId: "project-old",
				rootPath: "/old",
			},
			targetProject: { projectId: "project-new" },
			targetWorkspace: {
				workspaceId: "workspace-new",
				projectId: "project-new",
				rootPath: "/new",
			},
		},
	};
}

function paneEvents() {
	const listeners = new Map<string, (payload: unknown) => void>();
	const listen = vi.spyOn(bridge, "listenWhenReady").mockImplementation(async (event, handle) => {
		listeners.set(event, (payload) => handle({ event, id: 1, payload }));
		return () => { listeners.delete(event); };
	});
	return { listeners, listen };
}

describe("large-view source command routing", () => {
	it("announces the source only after its commands can be watched", async () => {
		let installed!: () => void;
		const listen = vi.spyOn(bridge, "listenWhenReady").mockImplementation(
			() => new Promise((resolve) => { installed = () => resolve(() => {}); }),
		);
		const emit = vi.spyOn(bridge, "emitWhenReady").mockResolvedValue();
		const stop = subscribeAgentSessionWindowCommands(vi.fn());
		try {
			expect(emit).not.toHaveBeenCalled();
			installed();
			await vi.waitFor(() => expect(emit).toHaveBeenCalledExactlyOnceWith(
				"dure://agent-session/source-ready", "win-large-view",
			));
		} finally {
			stop();
			listen.mockRestore();
			emit.mockRestore();
		}
	});

	it("keeps Chat unlocked through an empty first watch after reload until a real withdrawal", async () => {
		const backend = transport();
		const chat = { ...STRUCTURED_AGENT_PANE_UNAVAILABLE, inputLocked: false };
		const execute = vi.fn()
			.mockResolvedValueOnce({ kind: "chat_pane_watched", sequence: 1, presentation: chat })
			.mockResolvedValueOnce({ kind: "chat_pane_watched", sequence: 0, presentation: null });
		const unsubscribe = subscribeAgentSessionWindowCommands(execute, backend);
		const { listeners, listen } = paneEvents();
		const seen = vi.fn();
		const stop = agentSessionWindowChatPane(sourceRoute, backend)?.watch(seen);
		try {
			await vi.waitFor(() => expect(seen).toHaveBeenCalledExactlyOnceWith(chat));
			listeners.get("dure://agent-session/source-ready")?.(sourceRoute.sourceWindowLabel);
			await vi.waitFor(() => expect(backend.emitResult).toHaveBeenCalledTimes(2));
			expect(seen).toHaveBeenCalledExactlyOnceWith(chat);
			const deliver = listeners.get("dure://agent-session/chat-pane");
			const source = { sourceWindowLabel: sourceRoute.sourceWindowLabel, paneId: "agent:agent-1" };
			const next = { ...chat, newConversation: true };
			deliver?.({ ...source, sequence: 2, presentation: next });
			deliver?.({ ...source, sequence: 3, presentation: null });
			expect(seen.mock.calls).toEqual([[chat], [next], [null]]);
		} finally {
			stop?.();
			unsubscribe();
			listen.mockRestore();
		}
	});

	it("follows agent-keyed progress and drops the old row while a reloaded source answers", async () => {
		const backend = transport();
		const offer = { version: "0.3.81", refreshing: false, refused: false, rowText: null };
		const row = { ...offer, version: null, rowText: "Updating" };
		const answer = { kind: "agent_rehost_watched" as const, sequence: 3, presentation: offer };
		const execute = vi.fn(async () => answer);
		const unsubscribe = subscribeAgentSessionWindowCommands(execute, backend);
		const { listeners, listen } = paneEvents();
		const seen = vi.fn();
		const mirror = agentSessionWindowRehost(sourceRoute, backend);
		const stop = mirror?.watch(seen);
		try {
			await vi.waitFor(() => expect(seen).toHaveBeenCalledExactlyOnceWith(offer));
			const deliver = listeners.get("dure://agent-session/agent-rehost");
			const progress = { sourceWindowLabel: sourceRoute.sourceWindowLabel, sequence: 4, presentation: row };
			deliver?.({ ...progress, paneId: "agent:agent-1" });
			expect(seen).toHaveBeenCalledOnce();
			deliver?.({ ...progress, paneId: sourceRoute.agentId });
			expect(seen).toHaveBeenLastCalledWith(row);
			execute.mockResolvedValueOnce({ ...answer, sequence: 5 });
			listeners.get("dure://agent-session/source-ready")?.(sourceRoute.sourceWindowLabel);
			expect(seen).toHaveBeenLastCalledWith(null);
			await vi.waitFor(() => expect(seen).toHaveBeenLastCalledWith(offer));
			expect(execute).toHaveBeenCalledTimes(2);
			// After a failed press the source can confirm the very same offer.
			execute.mockResolvedValueOnce({ ...answer, sequence: 5 });
			mirror?.rewatch();
			await vi.waitFor(() => expect(seen.mock.calls).toEqual([
				[offer], [row], [null], [offer], [offer],
			]));
			expect(execute).toHaveBeenLastCalledWith(expect.objectContaining({ step: "watch" }));
		} finally {
			stop?.();
			unsubscribe();
			listen.mockRestore();
		}
	});

	it("executes an account switch in the exact source pane", async () => {
		const backend = transport();
		const execute = vi.fn(async () => ({
			kind: "completed" as const,
			conversationId: "conversation-1",
		}));
		const stop = subscribeAgentSessionWindowCommands(
			execute,
			backend,
			() => 10,
		);
		await vi.waitFor(() =>
			expect(backend.listenCommand).toHaveBeenCalledOnce(),
		);

		await expect(
			requestAgentSessionCredentialCommand(
				{
					action: "switch",
					agentId: "agent-1",
					targetCredentialId: "account-2",
					sourceWindowLabel: "win-workspace-2",
					sourcePaneOwnerId: "desktop-2:agent:agent-1",
				},
				backend,
				() => 10,
			),
		).resolves.toEqual({
			kind: "completed",
			conversationId: "conversation-1",
		});
		expect(backend.emitCommand).toHaveBeenCalledWith(
			"win-workspace-2",
			expect.objectContaining({
				action: "switch",
				replyWindowLabel: "win-large-view",
				sourcePaneOwnerId: "desktop-2:agent:agent-1",
			}),
		);
		expect(execute).toHaveBeenCalledWith({
			action: "switch",
			agentId: "agent-1",
			desktopId: "desktop-2",
			panelId: "agent:agent-1",
			targetCredentialId: "account-2",
		});
		stop();
	});

	it.each([
		["the agreement to share", { shareConversations: true }],
		["a pick that keeps the current login (#3836)", { keepCurrentLogin: true }],
	] as const)("carries %s to the window that owns the agent", async (_, option) => {
		const backend = transport();
		const execute = vi.fn(async () => ({
			kind: "completed" as const,
			conversationId: "conversation-1",
		}));
		const stop = subscribeAgentSessionWindowCommands(
			execute,
			backend,
			() => 10,
		);
		await vi.waitFor(() =>
			expect(backend.listenCommand).toHaveBeenCalledOnce(),
		);

		await expect(
			requestAgentSessionCredentialCommand(
				{
					action: "switch",
					agentId: "agent-1",
					targetCredentialId: "account-2",
					...option,
					sourceWindowLabel: "win-workspace-2",
					sourcePaneOwnerId: "desktop-2:agent:agent-1",
				},
				backend,
				() => 10,
			),
		).resolves.toEqual({
			kind: "completed",
			conversationId: "conversation-1",
		});
		expect(backend.emitCommand).toHaveBeenCalledWith(
			"win-workspace-2",
			expect.objectContaining({
				action: "switch",
				replyWindowLabel: "win-large-view",
				sourcePaneOwnerId: "desktop-2:agent:agent-1",
			}),
		);
		expect(execute).toHaveBeenCalledWith({
			action: "switch",
			agentId: "agent-1",
			desktopId: "desktop-2",
			panelId: "agent:agent-1",
			targetCredentialId: "account-2",
			...option,
		});
		stop();
	});

	it("presents a fork in the exact desktop owned by the source pane", async () => {
		const backend = transport();
		const execute = vi.fn(async () => ({ kind: "presented" as const }));
		const stop = subscribeAgentSessionWindowCommands(
			execute,
			backend,
			() => 10,
		);
		await vi.waitFor(() =>
			expect(backend.listenCommand).toHaveBeenCalledOnce(),
		);

		await expect(
			requestAgentSessionForkPresentation(
				{
					agentId: "agent-1",
					forkedAgentId: "agent-fork",
					sourceWindowLabel: "win-workspace-2",
					sourcePaneOwnerId: "desktop-2:agent:agent-1",
				},
				backend,
				() => 10,
			),
		).resolves.toEqual({ kind: "presented" });
		expect(backend.emitCommand).toHaveBeenCalledWith(
			"win-workspace-2",
			expect.objectContaining({
				action: "present_fork",
				forkedAgentId: "agent-fork",
				replyWindowLabel: "win-large-view",
				sourcePaneOwnerId: "desktop-2:agent:agent-1",
			}),
		);
		expect(execute).toHaveBeenCalledWith({
			action: "present_fork",
			agentId: "agent-1",
			desktopId: "desktop-2",
			panelId: "agent:agent-1",
			forkedAgentId: "agent-fork",
		});
		stop();
	});

	it("runs the large window's View moves in the exact source pane", async () => {
		const backend = transport();
		type Outcome = "scheduled" | "busy" | "completed" | "applied";
		const answers: Outcome[] = ["scheduled", "busy"];
		const execute = vi.fn(async (command: { action: string; step?: string }) => {
			if (command.action === "set_native_view") {
				return { kind: "view_set" as const };
			}
			const outcome: Outcome =
				command.step === "request"
					? (answers.shift() ?? "completed")
					: "applied";
			return { kind: "chat_handover" as const, outcome };
		});
		const stop = subscribeAgentSessionWindowCommands(execute, backend);
		await vi.waitFor(() =>
			expect(backend.listenCommand).toHaveBeenCalledOnce(),
		);
		const port = agentSessionWindowViewPort(
			{
				agentId: "agent-1",
				sourceWindowLabel: "win-workspace-2",
				sourcePaneOwnerId: "desktop-2:agent:agent-1",
			},
			backend,
		);

		await port.setView("conversation");
		// The View control is answered as the source pane's own is.
		await expect(port.requestChat()).resolves.toBe("scheduled");
		await expect(port.requestChat()).resolves.toBe("busy");
		await expect(port.requestChat()).resolves.toBe("completed");
		await port.applyChatNow();
		await port.cancelChat();

		expect(execute.mock.calls.map(([command]) => command)).toEqual([
			{
				action: "set_native_view",
				agentId: "agent-1",
				desktopId: "desktop-2",
				panelId: "agent:agent-1",
				view: "conversation",
			},
			...(
				["request", "request", "request", "apply_now", "cancel"] as const
			).map((step) => ({
				action: "chat_handover",
				agentId: "agent-1",
				desktopId: "desktop-2",
				panelId: "agent:agent-1",
				step,
			})),
		]);
		expect(backend.emitCommand).toHaveBeenCalledWith(
			"win-workspace-2",
			expect.objectContaining({ replyWindowLabel: "win-large-view" }),
		);
		stop();
	});

	it("runs the large window's project move steps in the exact source pane", async () => {
		const backend = transport();
		const plan = movePlan();
		const execute = vi.fn(async (command: { action: string; step?: string }) => {
			switch (command.step) {
				case "prepare":
					return {
						kind: "project_move_prepared" as const,
						moveId: "move-1",
						projects: [{ id: "project-new", displayName: "New" }],
						complete: true,
					};
				case "preview":
					return { kind: "project_move_previewed" as const, plan };
				case "status":
					return {
						kind: "project_move_status" as const,
						status: "repair_required" as const,
					};
				default:
					return { kind: "project_move_done" as const };
			}
		});
		const stop = subscribeAgentSessionWindowCommands(execute as never, backend);
		await vi.waitFor(() =>
			expect(backend.listenCommand).toHaveBeenCalledOnce(),
		);

		const prepared = await agentSessionWindowProjectMovePort(
			sourceRoute,
			backend,
		).prepare();
		expect(prepared).toMatchObject({
			projects: [{ id: "project-new", displayName: "New" }],
			complete: true,
		});
		await expect(prepared.preview("project-new")).resolves.toEqual(plan);
		await expect(prepared.status(plan as never)).resolves.toBe(
			"repair_required",
		);
		await prepared.repair(plan as never);
		await prepared.apply(plan as never);

		const source = {
			action: "project_move",
			agentId: "agent-1",
			desktopId: "desktop-2",
			panelId: "agent:agent-1",
		};
		// Later steps name the held move and the reviewed plan's operation;
		// the plan itself is never sent back to the source.
		expect(execute.mock.calls.map(([command]) => command)).toEqual([
			{ ...source, step: "prepare" },
			{ ...source, step: "preview", moveId: "move-1", projectId: "project-new" },
			...(["status", "repair", "apply"] as const).map((step) => ({
				...source,
				step,
				moveId: "move-1",
				operationId: "operation-1",
			})),
		]);
		expect(backend.emitCommand).toHaveBeenCalledWith(
			"win-workspace-2",
			expect.objectContaining({ replyWindowLabel: "win-large-view" }),
		);
		stop();
	});

	it("runs the large window's launch pill steps in the exact source pane", async () => {
		const backend = transport();
		const execute = vi.fn(async (command: { step?: string }) =>
			command.step === "run"
				? { kind: "launch_selection_ran" as const }
				: { kind: "launch_selection_unwatched" as const },
		);
		const stop = subscribeAgentSessionWindowCommands(execute as never, backend);
		await vi.waitFor(() =>
			expect(backend.listenCommand).toHaveBeenCalledOnce(),
		);
		const mirror = agentSessionWindowLaunchSelection(sourceRoute, backend);

		await mirror?.run({ kind: "select", field: "effort", value: "max" });

		expect(execute).toHaveBeenCalledWith({
			action: "launch_selection",
			step: "run",
			command: { kind: "select", field: "effort", value: "max" },
			agentId: "agent-1",
			desktopId: "desktop-2",
			panelId: "agent:agent-1",
			// A watch names the large window as the one to keep informed.
			replyWindowLabel: "win-large-view",
		});
		// A large window that lost its source pane has no launch pills to follow.
		expect(
			agentSessionWindowLaunchSelection(
				{ agentId: "agent-1", sourceWindowLabel: "win-workspace-2" },
				backend,
			),
		).toBeUndefined();
		stop();
	});

	it("runs a large window's Chat pane commands in the exact source pane", async () => {
		const backend = transport();
		const refusal = {
			code: "agent_runtime_source_busy",
			message: "The source is busy.",
			details: { disposition: "retry_same" },
			sourceActive: { expectedSourceRevision: 7 },
		};
		const execute = vi.fn(async (command: { step?: string }) =>
			command.step === "run"
				? {
						kind: "chat_pane_ran" as const,
						outcome: { kind: "runtime_transition_refused", refusal },
					}
				: { kind: "chat_pane_unwatched" as const },
		);
		const stop = subscribeAgentSessionWindowCommands(execute as never, backend);
		await vi.waitFor(() =>
			expect(backend.listenCommand).toHaveBeenCalledOnce(),
		);
		const mirror = agentSessionWindowChatPane(sourceRoute, backend);

		// The pane's refusal comes back as its outcome, intact.
		await expect(
			mirror?.run({ kind: "switch_to_terminal", sourceStopPolicy: "preserve" }),
		).resolves.toEqual({ kind: "runtime_transition_refused", refusal });
		expect(execute).toHaveBeenCalledWith({
			action: "chat_pane",
			step: "run",
			command: { kind: "switch_to_terminal", sourceStopPolicy: "preserve" },
			agentId: "agent-1",
			desktopId: "desktop-2",
			panelId: "agent:agent-1",
			replyWindowLabel: "win-large-view",
		});
		// A window that lost its source pane has no Chat pane to follow.
		expect(
			agentSessionWindowChatPane(
				{ agentId: "agent-1", sourceWindowLabel: "win-workspace-2" },
				backend,
			),
		).toBeUndefined();
		stop();
	});

	it("only forwards the update command, never a restart or a supplied update candidate", () => {
		const backend = transport();
		const execute = vi.fn(async () => ({ kind: "agent_rehost_ran" as const }));
		const stop = subscribeAgentSessionWindowCommands(execute, backend, () => 10);
		const receive = vi.mocked(backend.listenCommand).mock.calls[0][0];
		for (const command of ["restart", null, { agentId: "other" }, "update"]) {
			receive({
				...sourceRoute,
				action: "agent_rehost", step: "run", command,
				generation: "g", expiresAtMs: 30, replyWindowLabel: "win-large-view",
				panelId: "other", candidate: { agentId: "other" },
			});
		}
		expect(execute).toHaveBeenCalledExactlyOnceWith({
			action: "agent_rehost", step: "run", command: "update",
			agentId: "agent-1", desktopId: "desktop-2", panelId: "agent:agent-1",
			replyWindowLabel: "win-large-view",
		});
		stop();
	});

	it("validates the update receipt and routes the press through the source pane", async () => {
		const backend = transport();
		const execute = vi.fn(async () => ({ kind: "agent_rehost_ran" as const }));
		const stop = subscribeAgentSessionWindowCommands(execute, backend);
		try {
			const mirror = agentSessionWindowRehost(sourceRoute, backend);
			await expect(mirror?.run("update")).resolves.toBeUndefined();
			expect(execute).toHaveBeenCalledExactlyOnceWith({
				action: "agent_rehost", step: "run", command: "update",
				agentId: "agent-1", desktopId: "desktop-2", panelId: "agent:agent-1",
				replyWindowLabel: "win-large-view",
			});
			const malformed = { kind: "agent_rehost_ran" as const, outcome: "restart" };
			execute.mockResolvedValueOnce(malformed);
			await expect(mirror?.run("update")).rejects.toThrow(/receipt/);
		} finally {
			stop();
		}
	});

	it("drops malformed Chat pane steps before they reach the source pane", async () => {
		const backend = transport();
		let commandListener: ((payload: unknown) => void) | undefined;
		vi.mocked(backend.listenCommand).mockImplementation(async (listener) => {
			commandListener = listener;
			return () => {};
		});
		const execute = vi.fn();
		const stop = subscribeAgentSessionWindowCommands(execute, backend, () => 10);
		await vi.waitFor(() => expect(commandListener).toBeTypeOf("function"));

		for (const [generation, step] of [
			["generation-1", { step: "subscribe" }],
			["generation-2", { step: "run", command: { kind: "delete_agent" } }],
			[
				"generation-3",
				{
					step: "run",
					command: { kind: "switch_to_terminal", sourceStopPolicy: "force" },
				},
			],
			[
				"generation-4",
				{ step: "run", command: { kind: "switch_account", accountId: 3 } },
			],
			[
				"generation-5",
				{ step: "run", command: { kind: "sign_in", account: "extra" } },
			],
		] as const) {
			commandListener?.({
				action: "chat_pane",
				agentId: "agent-1",
				generation,
				sourcePaneOwnerId: "desktop-1:agent:agent-1",
				replyWindowLabel: "win-large-view",
				expiresAtMs: 30,
				...step,
			});
		}

		expect(execute).not.toHaveBeenCalled();
		stop();
	});

	it("keeps a source refusal's code and not-submitted mark across the bridge", async () => {
		const backend = transport();
		const stop = subscribeAgentSessionWindowCommands(async () => {
			throw Object.assign(new Error("client_project_move_preview_stale"), {
				code: "client_project_move_preview_stale",
				submitted: false,
			});
		}, backend);
		await vi.waitFor(() =>
			expect(backend.listenCommand).toHaveBeenCalledOnce(),
		);

		await expect(
			agentSessionWindowProjectMovePort(sourceRoute, backend).prepare(),
		).rejects.toMatchObject({
			code: "client_project_move_preview_stale",
			submitted: false,
		});
		stop();
	});

	it("carries the backend's reason for a kept source across the bridge (#2662)", async () => {
		const backend = transport();
		const stop = subscribeAgentSessionWindowCommands(async () => {
			throw Object.assign(new Error("agent_runtime_source_retained"), {
				code: "agent_runtime_source_retained",
				details: { reasonCode: "managed_provider_credential_stale" },
			});
		}, backend);
		await vi.waitFor(() =>
			expect(backend.listenCommand).toHaveBeenCalledOnce(),
		);

		await expect(
			agentSessionWindowProjectMovePort(sourceRoute, backend).prepare(),
		).rejects.toMatchObject({
			code: "agent_runtime_source_retained",
			details: { reasonCode: "managed_provider_credential_stale" },
		});
		stop();
	});

	it("rejects a project move receipt whose plan the contract refuses as uncertain", async () => {
		const backend = transport();
		const stop = subscribeAgentSessionWindowCommands(
			async (command) =>
				command.action === "project_move" && command.step === "prepare"
					? {
							kind: "project_move_prepared" as const,
							moveId: "move-1",
							projects: [],
							complete: true,
						}
					: {
							kind: "project_move_previewed" as const,
							plan: { ...movePlan(), source: { agentId: "agent-2" } } as never,
						},
			backend,
		);
		await vi.waitFor(() =>
			expect(backend.listenCommand).toHaveBeenCalledOnce(),
		);

		const prepared = await agentSessionWindowProjectMovePort(
			sourceRoute,
			backend,
		).prepare();
		await expect(prepared.preview("project-new")).rejects.toThrow(
			"outcome is uncertain",
		);
		stop();
	});

	it("sends nothing from a large window that lost its source pane", async () => {
		const backend = transport();
		const route = { agentId: "agent-1", sourceWindowLabel: "main" };

		await expect(
			agentSessionWindowViewPort(route, backend).requestChat(),
		).rejects.toThrow(t("workspace.agentWindow.sourcePaneMissing"));
		await expect(
			agentSessionWindowCredentialPort(route, backend).switch("account-2"),
		).rejects.toThrow(t("workspace.agentWindow.sourcePaneMissing"));
		await expect(
			agentSessionWindowProjectMovePort(route, backend).prepare(),
		).rejects.toThrow(t("workspace.agentWindow.sourcePaneMissing"));
		expect(backend.emitCommand).not.toHaveBeenCalled();
	});

	it("rejects a View receipt of the wrong kind as uncertain", async () => {
		const backend = transport();
		const stop = subscribeAgentSessionWindowCommands(
			async () => ({ kind: "applied" as const }),
			backend,
		);
		await vi.waitFor(() =>
			expect(backend.listenCommand).toHaveBeenCalledOnce(),
		);

		await expect(
			agentSessionWindowViewPort(
				{
					agentId: "agent-1",
					sourceWindowLabel: "main",
					sourcePaneOwnerId: "desktop-1:agent:agent-1",
				},
				backend,
			).setView("terminal"),
		).rejects.toThrow("outcome is uncertain");
		stop();
	});

	it("returns the source-window failure without replacing it with a local pane error", async () => {
		const backend = transport();
		const stop = subscribeAgentSessionWindowCommands(
			async () => {
				throw new Error("source credential inspection failed");
			},
			backend,
			() => 10,
		);
		await vi.waitFor(() =>
			expect(backend.listenCommand).toHaveBeenCalledOnce(),
		);

		await expect(
			requestAgentSessionCredentialCommand(
				{
					action: "apply_pending",
					agentId: "agent-1",
					sourceWindowLabel: "main",
					sourcePaneOwnerId: "desktop-1:agent:agent-1",
				},
				backend,
				() => 10,
			),
		).rejects.toThrow("source credential inspection failed");
		stop();
	});

	it("returns the source authority's Agent mismatch without deciding from the pane ID", async () => {
		const backend = transport();
		const execute = vi.fn(async () => {
			throw new Error("credential command source Agent mismatch");
		});
		const stop = subscribeAgentSessionWindowCommands(
			execute,
			backend,
			() => 10,
		);
		await vi.waitFor(() =>
			expect(backend.listenCommand).toHaveBeenCalledOnce(),
		);

		await expect(
			requestAgentSessionCredentialCommand(
				{
					action: "switch",
					agentId: "agent-1",
					targetCredentialId: "account-2",
					sourceWindowLabel: "main",
					sourcePaneOwnerId: "desktop-1:agent:agent-2",
				},
				backend,
				() => 10,
			),
		).rejects.toThrow("credential command source Agent mismatch");
		expect(execute).toHaveBeenCalledWith({
			action: "switch",
			agentId: "agent-1",
			desktopId: "desktop-1",
			panelId: "agent:agent-2",
			targetCredentialId: "account-2",
		});
		stop();
	});

	it("ignores expired and malformed source requests", async () => {
		let commandListener: ((payload: unknown) => void) | undefined;
		const backend = transport();
		backend.listenCommand = vi.fn(async (listener) => {
			commandListener = listener;
			return vi.fn();
		});
		const execute = vi.fn(async () => ({ kind: "applied" as const }));
		const stop = subscribeAgentSessionWindowCommands(
			execute,
			backend,
			() => 20,
		);
		await vi.waitFor(() => expect(commandListener).toBeTypeOf("function"));

		commandListener?.({
			action: "apply_pending",
			agentId: "agent-1",
			generation: "generation-1",
			sourcePaneOwnerId: "desktop-1:agent:agent-1",
			replyWindowLabel: "win-large-view",
			expiresAtMs: 20,
		});
		commandListener?.({
			action: "switch",
			agentId: "agent-1",
			generation: "generation-2",
			sourcePaneOwnerId: "not-a-pane-owner",
			replyWindowLabel: "win-large-view",
			targetCredentialId: "account-2",
			expiresAtMs: 30,
		});
		commandListener?.({
			action: "set_native_view",
			agentId: "agent-1",
			generation: "generation-3",
			sourcePaneOwnerId: "desktop-1:agent:agent-1",
			replyWindowLabel: "win-large-view",
			view: "chat",
			expiresAtMs: 30,
		});
		commandListener?.({
			action: "chat_handover",
			agentId: "agent-1",
			generation: "generation-4",
			sourcePaneOwnerId: "desktop-1:agent:agent-1",
			replyWindowLabel: "win-large-view",
			step: "discard",
			expiresAtMs: 30,
		});
		for (const [generation, step] of [
			["generation-5", { step: "commit", moveId: "move-1" }],
			["generation-6", { step: "apply", moveId: "move-1" }],
			["generation-7", { step: "preview", projectId: "project-new" }],
		] as const) {
			commandListener?.({
				action: "project_move",
				agentId: "agent-1",
				generation,
				sourcePaneOwnerId: "desktop-1:agent:agent-1",
				replyWindowLabel: "win-large-view",
				expiresAtMs: 30,
				...step,
			});
		}
		for (const [generation, step] of [
			["generation-8", { step: "subscribe" }],
			["generation-9", { step: "run", command: { kind: "restart" } }],
			[
				"generation-10",
				{ step: "run", command: { kind: "select", field: "provider", value: "x" } },
			],
		] as const) {
			commandListener?.({
				action: "launch_selection",
				agentId: "agent-1",
				generation,
				sourcePaneOwnerId: "desktop-1:agent:agent-1",
				replyWindowLabel: "win-large-view",
				expiresAtMs: 30,
				...step,
			});
		}

		expect(execute).not.toHaveBeenCalled();
		stop();
	});

	it("drops source requests whose ids or reply label exceed their bounds", async () => {
		let commandListener: ((payload: unknown) => void) | undefined;
		const backend = transport();
		backend.listenCommand = vi.fn(async (listener) => {
			commandListener = listener;
			return vi.fn();
		});
		const execute = vi.fn(async () => ({ kind: "presented" as const }));
		const stop = subscribeAgentSessionWindowCommands(
			execute,
			backend,
			() => 20,
		);
		await vi.waitFor(() => expect(commandListener).toBeTypeOf("function"));
		const request = {
			action: "present_fork",
			agentId: "agent-1",
			generation: "g".repeat(512),
			sourcePaneOwnerId: "desktop-1:agent:agent-1",
			replyWindowLabel: "w".repeat(128),
			forkedAgentId: "f".repeat(512),
			expiresAtMs: 30,
		};

		commandListener?.({ ...request, generation: "g".repeat(513) });
		commandListener?.({ ...request, replyWindowLabel: "w".repeat(129) });
		commandListener?.({ ...request, forkedAgentId: "f".repeat(513) });
		commandListener?.(request);

		await vi.waitFor(() => expect(execute).toHaveBeenCalled());
		expect(execute).toHaveBeenCalledOnce();
		expect(execute).toHaveBeenCalledWith(
			expect.objectContaining({ forkedAgentId: "f".repeat(512) }),
		);
		stop();
	});
});

describe("a command to a window that is not open", () => {
	const request = (backend: AgentSessionWindowCommandBackend) => {
		const outcome: { error?: unknown; result?: unknown } = {};
		void requestAgentSessionCredentialCommand(
			{ action: "switch", targetCredentialId: "account-2", ...sourceRoute },
			backend,
			() => 10,
		).then(
			(result) => {
				outcome.result = result;
			},
			(error) => {
				outcome.error = error;
			},
		);
		return outcome;
	};
	beforeEach(() => {
		vi.useFakeTimers();
	});
	afterEach(() => {
		vi.useRealTimers();
	});

	it("ends at once, not after the two minutes an answer may take", async () => {
		const windows = appWindows(["win-large-view", "main"]);
		const outcome = request(transport(windows));
		await vi.advanceTimersByTimeAsync(1_000);
		expect(outcome.error).toBeInstanceOf(AgentSessionWindowClosedError);
		expect(windows.listening()).toBe(0);
	});

	it.each(["closed", "refused", "older"])("handles the initial update watch when the source is %s", async (source) => {
		const windows = appWindows();
		const backend = transport(windows);
		if (source === "closed") windows.close(sourceRoute.sourceWindowLabel);
		const unsubscribe = source === "refused"
			? subscribeAgentSessionWindowCommands(async () => { throw new Error("source Agent mismatch"); }, backend)
			: undefined;
		const listener = vi.spyOn(bridge, "listenWhenReady").mockResolvedValue(() => {});
		const seen = vi.fn();
		const stop = agentSessionWindowRehost(sourceRoute, backend)?.watch(seen);
		try {
			await vi.advanceTimersByTimeAsync(121_000);
			if (source === "older") expect(seen).not.toHaveBeenCalled();
			else expect(seen).toHaveBeenCalledExactlyOnceWith(null);
		} finally {
			stop?.();
			unsubscribe?.();
			listener.mockRestore();
		}
	});

	it("ends as the window closes before it answered, and not when another one does", async () => {
		const windows = appWindows();
		const outcome = request(transport(windows));
		await vi.advanceTimersByTimeAsync(5_000);
		windows.close("main");
		await vi.advanceTimersByTimeAsync(5_000);
		expect(outcome).toEqual({});
		windows.close("win-workspace-2");
		await vi.advanceTimersByTimeAsync(0);
		expect(outcome.error).toBeInstanceOf(AgentSessionWindowClosedError);
		expect(windows.listening()).toBe(0);
	});

	it("is still told that the window is not open when it cannot follow the windows", async () => {
		const windows = appWindows(["win-large-view"]);
		windows.listenChanged.mockRejectedValue(new Error("no events"));
		const outcome = request(transport(windows));
		await vi.advanceTimersByTimeAsync(1_000);
		expect(outcome.error).toBeInstanceOf(AgentSessionWindowClosedError);
	});

	it("waits its two minutes, as before, when the windows cannot be listed", async () => {
		const windows = appWindows(["win-large-view"]);
		windows.labels.mockRejectedValue(new Error("no list"));
		const outcome = request(transport(windows));
		await vi.advanceTimersByTimeAsync(119_000);
		expect(outcome).toEqual({});
		await vi.advanceTimersByTimeAsync(1_001);
		expect(String(outcome.error)).toContain("response timed out");
		expect(windows.listening()).toBe(0);
	});

	it("stops following the windows when it began to only after the answer", async () => {
		const windows = appWindows();
		let follow: (stop: () => void) => void = () => {};
		const stopFollowing = vi.fn();
		windows.listenChanged.mockReturnValue(
			new Promise((resolve) => {
				follow = resolve;
			}),
		);
		const backend = transport(windows);
		const stop = subscribeAgentSessionWindowCommands(
			async () => ({ kind: "completed" as const, conversationId: "c-1" }),
			backend,
			() => 10,
		);
		await vi.advanceTimersByTimeAsync(0);
		const outcome = request(backend);
		await vi.advanceTimersByTimeAsync(1_000);
		expect(outcome.result).toBeDefined();
		follow(stopFollowing);
		await vi.advanceTimersByTimeAsync(0);
		expect(stopFollowing).toHaveBeenCalledOnce();
		stop();
	});

	it("sends the command without waiting for the list of windows, and stops following them once answered", async () => {
		const windows = appWindows();
		windows.labels.mockReturnValue(new Promise(() => {}));
		const backend = transport(windows);
		const stop = subscribeAgentSessionWindowCommands(
			async () => ({ kind: "completed" as const, conversationId: "c-1" }),
			backend,
			() => 10,
		);
		await vi.advanceTimersByTimeAsync(0);
		const outcome = request(backend);
		await vi.advanceTimersByTimeAsync(1_000);
		expect(outcome.result).toEqual({
			kind: "completed",
			conversationId: "c-1",
		});
		expect(windows.listening()).toBe(0);
		// A window that closes afterwards is no longer its concern.
		windows.close("win-workspace-2");
		expect(windows.labels).toHaveBeenCalledOnce();
		stop();
	});
});
