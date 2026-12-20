// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
	within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AgentUpdateDialog } from "@/components/agents/AgentUpdateDialog";
import {
	AgentUpdateAutomatic,
	AgentUpdateNotice,
} from "@/components/agents/AgentUpdateNotice";
import {
	AgentUpdateAutomaticRow,
	AgentUpdateSettingRow,
} from "@/components/agents/AgentUpdateSettingRow";
import { SCHEDULED_WORK_HOLDS_CAPABILITY } from "@/lib/agents/agentUpdateAutomatic";
import { agentUpdateBackend } from "@/lib/agents/agentUpdateBackend";
import {
	addAgentUpdate,
	resetAgentUpdateRunForTest,
} from "@/lib/agents/agentUpdateRun";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import type { DureBackendProfileSummary } from "@/lib/ipc/dureBackendProfiles";
import { sentences, t } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { useStore } from "@/store";
import {
	hmuxSessionSummaryFixture,
	managedAgentFixture,
	managedBindingFixture,
} from "@/test/agentFixtures";

vi.mock("@/lib/agents/agentUpdateBackend", () => ({
	agentUpdateBackend: {
		update: vi.fn(),
		check: vi.fn(),
		startAgain: vi.fn(),
		host: () => ({
			revision: "1",
			resting: { kind: "ready", scheduled: false },
		}),
		focused: () => new Set<string>(),
		watchHosts: () => () => {},
		tick: () => () => {},
		now: () => 0,
	},
}));

/** The backend on this computer as the backend watch read it, lacking
 * `missing`. */
function localBackendProfile(
	missing: readonly string[],
): DureBackendProfileSummary[] {
	return [
		{
			id: "local",
			default: true,
			kind: "local",
			missingCapabilities: missing,
			protocolSupported: true,
		} as unknown as DureBackendProfileSummary,
	];
}

const initial = useStore.getState();

/** An agent whose restart took: its new Host runs the installed release. */
function restarted(index: number) {
	const key = hmuxSessionMetadataKey("workspace-1", `session-${index}`);
	const sessions = useStore.getState().hmuxSessionMetadata;
	useStore.setState({
		hmuxSessionMetadata: {
			...sessions,
			[key]: { ...sessions[key]!, health: "current_healthy" },
		},
	});
}

function seed(names: readonly string[]) {
	useBackendCompatibilityStore.setState({
		localBackend: {
			profileId: "local",
			remote: null,
			kind: "current",
			version: "0.2.150",
		},
	});
	const agents = names.map((name, index) =>
		managedAgentFixture({
			id: `agent-${index}`,
			name,
			sessionId: `session-${index}`,
			runtimeBinding: managedBindingFixture({
				sessionId: `session-${index}`,
				workspaceId: "workspace-1",
			}),
		}),
	);
	useStore.setState({
		agents,
		projects: [
			{
				id: "project-1",
				name: "repo",
				path: "/repo",
				kind: "local",
				isRepo: true,
			},
		],
		hmuxSessionMetadata: Object.fromEntries(
			agents.map((agent) => [
				hmuxSessionMetadataKey("workspace-1", agent.sessionId),
				hmuxSessionSummaryFixture({
					sessionId: agent.sessionId,
					workspaceId: "workspace-1",
					health: "compatible_old_healthy",
					hostBuildVersion: "0.2.142+f384a6bb3981",
				}),
			]),
		),
	});
}

function renderCorner() {
	return render(
		<>
			<AgentUpdateNotice />
			<AgentUpdateDialog />
		</>,
	);
}

beforeEach(() => {
	useStore.setState(initial, true);
	useBackendCompatibilityStore.setState({
		localBackend: null,
		profiles: localBackendProfile([]),
	});
	resetAgentUpdateRunForTest();
});
afterEach(() => {
	cleanup();
	vi.mocked(agentUpdateBackend.update).mockReset();
	vi.mocked(agentUpdateBackend.startAgain).mockReset();
});

describe("Update agents", () => {
	it("says which agents run an older Dure, and Not now keeps it away for this version", async () => {
		seed(["Builder", "Reviewer"]);
		renderCorner();

		expect(
			await screen.findByRole("heading", {
				name: t("agents.update.cardTitleMany", { count: 2 }),
			}),
		).toBeTruthy();
		expect(
			screen.getByText(t("agents.update.cardBodyMany", { version: "0.2.150" })),
		).toBeTruthy();

		fireEvent.click(
			screen.getByRole("button", { name: t("agents.update.notNow") }),
		);
		expect(screen.queryByRole("heading")).toBeNull();
		expect(useStore.getState().uiPrefs.agentUpdateNotNow).toBe("0.2.150");
	});

	it("opens the list first, and restarts nothing until the person says so", async () => {
		seed(["Builder", "Reviewer"]);
		vi.mocked(agentUpdateBackend.update).mockResolvedValue({ kind: "updated" });
		renderCorner();

		fireEvent.click(
			await screen.findByRole("button", { name: t("agents.update.open") }),
		);
		expect(
			screen.getByRole("dialog", { name: t("agents.update.title") }),
		).toBeTruthy();
		expect(screen.getByText("Builder")).toBeTruthy();
		expect(screen.getAllByText("0.2.142 → 0.2.150")).toHaveLength(2);
		expect(screen.getAllByText(t("agents.update.state.ready"))).toHaveLength(2);
		expect(agentUpdateBackend.update).not.toHaveBeenCalled();

		fireEvent.click(
			screen.getByRole("button", {
				name: t("agents.update.startMany", { count: 2 }),
			}),
		);
		await waitFor(() =>
			expect(
				screen.getAllByText(t("agents.update.state.updated")),
			).toHaveLength(2),
		);
		expect(agentUpdateBackend.update).toHaveBeenCalledTimes(2);
	});

	it("offers Update agents for the others while an agent its pane handed over waits", async () => {
		seed(["Builder", "Reviewer"]);
		vi.mocked(agentUpdateBackend.update)
			.mockResolvedValueOnce({ kind: "waiting", reason: "agent_working", message: "" })
			.mockResolvedValue({ kind: "updated" });
		// Builder's pane hands it to the run, and the backend refuses for now.
		act(() => {
			addAgentUpdate(
				{
					agentId: "agent-0",
					sessionId: "session-0",
					name: "Builder",
					fromVersion: "0.2.142",
					toVersion: "0.2.150",
				},
				agentUpdateBackend,
			);
		});
		renderCorner();
		await waitFor(() => expect(agentUpdateBackend.update).toHaveBeenCalledOnce());

		// The card counts only the agent the run doesn't have.
		expect(
			await screen.findByRole("heading", {
				name: t("agents.update.cardTitleOne"),
			}),
		).toBeTruthy();
		fireEvent.click(
			await screen.findByRole("button", { name: t("agents.update.open") }),
		);
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.update.startOne") }),
		);
		await waitFor(() =>
			expect(agentUpdateBackend.update).toHaveBeenLastCalledWith(
				expect.objectContaining({ agentId: "agent-1" }),
			),
		);
		await waitFor(() =>
			expect(screen.getAllByText(t("agents.update.state.updated"))).toHaveLength(1),
		);
		// Builder keeps its wait; it was not asked again.
		expect(agentUpdateBackend.update).toHaveBeenCalledTimes(2);
	});

	it("offers nothing until this computer's backend runs the installed release", () => {
		seed(["Builder"]);
		useBackendCompatibilityStore.setState({
			localBackend: {
				profileId: "local",
				remote: null,
				// Still waiting for the one it replaces to let go: a restart
				// now would start on that one.
				kind: "waiting",
				sinceMs: 0,
				previousRelease: "0.2.142",
				version: "0.2.150",
			},
		});
		renderCorner();

		expect(
			screen.queryByRole("button", { name: t("agents.update.open") }),
		).toBeNull();
	});

	it("says when every agent runs the installed release", async () => {
		seed(["Builder", "Reviewer"]);
		vi.mocked(agentUpdateBackend.update).mockImplementation(
			async ({ agentId }) => {
				restarted(Number(agentId.slice("agent-".length)));
				return { kind: "updated" };
			},
		);
		renderCorner();
		fireEvent.click(
			await screen.findByRole("button", { name: t("agents.update.open") }),
		);
		fireEvent.click(
			screen.getByRole("button", {
				name: t("agents.update.startMany", { count: 2 }),
			}),
		);

		expect(
			await screen.findByText(
				t("agents.update.doneLine", { version: "0.2.150" }),
			),
		).toBeTruthy();
	});

	it("stops at an agent that stopped and didn't start: the one danger row, with its cause and Start again", async () => {
		seed(["Builder", "Reviewer"]);
		vi.mocked(agentUpdateBackend.update)
			.mockResolvedValueOnce({ kind: "start_failed", cause: "sign_in" })
			.mockResolvedValue({ kind: "updated" });
		vi.mocked(agentUpdateBackend.startAgain).mockResolvedValue({
			kind: "updated",
		});
		renderCorner();
		fireEvent.click(
			await screen.findByRole("button", { name: t("agents.update.open") }),
		);
		fireEvent.click(
			screen.getByRole("button", {
				name: t("agents.update.startMany", { count: 2 }),
			}),
		);

		const failed = await screen.findByText(
			`${t("agents.update.state.startFailed", { version: "0.2.150" })} ${t(
				"agents.chat.runtimeRepair.signInCause",
			)}`,
		);
		expect(failed.className).toContain("text-destructive");
		expect(
			screen.getByText(t("agents.update.stoppedLine", { name: "Builder" })),
		).toBeTruthy();
		// The run stopped there: the other agent was not taken.
		expect(agentUpdateBackend.update).toHaveBeenCalledTimes(1);
		expect(screen.getByText(t("agents.update.state.ready"))).toBeTruthy();
		expect(
			screen.getByRole("button", { name: t("agents.update.goOn") }),
		).toBeTruthy();

		await act(async () => {
			fireEvent.click(
				screen.getByRole("button", { name: t("agents.update.startAgain") }),
			);
		});
		await waitFor(() =>
			expect(
				screen.getAllByText(t("agents.update.state.updated")),
			).toHaveLength(2),
		);
		expect(agentUpdateBackend.startAgain).toHaveBeenCalledWith("agent-0");
		expect(agentUpdateBackend.update).toHaveBeenCalledTimes(2);
		expect(
			screen.queryByRole("button", { name: t("agents.update.goOn") }),
		).toBeNull();
	});

	it("offers no Start again for an agent Dure can't restart", async () => {
		seed(["Builder", "Reviewer"]);
		vi.mocked(agentUpdateBackend.update).mockResolvedValueOnce({
			kind: "start_failed",
			cause: "cannot_restart",
		});
		renderCorner();
		fireEvent.click(
			await screen.findByRole("button", { name: t("agents.update.open") }),
		);
		fireEvent.click(
			screen.getByRole("button", {
				name: t("agents.update.startMany", { count: 2 }),
			}),
		);

		expect(
			await screen.findByText(t("agents.update.cannotRestart")),
		).toBeTruthy();
		expect(
			screen.queryByRole("button", { name: t("agents.update.startAgain") }),
		).toBeNull();
		expect(
			screen.getByRole("button", { name: t("agents.update.goOn") }),
		).toBeTruthy();
	});

	it("goes on without the agent it stopped at, which stays listed with Start again", async () => {
		seed(["Builder", "Reviewer"]);
		vi.mocked(agentUpdateBackend.update)
			.mockResolvedValueOnce({ kind: "start_failed", cause: null })
			.mockResolvedValue({ kind: "updated" });
		renderCorner();
		fireEvent.click(
			await screen.findByRole("button", { name: t("agents.update.open") }),
		);
		fireEvent.click(
			screen.getByRole("button", {
				name: t("agents.update.startMany", { count: 2 }),
			}),
		);

		await act(async () => {
			fireEvent.click(
				await screen.findByRole("button", { name: t("agents.update.goOn") }),
			);
		});
		await waitFor(() =>
			expect(screen.getByText(t("agents.update.state.updated"))).toBeTruthy(),
		);
		expect(agentUpdateBackend.update).toHaveBeenCalledTimes(2);
		expect(
			screen.getByText(
				t("agents.update.state.startFailed", { version: "0.2.150" }),
			),
		).toBeTruthy();
		expect(
			screen.getByRole("button", { name: t("agents.update.startAgain") }),
		).toBeTruthy();
		expect(
			screen.queryByRole("button", { name: t("agents.update.goOn") }),
		).toBeNull();
	});
});

describe("Update agents after each update", () => {
	function renderAutomatic() {
		return render(
			<>
				<AgentUpdateAutomatic />
				<AgentUpdateNotice />
				<AgentUpdateDialog />
				<AgentUpdateSettingRow />
			</>,
		);
	}
	const autoTitle = () =>
		screen.queryByRole("heading", {
			name: t("agents.update.autoCardTitle", { version: "0.2.150" }),
		});

	it("updates the agents by itself, says how far it is, and closes the card once all run the release", async () => {
		seed(["Builder", "Reviewer"]);
		useStore.getState().setUiPrefs({ agentUpdateAutomatic: true });
		let finish: () => void = () => {};
		vi.mocked(agentUpdateBackend.update).mockImplementationOnce(
			() =>
				new Promise((resolve) => {
					finish = () => {
						restarted(0);
						resolve({ kind: "updated" });
					};
				}),
		);
		vi.mocked(agentUpdateBackend.update).mockImplementationOnce(async () => {
			restarted(1);
			return { kind: "updated" };
		});
		renderAutomatic();

		await waitFor(() => expect(autoTitle()).toBeTruthy());
		expect(
			screen.queryByRole("heading", {
				name: t("agents.update.cardTitleMany", { count: 2 }),
			}),
		).toBeNull();
		fireEvent.click(
			within(
				screen.getByRole("region", {
					name: t("agents.update.autoCardTitle", { version: "0.2.150" }),
				}),
			).getByRole("button", { name: t("agents.update.show") }),
		);
		expect(
			await screen.findByRole("dialog", { name: t("agents.update.title") }),
		).toBeTruthy();
		// Show answered the card; the list says the rest.
		expect(autoTitle()).toBeNull();

		await act(async () => finish());
		await waitFor(() =>
			expect(
				screen.getByText(
					t("agents.update.settings.done", { version: "0.2.150" }),
				),
			).toBeTruthy(),
		);
		expect(
			vi.mocked(agentUpdateBackend.update).mock.calls.map(
				([asked]) => asked.scheduledWorkHolds,
			),
		).toEqual([true, true]);
	});

	it("shows no card once it has updated every agent", async () => {
		seed(["Builder"]);
		useStore.getState().setUiPrefs({ agentUpdateAutomatic: true });
		vi.mocked(agentUpdateBackend.update).mockImplementation(async () => {
			restarted(0);
			return { kind: "updated" };
		});
		renderAutomatic();

		await waitFor(() =>
			expect(
				screen.getByText(
					t("agents.update.settings.done", { version: "0.2.150" }),
				),
			).toBeTruthy(),
		);
		expect(autoTitle()).toBeNull();
		expect(screen.queryByRole("button", { name: t("common.close") })).toBeNull();
	});

	it("leaves an agent with scheduled tasks to the person, and Update now restarts it", async () => {
		seed(["Builder"]);
		useStore.getState().setUiPrefs({ agentUpdateAutomatic: true });
		vi.mocked(agentUpdateBackend.update)
			.mockResolvedValueOnce({
				kind: "waiting",
				reason: "scheduled_tasks",
				message: "",
			})
			.mockResolvedValueOnce({ kind: "updated" });
		renderAutomatic();

		// Only an agent left to the person: the card counts it.
		expect(
			await screen.findByRole("heading", {
				name: t("agents.update.cardTitleOne"),
			}),
		).toBeTruthy();
		expect(autoTitle()).toBeNull();
		expect(
			screen.getAllByText(
				sentences([
					t("agents.update.settings.progress", { updated: 0, total: 1 }),
					t("agents.update.settings.forYouOne"),
				]),
			).length,
		).toBeGreaterThan(0);
		fireEvent.click(
			within(
				screen.getByRole("region", { name: t("agents.update.cardTitleOne") }),
			).getByRole("button", { name: t("agents.update.show") }),
		);

		expect(
			await screen.findByText(t("agents.update.state.scheduledTasks")),
		).toBeTruthy();
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.update.updateNow") }),
		);
		await waitFor(() =>
			expect(screen.getByText(t("agents.update.state.updated"))).toBeTruthy(),
		);
		expect(
			vi.mocked(agentUpdateBackend.update).mock.calls.map(
				([asked]) => asked.scheduledWorkHolds,
			),
		).toEqual([true, false]);
	});

	it("starts only once this computer's backend is known to wait for scheduled tasks", async () => {
		seed(["Builder"]);
		useStore.getState().setUiPrefs({ agentUpdateAutomatic: true });
		vi.mocked(agentUpdateBackend.update).mockResolvedValue({ kind: "updated" });
		useBackendCompatibilityStore.setState({ profiles: [] });
		render(<AgentUpdateAutomatic />);
		await act(async () => {});
		useBackendCompatibilityStore.setState({
			profiles: localBackendProfile([SCHEDULED_WORK_HOLDS_CAPABILITY]),
		});
		await act(async () => {});
		expect(agentUpdateBackend.update).not.toHaveBeenCalled();

		useBackendCompatibilityStore.setState({ profiles: localBackendProfile([]) });
		await waitFor(() =>
			expect(agentUpdateBackend.update).toHaveBeenCalledWith(
				expect.objectContaining({ scheduledWorkHolds: true }),
			),
		);
	});

	it("turns on only where this computer's backend can wait for scheduled tasks", async () => {
		const switchDisabled = (element: HTMLElement) =>
			element.hasAttribute("disabled") ||
			element.getAttribute("aria-disabled") === "true";
		useBackendCompatibilityStore.setState({
			profiles: localBackendProfile([SCHEDULED_WORK_HOLDS_CAPABILITY]),
		});
		useStore.getState().setUiPrefs({ agentUpdateAutomatic: true });
		render(<AgentUpdateAutomaticRow />);

		expect(
			await screen.findByText(t("agents.update.auto.needsBackend")),
		).toBeTruthy();
		const unsupported = screen.getByRole("switch", {
			name: t("agents.update.auto.title"),
		});
		expect(unsupported.getAttribute("aria-checked")).toBe("false");
		expect(switchDisabled(unsupported)).toBe(true);
		cleanup();

		// Not read yet: off, with no reason to give.
		useBackendCompatibilityStore.setState({ profiles: [] });
		render(<AgentUpdateAutomaticRow />);
		expect(
			switchDisabled(
				screen.getByRole("switch", { name: t("agents.update.auto.title") }),
			),
		).toBe(true);
		expect(screen.queryByText(t("agents.update.auto.needsBackend"))).toBeNull();
		cleanup();

		useBackendCompatibilityStore.setState({ profiles: localBackendProfile([]) });
		useStore.getState().setUiPrefs({ agentUpdateAutomatic: false });
		render(<AgentUpdateAutomaticRow />);
		expect(await screen.findByText(t("agents.update.auto.desc"))).toBeTruthy();
		const supported = screen.getByRole("switch", {
			name: t("agents.update.auto.title"),
		});
		expect(switchDisabled(supported)).toBe(false);
		fireEvent.click(supported);
		expect(useStore.getState().uiPrefs.agentUpdateAutomatic).toBe(true);
	});
});
