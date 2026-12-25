// @vitest-environment jsdom

import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AutomationEditor } from "@/components/automations/AutomationEditor";
import type { AutomationSchedule } from "@/lib/automations/scheduleContract";
import { setLang, t } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { createScheduleClient } from "@/lib/ipc/dureSchedule";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import { chooseSelectValue } from "@/test/select";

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
function fixture({ loseFirstPut = false }: { loseFirstPut?: boolean } = {}) {
	let lost = false;
	let occurrence: Record<string, unknown> | undefined;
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
					occurrence = {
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
					result = { occurrence };
					break;
				}
				case "schedule.occurrences":
					result = { occurrences: occurrence ? [occurrence] : [] };
					break;
				case "schedule.inspect":
					result = {
						occurrence,
						resultMarkdown: "Reviewed the latest changes.",
					};
					break;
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
					pro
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
					pro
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
			fireEvent.change(screen.getByLabelText(t("automations.prompt")), {
				target: { value: "Report the open pull requests" },
			});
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
			fireEvent.click(screen.getByRole("button", { name: /Result/ }));
			expect(
				screen.getByText(t("automations.agentPrompt.resultHelp")),
			).toBeTruthy();
		} finally {
			useStore.setState({ agents });
		}
	});

	it("saves an explicit no-worktree choice and preserves it on later edits", async () => {
		const { client, invokeCommand } = fixture();
		const onSaved = vi.fn();
		render(
			<AutomationEditor
				client={client}
				authority={authority}
				schedule={existing}
				pro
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

	it("runs only the saved configuration and shows the retained report", async () => {
		const { client, invokeCommand } = fixture();
		const onSaved = vi.fn();
		render(
			<AutomationEditor
				client={client}
				authority={authority}
				schedule={providerDefault}
				pro
				onSaved={onSaved}
				onClose={vi.fn()}
			/>,
		);
		const runButton = () =>
			screen.getByRole("button", { name: "Run" }) as HTMLButtonElement;
		expect(runButton().disabled).toBe(false);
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
		expect(runButton().disabled).toBe(true);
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
		expect(runButton().disabled).toBe(false);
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
				pro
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

	it("uses provider defaults after switching the provider of a saved schedule", async () => {
		const { client, invokeCommand } = fixture();
		const onSaved = vi.fn();
		render(
			<AutomationEditor
				client={client}
				authority={authority}
				schedule={providerDefault}
				pro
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

	it("keeps results and pause available in Basic without exposing creation or manual runs", async () => {
		const { client, invokeCommand } = fixture();
		const onSaved = vi.fn();
		render(
			<AutomationEditor
				client={client}
				authority={authority}
				schedule={existing}
				pro={false}
				onSaved={onSaved}
				onClose={vi.fn()}
			/>,
		);
		await screen.findByText("No runs yet");
		expect(screen.queryByRole("button", { name: "Run" })).toBeNull();
		expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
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
				pro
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
				pro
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
