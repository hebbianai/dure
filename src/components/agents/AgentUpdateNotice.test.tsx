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
import {
	SCHEDULED_WORK_HOLDS_CAPABILITY,
	STOP_BACKGROUND_WORK_CAPABILITY,
} from "@/lib/agents/agentUpdateAutomatic";
import {
	agentBackgroundProcesses,
	agentUpdateBackend,
} from "@/lib/agents/agentUpdateBackend";
import {
	AGENT_UPDATE_RETRY_MS,
	addAgentUpdate,
	getAgentUpdateRun,
	isAgentUpdateRunning,
	openAgentUpdate,
	resetAgentUpdateRunForTest,
} from "@/lib/agents/agentUpdateRun";
import { useAgentHostBuildStore } from "@/lib/agents/agentHostBuildRead";
import type { DureBackendProfileSummary } from "@/lib/ipc/dureBackendProfiles";
import type { BackgroundProcessesV1 } from "../../../cli/lib/contracts/agent-runtime.mjs";
import { stopBackgroundConfirmText } from "@/lib/agents/agentUpdateText";
import { sentences, t } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { useStore } from "@/store";
import { applyingRestartFixture } from "@/test/managedRehostFixtures";
import {
	managedAgentFixture,
	managedBindingFixture,
} from "@/test/agentFixtures";
import { seedAgentHostBuild } from "@/test/agentHostBuildFixtures";
import { focusByKeyboard } from "@/test/keyboardFocus";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import { testDureBackendProfile } from "@/test/dureBackendRouteFixtures";
import { onOpenSettings } from "@/lib/settings/settingsBus";
import type { Agent } from "@/types";

/** What each agent's Host reads as, ready unless a test says otherwise; and
 * what agents were asked. */
const fake = vi.hoisted(() => ({
	resting: {} as Record<string, object>,
	asks: {} as Record<string, object>,
}));
vi.mock("@/lib/agents/agentUpdateBackend", () => ({
	agentBackgroundProcesses: vi.fn(async () => ({
		backgroundProcesses: [],
		moreBackgroundProcesses: 0,
	})),
	agentUpdateBackend: {
		message: vi.fn(async () => "sent" as const),
		asks: () => ({ ...fake.asks }),
		setAsk: (agentId: string, ask: object | null) => {
			if (ask) fake.asks[agentId] = ask;
			else delete fake.asks[agentId];
		},
		update: vi.fn(),
		check: vi.fn(),
		startAgain: vi.fn(),
		host: (agentId: string) => ({
			session: agentId.replace("agent", "session"),
			revision: "1",
			resting: fake.resting[agentId] ?? { kind: "ready", scheduled: false },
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
	seedAgentHostBuild(useStore.getState().agents[index]!, "0.2.150");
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
	});
	for (const agent of agents) seedAgentHostBuild(agent, "0.2.142");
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
	useAgentHostBuildStore.setState({ backends: {} });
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
	vi.mocked(agentUpdateBackend.message).mockClear();
	fake.resting = {};
	fake.asks = {};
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
		expect(useStore.getState().uiPrefs.agentUpdateNotNow).toEqual({ local: "0.2.150" });
	});

	it("says nothing of the local network where macOS doesn't guard it", async () => {
		setDesktopPlatform("linux");
		seed(["Builder"]);
		renderCorner();

		await screen.findByRole("button", { name: t("agents.update.open") });
		expect(screen.queryByText(t("agents.update.cardLocalNetworkOne"))).toBeNull();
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

	it("keeps a held restart on its Update agents row across Host changes", async () => {
		seed(["Builder"]);
		openAgentUpdate();
		renderCorner();
		const list = within(await screen.findByRole("list", { name: t("agents.update.title") }));
		vi.useFakeTimers();
		try {
			const agent = useStore.getState().agents[0]!;
			act(() => useStore.setState({ agentRuntimeLaunchPresentation: applyingRestartFixture(agent) }));
			expect(list.getByText(t("agents.restart.restarting"))).toBeTruthy();
			const button = { name: t("agents.restart.finish") };
			expect(list.queryByRole("button", button)).toBeNull();
			expect(screen.queryByRole("button", { name: t("agents.update.startOne") })).toBeNull();
			act(() => {
				useStore.setState({ agentActivity: { [agent.id]: "exited" } });
				// The next Host list can lose the old process before Hmux finishes.
				useAgentHostBuildStore.setState({ backends: {} });
				vi.advanceTimersByTime(29_999);
			});
			expect(list.getByText(t("agents.restart.restarting"))).toBeTruthy();
			expect(list.queryByRole("button", button)).toBeNull();
			act(() => { vi.advanceTimersByTime(1); });
			const current = within(screen.getByRole("list", { name: t("agents.update.title") }));
			expect(current.getByText(t("agents.restart.unfinished"))).toBeTruthy();
			expect(current.getByRole("button", button)).toBeTruthy();
			expect(agentUpdateBackend.update).not.toHaveBeenCalled();
			act(() => useStore.setState({ agentRuntimeLaunchPresentation: {} }));
			expect(screen.queryByText(t("agents.restart.unfinished"))).toBeNull();
			expect(screen.queryByRole("button", button)).toBeNull();
		} finally {
			vi.useRealTimers();
		}
	});

	it("shows the current restart even if a previous session finished an update", async () => {
		seed(["Builder"]);
		vi.mocked(agentUpdateBackend.update).mockResolvedValue({ kind: "updated" });
		openAgentUpdate();
		renderCorner();
		const start = { name: t("agents.update.startOne") };
		fireEvent.click(await screen.findByRole("button", start));
		expect(await screen.findByText(t("agents.update.state.updated"))).toBeTruthy();
		const next = {
			...useStore.getState().agents[0]!,
			sessionId: "next",
			runtimeBinding: managedBindingFixture({ sessionId: "next" }),
		};
		act(() => {
			seedAgentHostBuild(next, "0.2.148");
			useStore.setState({
				agents: [next],
				agentRuntimeLaunchPresentation: applyingRestartFixture(next, Date.now() - 30_000),
			});
		});
		expect(screen.queryByRole("button", start)).toBeNull();
		expect(screen.getByText("0.2.148 → 0.2.150")).toBeTruthy();
		expect(screen.getByText(t("agents.restart.unfinished"))).toBeTruthy();
		expect(screen.getByRole("button", { name: t("agents.restart.finish") })).toBeTruthy();
	});

	it("replaces Update now on a waiting row until its named restart ends", async () => {
		seed(["Builder"]);
		vi.mocked(agentUpdateBackend.update).mockResolvedValue({
			kind: "waiting", reason: "scheduled_tasks", message: "",
		});
		openAgentUpdate();
		renderCorner();
		fireEvent.click(await screen.findByRole("button", { name: t("agents.update.startOne") }));
		const update = { name: t("agents.update.updateNow") };
		expect(await screen.findByRole("button", update)).toBeTruthy();
		const agent = useStore.getState().agents[0]!;
		act(() => useStore.setState({
			agentRuntimeLaunchPresentation: applyingRestartFixture(agent, Date.now() - 30_000),
		}));
		expect(screen.getByText(t("agents.restart.unfinished"))).toBeTruthy();
		expect(screen.queryByRole("button", update)).toBeNull();
		expect(screen.getByRole("button", { name: t("agents.restart.finish") })).toBeTruthy();
		act(() => useStore.setState({ agentRuntimeLaunchPresentation: {} }));
		expect(screen.queryByText(t("agents.restart.unfinished"))).toBeNull();
		expect(screen.getByRole("button", update)).toBeTruthy();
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
					profileId: "local",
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

	it("asks every agent only its background work holds to finish, once, beside Update agents", async () => {
		seed(["Builder", "Reviewer", "Lead", "Docs"]);
		const background = {
			kind: "waiting",
			reason: "agent_background_work",
			message: "",
		} as const;
		const working = { activity: "working", backgroundWork: true } as const;
		useStore.setState({
			sessionAgentRuntimeState: {
				"session-0": { ...working },
				"session-1": { ...working },
				// Holds only scheduled tasks: not asked.
				"session-2": { ...working, scheduledOnly: true },
			} as never,
		});
		fake.resting = { "agent-0": background, "agent-1": background };
		vi.mocked(agentUpdateBackend.update).mockResolvedValue(background);
		renderCorner();
		fireEvent.click(
			await screen.findByRole("button", { name: t("agents.update.open") }),
		);
		expect(
			screen.getByRole("button", {
				name: t("agents.update.startMany", { count: 4 }),
			}),
		).toBeTruthy();
		fireEvent.click(
			screen.getByRole("button", {
				name: t("agents.update.askMany", { count: 2 }),
			}),
		);

		await waitFor(() =>
			expect(screen.getAllByText(t("agents.update.state.asked"))).toHaveLength(2),
		);
		expect(
			vi.mocked(agentUpdateBackend.message).mock.calls.map(([id]) => id),
		).toEqual(["agent-0", "agent-1"]);
		// Both were asked, and the run has them: only the others are left.
		expect(
			screen.queryByRole("button", { name: t("agents.update.askOne") }),
		).toBeNull();
		expect(
			screen.getByRole("button", {
				name: t("agents.update.startMany", { count: 2 }),
			}),
		).toBeTruthy();
	});

	it("goes on with an agent asked before the app was closed", async () => {
		seed(["Builder"]);
		fake.asks = { "agent-0": { sessionId: "session-0", version: "0.2.150" } };
		vi.mocked(agentUpdateBackend.update).mockResolvedValue({ kind: "updated" });
		render(<AgentUpdateAutomatic />);
		await waitFor(() =>
			expect(agentUpdateBackend.update).toHaveBeenCalledWith(
				expect.objectContaining({ agentId: "agent-0" }),
			),
		);
		expect(agentUpdateBackend.message).not.toHaveBeenCalled();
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

	it("offers no Start again for an agent whose sign-in file stops every start (#2662)", async () => {
		seed(["Builder", "Reviewer"]);
		vi.mocked(agentUpdateBackend.update).mockResolvedValueOnce({
			kind: "start_failed",
			cause: "sign_in",
			check: "credential_file_untrusted",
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
			await screen.findByText(t("agents.accountCheck.signInFile"), {
				exact: false,
			}),
		).toBeTruthy();
		expect(
			screen.queryByRole("button", { name: t("agents.update.startAgain") }),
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
				screen.getByText(t("agents.update.settings.done")),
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
				screen.getByText(t("agents.update.settings.done")),
			).toBeTruthy(),
		);
		expect(autoTitle()).toBeNull();
		expect(screen.queryByRole("button", { name: t("common.close") })).toBeNull();
	});

	it.each(["terminal_dialog", "start_held", undefined] as const)(
		"counts a resumed terminal waiting for input (%s) until answered, without restarting again",
		async (inputReason) => {
			seed(["Builder"]);
			useStore.getState().setUiPrefs({ agentUpdateAutomatic: true });
			const resumed = { sessionId: "resumed", terminalEpoch: "new" };
			vi.mocked(agentUpdateBackend.update).mockImplementation(async () => {
				const agent = useStore.getState().agents[0]!;
				useStore.setState({
					agents: [{
						...agent,
						sessionId: resumed.sessionId,
						runtimeBinding: managedBindingFixture({ sessionId: resumed.sessionId }),
					}],
				});
				restarted(0);
				return { kind: "updated", resumed };
			});
			renderAutomatic();
			await screen.findByText(t("agents.update.settings.done"));

			const dialog = {
				terminalEpoch: "new",
				lifecycle: "running",
				activity: "waiting",
				attention: "input_required",
				inputReason,
				turnCompletedCount: "0",
				revision: "2",
				observedThroughOutputSeq: "3",
				source: "process_lifecycle",
			} as const;
			act(() => useStore.setState({ sessionAgentRuntimeState: { resumed: dialog } }));
			expect(screen.queryByText(t("agents.update.settings.done"))).toBeNull();
			const progress = sentences([
				t("agents.update.settings.progress", { updated: 0, total: 1 }),
				t("agents.update.settings.forYouOne"),
			]);
			expect(screen.getAllByText(progress)).toHaveLength(2);
			expect(screen.queryByText(t("agents.update.cardTitleOne"))).toBeNull();
			act(() => openAgentUpdate());
			expect(await screen.findByText(t("agents.update.state.attention"))).toBeTruthy();
			expect(screen.queryByText(t("agents.update.waitLine"))).toBeNull();
			act(() => useStore.setState({
				sessionAgentRuntimeState: {
					resumed: { ...dialog, attention: "none", inputReason: undefined, revision: "3" },
				},
			}));
			expect(screen.getByText(t("agents.update.state.updated"))).toBeTruthy();
			for (const later of [
				// A task can ask an unstructured question during its first turn.
				{ source: "provider_event" as const, inputReason: undefined },
				{ turnCompletedCount: "1" },
				{ terminalEpoch: "other" },
				{ inputReason: "held_prompts" as const },
			]) {
				act(() => useStore.setState({
					sessionAgentRuntimeState: { resumed: { ...dialog, ...later } },
				}));
				expect(screen.getByText(t("agents.update.state.updated"))).toBeTruthy();
			}
			expect(agentUpdateBackend.update).toHaveBeenCalledTimes(1);
		},
	);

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

	it("says on a Mac what an agent it left to the person may lack, once only those are left (#4060)", async () => {
		setDesktopPlatform("macos");
		seed(["Builder"]);
		useStore.getState().setUiPrefs({ agentUpdateAutomatic: true });
		let leaveToPerson: () => void = () => {};
		vi.mocked(agentUpdateBackend.update).mockReturnValueOnce(
			new Promise((resolve) => {
				leaveToPerson = () =>
					resolve({ kind: "waiting", reason: "scheduled_tasks", message: "" });
			}),
		);
		renderAutomatic();

		await waitFor(() => expect(autoTitle()).toBeTruthy());
		expect(screen.queryByText(t("agents.update.cardLocalNetworkOne"))).toBeNull();
		await act(async () => leaveToPerson());
		expect(
			await screen.findByText(t("agents.update.cardLocalNetworkOne")),
		).toBeTruthy();
	});

	it("omits the local-network line on a Mac when the agent left to the person runs under launchd_starter (#4060)", async () => {
		setDesktopPlatform("macos");
		seed(["Builder"]);
		seedAgentHostBuild(useStore.getState().agents[0]!, {
			kind: "running",
			release: "0.2.142",
			hostLaunchMode: "launchd_starter",
		});
		useStore.getState().setUiPrefs({ agentUpdateAutomatic: true });
		vi.mocked(agentUpdateBackend.update).mockResolvedValueOnce({
			kind: "waiting",
			reason: "scheduled_tasks",
			message: "",
		});
		renderAutomatic();

		expect(
			await screen.findByRole("heading", {
				name: t("agents.update.cardTitleOne"),
			}),
		).toBeTruthy();
		expect(screen.queryByText(t("agents.update.cardLocalNetworkOne"))).toBeNull();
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

describe("Update agents for agents on servers", () => {
	const SERVER = "build-server-in-the-basement.example.internal";

	/** Builder on this computer, 0.2.142 → 0.2.153, and Indexer on a server
	 * that installed 0.2.150, its Host on 0.2.148 (`serverAgent` names it).
	 * `gpu` adds a server the watch can't reach, with an agent of its own. */
	function seedServers({
		gpu = false,
		serverAgent = "Indexer",
	}: { gpu?: boolean; serverAgent?: string } = {}) {
		useBackendCompatibilityStore.setState({
			localBackend: {
				profileId: "local",
				remote: null,
				kind: "current",
				version: "0.2.153",
			},
			backends: [
				{ profileId: "build", remote: null, kind: "current", version: "0.2.150" },
				...(gpu
					? [{ profileId: "gpu", remote: null, kind: "unreachable" as const }]
					: []),
			],
			profiles: [
				...localBackendProfile([]),
				testDureBackendProfile("build", "ssh"),
				testDureBackendProfile("gpu", "ssh"),
			],
		});
		const onServer = (id: string, name: string, hostId: string, profileId: string) =>
			managedAgentFixture({
				id,
				name,
				projectId: `project-${hostId}`,
				sessionId: `session-${id}`,
				runtimeBinding: {
					...managedBindingFixture({
						sessionId: `session-${id}`,
						workspaceId: "workspace-1",
					}),
					source: "ssh",
					hostId,
					backendProfileId: profileId,
					commandBridgeNonce: "nonce-1",
				} as unknown as Agent["runtimeBinding"],
			});
		const builder = managedAgentFixture({
			id: "agent-0",
			name: "Builder",
			sessionId: "session-agent-0",
			runtimeBinding: managedBindingFixture({
				sessionId: "session-agent-0",
				workspaceId: "workspace-1",
			}),
		});
		const indexer = onServer("agent-s", serverAgent, "host-build", "build");
		const trainer = onServer("agent-g", "Trainer", "host-gpu", "gpu");
		const remote = (hostId: string) => ({
			id: `project-${hostId}`,
			name: "repo",
			path: "/srv/repo",
			kind: "ssh" as const,
			sshHostId: hostId,
			isRepo: true,
		});
		useStore.setState({
			agents: [builder, indexer, ...(gpu ? [trainer] : [])],
			projects: [
				{ id: "project-1", name: "repo", path: "/repo", kind: "local", isRepo: true },
				remote("host-build"),
				remote("host-gpu"),
			],
			sshHosts: [
				{ id: "host-build", name: SERVER, host: "build.example", port: 22, user: "dev", auth: "auto" },
				{ id: "host-gpu", name: "gpu-01", host: "gpu.example", port: 22, user: "dev", auth: "auto" },
			],
		});
		seedAgentHostBuild(builder, "0.2.142");
		seedAgentHostBuild(indexer, "0.2.148", "build");
		return { builder, indexer };
	}

	function renderAll() {
		return render(
			<>
				<AgentUpdateNotice />
				<AgentUpdateDialog />
				<AgentUpdateSettingRow />
			</>,
		);
	}
	/** The innermost element that reads `text`, as a sentence the server's
	 * name is drawn in. */
	const sentence =
		(text: string) =>
		(_: string, element: Element | null): boolean =>
			element?.textContent === text &&
			![...element.children].some((child) => child.textContent === text);
	/** The corner card, which Settings' row of the same name isn't. */
	const card = (count: number) =>
		screen.findByRole("region", {
			name:
				count === 1
					? t("agents.update.cardTitleOne")
					: t("agents.update.cardTitleMany", { count }),
		});

	it("lists a server's agent with its server, each agent going to the Dure installed where it runs", async () => {
		seedServers();
		renderAll();

		const offer = await card(2);
		expect(within(offer).getByText(t("agents.update.cardBodyReleases"))).toBeTruthy();
		fireEvent.click(within(offer).getByRole("button", { name: t("agents.update.open") }));
		const list = screen.getByRole("dialog", { name: t("agents.update.title") });
		expect(within(list).getByText(t("agents.update.lineReleases"))).toBeTruthy();
		// This computer's row has no place; the server's names it whole.
		expect(within(list).getByText("0.2.142 → 0.2.153")).toBeTruthy();
		expect(within(list).getByText("0.2.148 → 0.2.150")).toBeTruthy();
		expect(
			within(list).getAllByText(
				sentence(`${t("agents.update.rowServer", { server: SERVER })} ·`),
			),
		).toHaveLength(1);
		// The name is drawn whole, apart from the words around it.
		expect(within(list).getByText(SERVER).tagName).toBe("SPAN");
	});

	it("names the server when the one agent offered runs there, and Not now holds there until a newer release", async () => {
		const { builder } = seedServers();
		seedAgentHostBuild(builder, "0.2.153");
		renderAll();

		const offer = await card(1);
		expect(
			within(offer).getByText(
				sentence(
					t("agents.update.cardBodyOneServer", { version: "0.2.150", server: SERVER }),
				),
			),
		).toBeTruthy();
		fireEvent.click(within(offer).getByRole("button", { name: t("agents.update.notNow") }));
		expect(useStore.getState().uiPrefs.agentUpdateNotNow).toEqual({ build: "0.2.150" });
		cleanup();
		resetAgentUpdateRunForTest();

		// Next app session: the same release stays answered.
		renderAll();
		expect(screen.queryByRole("region")).toBeNull();
		cleanup();

		// The server installs a newer release: its agent is offered again.
		useBackendCompatibilityStore.setState({
			backends: [
				{ profileId: "build", remote: null, kind: "current", version: "0.2.151" },
			],
		});
		renderAll();
		expect(
			await screen.findByText(
				sentence(
					t("agents.update.cardBodyOneServer", { version: "0.2.151", server: SERVER }),
				),
			),
		).toBeTruthy();
	});

	it("says on a Mac that its own agents may lack the local network until they restart, not a server's (#4060)", async () => {
		setDesktopPlatform("macos");
		const { builder } = seedServers();
		renderAll();

		expect(
			within(await card(2)).getByText(t("agents.update.cardLocalNetworkMany")),
		).toBeTruthy();

		act(() => seedAgentHostBuild(builder, "0.2.153"));
		expect(
			within(await card(1)).queryByText(t("agents.update.cardLocalNetworkOne")),
		).toBeNull();
	});

	it("omits the local-network line on a Mac when every local agent runs under launchd_starter, and keeps it if any runs directly (#4060)", async () => {
		setDesktopPlatform("macos");
		seed(["Starter", "Legacy"]);
		const [starterAgent, legacyAgent] = useStore.getState().agents;
		seedAgentHostBuild(starterAgent!, {
			kind: "running",
			release: "0.2.142",
			hostLaunchMode: "launchd_starter",
		});
		seedAgentHostBuild(legacyAgent!, {
			kind: "running",
			release: "0.2.142",
			hostLaunchMode: "launchd_starter",
		});
		renderCorner();

		expect(
			within(await card(2)).queryByText(t("agents.update.cardLocalNetworkMany")),
		).toBeNull();
		expect(
			screen.queryByText(t("agents.update.cardLocalNetworkOne")),
		).toBeNull();

		// One local agent still runs without the starter: show the line.
		act(() =>
			seedAgentHostBuild(legacyAgent!, {
				kind: "running",
				release: "0.2.142",
			}),
		);
		expect(
			within(await card(2)).getByText(t("agents.update.cardLocalNetworkMany")),
		).toBeTruthy();

		// Update the legacy agent so only the starter agent remains: omit again.
		act(() => seedAgentHostBuild(legacyAgent!, "0.2.150"));
		expect(
			within(await card(1)).queryByText(t("agents.update.cardLocalNetworkOne")),
		).toBeNull();
	});

	it("remembers Not now on each backend: a server's later release brings the card back though this computer's is newer", async () => {
		seedServers();
		renderAll();
		fireEvent.click(
			within(await card(2)).getByRole("button", { name: t("agents.update.notNow") }),
		);
		expect(useStore.getState().uiPrefs.agentUpdateNotNow).toEqual({
			local: "0.2.153",
			build: "0.2.150",
		});
		cleanup();
		resetAgentUpdateRunForTest();

		renderAll();
		expect(screen.queryByRole("region")).toBeNull();
		cleanup();

		// 0.2.151 is older than this computer's 0.2.153, but new on the server.
		useBackendCompatibilityStore.setState({
			backends: [
				{ profileId: "build", remote: null, kind: "current", version: "0.2.151" },
			],
		});
		renderAll();
		expect(await card(2)).toBeTruthy();
	});

	it("lists this computer's agents first, then each server's, before and after the run", async () => {
		seedServers({ serverAgent: "Archiver" });
		vi.mocked(agentUpdateBackend.update).mockImplementation(async ({ agentId }) => {
			const agent = useStore.getState().agents.find((one) => one.id === agentId)!;
			if (agentId === "agent-0") seedAgentHostBuild(agent, "0.2.153");
			else seedAgentHostBuild(agent, "0.2.150", "build");
			return { kind: "updated" };
		});
		renderAll();
		fireEvent.click(
			within(await card(2)).getByRole("button", { name: t("agents.update.open") }),
		);
		const list = screen.getByRole("dialog", { name: t("agents.update.title") });
		const names = () =>
			within(list)
				.getAllByRole("listitem")
				.map((row) => row.textContent);
		const order = (rows: (string | null)[]) =>
			["Builder", "Archiver"].map((name) =>
				rows.findIndex((text) => text?.includes(name)),
			);
		expect(order(names())).toEqual([0, 1]);
		fireEvent.click(
			within(list).getByRole("button", {
				name: t("agents.update.startMany", { count: 2 }),
			}),
		);
		expect(
			await within(list).findByText(t("agents.update.doneLineReleases")),
		).toBeTruthy();
		expect(order(names())).toEqual([0, 1]);
	});

	it("says they are up to date once done across two releases, and names the server that wasn't checked under that", async () => {
		const run = async () => {
			vi.mocked(agentUpdateBackend.update).mockImplementation(
				async ({ agentId }) => {
					const agent = useStore.getState().agents.find((one) => one.id === agentId)!;
					if (agentId === "agent-0") seedAgentHostBuild(agent, "0.2.153");
					else seedAgentHostBuild(agent, "0.2.150", "build");
					return { kind: "updated" };
				},
			);
			renderAll();
			fireEvent.click(
				within(await card(2)).getByRole("button", { name: t("agents.update.open") }),
			);
			fireEvent.click(
				screen.getByRole("button", {
					name: t("agents.update.startMany", { count: 2 }),
				}),
			);
		};
		seedServers();
		await run();
		const list = () => screen.getByRole("dialog", { name: t("agents.update.title") });
		expect(
			await within(list()).findByText(t("agents.update.doneLineReleases")),
		).toBeTruthy();
		// Settings speaks of every agent, so it names no release.
		expect(screen.getByText(t("agents.update.settings.done"))).toBeTruthy();
		cleanup();
		resetAgentUpdateRunForTest();

		// gpu-01 is unreachable: the list's line speaks of its own agents and
		// stays; the server is named under it, and Settings claims only the
		// agents elsewhere.
		seedServers({ gpu: true });
		const opened: (string | undefined)[] = [];
		const stop = onOpenSettings((page) => opened.push(page));
		await run();
		const unchecked = t("agents.update.uncheckedOne", { server: "gpu-01" });
		expect(
			await within(list()).findByText(t("agents.update.doneLineReleases")),
		).toBeTruthy();
		expect(within(list()).getByText(sentence(unchecked))).toBeTruthy();
		expect(screen.queryByText("Trainer")).toBeNull();
		expect(
			screen.getByText(
				sentence(`${unchecked} ${t("agents.update.settings.elsewhereDone")}`),
			),
		).toBeTruthy();
		expect(screen.queryByText(t("agents.update.settings.done"))).toBeNull();
		fireEvent.click(
			within(list()).getByRole("button", { name: t("agents.update.show") }),
		);
		expect(opened).toEqual(["backends"]);
		expect(screen.queryByRole("dialog")).toBeNull();
		// Settings' Show opens what its line names too.
		fireEvent.click(screen.getByRole("button", { name: t("agents.update.show") }));
		expect(opened).toEqual(["backends", "backends"]);
		stop();
	});
});

describe("Background progress indicator and restarting over background work", () => {
	it("shows a compact bottom-right progress indicator when the dialog closes while updates continue, reopens on click, and clears when done", async () => {
		seed(["Builder", "Reviewer"]);
		let finishBuilder: () => void = () => {};
		vi.mocked(agentUpdateBackend.update)
			.mockImplementationOnce(
				() =>
					new Promise((resolve) => {
						finishBuilder = () => {
							restarted(0);
							resolve({ kind: "updated" });
						};
					}),
			)
			.mockImplementationOnce(async () => {
				restarted(1);
				return { kind: "updated" };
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
		// Close the dialog while Builder is still updating.
		fireEvent.click(
			screen.getAllByRole("button", { name: t("common.close") })[0]!,
		);
		expect(screen.queryByRole("dialog")).toBeNull();

		const region = await screen.findByRole("region", {
			name: t("agents.update.autoCardTitle", { version: "0.2.150" }),
		});
		expect(
			within(region).getByText(
				t("agents.update.settings.progress", { updated: 0, total: 2 }),
			),
		).toBeTruthy();

		// Clicking the progress bar reopens the Update agents dialog.
		fireEvent.click(
			within(region).getByText(
				t("agents.update.autoCardTitle", { version: "0.2.150" }),
			),
		);
		expect(
			await screen.findByRole("dialog", { name: t("agents.update.title") }),
		).toBeTruthy();
		// While the dialog is open, the corner progress bar is hidden.
		expect(
			screen.queryByRole("region", {
				name: t("agents.update.autoCardTitle", { version: "0.2.150" }),
			}),
		).toBeNull();

		// Closing the dialog shows the indicator again; its × hides only the
		// indicator while updates keep running.
		fireEvent.click(
			screen.getAllByRole("button", { name: t("common.close") })[0]!,
		);
		const reopenedRegion = await screen.findByRole("region", {
			name: t("agents.update.autoCardTitle", { version: "0.2.150" }),
		});
		fireEvent.click(
			within(reopenedRegion).getByRole("button", {
				name: t("agents.update.hideProgress"),
			}),
		);
		expect(
			screen.queryByRole("region", {
				name: t("agents.update.autoCardTitle", { version: "0.2.150" }),
			}),
		).toBeNull();

		// The update continues in the background and finishes both agents.
		await act(async () => finishBuilder());
		await waitFor(() =>
			expect(agentUpdateBackend.update).toHaveBeenCalledTimes(2),
		);
	});

	/** Starts the update of both agents, closes the list once the run settled,
	 * and returns the indicator with its title. */
	async function progressInCorner() {
		renderCorner();
		fireEvent.click(
			await screen.findByRole("button", { name: t("agents.update.open") }),
		);
		await act(async () => {
			fireEvent.click(
				screen.getByRole("button", {
					name: t("agents.update.startMany", { count: 2 }),
				}),
			);
		});
		fireEvent.click(
			screen.getAllByRole("button", { name: t("common.close") })[0]!,
		);
		const title = t("agents.update.autoCardTitle", { version: "0.2.150" });
		return {
			title,
			region: within(await screen.findByRole("region", { name: title })),
		};
	}
	const hideButton = { name: t("agents.update.hideProgress") };
	const hint = () =>
		document.querySelector<HTMLElement>('[data-slot="tooltip-content"]');

	it("names the × Hide progress and says on keyboard focus that the update continues", async () => {
		seed(["Builder", "Reviewer"]);
		vi.mocked(agentUpdateBackend.update).mockReturnValue(new Promise(() => {}));
		const { region, title } = await progressInCorner();

		const hide = region.getByRole("button", hideButton);
		expect(region.queryByRole("button", { name: t("common.close") })).toBeNull();
		expect(hint()).toBeNull();
		focusByKeyboard(hide);
		expect(
			within(hint()!).getByText(t("agents.update.hideProgress"), {
				selector: '[data-slot="tooltip-label"]',
			}),
		).toBeTruthy();
		expect(
			within(hint()!).getByText(t("agents.update.goesOn"), {
				selector: '[data-slot="tooltip-description"]',
			}),
		).toBeTruthy();
		// A screen reader has the name from the button; the hint adds the rest.
		expect(screen.getByRole("tooltip").textContent).toBe(
			t("agents.update.goesOn"),
		);

		// Escape closes the hint, and the progress stays.
		fireEvent.keyDown(hide, { key: "Escape" });
		expect(hint()).toBeNull();
		expect(region.getByRole("button", hideButton)).toBe(hide);

		fireEvent.click(region.getByText(title));
		expect(
			await screen.findByRole("dialog", { name: t("agents.update.title") }),
		).toBeTruthy();
	});

	it("doesn't say that the update continues once it stopped at an agent", async () => {
		seed(["Builder", "Reviewer"]);
		vi.mocked(agentUpdateBackend.update).mockResolvedValueOnce({
			kind: "start_failed",
			cause: null,
		});
		const { region, title } = await progressInCorner();
		const said = region.getByRole("status");
		expect(said.textContent).toBe(
			t("agents.update.stoppedLine", { name: "Builder" }),
		);
		// It wraps, with the agent's name in one piece.
		expect(said.className).not.toContain("truncate");
		expect(within(said).getByText("Builder").textContent).toBe("Builder");

		focusByKeyboard(region.getByRole("button", hideButton));
		expect(hint()?.textContent).toContain(t("agents.update.hideProgress"));
		expect(screen.queryByText(t("agents.update.goesOn"))).toBeNull();

		fireEvent.click(region.getByText(title));
		expect(
			await screen.findByRole("dialog", { name: t("agents.update.title") }),
		).toBeTruthy();
	});

	it("doesn't say that the update continues while it waits only for the person", async () => {
		seed(["Builder", "Reviewer"]);
		vi.mocked(agentUpdateBackend.update).mockResolvedValue({
			kind: "waiting",
			reason: "scheduled_tasks",
			message: "",
		});
		const { region } = await progressInCorner();

		focusByKeyboard(region.getByRole("button", hideButton));
		expect(hint()?.textContent).toContain(t("agents.update.hideProgress"));
		expect(screen.queryByText(t("agents.update.goesOn"))).toBeNull();
	});

	it("finishes both agents after the progress is hidden while one still waits", async () => {
		seed(["Builder", "Reviewer"]);
		let wake: () => void = () => {};
		const tick = vi.spyOn(agentUpdateBackend, "tick").mockImplementation((next) => {
			wake = next;
			return () => {};
		});
		const now = vi.spyOn(agentUpdateBackend, "now");
		try {
			vi.mocked(agentUpdateBackend.update)
				.mockImplementationOnce(async () => {
					restarted(0);
					return { kind: "updated" };
				})
				.mockResolvedValueOnce({
					kind: "waiting",
					reason: "agent_working",
					message: "",
				})
				.mockImplementationOnce(async () => {
					restarted(1);
					return { kind: "updated" };
				});
			const { region, title } = await progressInCorner();
			expect(
				region.getByText(t("agents.update.settings.restsOne"), { exact: false }),
			).toBeTruthy();

			fireEvent.click(region.getByRole("button", hideButton));
			expect(screen.queryByRole("region", { name: title })).toBeNull();
			expect(isAgentUpdateRunning()).toBe(true);

			// The waiting agent is asked again later, with the progress hidden.
			now.mockReturnValue(AGENT_UPDATE_RETRY_MS);
			await act(async () => wake());
			await waitFor(() => expect(isAgentUpdateRunning()).toBe(false));
			expect(
				vi.mocked(agentUpdateBackend.update).mock.calls.map(([one]) => one.agentId),
			).toEqual(["agent-0", "agent-1", "agent-1"]);
			expect(getAgentUpdateRun().rows.map((row) => row.state.kind)).toEqual([
				"updated",
				"updated",
			]);
			expect(screen.queryByRole("region", { name: title })).toBeNull();
		} finally {
			tick.mockRestore();
			now.mockRestore();
		}
	});

	it("offers Restart anyway with inline confirmation for background-work rows when the backend supports it", async () => {
		seed(["Builder"]);
		const background = {
			kind: "waiting",
			reason: "agent_background_work",
			message: "",
		} as const;
		useStore.setState({
			sessionAgentRuntimeState: {
				"session-0": { activity: "working", backgroundWork: true },
			} as never,
		});
		fake.resting = { "agent-0": background };
		vi.mocked(agentUpdateBackend.update).mockImplementation(async (asked) => {
			if (asked.stopBackgroundWork) {
				restarted(0);
				return { kind: "updated" };
			}
			return background;
		});

		// Without the capability, Restart anyway is hidden.
		useBackendCompatibilityStore.setState({
			profiles: localBackendProfile([STOP_BACKGROUND_WORK_CAPABILITY]),
		});
		renderCorner();
		fireEvent.click(
			await screen.findByRole("button", { name: t("agents.update.open") }),
		);
		expect(
			screen.queryByRole("button", { name: t("agents.update.restartAnyway") }),
		).toBeNull();

		// Once the backend lists the capability, Restart anyway appears with inline confirmation.
		act(() => {
			useBackendCompatibilityStore.setState({
				profiles: localBackendProfile([]),
			});
		});
		const restartButton = await screen.findByRole("button", {
			name: t("agents.update.restartAnyway"),
		});
		fireEvent.click(restartButton);
		// Its backend names no process, so a script may still run.
		expect(
			await screen.findByText(t("agents.update.stopBackgroundConfirm")),
		).toBeTruthy();
		expect(agentUpdateBackend.update).not.toHaveBeenCalled();

		fireEvent.click(
			screen.getByRole("button", { name: t("agents.update.stopAndUpdate") }),
		);
		await waitFor(() =>
			expect(agentUpdateBackend.update).toHaveBeenCalledWith(
				expect.objectContaining({
					agentId: "agent-0",
					stopBackgroundWork: true,
				}),
			),
		);
		await waitFor(() =>
			expect(
				screen.getByText(t("agents.update.state.updatedUntold")),
			).toBeTruthy(),
		);
	});

	it("names the processes Restart anyway stops before it asks, and restarts with exactly that list (#4681)", async () => {
		seed(["Builder"]);
		const background = {
			kind: "waiting",
			reason: "agent_background_work",
			message: "",
		} as const;
		useStore.setState({
			sessionAgentRuntimeState: {
				"session-0": { activity: "working", backgroundWork: true },
			} as never,
		});
		fake.resting = { "agent-0": background };
		vi.mocked(agentUpdateBackend.update).mockResolvedValue({
			kind: "updated",
			agreed: {
				stopped: [],
				stillRunning: [{ processId: 101, program: "node" }],
				notice: "",
			},
		});
		const processes = Array.from({ length: 10 }, (_, index) => ({
			processId: 101 + index,
			startTime: `${index}`,
			program: "node",
		}));
		let answer: (read: BackgroundProcessesV1) => void = () => {};
		vi.mocked(agentBackgroundProcesses).mockReturnValueOnce(
			new Promise((resolve) => {
				answer = resolve;
			}),
		);
		useBackendCompatibilityStore.setState({
			profiles: localBackendProfile([]),
		});
		renderCorner();
		fireEvent.click(
			await screen.findByRole("button", { name: t("agents.update.open") }),
		);
		const anyway = { name: t("agents.update.restartAnyway") };
		fireEvent.click(await screen.findByRole("button", anyway));
		// Nothing can be agreed to while the names are read.
		const confirm = { name: t("agents.update.stopAndUpdate") };
		expect(screen.getByRole("button", anyway)).toHaveProperty("disabled", true);
		expect(screen.queryByRole("button", confirm)).toBeNull();
		const checking = t("agents.update.stopProcessesReading");
		expect(screen.getByText(checking)).toBeTruthy();

		await act(async () =>
			answer({ backgroundProcesses: processes, moreBackgroundProcesses: 5 }),
		);
		expect(screen.queryByText(checking)).toBeNull();
		// Each process that is sent is named: nobody agrees to a hidden one.
		const names = processes
			.map(({ processId }) => `node (${processId})`)
			.join(", ");
		expect(
			screen.getByText(
				sentences([
					t("agents.update.stopProcessesConfirm", { processes: names }),
					t("agents.update.stopProcessesMore.other", { n: 5 }),
				]),
			),
		).toBeTruthy();
		expect(
			screen.queryByText(t("agents.update.stopBackgroundConfirm")),
		).toBeNull();
		expect(agentUpdateBackend.update).not.toHaveBeenCalled();

		fireEvent.click(screen.getByRole("button", confirm));
		await waitFor(() =>
			expect(agentUpdateBackend.update).toHaveBeenCalledWith(
				expect.objectContaining({
					stopBackgroundWork: true,
					stopProcesses: processes,
				}),
			),
		);
		const still = await screen.findByText(
			t("agents.update.state.stillRuns", { processes: "node (101)" }),
		);
		expect(still.className).toContain("text-status-warn");
	});

	it("says that the processes couldn't be listed, and still lets the person restart (#4681)", () => {
		const mayRun = t("agents.update.stopBackgroundConfirm");
		const none = { backgroundProcesses: [], moreBackgroundProcesses: 0 };
		expect(stopBackgroundConfirmText(none)).toBe(mayRun);
		expect(stopBackgroundConfirmText(null)).toBe(
			sentences([mayRun, t("agents.update.stopProcessesUnread")]),
		);
	});
});
