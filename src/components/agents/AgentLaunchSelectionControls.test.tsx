// @vitest-environment jsdom

import { codexModelCatalog, claudeModelCatalog } from "@/test/providerModelCatalogFixtures";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { chooseSelectValue, openSelect } from "@/test/select";
import {
	AgentLaunchSelectionSurfaceControls,
	useAgentLaunchSelectionOwner,
} from "@/components/agents/AgentLaunchSelectionControls";
import { AgentLaunchSelectionControls } from "@/test/agentLaunchSelectionControls";
import type { AgentLaunchSelectionPresentationV1 } from "@/lib/agents/agentLaunchSelectionSurface";
import type { AgentRuntimeLaunchSelectionView } from "@/lib/agents/agentRuntimeLaunchSelection";
import { useAgentLaunchControlsPresentation } from "@/components/agents/useAgentToolbarControls";
import { t } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";
import { invokePaneAction, paneActionSnapshot, registerPaneActions } from "@/lib/workspace/pane/paneActionRegistry";
import { checkForAppUpdatesInSettings } from "@/lib/platform/updater";
import { agentLaunchSelectionFixture as launchView } from "@/test/agentLaunchSelectionFixture";
import { servedLogin } from "@/test/loginUsageFixture";

vi.mock("@/lib/platform/updater", async (orig) => ({
	...(await orig<object>()),
	checkForAppUpdatesInSettings: vi.fn(),
}));
const { usageRecentMock, signInDialogOpenMock } = vi.hoisted(() => ({
	usageRecentMock: vi.fn(),
	signInDialogOpenMock: vi.fn(),
}));
vi.mock("@/lib/ipc", async (orig) => ({
	...(await orig<object>()),
	usageRecent: usageRecentMock,
}));
vi.mock("@/components/agents/useSignInDialog", () => ({
	useSignInDialog: () => ({ open: signInDialogOpenMock, dialog: null }),
}));


// The owner's pills as a window that doesn't lock them sees them: one
// that predates `busy`, or a menu already open when the pane got busy.
function Unlocked({ launch, busy, published }: {
	launch: AgentRuntimeLaunchSelectionView;
	busy: boolean;
	published: AgentLaunchSelectionPresentationV1[];
}) {
	const surface = useAgentLaunchSelectionOwner({
		runtime: "terminal", provider: "codex", launch, catalog: codexModelCatalog, busy,
	});
	if (!surface) return null;
	published.push(surface.presentation);
	return <AgentLaunchSelectionSurfaceControls surface={surface} busy={false} />;
}

function Owner({ turnRunning, takesNextTurn, published }: {
	turnRunning: boolean;
	takesNextTurn: boolean;
	published: AgentLaunchSelectionPresentationV1[];
}) {
	const surface = useAgentLaunchSelectionOwner({
		runtime: "chat",
		provider: "codex",
		launch: launchView({ loaded: true, model: "gpt-5.6-sol", effort: "high" }),
		catalog: codexModelCatalog,
		busy: false,
		turnRunning,
		turnSettings: takesNextTurn ? { model: "gpt-5.6-sol", effort: "high" } : null,
	});
	if (surface) published.push(surface.presentation);
	return null;
}

function Toolbar({ launch, catalog }: {
	launch: AgentRuntimeLaunchSelectionView;
	catalog?: typeof codexModelCatalog;
}) {
	const presentation = useAgentLaunchControlsPresentation(launch);
	return (
		<AgentLaunchSelectionControls runtime="chat" provider="codex" launch={launch}
			catalog={catalog} busy={false} presentation={presentation} />
	);
}

describe("AgentLaunchSelectionControls", () => {
	afterEach(() => {
		cleanup();
		usageRecentMock.mockReset();
		signInDialogOpenMock.mockReset();
	});

	it("marks the model whose quota is used up on the Agent's Antigravity account, and says until when", async () => {
		const now = Math.floor(Date.now() / 1000);
		const usage = { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0, usedPercent: null,
			usedPercentWeekly: null, resetsAt: null, weeklyResetsAt: null, rateLimits: [] };
		usageRecentMock.mockResolvedValue({
			claude: usage, codex: usage, codexAccounts: [],
			antigravityLogins: [servedLogin("acc-work", {
				capturedAt: now,
				groupWindows: [{ group: "Gemini Models", window: "5h",
					usedPercent: 100, resetsAt: now + 2 * 3600 + 600 }],
			})],
		});
		const account = { id: "acc-work", name: "work", provider: "antigravity" as const, dir: "/fixture/antigravity-work" };
		render(
			<AgentLaunchSelectionControls
				runtime="terminal"
				provider="antigravity"
				launch={launchView({ loaded: true, model: "gemini-4-neon" })}
				account={account}
				busy={false}
			/>,
		);
		const pill = await screen.findByRole("combobox", { name: /Gemini Models/ });
		expect(pill.getAttribute("aria-label")).toMatch(/work.*Gemini Models.*2.*10/);
		openSelect(pill);
		// The menu's first row, above any long list of models.
		const note = await screen.findByRole("note");
		expect(note.textContent).toMatch(/Gemini Models/);
		const options = screen.getAllByRole("option");
		expect(note.compareDocumentPosition(options[0]) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
	});

	it("reads no usage for the person's own login, a launch back to Auto, or a provider without quota groups", async () => {
		usageRecentMock.mockResolvedValue({});
		const account = { id: "acc-work", name: "work", provider: "antigravity" as const, dir: "/fixture/antigravity-work" };
		const { unmount } = render(
			<AgentLaunchSelectionControls runtime="terminal" provider="antigravity"
				launch={launchView({ loaded: true, model: "gemini-4-neon" })} busy={false} />,
		);
		unmount();
		render(
			<AgentLaunchSelectionControls runtime="terminal" provider="antigravity" account={account}
				launch={launchView({ loaded: true, model: "gemini-4-neon",
					pending: { requestId: "r", selection: { model: null, effort: null, permissionMode: "default" } } })}
				busy={false} />,
		);
		cleanup();
		render(
			<AgentLaunchSelectionControls runtime="chat" provider="codex"
				account={{ ...account, provider: "codex" }}
				launch={launchView({ loaded: true, model: "gpt-5" })} catalog={codexModelCatalog} busy={false} />,
		);
		await act(async () => {});
		expect(usageRecentMock).not.toHaveBeenCalled();
	});
	it("exposes the mounted menu choices and calls the same selection handler from external actions", async () => {
		const receipt = { outcome: "applied" as const, value: { conversationId: "original", selectionRevision: 4 } };
		const switchSelection = vi.fn(async () => receipt);
		const launch = launchView({ paneId: "agent:control-test", loaded: true, model: "gpt-5.6-sol", effort: "high", selectionRevision: 3, conversationId: "original", switchSelection });
		const remove = registerPaneActions({ owner: {}, paneId: launch.paneId as string, status: "idle", actions: {} });
		try {
			render(<AgentLaunchSelectionControls runtime="chat" provider="codex" launch={launch} catalog={codexModelCatalog} busy={false} />);
			const definitions = paneActionSnapshot(launch.paneId as string)?.actionDefinitions;
			expect(definitions?.["settings.effort"].current).toEqual({ value: "high", selectionRevision: 3, conversationId: "original" });
			openSelect(screen.getByRole("combobox", { name: t("agents.chat.effortLabel") }));
			fireEvent.click(screen.getByRole("option", { name: "Max" }));
			await act(async () => {
				expect(await invokePaneAction(launch.paneId as string, "settings.effort", { value: "max", expectedSourceRevision: 3, expectedConversationId: "original" })).toMatchObject({ result: receipt });
			});
			expect(switchSelection).toHaveBeenCalledTimes(2);
			const source = { model: "gpt-5.6-sol", effort: "high", permissionMode: "skip_permissions" as const };
			const calls = vi.mocked(launch.switchSelection).mock.calls;
			expect(calls[0][0](source)).toEqual(calls[1][0](source));
			expect(calls[1][1]).toEqual({ expectedSourceRevision: 3, expectedConversationId: "original" });
		} finally { remove(); }
	});
	it("offers only supported permissions for a Pi pane", () => {
		render(<AgentLaunchSelectionControls runtime="chat" provider="pi" launch={launchView({ loaded: true })} busy={false} />);
		openSelect(screen.getByRole("combobox", { name: t("agents.chat.permissionLabel") }));
		expect(screen.getByRole("option", { name: t("agents.chat.permissionDefault") })).toBeTruthy();
		expect(screen.queryByRole("option", { name: t("agents.chat.permissionAutoEdit") })).toBeNull();
		expect(screen.queryByRole("option", { name: t("agents.chat.permissionSkip") })).toBeNull();
	});

	it("shows Model, Effort and Permissions, and a pill the person hides stays hidden", async () => {
		const previousPrefs = useStore.getState().uiPrefs;
		const launch = launchView({ loaded: true, model: "gpt-5.6-sol", effort: "high" });
		const pill = (key: string) => screen.queryByRole("combobox", { name: t(key) });
		try {
			useStore.setState({
				uiPrefs: { ...previousPrefs, hiddenToolbarControls: [] },
			});
			render(<Toolbar launch={launch} catalog={codexModelCatalog} />);
			expect(pill("agents.chat.modelLabel")).toBeTruthy();
			expect(pill("agents.chat.effortLabel")).toBeTruthy();
			expect(pill("agents.chat.permissionLabel")).toBeTruthy();

			fireEvent.contextMenu(pill("agents.chat.modelLabel") as HTMLElement);
			fireEvent.click(screen.getByRole("menuitem", {
				name: t("panels.agent.toolbar.hideControl", { label: t("agents.chat.modelLabel") }),
			}));
			await waitFor(() => expect(pill("agents.chat.modelLabel")).toBeNull());
			expect(useStore.getState().uiPrefs.hiddenToolbarControls).toEqual(["launch-model"]);
			expect(pill("agents.chat.effortLabel")).toBeTruthy();
			fireEvent.contextMenu(pill("agents.chat.permissionLabel") as HTMLElement);
			fireEvent.click(screen.getByRole("menuitem", {
				name: t("panels.agent.toolbar.hideControl", { label: t("agents.chat.permissionLabel") }),
			}));
			await waitFor(() => expect(pill("agents.chat.permissionLabel")).toBeNull());
			expect(pill("agents.chat.modelLabel")).toBeNull();
		} finally {
			cleanup();
			useStore.setState({ uiPrefs: previousPrefs });
		}
	});

	it("reveals hidden Skip approvals without changing permissions", () => {
		const previousPrefs = useStore.getState().uiPrefs;
		const launch = launchView({
			loaded: true,
			permissionMode: "skip_permissions",
		});
		try {
			useStore.setState({
				uiPrefs: { ...previousPrefs, hiddenToolbarControls: ["launch-permissions"] },
			});
			render(<Toolbar launch={launch} />);
			const permissionButton = { name: t("agents.chat.permissionLabel") };
			expect(screen.getByRole("combobox", permissionButton)).toBeTruthy();
			expect(launch.permissionMode).toBe("skip_permissions");
			expect(launch.switchSelection).not.toHaveBeenCalled();
		} finally {
			cleanup();
			useStore.setState({ uiPrefs: previousPrefs });
		}
	});

	it("refreshes a provider-owned catalog when the model menu opens", async () => {
		const load = vi.fn().mockResolvedValue({ models: [
			{ value: "gpt-next", displayName: "Provider Next", supportsEffort: true,
				supportedEffortLevels: ["deep"] },
		] });
		render(<AgentLaunchSelectionControls runtime="chat" provider="codex" launch={launchView()}
			busy={false} {...{ catalogSource: { key: "codex:default", load } }} />);
		expect(load).not.toHaveBeenCalled();
		openSelect(screen.getByRole("combobox", { name: t("agents.chat.modelLabel") }));
		await waitFor(() => expect(screen.queryByText("Provider Next")).not.toBeNull());
		expect(screen.queryByText("GPT-5.6 Sol")).toBeNull();
		fireEvent.keyDown(screen.getByRole("listbox"), { key: "Escape" });
		load.mockResolvedValue({ models: [{ value: "gpt-later", displayName: "Provider Later",
			supportsEffort: false, supportedEffortLevels: [] }] });
		openSelect(screen.getByRole("combobox", { name: t("agents.chat.modelLabel") }));
		await waitFor(() => expect(screen.queryByText("Provider Later")).not.toBeNull());
		expect(screen.queryByText("Provider Next")).toBeNull();
	});

	it("marks a model the Chat runtime can't run, says what it needs and never offers it", async () => {
		const catalog = {
			chatRuntimeVersion: "2.1.234",
			models: [
				{ ...claudeModelCatalog[0], resolvedModel: "claude-fable-5-2",
					minimumRuntimeVersion: "2.1.290" },
				{ value: "haiku", displayName: "Haiku", supportsEffort: false,
					supportedEffortLevels: [] },
			],
		};
		const switchSelection = vi.fn(async () => ({ outcome: "applied" as const }));
		const launch = launchView({ paneId: "agent:chat-runtime", loaded: true, switchSelection });
		const remove = registerPaneActions({ owner: {}, paneId: "agent:chat-runtime", status: "idle", actions: {} });
		try {
			render(<AgentLaunchSelectionControls runtime="chat" provider="claude" launch={launch}
				busy={false} catalogSource={{ key: "claude:chat", load: async () => catalog }} />);
			openSelect(screen.getByRole("combobox", { name: t("agents.chat.modelLabel") }));
			const fable = await screen.findByRole("option", { name: /Fable/ });
			expect(fable.getAttribute("aria-disabled")).toBe("true");
			expect(fable.textContent).toBe(`Fable${t("agents.catalog.modelNeedsNewerRuntime", {
				program: "Claude Code", needed: "2.1.290",
			})}`);
			expect(screen.getByRole("option", { name: "Haiku" }).getAttribute("aria-disabled")).toBeNull();
			fireEvent.click(fable);
			expect(switchSelection).not.toHaveBeenCalled();
			// One footer names what this Chat runs and offers the Dure update that brings a newer one.
			expect(screen.getByText(t("agents.catalog.chatRuntimeVersion", {
				program: "Claude Code", running: "2.1.234",
			}))).toBeTruthy();
			fireEvent.click(screen.getByRole("option", { name: t("settings.general.appUpdates.check") }));
			await waitFor(() => expect(checkForAppUpdatesInSettings).toHaveBeenCalledOnce());
			expect(switchSelection).not.toHaveBeenCalled();
			const values = paneActionSnapshot("agent:chat-runtime")?.actionDefinitions?.["settings.model"]
				.parameters?.value;
			expect(values).toMatchObject({ values: [null, "haiku"] });
		} finally { remove(); }
	});

	it("leaves a Terminal's models unmarked: the installed CLI that reports them runs them", async () => {
		const catalog = {
			chatRuntimeVersion: "2.1.234",
			models: [{ ...claudeModelCatalog[0], minimumRuntimeVersion: "2.1.290" }],
		};
		render(<AgentLaunchSelectionControls runtime="terminal" provider="claude" launch={launchView({ loaded: true })}
			busy={false} catalogSource={{ key: "claude:terminal", load: async () => catalog }} />);
		openSelect(screen.getByRole("combobox", { name: t("agents.chat.modelLabel") }));
		const fable = await screen.findByRole("option", { name: "Fable" });
		expect(fable.getAttribute("aria-disabled")).toBeNull();
		expect(screen.queryByRole("option", { name: t("settings.general.appUpdates.check") })).toBeNull();
	});

	it("derives an unloaded model change from the exact action-time source", () => {
		const launch = launchView({
			model: "gpt-5.6-sol",
			effort: "ultra",
			permissionMode: "skip_permissions",
		});
		render(
			<AgentLaunchSelectionControls
				runtime="chat"
				provider="codex"
				catalog={codexModelCatalog}
				launch={launch}
				busy={false}
			/>,
		);
		const modelTrigger = screen.getByRole("combobox", {
			name: t("agents.chat.modelLabel"),
		});
		expect(screen.queryByText("GPT-5.6 Sol")).toBeNull();
		// Nothing known yet: the pill reads as its label, not a bare dash.
		expect(screen.getByText(t("agents.chat.modelLabel"))).toBeTruthy();
		openSelect(modelTrigger);
		fireEvent.click(screen.getByText("GPT-5.6 Luna"));

		const update = vi.mocked(launch.switchSelection).mock.calls[0]?.[0];
		expect(typeof update).toBe("function");
		if (typeof update !== "function") throw new Error("expected updater");
		expect(
			update({
				model: "gpt-5.6-sol",
				effort: "ultra",
				permissionMode: "skip_permissions",
			}),
		).toEqual({
			model: "gpt-5.6-luna",
			effort: null,
			permissionMode: "skip_permissions",
		});
	});

	it("returns the model to Auto while preserving only default-safe effort", () => {
		const launch = launchView({
			loaded: true,
			model: "gpt-5.6-sol",
			effort: "xhigh",
		});
		render(
			<AgentLaunchSelectionControls
				runtime="chat"
				provider="codex"
				catalog={codexModelCatalog}
				launch={launch}
				busy={false}
			/>,
		);

		openSelect(screen.getByRole("combobox", { name: t("agents.chat.modelLabel") }));
		fireEvent.click(screen.getByText(t("agents.quickDispatch.autoModel")));

		const update = vi.mocked(launch.switchSelection).mock.calls[0]?.[0];
		if (typeof update !== "function") throw new Error("expected updater");
		expect(
			update({
				model: "gpt-5.6-sol",
				effort: "xhigh",
				permissionMode: "auto_edit",
			}),
		).toEqual({
			model: null,
			effort: "xhigh",
			permissionMode: "auto_edit",
		});
		expect(
			update({
				model: "gpt-5.6-sol",
				effort: "ultra",
				permissionMode: "skip_permissions",
			}),
		).toEqual({
			model: null,
			effort: null,
			permissionMode: "skip_permissions",
		});
	});

	it("during a turn, takes a named effort from the next turn and keeps Auto and permissions for after it", () => {
		const launch = launchView({
			loaded: true,
			model: "gpt-5.6-sol",
			effort: "high",
			permissionMode: "default",
		});
		render(
			<AgentLaunchSelectionControls
				runtime="chat"
				provider="codex"
				catalog={codexModelCatalog}
				launch={launch}
				busy={false}
				turnRunning
				turnSettings={{ model: "gpt-5.6-sol", effort: "low" }}
			/>,
		);
		const waiting = t("agents.runtime.fromNextTurn");
		// The runtime still runs Low: High waits for the next turn.
		const effort = screen.getByRole("combobox", {
			name: `${t("agents.chat.effortLabel")}: ${waiting}`,
		});
		const model = screen.getByRole("combobox", { name: t("agents.chat.modelLabel") });
		const permission = screen.getByRole("combobox", {
			name: t("agents.chat.permissionLabel"),
		});
		expect([effort, model, permission].map((pill) => pill.hasAttribute("disabled")))
			.toEqual([false, false, true]);

		// The composer says so beside the pills, and the menu as its first row.
		expect(screen.getByRole("status").textContent).toBe(waiting);
		openSelect(effort);
		// The open menu hides the rest from assistive tech: this is its row.
		const listbox = screen.getByRole("listbox");
		expect(listbox.contains(screen.getByRole("status"))).toBe(true);
		expect(screen.getByRole("status").textContent).toBe(waiting);
		const auto = screen.getByRole("option", {
			name: new RegExp(t("agents.quickDispatch.autoEffort")),
		});
		expect(auto.getAttribute("aria-disabled")).toBe("true");
		expect(auto.textContent).toContain(t("agents.runtime.restartsAfterTurn"));
		fireEvent.click(screen.getByRole("option", { name: "Medium" }));
		expect(vi.mocked(launch.switchSelection).mock.calls[0]?.[2]).toEqual({
			inPlace: true,
		});
	});

	it("says a pick runs from this turn once a turn carries it, and that it didn't take when that turn ran other values", () => {
		const launch = launchView({
			loaded: true,
			model: "gpt-5.6-sol",
			effort: "high",
			permissionMode: "default",
		});
		const controls = (started: { ended: boolean }) => (
			<AgentLaunchSelectionControls
				runtime="chat"
				provider="codex"
				catalog={codexModelCatalog}
				launch={launch}
				busy={false}
				turnRunning={!started.ended}
				turnSettings={{
					model: "gpt-5.6-sol",
					effort: "low",
					started: { model: "gpt-5.6-sol", effort: "high", ...started },
				}}
			/>
		);
		const { rerender } = render(controls({ ended: false }));
		// The running turn started with High: it waits on this turn's end.
		const thisTurn = t("agents.runtime.fromThisTurn");
		expect(
			screen.getByRole("combobox", {
				name: `${t("agents.chat.effortLabel")}: ${thisTurn}`,
			}),
		).toBeTruthy();
		expect(screen.getByRole("status").textContent).toBe(thisTurn);

		// Its end says the runtime ran Low: the pick didn't take.
		rerender(controls({ ended: true }));
		const notTaken = t("agents.runtime.pickNotTaken");
		openSelect(
			screen.getByRole("combobox", {
				name: `${t("agents.chat.effortLabel")}: ${notTaken}`,
			}),
		);
		expect(screen.getByRole("note").textContent).toBe(notTaken);
	});

	it("says in each menu what a pick does before it is made: from the next turn, or a restart that keeps the conversation (#2718)", () => {
		const launch = (recorded = true) =>
			launchView({
				loaded: true,
				model: "gpt-5.6-sol",
				effort: "ultra",
				permissionMode: "default",
				...(recorded ? { conversationId: "fixture-thread" } : {}),
			});
		/** The open menu's rows, by option value or as its note rows. */
		const menu = (label: string) => {
			openSelect(screen.getByRole("combobox", { name: label }));
			const listbox = screen.getByRole("listbox");
			const rows = Object.fromEntries(
				screen
					.getAllByRole("option")
					.map((option) => [option.dataset.value ?? "", option.textContent]),
			);
			const titles = Object.fromEntries(
				screen
					.getAllByRole("option")
					.map((option) => [option.dataset.value ?? "", option.getAttribute("title")]),
			);
			const notes = [...listbox.querySelectorAll("p")].map((row) => row.textContent);
			fireEvent.keyDown(listbox, { key: "Escape" });
			return { rows, titles, notes };
		};
		const next = t("agents.runtime.pickAppliesNextTurn");
		const restartsNote = t("agents.runtime.pickRestarts");
		const restarts = t("agents.runtime.optionRestarts");

		// A Codex Chat that takes a named model and effort from its next turn.
		render(
			<AgentLaunchSelectionControls
				runtime="chat"
				provider="codex"
				catalog={codexModelCatalog}
				launch={launch()}
				busy={false}
				turnSettings={{ model: "gpt-5.6-sol", effort: "ultra" }}
			/>,
		);
		const model = menu(t("agents.chat.modelLabel"));
		expect(model.notes).toEqual([next]);
		// Auto, and Luna, which offers no Ultra, restart it; they stay offered.
		expect(model.rows).toEqual({
			"": `${t("agents.quickDispatch.autoModel")}${restarts}`,
			"gpt-5.6-sol": "GPT-5.6 Sol",
			"gpt-5.6-luna": `GPT-5.6 Luna${restarts}`,
		});
		const effort = menu(t("agents.chat.effortLabel"));
		expect(effort.notes).toEqual([next]);
		// Luna's reason can't be seen, so its tooltip says it; Auto's can.
		expect(model.titles).toEqual({
			"": null,
			"gpt-5.6-sol": null,
			"gpt-5.6-luna": t("agents.runtime.optionRestartsEffort", {
				effort: effort.rows.ultra ?? "",
			}),
		});
		expect(effort.rows[""]).toBe(`${t("agents.quickDispatch.autoEffort")}${restarts}`);
		expect(Object.values(effort.rows).filter((row) => row?.endsWith(restarts)))
			.toHaveLength(1);
		expect(menu(t("agents.chat.permissionLabel")).notes).toEqual([restartsNote]);
		cleanup();

		// Every pick restarts any other agent: each menu says so once, and no
		// option is marked.
		render(
			<AgentLaunchSelectionControls
				runtime="terminal"
				provider="codex"
				catalog={codexModelCatalog}
				launch={launch()}
				busy={false}
			/>,
		);
		for (const label of [
			"agents.chat.modelLabel",
			"agents.chat.effortLabel",
			"agents.chat.permissionLabel",
		] as const) {
			const { rows, notes } = menu(t(label));
			expect(notes).toEqual([restartsNote]);
			expect(Object.values(rows).some((row) => row?.endsWith(restarts))).toBe(false);
		}
		cleanup();

		// With no conversation recorded, a restart may start a new one: the
		// menu promises none.
		render(
			<AgentLaunchSelectionControls
				runtime="terminal"
				provider="codex"
				catalog={codexModelCatalog}
				launch={launch(false)}
				busy={false}
			/>,
		);
		expect(menu(t("agents.chat.modelLabel")).notes).toEqual([
			t("agents.runtime.pickRestartsAgent"),
		]);
	});

	it("says where a pick stands instead of what a pick does, and marks no option a turn holds back (#2718)", () => {
		const controls = (turnRunning: boolean) => (
			<AgentLaunchSelectionControls
				runtime="chat"
				provider="codex"
				catalog={codexModelCatalog}
				launch={launchView({
					loaded: true,
					model: "gpt-5.6-sol",
					effort: "ultra",
					permissionMode: "default",
					conversationId: "fixture-thread",
				})}
				busy={false}
				turnRunning={turnRunning}
				// Ultra waits for the next turn; the model runs.
				turnSettings={{ model: "gpt-5.6-sol", effort: "high" }}
			/>
		);
		const { rerender } = render(controls(false));
		const waiting = t("agents.runtime.fromNextTurn");
		openSelect(
			screen.getByRole("combobox", {
				name: `${t("agents.chat.effortLabel")}: ${waiting}`,
			}),
		);
		expect(
			[...screen.getByRole("listbox").querySelectorAll("p")].map((row) => row.textContent),
		).toEqual([waiting]);
		fireEvent.keyDown(screen.getByRole("listbox"), { key: "Escape" });

		// During a turn, a pick that would restart waits, with why, unmarked.
		rerender(controls(true));
		openSelect(screen.getByRole("combobox", { name: t("agents.chat.modelLabel") }));
		const listbox = screen.getByRole("listbox");
		expect([...listbox.querySelectorAll("p")].map((row) => row.textContent)).toEqual([
			t("agents.runtime.pickAppliesNextTurn"),
		]);
		const luna = screen.getByRole("option", { name: /GPT-5.6 Luna/ });
		expect(luna.getAttribute("aria-disabled")).toBe("true");
		expect(luna.textContent).toContain(t("agents.runtime.restartsAfterTurn"));
		expect(luna.querySelector('[data-slot="select-item-trailing"]')).toBeNull();
	});

	it("keeps every pill for after the turn on a runtime that takes none in place", () => {
		render(
			<AgentLaunchSelectionControls
				runtime="chat"
				provider="codex"
				catalog={codexModelCatalog}
				launch={launchView({ loaded: true, model: "gpt-5.6-sol", effort: "high" })}
				busy={false}
				turnRunning
			/>,
		);
		for (const name of ["agents.chat.modelLabel", "agents.chat.effortLabel"] as const) {
			expect(screen.getByRole("combobox", { name: t(name) }).hasAttribute("disabled"))
				.toBe(true);
		}
	});

	it("keeps a Claude Chat's model and effort unlocked during a turn, says next step, and confirms aliases and ultracode (#2718)", () => {
		const catalog = [
			{
				value: "opus",
				resolvedModel: "claude-opus-5-6",
				displayName: "Opus",
				supportsEffort: true,
				supportedEffortLevels: ["low", "medium", "high", "xhigh", "max"],
			},
			{
				value: "sonnet",
				resolvedModel: "claude-sonnet-5-6",
				displayName: "Sonnet",
				supportsEffort: true,
				supportedEffortLevels: ["low", "medium", "high", "xhigh", "max"],
			},
		];
		const launch = launchView({
			loaded: true,
			model: "opus",
			effort: "ultracode",
			permissionMode: "default",
			conversationId: "claude-session-1",
		});
		const renderClaude = (
			turnRunning: boolean,
			turnSettings: Parameters<typeof AgentLaunchSelectionControls>[0]["turnSettings"],
		) => (
			<AgentLaunchSelectionControls
				runtime="chat"
				provider="claude"
				catalog={catalog}
				launch={launch}
				busy={false}
				turnRunning={turnRunning}
				turnSettings={turnSettings}
			/>
		);

		// 1. Confirmed alias (`opus` -> `claude-opus-5-6`) and `ultracode` (-> `xhigh`):
		// no waiting status, and during a turn the menu says "Applies from the next step".
		const { rerender } = render(
			renderClaude(true, {
				model: "claude-opus-5-6",
				effort: "xhigh",
				inSession: true,
			}),
		);
		const modelPill = screen.getByRole("combobox", { name: t("agents.chat.modelLabel") });
		const effortPill = screen.getByRole("combobox", { name: t("agents.chat.effortLabel") });
		const permissionPill = screen.getByRole("combobox", {
			name: t("agents.chat.permissionLabel"),
		});
		expect([modelPill, effortPill, permissionPill].map((pill) => pill.hasAttribute("disabled")))
			.toEqual([false, false, true]);
		expect(screen.queryByRole("status")).toBeNull();

		openSelect(modelPill);
		const listbox = screen.getByRole("listbox");
		expect([...listbox.querySelectorAll("p")].map((row) => row.textContent)).toEqual([
			t("agents.runtime.pickAppliesNextStep"),
		]);
		fireEvent.click(screen.getByRole("option", { name: "Sonnet" }));
		expect(vi.mocked(launch.switchSelection).mock.calls[0]?.[2]).toEqual({
			inPlace: true,
		});

		// 2. Mid-turn unconfirmed pick says "From the next step" when wide and
		// names the pick ("Opus from the next step") when pills fold in a narrow pane.
		rerender(
			renderClaude(true, {
				model: "claude-sonnet-5-6",
				effort: "xhigh",
				inSession: true,
			}),
		);
		const nextStep = t("agents.runtime.fromNextStep");
		expect(
			screen.getByRole("combobox", {
				name: `${t("agents.chat.modelLabel")}: ${nextStep}`,
			}),
		).toBeTruthy();
		const statusSpans = [...screen.getByRole("status").querySelectorAll("span")];
		expect(statusSpans.map((span) => span.textContent)).toEqual([
			nextStep,
			t("agents.runtime.namedFromNextStep", { pick: "Opus" }),
		]);
		expect(statusSpans[0]?.className).toContain("@max-sm/chat:hidden");
		expect(statusSpans[1]?.className).toContain("@max-sm/chat:inline");

		// Effort-only waiting names the effort pick at the effort pill's fold step.
		rerender(
			renderClaude(true, {
				model: "claude-opus-5-6",
				effort: "low",
				inSession: true,
			}),
		);
		const effortStatusSpans = [...screen.getByRole("status").querySelectorAll("span")];
		expect(effortStatusSpans.map((span) => span.textContent)).toEqual([
			nextStep,
			t("agents.runtime.namedFromNextStep", { pick: "Ultracode" }),
		]);
		expect(effortStatusSpans[0]?.className).toContain("@max-md/chat:hidden");
		expect(effortStatusSpans[1]?.className).toContain("@max-md/chat:inline");

		// Both model and effort waiting steps from wide -> effort folded -> both folded.
		rerender(
			renderClaude(true, {
				model: "claude-sonnet-5-6",
				effort: "low",
				inSession: true,
			}),
		);
		const bothStatusSpans = [...screen.getByRole("status").querySelectorAll("span")];
		expect(bothStatusSpans.map((span) => span.textContent)).toEqual([
			nextStep,
			t("agents.runtime.namedFromNextStep", { pick: "Ultracode" }),
			t("agents.runtime.namedFromNextStep", { pick: "Opus · Ultracode" }),
		]);
		expect(bothStatusSpans[0]?.className).toContain("@max-md/chat:hidden");
		expect(bothStatusSpans[1]?.className).toContain("@max-md/chat:inline");
		expect(bothStatusSpans[1]?.className).toContain("@max-sm/chat:hidden");
		expect(bothStatusSpans[2]?.className).toContain("@max-sm/chat:inline");

		// 3. Once the turn ends without confirming, it falls back to "From the next turn".
		rerender(
			renderClaude(false, {
				model: "claude-sonnet-5-6",
				effort: "low",
				inSession: true,
			}),
		);
		expect(screen.getByRole("status").textContent).toBe(
			t("agents.runtime.fromNextTurn"),
		);
	});

	it("uses the session's own catalog over an installed CLI catalog when confirming a Claude pick (#2718)", async () => {
		const sessionCatalog = [
			{
				value: "opus",
				resolvedModel: "claude-opus-5-5[1m]",
				displayName: "Pinned Opus",
				supportsEffort: true,
				supportedEffortLevels: ["high", "xhigh"],
			},
		];
		const installedCatalog = {
			models: [
				{
					value: "opus",
					resolvedModel: "claude-opus-5-6",
					displayName: "Installed Opus",
					supportsEffort: true,
					supportedEffortLevels: ["high", "xhigh"],
				},
			],
		};
		const launch = launchView({
			loaded: true,
			model: "opus",
			effort: "xhigh",
			permissionMode: "default",
		});
		const catalogSource = {
			key: "claude-local",
			profileId: "local",
			load: vi.fn(async () => installedCatalog),
		};
		render(
			<AgentLaunchSelectionControls
				runtime="chat"
				provider="claude"
				catalog={sessionCatalog}
				catalogSource={catalogSource}
				launch={launch}
				busy={false}
				turnRunning={false}
				turnSettings={{
					model: "claude-opus-5-5[1m]",
					effort: "xhigh",
					inSession: true,
				}}
			/>,
		);
		// Open the model menu so `discovered.catalog` loads a different `resolvedModel`.
		openSelect(screen.getByRole("combobox", { name: t("agents.chat.modelLabel") }));
		await screen.findByRole("option", { name: "Installed Opus" });
		// Confirmation must still consult the pinned session catalog and stay confirmed.
		expect(screen.queryByRole("status")).toBeNull();
	});

	it("returns effort to Auto without changing the other source fields", () => {
		const launch = launchView({
			loaded: true,
			model: "gpt-5.6-sol",
			effort: "ultra",
			permissionMode: "skip_permissions",
		});
		render(
			<AgentLaunchSelectionControls
				runtime="chat"
				provider="codex"
				catalog={codexModelCatalog}
				launch={launch}
				busy={false}
			/>,
		);

		openSelect(screen.getByRole("combobox", { name: t("agents.chat.effortLabel") }));
		fireEvent.click(screen.getByText(t("agents.quickDispatch.autoEffort")));

		const update = vi.mocked(launch.switchSelection).mock.calls[0]?.[0];
		if (typeof update !== "function") throw new Error("expected updater");
		expect(
			update({
				model: "gpt-5.6-sol",
				effort: "ultra",
				permissionMode: "skip_permissions",
			}),
		).toEqual({
			model: "gpt-5.6-sol",
			effort: null,
			permissionMode: "skip_permissions",
		});
	});

	it("treats the already selected launch value as a semantic no-op", () => {
		const launch = launchView({
			loaded: true,
			model: "gpt-5.6-sol",
			effort: "xhigh",
			permissionMode: "default",
		});
		render(
			<AgentLaunchSelectionControls
				runtime="chat"
				provider="codex"
				catalog={codexModelCatalog}
				launch={launch}
				busy={false}
			/>,
		);

		openSelect(screen.getByRole("combobox", { name: t("agents.chat.modelLabel") }));
		fireEvent.click(
			screen.getByRole("option", { name: "GPT-5.6 Sol" }),
		);

		expect(launch.switchSelection).not.toHaveBeenCalled();
	});

	it("shows a localized failure instead of a raw backend code", () => {
		const rawCode = "agent_runtime_structured_profile_unavailable";
		const dismissError = vi.fn();
		render(
			<AgentLaunchSelectionControls
				runtime="chat"
				provider="codex"
				catalog={codexModelCatalog}
				launch={launchView({ error: rawCode, dismissError })}
				busy={false}
			/>,
		);

		expect(screen.queryByText(rawCode)).toBeNull();
		expect(screen.getByTitle(rawCode).textContent).toBe(
			t("agents.runtime.pickFailed"),
		);
		// It is read whole: on its own line, not cut off beside the pills.
		expect(screen.getByTitle(rawCode).className).not.toContain("truncate");
		fireEvent.click(screen.getByRole("button", { name: t("common.close") }));
		expect(dismissError).toHaveBeenCalledOnce();
	});

	it("says a pick it refused for being busy wasn't made, wherever its pills were open (#2718)", async () => {
		const published: AgentLaunchSelectionPresentationV1[] = [];
		const latest = () => published[published.length - 1];
		const switchSelection = vi.fn(async () => ({ outcome: "applied" as const }));
		const launch = launchView({ loaded: true, model: "gpt-5.6-sol", effort: "high", selectionRevision: 1, switchSelection });
		const { rerender } = render(<Unlocked published={published} launch={launch} busy />);
		expect(latest()?.busy).toBe(true);
		const effort = () => screen.getByRole("combobox", { name: t("agents.chat.effortLabel") });
		const refusal = () => screen.queryByTitle(t("agents.runtime.busyRefusedDetail"));
		const pickMax = async () => {
			chooseSelectValue(effort(), "max");
			await act(async () => {});
		};

		await pickMax();
		expect(switchSelection).not.toHaveBeenCalled();
		expect(refusal()?.textContent).toBe(t("agents.runtime.busyRefused"));
		// It is in what the pane publishes, so every window that follows says so.
		expect(latest()).toMatchObject({
			error: t("agents.runtime.busyRefusedDetail"),
			errorMessage: t("agents.runtime.busyRefused"),
		});
		fireEvent.click(screen.getByRole("button", { name: t("common.close") }));
		await waitFor(() => expect(refusal()).toBeNull());
		// It covered no launch error of the pane's, so it dismisses none.
		expect(launch.dismissError).not.toHaveBeenCalled();

		// It stays until the next command, which runs once the pane is free.
		await pickMax();
		expect(refusal()).not.toBeNull();
		rerender(<Unlocked published={published} launch={launch} busy={false} />);
		expect(latest()).not.toHaveProperty("busy");
		expect(refusal()).not.toBeNull();
		await pickMax();
		expect(switchSelection).toHaveBeenCalledOnce();
		expect(refusal()).toBeNull();

		// A switch that lands from anywhere, such as `dure client pane act`,
		// ends it: it was about the selection before.
		rerender(<Unlocked published={published} launch={launch} busy />);
		await pickMax();
		expect(refusal()).not.toBeNull();
		rerender(<Unlocked published={published} launch={{ ...launch, selectionRevision: 2 }} busy />);
		expect(refusal()).toBeNull();

		// So does a launch error, which doesn't give the place back to it.
		const moved = { ...launch, selectionRevision: 2 };
		await pickMax();
		expect(refusal()).not.toBeNull();
		rerender(<Unlocked published={published} launch={{ ...moved, error: "backend refused" }} busy />);
		expect(refusal()).toBeNull();
		expect(screen.getByTitle("backend refused")).toBeTruthy();
		rerender(<Unlocked published={published} launch={moved} busy />);
		expect(refusal()).toBeNull();

		// And one refused for another runtime of the Agent isn't this one's.
		await pickMax();
		expect(refusal()).not.toBeNull();
		rerender(<Unlocked published={published} launch={{ ...moved, ownerKey: "fixture-runtime-2" }} busy />);
		expect(refusal()).toBeNull();
	});

	it("publishes a turn that holds the picks as busy, so the pills that follow lock too (#2718)", () => {
		const published: AgentLaunchSelectionPresentationV1[] = [];
		const latest = () => published[published.length - 1];
		const { rerender } = render(<Owner published={published} turnRunning={false} takesNextTurn={false} />);
		expect(latest()).not.toHaveProperty("busy");
		// A runtime that restarts for any pick takes none while a turn runs.
		rerender(<Owner published={published} turnRunning takesNextTurn={false} />);
		expect(latest()?.busy).toBe(true);
		// One that takes a pick from its next turn takes it during the turn.
		rerender(<Owner published={published} turnRunning takesNextTurn />);
		expect(latest()).not.toHaveProperty("busy");
	});

	it("closes every open menu when the owner gets busy, so no pick it would refuse is offered (#2718)", () => {
		const launch = launchView({ loaded: true, model: "gpt-5.6-sol", effort: "high" });
		const { rerender } = render(
			<AgentLaunchSelectionControls runtime="chat" provider="codex" launch={launch} catalog={codexModelCatalog} busy={false} />,
		);
		for (const label of ["agents.chat.modelLabel", "agents.chat.effortLabel", "agents.chat.permissionLabel"]) {
			openSelect(screen.getByRole("combobox", { name: t(label) }));
			expect(screen.queryAllByRole("option").length).toBeGreaterThan(0);
			rerender(
				<AgentLaunchSelectionControls runtime="chat" provider="codex" launch={launch} catalog={codexModelCatalog} busy />,
			);
			expect(screen.queryAllByRole("option")).toHaveLength(0);
			rerender(
				<AgentLaunchSelectionControls runtime="chat" provider="codex" launch={launch} catalog={codexModelCatalog} busy={false} />,
			);
		}
		expect(launch.switchSelection).not.toHaveBeenCalled();
	});

	it("keeps launch controls available beside a failed hydration retry", () => {
		const retryHydration = vi.fn();
		const launch = launchView({ hydrationError: true, retryHydration });
		render(
			<AgentLaunchSelectionControls
				runtime="chat"
				provider="claude"
				catalog={claudeModelCatalog}
				launch={launch}
				busy={false}
			/>,
		);

		expect(
			screen.getByText(t("agents.runtime.launchSelectionUnavailable")),
		).toBeTruthy();
		expect(
			screen.getByRole("combobox", { name: t("agents.chat.modelLabel") }),
		).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: t("common.retry") }));

		expect(retryHydration).toHaveBeenCalledOnce();
		expect(launch.switchSelection).not.toHaveBeenCalled();
	});

	it("explains an unsupported installed version and lets the person enter a model name", async () => {
		const switchSelection = vi.fn(async () => ({ outcome: "applied" as const }));
		const launch = launchView({
			loaded: true,
			model: null,
			effort: null,
			switchSelection,
		});
		const catalogSource = {
			key: "local:grok",
			load: vi.fn().mockRejectedValue(
				new DureBackendRequestError(
					"provider_catalog_version_unsupported",
					"older grok",
					{ kind: "operation", disposition: "terminal" },
				),
			),
		};
		render(
			<AgentLaunchSelectionControls
				runtime="terminal"
				provider="grok"
				launch={launch}
				catalogSource={catalogSource}
				busy={false}
			/>,
		);
		openSelect(screen.getByRole("combobox", { name: t("agents.chat.modelLabel") }));
		expect(
			await screen.findByText(
				t("agents.catalog.versionUnsupported", { provider: "Grok Build" }),
			),
		).toBeTruthy();
		fireEvent.click(
			screen.getByRole("option", { name: t("agents.catalog.enterModelName") }),
		);

		const input = await screen.findByRole("textbox", {
			name: t("agents.catalog.customModelTitle"),
		});
		fireEvent.change(input, { target: { value: "bad model!" } });
		fireEvent.click(screen.getByRole("button", { name: t("common.save") }));
		expect(
			screen.getByText(t("agents.catalog.customModelInvalid")),
		).toBeTruthy();
		expect(switchSelection).not.toHaveBeenCalled();

		fireEvent.change(input, { target: { value: "  grok-4.5  " } });
		fireEvent.click(screen.getByRole("button", { name: t("common.save") }));
		await waitFor(() => expect(switchSelection).toHaveBeenCalledOnce());
		const [update] = vi.mocked(launch.switchSelection).mock.calls[0];
		expect(
			update({ model: null, effort: "high", permissionMode: "default" }),
		).toEqual({ model: "grok-4.5", effort: null, permissionMode: "default" });
	});

	it("offers provider sign-in when the catalog reports a missing login without offering custom model entry", async () => {
		const launch = launchView({ loaded: true, model: null, effort: null });
		const catalogSource = {
			key: "local:grok",
			profileId: "local",
			load: vi.fn().mockRejectedValue(
				new DureBackendRequestError(
					"provider_catalog_not_signed_in",
					"not signed in",
					{ kind: "operation", disposition: "terminal" },
				),
			),
		};
		render(
			<AgentLaunchSelectionControls
				runtime="terminal"
				provider="grok"
				launch={launch}
				catalogSource={catalogSource}
				busy={false}
			/>,
		);
		openSelect(screen.getByRole("combobox", { name: t("agents.chat.modelLabel") }));
		expect(
			await screen.findByText(t("agents.catalog.notSignedIn")),
		).toBeTruthy();
		expect(
			screen.queryByRole("option", {
				name: t("agents.catalog.enterModelName"),
			}),
		).toBeNull();
		fireEvent.click(
			screen.getByRole("option", {
				name: t("agents.catalog.signInToProvider", { provider: "Grok Build" }),
			}),
		);
		expect(signInDialogOpenMock).toHaveBeenCalledOnce();
		expect(signInDialogOpenMock.mock.calls[0]?.[0]).toMatchObject({
			action: { kind: "command", command: "grok login" },
		});
	});
});
