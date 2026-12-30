// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { focusByKeyboard } from "@/test/keyboardFocus";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AutomationEditor } from "@/components/automations/AutomationEditor";
import type { AutomationSchedule } from "@/lib/automations/scheduleContract";
import { setLang, t } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { createScheduleClient } from "@/lib/ipc/dureSchedule";
import { onOpenSettings } from "@/lib/settings/settingsBus";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import { chooseSelectValue, openSelect } from "@/test/select";
import { buttonDisabled } from "@/qa/buttonDisabled";

const authority: DureBackendRouteAuthorityV1 = {
	schemaVersion: 1,
	profileId: "local",
	revision: `sha256:${"a".repeat(64)}`,
	backend: { id: "backend-local", generation: "g1" },
	target: { source: "local", hostId: "local" },
};
const existing: AutomationSchedule = {
	schemaVersion: 1,
	scheduleId: "daily",
	revision: 4,
	name: "Review",
	enabled: true,
	expression: "0 9 * * 1-5",
	timezone: "UTC",
	createdAtMs: 1,
	updatedAtMs: 1,
	runTemplate: {
		projectId: "dure",
		providerId: "claude",
		prompt: "Review changes",
		model: "opus",
		effort: "high",
		permissionMode: "default",
		executionProfile: {
			kind: "credential_reference",
			reference_id: "cred_work",
			credential_generation: "g1",
		},
		worktree: { kind: "dedicated", baseCommitSha: "a".repeat(40) },
	},
};
/** Switching the provider needs a schedule that does not pin a credential. */
const providerDefault: AutomationSchedule = {
	...existing,
	runTemplate: {
		...existing.runTemplate,
		executionProfile: { kind: "provider_default" },
	},
};
function fixture({
	loseFirstPut = false,
	refusePut,
	runs = [],
}: {
	loseFirstPut?: boolean;
	/** The code the backend refuses every save with. */
	refusePut?: string;
	/** The runs the schedule already has, newest first. */
	runs?: Record<string, unknown>[];
} = {}) {
	let lost = false;
	let occurrences = runs;
	const invokeCommand = vi.fn(
		async (_command: string, args: Record<string, unknown>) => {
			const body = args.body as Record<string, unknown>;
			let result: Record<string, unknown>;
			switch (args.operation) {
				case "projects.list":
					result = {
						complete: true,
						projects: [{ id: "dure", displayName: "Dure" }],
					};
					break;
				case "schedule.put": {
					if (refusePut)
						throw new DureBackendRequestError(refusePut, refusePut, {
							kind: "operation",
							disposition: "retry_same",
						});
					if (loseFirstPut && !lost) {
						lost = true;
						throw new DureBackendRequestError("timeout", "Response lost", {
							kind: "transport",
						});
					}
					const { expectedRevision, idempotencyKey: _key, ...record } = body;
					result = {
						schedule: {
							...record,
							revision: Number(expectedRevision) + 1,
							createdAtMs: 1,
							updatedAtMs: 2,
						},
					};
					break;
				}
				case "schedule.run_once": {
					const occurrence = {
						schemaVersion: 2,
						scheduleId: body.scheduleId,
						scheduleRevision: body.expectedRevision,
						trigger: { kind: "manual" },
						idempotencyKey: body.idempotencyKey,
						launchState: "started",
						operationId: "op-1",
						createdAtMs: 100,
						updatedAtMs: 101,
						run: {
							runId: "run-1",
							taskId: "task-1",
							dispatchId: "dispatch-1",
							generation: 1,
							workspaceId: "workspace-1",
							completed: true,
						},
					};
					occurrences = [occurrence, ...occurrences];
					result = { occurrence };
					break;
				}
				case "schedule.occurrences":
					result = { occurrences };
					break;
				case "schedule.inspect": {
					const occurrence = occurrences.find(
						(each) => each.idempotencyKey === body.idempotencyKey,
					);
					result = {
						occurrence,
						// A prompt for an agent that exists keeps no report.
						resultMarkdown:
							occurrence?.agentId === undefined
								? "Reviewed the latest changes."
								: null,
					};
					break;
				}
				default:
					throw new Error(`Unexpected operation: ${args.operation}`);
			}
			return {
				schemaVersion: 1,
				routeAuthority: authority,
				backendId: authority.backend.id,
				backendGeneration: authority.backend.generation,
				result: { schemaVersion: 1, ...result },
			};
		},
	);
	return { client: createScheduleClient({ invokeCommand }), invokeCommand };
}

describe("AutomationEditor", () => {
	beforeEach(() => setLang("en"));
	afterEach(() => {
		cleanup();
		setLang("ko");
	});

	it("records the Default agent pane choice each time the schedule is saved", async () => {
		const pane = useStore.getState().uiPrefs.defaultAgentPane;
		const setPane = (defaultAgentPane: "terminal" | "chat") =>
			useStore.setState((state) => ({
				uiPrefs: { ...state.uiPrefs, defaultAgentPane },
			}));
		try {
			const { client, invokeCommand } = fixture();
			const onSaved = vi.fn();
			render(
				<AutomationEditor
					client={client}
					authority={authority}
					schedule={existing}
					onSaved={onSaved}
					onClose={vi.fn()}
				/>,
			);
			const save = async (expected: number) => {
				fireEvent.click(screen.getByRole("button", { name: "Save" }));
				await waitFor(() => expect(onSaved).toHaveBeenCalledTimes(expected));
				const puts = invokeCommand.mock.calls.filter(
					([, args]) => args.operation === "schedule.put",
				);
				return puts[puts.length - 1]?.[1].body as {
					runTemplate: Record<string, unknown>;
				};
			};
			setPane("terminal");
			fireEvent.change(screen.getByLabelText(t("automations.name")), {
				target: { value: "Terminal review" },
			});
			expect((await save(1)).runTemplate).toMatchObject({
				interactionPreference: "native_cli",
				worktree: existing.runTemplate.worktree,
			});
			setPane("chat");
			fireEvent.change(screen.getByLabelText(t("automations.name")), {
				target: { value: "Chat review" },
			});
			expect((await save(2)).runTemplate).not.toHaveProperty(
				"interactionPreference",
			);
		} finally {
			setPane(pane);
		}
	});

	it("names the agent a schedule sends its prompt to and saves a changed prompt for it (#3508)", async () => {
		const { runTemplate: _starts, ...facts } = existing;
		const sends: AutomationSchedule = {
			...facts,
			agentPrompt: { agentId: "agent-1", prompt: "How is it going?" },
		};
		const agents = useStore.getState().agents;
		useStore.setState({
			agents: [agentFixture({ id: "agent-1", displayName: "Release lead" })],
		});
		try {
			const { client, invokeCommand } = fixture();
			const onSaved = vi.fn();
			render(
				<AutomationEditor
					client={client}
					authority={authority}
					schedule={sends}
					onSaved={onSaved}
					onClose={vi.fn()}
				/>,
			);
			const sendsTo = t("automations.sendsTo", { name: "Release lead" });
			expect(
				screen.getByText(`${t("automations.active")} · ${sendsTo}`),
			).toBeTruthy();
			fireEvent.click(screen.getByRole("button", { name: /Release lead/ }));
			// A fact of the schedule, not a field to change.
			expect(
				screen.getByText(t("automations.agentPrompt.agent")).nextElementSibling
					?.textContent,
			).toBe("Release lead");
			// It starts no agent: nothing of a new agent's is asked.
			expect(screen.queryByLabelText(t("automations.project"))).toBeNull();
			expect(screen.queryByLabelText(t("automations.provider"))).toBeNull();
			// Everything around the field calls it a prompt.
			expect(screen.queryByLabelText(t("automations.prompt"))).toBeNull();
			fireEvent.change(
				screen.getByLabelText(t("automations.agentPrompt.prompt")),
				{ target: { value: "Report the open pull requests" } },
			);
			fireEvent.click(screen.getByRole("button", { name: "Save" }));
			await waitFor(() => expect(onSaved).toHaveBeenCalledOnce());
			const put = invokeCommand.mock.calls.find(
				([, args]) => args.operation === "schedule.put",
			)?.[1];
			expect(put?.body).toMatchObject({
				agentPrompt: {
					agentId: "agent-1",
					prompt: "Report the open pull requests",
				},
			});
			expect(put?.body).not.toHaveProperty("runTemplate");
			// It starts no agent in a project, so it reads none.
			expect(
				invokeCommand.mock.calls.some(
					([, args]) => args.operation === "projects.list",
				),
			).toBe(false);
			fireEvent.click(screen.getByRole("button", { name: /Result/ }));
			expect(
				screen.getByText(t("automations.agentPrompt.resultHelp")),
			).toBeTruthy();
		} finally {
			useStore.setState({ agents });
		}
	});

	describe("a schedule its agent's end turned off (#3508)", () => {
		const { runTemplate: _starts, ...facts } = existing;
		const paused: AutomationSchedule = {
			...facts,
			enabled: false,
			agentPrompt: { agentId: "agent-1", prompt: "How is it going?" },
		};
		const notSent = (errorCode: string) => ({
			schemaVersion: 2,
			scheduleId: paused.scheduleId,
			scheduleRevision: paused.revision,
			trigger: { kind: "scheduled", scheduledForMs: 50 },
			idempotencyKey: "due-1",
			agentId: "agent-1",
			launchState: "failed",
			errorCode,
			createdAtMs: 50,
			updatedAtMs: 51,
		});
		const open = (...runs: Record<string, unknown>[]) => {
			const { client, invokeCommand } = fixture({ runs });
			const onSaved = vi.fn();
			render(
				<AutomationEditor
					client={client}
					authority={authority}
					schedule={paused}
					note={{ kind: "agent_gone" }}
					onSaved={onSaved}
					onClose={vi.fn()}
				/>,
			);
			return { invokeCommand, onSaved };
		};
		/** Neither Run nor Resume schedule is offered, and each says why. */
		const offersNothing = (reason: string) => {
			for (const name of [
				t("automations.testRun"),
				t("automations.resume"),
			]) {
				const button = screen.getByRole("button", { name });
				expect(button.getAttribute("aria-disabled")).toBe("true");
				focusByKeyboard(button);
				expect(screen.getByRole("tooltip").textContent).toBe(reason);
			}
		};
		const kept = useStore.getState();
		afterEach(() =>
			useStore.setState({
				agents: kept.agents,
				projects: kept.projects,
				agentActivity: kept.agentActivity,
			}),
		);

		it("says to resume the agent first, and offers Run and Resume schedule once it runs", async () => {
			useStore.setState({
				agents: [
					agentFixture({
						id: "agent-1",
						displayName: "Release lead",
						interactionProfile: {
							schemaVersion: 1,
							kind: "structured_protocol",
							backendProfileId: "local",
							interactionSessionId: "interaction-1",
						},
					}),
				],
				projects: [
					{
						id: "project-1",
						name: "Project",
						path: "/repo",
						kind: "local",
						isRepo: true,
					},
				],
				agentActivity: { "agent-1": "exited" },
			});
			const { invokeCommand, onSaved } = open(
				// A later prompt, merged into the one that still waited.
				{
					...notSent("schedule_prompt_merged"),
					idempotencyKey: "due-2",
					createdAtMs: 60,
					updatedAtMs: 61,
				},
				notSent("schedule_agent_ended"),
			);
			offersNothing(
				t("automations.pausedAgentGone", { name: "Release lead" }),
			);
			fireEvent.click(
				screen.getByRole("radio", { name: t("automations.runs") }),
			);
			// Runs opens on the run that turned the schedule off, not the newest.
			const step = t("automations.agentPrompt.resumeAgent", {
				name: "Release lead",
			});
			expect(await screen.findByText(step)).toBeTruthy();
			// The person resumed the agent.
			act(() =>
				useStore.setState({ agentActivity: { "agent-1": "working" } }),
			);
			expect(screen.queryByText(step)).toBeNull();
			expect(
				screen.getByRole("button", { name: t("automations.testRun") }).getAttribute("aria-disabled"),
			).toBeNull();
			fireEvent.click(
				screen.getByRole("button", { name: t("automations.resume") }),
			);
			await waitFor(() => expect(onSaved).toHaveBeenCalledOnce());
			expect(
				invokeCommand.mock.calls.find(
					([, args]) => args.operation === "schedule.put",
				)?.[1].body,
			).toMatchObject({ enabled: true, agentPrompt: paused.agentPrompt });
		});

		it("says why a resume the backend refuses did nothing, and stays usable", async () => {
			// Only the backend knows the agent ended.
			useStore.setState({
				agents: [agentFixture({ id: "agent-1" })],
				agentActivity: {},
			});
			const { client } = fixture({ refusePut: "schedule_agent_ended" });
			render(
				<AutomationEditor
					client={client}
					authority={authority}
					schedule={paused}
					onSaved={vi.fn()}
					onClose={vi.fn()}
				/>,
			);
			fireEvent.click(
				screen.getByRole("button", { name: t("automations.resume") }),
			);
			expect(
				await screen.findByText(t("automations.agentPrompt.notChanged")),
			).toBeTruthy();
			// A refusal is an answer: nothing is left to send again.
			expect(
				screen.queryByRole("button", { name: t("common.retry") }),
			).toBeNull();
			await waitFor(() =>
				expect(
					screen.getByRole("button", { name: t("automations.resume") }),
				).toHaveProperty("disabled", false),
			);
		});

		it("says to replace the schedule where the agent ended with nothing to resume", async () => {
			// A terminal agent with no conversation to go back to.
			useStore.setState({
				agents: [agentFixture({ id: "agent-1", displayName: "Release lead" })],
				agentActivity: { "agent-1": "exited" },
			});
			open(notSent("schedule_agent_ended"));
			offersNothing(
				t("automations.pausedAgentGone", { name: "Release lead" }),
			);
			fireEvent.click(
				screen.getByRole("radio", { name: t("automations.runs") }),
			);
			expect(
				await screen.findByText(t("automations.agentPrompt.replace")),
			).toBeTruthy();
		});

		it("keeps Run and Resume schedule offered for an agent this app doesn't list, which may still run", async () => {
			useStore.setState({ agents: [] });
			open(notSent("schedule_agent_not_found"));
			expect(buttonDisabled(screen.getByRole("button", { name: t("automations.testRun") }))).toBe(false);
			expect(screen.getByRole("button", { name: t("automations.resume") })).toHaveProperty("disabled", false);
			fireEvent.click(
				screen.getByRole("radio", { name: t("automations.runs") }),
			);
			expect(
				await screen.findByText(t("automations.agentPrompt.replace")),
			).toBeTruthy();
		});
	});

	const scheduledRun = {
		schemaVersion: 2,
		scheduleId: existing.scheduleId,
		scheduleRevision: existing.revision,
		trigger: { kind: "scheduled", scheduledForMs: 50 },
		idempotencyKey: "due-1",
		operationId: "op-1",
		launchState: "started",
		createdAtMs: 50,
		updatedAtMs: 51,
	};

	function showRun(run: Record<string, unknown>) {
		const { client } = fixture({ runs: [run] });
		render(
			<AutomationEditor client={client} authority={authority} schedule={existing}
				onSaved={vi.fn()} onClose={vi.fn()} />,
		);
		fireEvent.click(screen.getByText(t("automations.runs")));
	}

	it("shows the original error code under a failed start with a generic blocker", async () => {
		showRun({
			...scheduledRun, launchState: "failed", errorCode: "launch_error", blockedReason: "start_failed",
		});
		await screen.findByRole("heading", { name: t("automations.startFailed") });
		expect(screen.getByText("launch_error")).toBeTruthy();
	});

	it.each([
		{ launchState: "failed", errorCode: "login_failed", blockedReason: "sign_in" },
		{
			launchState: "started", blockedReason: "usage_limit",
			runtime: { state: "unavailable", observedAtMs: 52, errorCode: "schedule_runtime_not_native" },
		},
	])("opens the schedule provider for a $launchState run without a session", async (run) => {
		const open = vi.fn();
		const stop = onOpenSettings(open);
		try {
			showRun({ ...scheduledRun, ...run });
			fireEvent.click(await screen.findByRole("button", { name: t("agents.chat.recovery.manageAccounts") }));
			expect(open).toHaveBeenCalledWith("accounts", { server: "local", provider: "claude" });
		} finally {
			stop();
		}
	});

	it("does not offer Accounts for an old pause on a schedule that is on", async () => {
		const { client } = fixture();
		render(
			<AutomationEditor
				client={client}
				authority={authority}
				schedule={existing}
				note={{ kind: "automatic", reason: "sign_in", atMs: 5 }}
				onSaved={vi.fn()}
				onClose={vi.fn()}
			/>,
		);
		fireEvent.click(screen.getByText(t("automations.runs")));
		await screen.findByText(t("automations.noRuns"));
		expect(screen.getByText(t("automations.active"))).toBeTruthy();
		expect(screen.queryByRole("button", { name: t("agents.chat.recovery.manageAccounts") })).toBeNull();
	});

	it("offers Accounts for a blocked run and keeps a run without a blocker unchanged", async () => {
		const run = scheduledRun;
		const { client } = fixture({
			runs: [{ ...run, idempotencyKey: "due-2", operationId: "op-2", blockedReason: "usage_limit" }, run],
		});
		render(
			<AutomationEditor
				client={client}
				authority={authority}
				schedule={existing}
				onSaved={vi.fn()}
				onClose={vi.fn()}
			/>,
		);
		fireEvent.click(screen.getByText(t("automations.runs")));
		const accounts = { name: t("agents.chat.recovery.manageAccounts") };
		await screen.findByRole("heading", { name: "Usage limit reached" });
		expect(screen.getByRole("button", { name: /Usage limit reached/ })).toBeTruthy();
		expect(screen.getByRole("button", accounts)).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: /awaiting report/i }));
		await screen.findByRole("heading", { name: t("automations.awaitingReport") });
		expect(screen.queryByRole("button", accounts)).toBeNull();
	});

	it("opens Accounts for the paused schedule and never saves the pause as an edit", async () => {
		const { client, invokeCommand } = fixture();
		const onSaved = vi.fn();
		const open = vi.fn();
		const stop = onOpenSettings(open);
		const autoPause = { reason: "sign_in", atMs: Date.now() - 300_000 };
		try {
			render(
				<AutomationEditor
					client={client}
					authority={authority}
					schedule={{ ...existing, enabled: false, autoPause }}
					note={{ kind: "automatic", ...autoPause }}
					onSaved={onSaved}
					onClose={vi.fn()}
				/>,
			);
			expect(screen.getByText(/Dure paused/).textContent).toContain("5m ago");
			fireEvent.click(screen.getByRole("button", { name: t("agents.chat.recovery.manageAccounts") }));
			expect(open).toHaveBeenCalledWith("accounts", { server: "local", provider: "claude" });
			fireEvent.change(screen.getByLabelText(t("automations.name")), { target: { value: "Morning review" } });
			fireEvent.click(screen.getByRole("button", { name: "Save" }));
			await waitFor(() => expect(onSaved).toHaveBeenCalledOnce());
			const body = invokeCommand.mock.calls.find(([, args]) => args.operation === "schedule.put")?.[1].body;
			expect(body).toMatchObject({ name: "Morning review", enabled: false });
			expect(screen.getByText(/Dure paused/).textContent).toContain("5m ago");
			expect(body).not.toHaveProperty("autoPause");
		} finally {
			stop();
		}
	});

	it("still names the folder decline after an edit of the paused schedule", async () => {
		const { client } = fixture();
		const onSaved = vi.fn();
		render(
			<AutomationEditor
				client={client}
				authority={authority}
				schedule={{ ...existing, enabled: false, autoPause: { reason: "folder_trust", atMs: 1 } }}
				note={{ kind: "not_trusted" }}
				onSaved={onSaved}
				onClose={vi.fn()}
			/>,
		);
		fireEvent.change(screen.getByLabelText(t("automations.name")), { target: { value: "Morning review" } });
		fireEvent.click(screen.getByRole("button", { name: "Save" }));
		await waitFor(() => expect(onSaved).toHaveBeenCalledOnce());
		expect(screen.getByText(t("automations.pausedNotTrusted"))).toBeTruthy();
		expect(screen.queryByText(/Dure paused/)).toBeNull();
	});

	it("clears the automatic pause on resume and keeps a later manual pause plain", async () => {
		const { client } = fixture();
		const autoPause = { reason: "usage_limit", atMs: 1 };
		render(
			<AutomationEditor
				client={client}
				authority={authority}
				schedule={{ ...existing, enabled: false, autoPause }}
				note={{ kind: "automatic", ...autoPause }}
				onSaved={vi.fn()}
				onClose={vi.fn()}
			/>,
		);
		fireEvent.click(screen.getByText(t("automations.runs")));
		expect(screen.getByText(/Dure paused/)).toBeTruthy();
		await screen.findByText(t("automations.noRuns"));
		const accounts = { name: t("agents.chat.recovery.manageAccounts") };
		expect(screen.getByRole("button", accounts)).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: t("automations.resume") }));
		await screen.findByText(t("automations.active"));
		expect(screen.queryByRole("button", accounts)).toBeNull();
		expect(screen.queryByText(/Dure paused/)).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: t("automations.pause") }));
		await screen.findByText(t("automations.paused"));
		expect(screen.queryByText(/Dure paused/)).toBeNull();
	});

	it("resumes a schedule the person paused", async () => {
		const { client, invokeCommand } = fixture();
		const onSaved = vi.fn();
		render(
			<AutomationEditor
				client={client}
				authority={authority}
				schedule={{ ...existing, enabled: false }}
				onSaved={onSaved}
				onClose={vi.fn()}
			/>,
		);
		expect(
			screen.queryByRole("button", { name: t("automations.pause") }),
		).toBeNull();
		fireEvent.click(
			screen.getByRole("button", { name: t("automations.resume") }),
		);
		await waitFor(() => expect(onSaved).toHaveBeenCalledOnce());
		expect(
			invokeCommand.mock.calls.find(
				([, args]) => args.operation === "schedule.put",
			)?.[1].body,
		).toMatchObject({ enabled: true, runTemplate: existing.runTemplate });
		// Now it is on, so it offers the pause again.
		expect(
			await screen.findByRole("button", { name: t("automations.pause") }),
		).toBeTruthy();
	});

	it("saves an explicit no-worktree choice and preserves it on later edits", async () => {
		const { client, invokeCommand } = fixture();
		const onSaved = vi.fn();
		render(
			<AutomationEditor
				client={client}
				authority={authority}
				schedule={existing}
				onSaved={onSaved}
				onClose={vi.fn()}
			/>,
		);
		fireEvent.click(screen.getByRole("button", { name: /Agent/ }));
		chooseSelectValue(
			screen.getByLabelText(t("automations.workspace")),
			"project_root",
		);
		expect(screen.getByText(t("automations.noWorktreeHelp"))).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: "Save" }));
		await waitFor(() => expect(onSaved).toHaveBeenCalledOnce());
		const put = invokeCommand.mock.calls.find(
			([, args]) => args.operation === "schedule.put",
		)?.[1];
		expect(put?.body).toMatchObject({
			runTemplate: { worktree: { kind: "project_root" } },
		});
		expect(put?.body).toHaveProperty("runTemplate.worktree", {
			kind: "project_root",
		});
	});

	it.each([true, false, null])("shows an inherited Cline bypass without turning it into an override (approval capability %s)", async (commandApproval) => {
		const { client } = fixture();
		const schedule: AutomationSchedule = {
			...providerDefault,
			runTemplate: { ...providerDefault.runTemplate, providerId: "cline", permissionMode: undefined },
		};
		const { skipPermissions, providerLaunchDefaultsProfileId, providerLaunchDefaultsBackend } = useStore.getState();
		try {
			useStore.setState({ skipPermissions: { ...skipPermissions, cline: true }, providerLaunchDefaultsProfileId: commandApproval === null ? null : authority.profileId,
				providerLaunchDefaultsBackend: commandApproval === null ? null : { ...authority.backend, commandApproval } });
			render(<AutomationEditor client={client} authority={authority} schedule={schedule} onSaved={vi.fn()} onClose={vi.fn()} />);
			fireEvent.click(screen.getByRole("button", { name: /Agent/ }));
			const mode = await screen.findByLabelText(t("automations.permissions"));
			expect(mode.textContent).toContain(t("automations.defaultPermissions"));
			expect(mode.textContent).toContain(t("agents.chat.permissionSkip"));
			chooseSelectValue(mode, "default");
			expect(mode.textContent).toContain(commandApproval ? t("automations.requireApprovals") : t("agents.chat.permissionDefault"));
			const hints = (["agents.permission.asks", "agents.permission.withoutAsking"] as const)
				.map((key) => Boolean(screen.queryByText(t(key, { agent: "Cline" }))));
			expect(hints).toEqual([commandApproval === true, commandApproval === false]);
		} finally {
			useStore.setState({ skipPermissions, providerLaunchDefaultsProfileId, providerLaunchDefaultsBackend });
		}
	});

	it("shows a saved Goose bypass until the user replaces it", async () => {
		const { client } = fixture();
		const schedule: AutomationSchedule = {
			...providerDefault,
			runTemplate: { ...providerDefault.runTemplate, providerId: "goose", permissionMode: "skip_permissions" },
		};
		render(<AutomationEditor client={client} authority={authority} schedule={schedule} onSaved={vi.fn()} onClose={vi.fn()} />);
		fireEvent.click(screen.getByRole("button", { name: /Agent/ }));
		const mode = await screen.findByLabelText(t("automations.permissions"));
		expect(mode.textContent).toContain(t("automations.skipPermissions"));
		chooseSelectValue(mode, "default");
		expect(mode.textContent).toContain("Provider rules");
		openSelect(mode);
		expect(screen.queryByRole("option", { name: t("automations.skipPermissions") })).toBeNull();
	});

	it.each(["goose", "kiro"])("offers only provider rules and inheritance for a saved %s schedule", async (providerId) => {
		const { client } = fixture();
		const schedule = { ...providerDefault, runTemplate: { ...providerDefault.runTemplate, providerId } };
		render(<AutomationEditor client={client} authority={authority} schedule={schedule} onSaved={vi.fn()} onClose={vi.fn()} />);
		fireEvent.click(screen.getByRole("button", { name: /Agent/ }));
		openSelect(await screen.findByLabelText(t("automations.permissions")));
		expect(screen.getByRole("option", { name: "Provider rules" })).toBeTruthy();
		expect(screen.queryByRole("option", { name: "Skip permission prompts" })).toBeNull();
	});

	it("runs only the saved configuration and shows the retained report", async () => {
		const { client, invokeCommand } = fixture();
		const onSaved = vi.fn();
		render(
			<AutomationEditor
				client={client}
				authority={authority}
				schedule={providerDefault}
				onSaved={onSaved}
				onClose={vi.fn()}
			/>,
		);
		const runButton = () =>
			screen.getByRole("button", { name: "Run" }) as HTMLButtonElement;
		expect(buttonDisabled(runButton())).toBe(false);
		fireEvent.change(screen.getByLabelText("Name"), {
			target: { value: "Morning review" },
		});
		fireEvent.click(screen.getByRole("button", { name: /Agent/ }));
		await waitFor(() =>
			expect(screen.getByLabelText("Model")).toHaveProperty("value", "opus"),
		);
		chooseSelectValue(
			screen.getByLabelText(t("automations.provider")),
			"codex",
		);
		fireEvent.change(screen.getByLabelText("Model"), {
			target: { value: "gpt-6-astra" },
		});
		fireEvent.change(screen.getByLabelText("Reasoning effort"), {
			target: { value: "xhigh" },
		});
		// 저장하지 않은 변경은 실행할 수 없다 — 실행은 저장된 설정만 쓴다.
		expect(runButton().getAttribute("aria-disabled")).toBe("true");
		fireEvent.click(screen.getByRole("button", { name: "Save" }));
		await waitFor(() => expect(onSaved).toHaveBeenCalledOnce());
		const put = invokeCommand.mock.calls.find(
			([, args]) => args.operation === "schedule.put",
		)?.[1];
		expect(put?.body).toMatchObject({
			scheduleId: existing.scheduleId,
			name: "Morning review",
			expectedRevision: 4,
			runTemplate: {
				providerId: "codex",
				model: "gpt-6-astra",
				effort: "xhigh",
			},
		});
		expect(buttonDisabled(runButton())).toBe(false);
		fireEvent.click(runButton());
		await screen.findByText("Reviewed the latest changes.");
		expect(
			screen.getByRole("heading", { name: "Report received" }),
		).toBeTruthy();
		const run = invokeCommand.mock.calls.find(
			([, args]) => args.operation === "schedule.run_once",
		)?.[1];
		expect(run?.body).toMatchObject({ expectedRevision: 5 });
		expect(run?.route).toEqual({ kind: "exact", authority });
	});

	it("retries an uncertain edit with the original payload and keeps credential and worktree identity", async () => {
		const { client, invokeCommand } = fixture({ loseFirstPut: true });
		const onSaved = vi.fn();
		render(
			<AutomationEditor
				client={client}
				authority={authority}
				schedule={existing}
				onSaved={onSaved}
				onClose={vi.fn()}
			/>,
		);
		fireEvent.change(screen.getByLabelText("Name"), {
			target: { value: "Weekly review" },
		});
		fireEvent.click(screen.getByRole("button", { name: "Save" }));
		await screen.findByText("Response lost");
		expect((screen.getByLabelText("Name") as HTMLInputElement).disabled).toBe(
			true,
		);
		fireEvent.click(screen.getByRole("button", { name: "Try again" }));
		await waitFor(() => expect(onSaved).toHaveBeenCalledOnce());
		const puts = invokeCommand.mock.calls.filter(
			([, args]) => args.operation === "schedule.put",
		);
		expect(puts).toHaveLength(2);
		expect(puts[1]).toEqual(puts[0]);
		expect(puts[0][1].body).toMatchObject({
			expectedRevision: 4,
			name: "Weekly review",
			runTemplate: existing.runTemplate,
		});
		expect((screen.getByLabelText("Name") as HTMLInputElement).value).toBe(
			"Weekly review",
		);
	});

	it("keeps a shutdown schedule editable and pausable without offering a run", async () => {
		const { client } = fixture();
		const schedule = {
			...providerDefault,
			runTemplate: { ...providerDefault.runTemplate, providerId: "codebuff" },
		};
		render(<AutomationEditor client={client} authority={authority} schedule={schedule} onSaved={vi.fn()} onClose={vi.fn()} />);
		fireEvent.click(screen.getByRole("button", { name: /Agent/ }));
		await screen.findByLabelText("Model");
		expect(screen.queryByRole("button", { name: "Run" })).toBeNull();
		expect(buttonDisabled(screen.getByRole("button", { name: "Pause schedule" }))).toBe(false);
		const provider = screen.getByLabelText(t("automations.provider"));
		expect(provider.textContent).toContain("Codebuff shut down on December 1, 2026. Choose another agent.");
		chooseSelectValue(provider, "codex");
		expect(provider.textContent).toContain("Codex");
	});

	it("uses provider defaults after switching the provider of a saved schedule", async () => {
		const { client, invokeCommand } = fixture();
		const onSaved = vi.fn();
		render(
			<AutomationEditor
				client={client}
				authority={authority}
				schedule={providerDefault}
				onSaved={onSaved}
				onClose={vi.fn()}
			/>,
		);
		fireEvent.click(screen.getByRole("button", { name: /Agent/ }));
		await waitFor(() =>
			expect(screen.getByLabelText("Model")).toHaveProperty("value", "opus"),
		);
		chooseSelectValue(
			screen.getByLabelText(t("automations.provider")),
			"codex",
		);
		expect(screen.getByLabelText("Model")).toHaveProperty("value", "");
		expect(screen.getByLabelText("Reasoning effort")).toHaveProperty(
			"value",
			"",
		);
		fireEvent.click(screen.getByRole("button", { name: "Save" }));
		await waitFor(() => expect(onSaved).toHaveBeenCalledOnce());
		const put = invokeCommand.mock.calls.find(
			([, args]) => args.operation === "schedule.put",
		)?.[1];
		expect(put?.body).toMatchObject({
			runTemplate: { providerId: "codex", model: undefined, effort: undefined },
		});
	});

	it("offers editing, manual runs, results and pause together", async () => {
		const { client, invokeCommand } = fixture();
		const onSaved = vi.fn();
		render(
			<AutomationEditor
				client={client}
				authority={authority}
				schedule={existing}
				onSaved={onSaved}
				onClose={vi.fn()}
			/>,
		);
		fireEvent.click(screen.getByText(t("automations.runs")));
		await screen.findByText("No runs yet");
		expect(screen.queryByRole("button", { name: "Run" })).toBeTruthy();
		expect(screen.queryByRole("button", { name: "Save" })).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: "Pause schedule" }));
		await waitFor(() => expect(onSaved).toHaveBeenCalledOnce());
		expect(
			invokeCommand.mock.calls.find(
				([, args]) => args.operation === "schedule.put",
			)?.[1].body,
		).toMatchObject({
			enabled: false,
			expectedRevision: 4,
			runTemplate: existing.runTemplate,
		});
	});

	it("keeps an unsaved draft until the user confirms closing", () => {
		const { client } = fixture();
		const onClose = vi.fn();
		render(
			<AutomationEditor
				client={client}
				authority={authority}
				schedule={existing}
				onSaved={vi.fn()}
				onClose={onClose}
			/>,
		);
		fireEvent.change(screen.getByLabelText("Name"), {
			target: { value: "New review" },
		});
		fireEvent.click(screen.getByRole("button", { name: "Close" }));
		expect(onClose).not.toHaveBeenCalled();
		fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
		expect((screen.getByLabelText("Name") as HTMLInputElement).value).toBe(
			"New review",
		);
	});

	it("opens the new test result after an older run was explicitly selected", async () => {
		const { client, invokeCommand } = fixture();
		render(
			<AutomationEditor
				client={client}
				authority={authority}
				schedule={existing}
				onSaved={vi.fn()}
				onClose={vi.fn()}
			/>,
		);
		fireEvent.click(screen.getByRole("button", { name: "Run" }));
		await screen.findByText("Reviewed the latest changes.");
		fireEvent.click(
			screen.getByRole("button", { name: /Manual · Report received/ }),
		);
		fireEvent.click(screen.getByRole("button", { name: "Run" }));
		await waitFor(() => {
			const starts = invokeCommand.mock.calls.filter(
				([, args]) => args.operation === "schedule.run_once",
			);
			expect(starts).toHaveLength(2);
			const inspections = invokeCommand.mock.calls.filter(
				([, args]) => args.operation === "schedule.inspect",
			);
			const latestBody = inspections[inspections.length - 1][1].body as Record<
				string,
				unknown
			>;
			const latestStart = starts[1][1].body as Record<string, unknown>;
			expect(latestBody.idempotencyKey).toBe(latestStart.idempotencyKey);
		});
	});
});
