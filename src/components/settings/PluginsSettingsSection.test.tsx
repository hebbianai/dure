// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	refreshPluginViewCatalog,
	resetPluginViewCatalogForTests,
	usePluginViewCatalog,
} from "@/components/plugins/usePluginViewCatalog";
import { currentLang, setLang, t } from "@/lib/i18n";
import type {
	DurePluginCatalogEntry,
	DurePluginCatalogOutcomeV2,
	DurePluginCatalogSnapshotV2,
	DurePluginSettingsSnapshot,
} from "@/lib/plugins/durePlugins";

const mocks = vi.hoisted(() => ({
	list: vi.fn(),
	get: vi.fn(),
	update: vi.fn(),
	permissionSnapshot: vi.fn(),
}));

vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	durePluginCatalogV2: mocks.list,
	durePluginSettingsGet: mocks.get,
	durePluginSettingsUpdate: mocks.update,
	durePluginPermissionSnapshot: mocks.permissionSnapshot,
}));

import { PluginsSettingsSection } from "@/components/settings/PluginsSettingsSection";
import { useStore } from "@/store";

const beadsEntry: DurePluginCatalogEntry = {
	manifest: {
		schema_version: 2,
		id: "dure.beads",
		publisher: "dure",
		version: "0.2.0",
		display_name: "Beads",
		description: {
			default:
				"The Beads package includes integration plugins for Codex and Claude Code.",
			translations: {
				ko: "Beads 패키지에는 Codex와 Claude Code 연동 플러그인이 함께 포함되어 있습니다.",
			},
		},
		host_api: { min_inclusive: 1, max_inclusive: 2 },
		agent_integrations: [
			{
				id: "dure.beads.codex",
				adapter: "codex",
				required: false,
				resource: "./agents/codex",
				selector: { plugin: "dure-beads", marketplace: "dure-bundled" },
			},
			{
				id: "dure.beads.claude",
				adapter: "claude",
				required: false,
				resource: "./agents/claude",
				selector: { plugin: "dure-beads", marketplace: "dure-bundled" },
			},
		],
	},
	compatibility: {
		status: "supported",
		negotiated_host_api_version: 2,
		contributions: [],
		ignored_optional_contributions: [],
		enabled_agent_integrations: ["dure.beads.codex", "dure.beads.claude"],
		ignored_optional_agent_integrations: [],
	},
	distribution: "bundled",
	installed: true,
	removable: false,
	settings_contribution: {
		target: {
			identity: {
				source_id: "dure.bundled",
				candidate_id: "dure.beads.bundled",
			},
			plugin_id: "dure.beads",
			version: "0.2.0",
			contribution_id: "dure.beads.settings",
		},
		contribution_id: "dure.beads.settings",
		schema: {
			schema_version: 1,
			settings: [
				{
					kind: "boolean",
					key: "notifications",
					title: { default: "Beads notifications" },
					description: { default: "Notification description" },
					scope: "user",
					default: true,
				},
				{
					kind: "boolean",
					key: "auto_claim",
					title: { default: "Auto claim" },
					description: { default: "Claim assigned workspace issues." },
					scope: "workspace",
					default: false,
				},
			],
		},
	},
	issue_tracker_contributions: [],
	view_contributions: [],
};

const beadsOutcome: DurePluginCatalogOutcomeV2 = {
	status: "available",
	identity: {
		source_id: "dure.bundled",
		candidate_id: "dure.beads.bundled",
	},
	entry: beadsEntry,
};

const userSettings: DurePluginSettingsSnapshot = {
	target: beadsEntry.settings_contribution!.target,
	scope: "user",
	scope_key: null,
	values: { notifications: true },
};

function snapshot(
	outcomes: DurePluginCatalogOutcomeV2[] = [beadsOutcome],
): DurePluginCatalogSnapshotV2 {
	return { schema_version: 2, outcomes };
}

function CatalogProbe() {
	const state = usePluginViewCatalog();
	return (
		<div>catalog consumers: {state.snapshot?.outcomes.length ?? "loading"}</div>
	);
}

describe("PluginsSettingsSection", () => {
	const previousLang = currentLang();
	let previousState: ReturnType<typeof useStore.getState>;

	beforeEach(() => {
		setLang("en");
		previousState = useStore.getState();
		useStore.setState({ focusCtx: null, projects: [] });
		mocks.list.mockReset();
		mocks.get.mockReset();
		mocks.update.mockReset();
		mocks.permissionSnapshot.mockReset();
	});

	afterEach(() => {
		cleanup();
		resetPluginViewCatalogForTests();
		useStore.setState(previousState);
		setLang(previousLang);
		vi.resetAllMocks();
	});

	it("renders a bundled plugin with integrations, compatibility, metadata, and no premature settings IPC", async () => {
		mocks.list.mockResolvedValue(snapshot());
		mocks.get.mockResolvedValue(userSettings);

		render(<PluginsSettingsSection />);

		expect(await screen.findByText("Beads")).toBeTruthy();
		expect(
			screen.getByText(
				`${t("common.installed")} · v0.2.0 · ${t("sidebar.plugins.builtIn")}`,
			),
		).toBeTruthy();
		expect(
			screen.getByText(
				"The Beads package includes integration plugins for Codex and Claude Code.",
			),
		).toBeTruthy();
		expect(screen.getByText("Codex · Claude Code")).toBeTruthy();
		expect(screen.getByText(t("sidebar.plugins.compatible"))).toBeTruthy();
		expect(
			screen.getByText(t("sidebar.plugins.builtInDescription")),
		).toBeTruthy();
		expect(mocks.get).not.toHaveBeenCalled();
	});

	it("preserves dure.core delegate-once workflow and user-installed external plugins accurately", async () => {
		const coreDelegate: DurePluginCatalogOutcomeV2 = {
			status: "available",
			identity: { source_id: "dure.bundled", candidate_id: "dure.core.bundled" },
			entry: {
				...beadsEntry,
				manifest: {
					...beadsEntry.manifest,
					id: "dure.core",
					display_name: "Dure Core",
					version: "0.1.0",
					description: { default: "Built-in delegation workflows." },
					agent_integrations: [],
				},
				compatibility: {
					status: "supported",
					negotiated_host_api_version: 2,
					contributions: [
						{
							family: "dure.workflows",
							id: "dure.core.delegate-once",
							family_api_version: 1,
							placement: "ui",
						},
					],
					ignored_optional_contributions: [],
					enabled_agent_integrations: [],
					ignored_optional_agent_integrations: [],
				},
				distribution: "bundled",
				installed: true,
				settings_contribution: null,
				workflow_contributions: [
					{
						contribution_id: "dure.core.delegate-once",
						workflow: {
							schema_version: 1,
							kind: "workflow.delegate_once",
							title: { default: "Delegate once" },
							description: { default: "Start a single worker delegation." },
						},
					},
				],
			},
		};
		const externalPlugin: DurePluginCatalogOutcomeV2 = {
			status: "available",
			identity: { source_id: "user.local", candidate_id: "acme.tracker" },
			entry: {
				...beadsEntry,
				manifest: {
					...beadsEntry.manifest,
					id: "acme.tracker",
					publisher: "acme",
					display_name: "Acme Tracker",
					version: "1.4.2",
					description: { default: "User-installed external tracker." },
					agent_integrations: [],
				},
				compatibility: {
					status: "supported",
					negotiated_host_api_version: 2,
					contributions: [],
					ignored_optional_contributions: [],
					enabled_agent_integrations: [],
					ignored_optional_agent_integrations: [],
				},
				distribution: "installed",
				installed: true,
				removable: true,
				settings_contribution: null,
			},
		};
		mocks.list.mockResolvedValue(snapshot([coreDelegate, externalPlugin]));

		render(<PluginsSettingsSection />);

		const coreCard = (await screen.findByText("Dure Core")).closest(
			'[data-plugin-id="dure.core"]',
		)!;
		const externalCard = screen
			.getByText("Acme Tracker")
			.closest('[data-plugin-id="acme.tracker"]')!;

		expect(coreCard.textContent).toContain(
			`${t("common.installed")} · v0.1.0 · ${t("sidebar.plugins.builtIn")}`,
		);
		expect(coreCard.textContent).toContain(
			t("sidebar.plugins.builtInDescription"),
		);

		expect(externalCard.textContent).toContain(
			`${t("common.installed")} · v1.4.2`,
		);
		expect(externalCard.textContent).not.toContain(
			t("sidebar.plugins.builtIn"),
		);
		expect(externalCard.textContent).not.toContain(
			t("sidebar.plugins.builtInDescription"),
		);
	});

	it("renders each plugin's own PluginMark and falls back to the package box icon", async () => {
		const beadsWithView: DurePluginCatalogOutcomeV2 = {
			...beadsOutcome,
			entry: {
				...beadsEntry,
				view_contributions: [
					{
						contribution_id: "dure.beads.views",
						views: {
							schema_version: 1,
							containers: [
								{
									id: "dure.beads.issues",
									location: "primary_sidebar",
									title: { default: "Beads" },
									icon: "list_todo",
								},
							],
							views: [],
						},
					},
				],
			},
		};
		const github: DurePluginCatalogOutcomeV2 = {
			status: "available",
			identity: {
				source_id: "dure.bundled",
				candidate_id: "dure.github.bundled",
			},
			entry: {
				...beadsEntry,
				manifest: {
					...beadsEntry.manifest,
					id: "dure.github",
					display_name: "GitHub",
				},
				settings_contribution: null,
				view_contributions: [
					{
						contribution_id: "dure.github.views",
						views: {
							schema_version: 1,
							containers: [
								{
									id: "dure.github.work",
									location: "primary_sidebar",
									title: { default: "GitHub" },
									icon: "github",
								},
							],
							views: [],
						},
					},
				],
			},
		};
		const core: DurePluginCatalogOutcomeV2 = {
			status: "available",
			identity: { source_id: "dure.bundled", candidate_id: "dure.core.bundled" },
			entry: {
				...beadsEntry,
				manifest: {
					...beadsEntry.manifest,
					id: "dure.core",
					display_name: "Dure Core",
				},
				settings_contribution: null,
				view_contributions: [],
			},
		};
		mocks.list.mockResolvedValue(snapshot([beadsWithView, github, core]));

		render(<PluginsSettingsSection />);

		await screen.findByText("Dure Core");
		const cardOf = (id: string) =>
			document.querySelector(`[data-plugin-id="${id}"]`) as HTMLElement;
		expect(
			cardOf("dure.github").querySelector("svg path")?.getAttribute("d"),
		).toMatch(/^M15 22v-4/);
		expect(
			cardOf("dure.beads").querySelector("svg")?.getAttribute("class"),
		).toContain("lucide-list-todo");
		expect(
			cardOf("dure.core").querySelector("svg")?.getAttribute("class"),
		).toContain("lucide-box");
	});

	it("filters catalog entries by search query and shows an empty state when nothing matches", async () => {
		const second: DurePluginCatalogOutcomeV2 = {
			status: "available",
			identity: { source_id: "dure.bundled", candidate_id: "dure.github" },
			entry: {
				...beadsEntry,
				manifest: {
					...beadsEntry.manifest,
					id: "dure.github",
					display_name: "GitHub",
					description: { default: "Pull requests and issues." },
				},
				settings_contribution: null,
			},
		};
		mocks.list.mockResolvedValue(snapshot([beadsOutcome, second]));

		render(<PluginsSettingsSection />);
		await screen.findByText("GitHub");

		const search = screen.getByPlaceholderText(t("sidebar.plugins.search"));
		fireEvent.change(search, { target: { value: "github" } });
		expect(screen.getByText("GitHub")).toBeTruthy();
		expect(screen.queryByText("Beads")).toBeNull();

		fireEvent.change(search, { target: { value: "does-not-exist" } });
		expect(screen.getByText(t("common.noResults"))).toBeTruthy();

		fireEvent.click(screen.getByRole("button", { name: t("common.clearSearch") }));
		expect(screen.getByText("Beads")).toBeTruthy();
		expect(screen.getByText("GitHub")).toBeTruthy();
	});

	it("shares one catalog request and publishes refresh to every consumer", async () => {
		mocks.list
			.mockResolvedValueOnce(snapshot())
			.mockResolvedValueOnce(snapshot([]));

		render(
			<>
				<PluginsSettingsSection />
				<CatalogProbe />
			</>,
		);

		expect(await screen.findByText("catalog consumers: 1")).toBeTruthy();
		expect(screen.getByText("Beads")).toBeTruthy();
		expect(mocks.list).toHaveBeenCalledTimes(1);

		fireEvent.click(screen.getByRole("button", { name: t("common.refresh") }));

		expect(await screen.findByText("catalog consumers: 0")).toBeTruthy();
		expect(await screen.findByText(t("common.noResults"))).toBeTruthy();
		expect(screen.queryByText("Beads")).toBeNull();
		expect(mocks.list).toHaveBeenCalledTimes(2);
	});

	it("recovers the shared catalog after a transient load failure", async () => {
		mocks.list
			.mockRejectedValueOnce(new Error("catalog offline"))
			.mockResolvedValueOnce(snapshot());

		render(<PluginsSettingsSection />);

		expect(await screen.findByText("Error: catalog offline")).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: t("common.refresh") }));

		expect(await screen.findByText("Beads")).toBeTruthy();
		expect(screen.queryByText("Error: catalog offline")).toBeNull();
		expect(mocks.list).toHaveBeenCalledTimes(2);
	});

	it("opens DurePluginSettingsDialog with workspace context from store and persists updates", async () => {
		const workspaceSettings: DurePluginSettingsSnapshot = {
			target: beadsEntry.settings_contribution!.target,
			scope: "workspace",
			scope_key: "local:local:proj-1",
			values: { auto_claim: false },
		};
		useStore.setState({
			focusCtx: { cwd: "/repo/subdir", label: "Repo", source: "local" },
			projects: [
				{
					id: "proj-1",
					name: "Repo",
					path: "/repo",
					kind: "local",
					isRepo: true,
				},
			],
		});
		mocks.list.mockResolvedValue(snapshot());
		mocks.permissionSnapshot.mockResolvedValue({
			schema_version: 1,
			workspace_root: "/repo",
			plugin_id: "dure.beads",
			profiles: [],
		});
		mocks.get.mockImplementation(async (_target, scope) =>
			scope === "workspace" ? workspaceSettings : userSettings,
		);
		mocks.update.mockImplementation(
			async (next: DurePluginSettingsSnapshot) => next,
		);

		render(<PluginsSettingsSection />);
		await screen.findByText("Beads");

		fireEvent.click(
			screen.getByRole("button", {
				name: `Beads · ${t("sidebar.plugins.settingsTitle")}`,
			}),
		);

		const toggle = await screen.findByRole("switch", {
			name: "Beads notifications",
		});
		await waitFor(() =>
			expect(toggle.getAttribute("data-state")).toBe("checked"),
		);
		expect(mocks.get).toHaveBeenCalledWith(
			beadsEntry.settings_contribution!.target,
			"user",
		);
		expect(mocks.get).toHaveBeenCalledWith(
			beadsEntry.settings_contribution!.target,
			"workspace",
			"local:local:proj-1",
			"/repo",
		);

		fireEvent.click(toggle);
		await waitFor(() =>
			expect(mocks.update).toHaveBeenCalledWith({
				...userSettings,
				values: { notifications: false },
			}),
		);
	});

	it("closes an open settings dialog instead of retargeting when the package contract changes", async () => {
		const nextEntry: DurePluginCatalogEntry = {
			...beadsEntry,
			manifest: { ...beadsEntry.manifest, version: "0.3.0" },
			settings_contribution: {
				...beadsEntry.settings_contribution!,
				target: {
					...beadsEntry.settings_contribution!.target,
					identity: {
						source_id: "dure.bundled",
						candidate_id: "dure.beads.next",
					},
					version: "0.3.0",
				},
			},
		};
		mocks.list
			.mockResolvedValueOnce(snapshot())
			.mockResolvedValueOnce(
				snapshot([
					{
						...beadsOutcome,
						identity: {
							source_id: "dure.bundled",
							candidate_id: "dure.beads.next",
						},
						entry: nextEntry,
					},
				]),
			);
		mocks.get.mockResolvedValue(userSettings);

		render(<PluginsSettingsSection />);
		await screen.findByText("Beads");
		fireEvent.click(
			screen.getByRole("button", {
				name: `Beads · ${t("sidebar.plugins.settingsTitle")}`,
			}),
		);
		expect(
			await screen.findByRole("dialog", {
				name: `Beads · ${t("sidebar.plugins.settingsTitle")}`,
			}),
		).toBeTruthy();

		await act(async () => {
			await refreshPluginViewCatalog();
		});

		expect(await screen.findByText(/v0\.3\.0/)).toBeTruthy();
		await waitFor(() =>
			expect(
				screen.queryByRole("dialog", {
					name: `Beads · ${t("sidebar.plugins.settingsTitle")}`,
				}),
			).toBeNull(),
		);
	});

	it("opens settings for a permission-only plugin without issuing settings schema IPC", async () => {
		const agentOnly: DurePluginCatalogEntry = {
			...beadsEntry,
			manifest: {
				...beadsEntry.manifest,
				id: "example.agent-only",
				publisher: "example",
				display_name: "Agent only",
				description: undefined,
			},
			settings_contribution: null,
		};
		mocks.list.mockResolvedValue(
			snapshot([
				{
					status: "available",
					identity: { source_id: "dure.bundled", candidate_id: "agent-only" },
					entry: agentOnly,
				},
			]),
		);

		render(<PluginsSettingsSection />);
		await screen.findByText("Agent only");
		fireEvent.click(
			screen.getByRole("button", {
				name: `Agent only · ${t("sidebar.plugins.settingsTitle")}`,
			}),
		);

		expect(
			await screen.findByRole("dialog", {
				name: `Agent only · ${t("sidebar.plugins.settingsTitle")}`,
			}),
		).toBeTruthy();
		expect(
			screen.getByText(t("sidebar.pluginSettings.noSettings")),
		).toBeTruthy();
		expect(mocks.get).not.toHaveBeenCalled();
	});

	it("renders rejected and conflict outcomes cleanly beside available plugins", async () => {
		mocks.list.mockResolvedValue(
			snapshot([
				beadsOutcome,
				{
					status: "rejected",
					identity: { source_id: "dure.installed", candidate_id: "broken" },
					manifest: {
						...beadsEntry.manifest,
						id: "example.broken",
						publisher: "example",
						display_name: "Broken package",
					},
					reason: {
						kind: "invalid_contribution",
						contribution_id: "example.broken.views",
						family: "dure.views",
					},
				},
				{
					status: "rejected",
					identity: { source_id: "dure.installed", candidate_id: "unreadable" },
					manifest: null,
					reason: { kind: "catalog_policy_unavailable" },
				},
				{
					status: "conflict",
					plugin_id: "example.duplicate",
					candidates: [
						{
							source_id: "dure.installed",
							candidate_id: "first",
							version: "1.0.0",
						},
						{
							source_id: "dure.installed",
							candidate_id: "second",
							version: "2.0.0",
						},
					],
				},
			]),
		);

		render(<PluginsSettingsSection />);

		expect(await screen.findByText("Beads")).toBeTruthy();
		expect(screen.getByText("Broken package")).toBeTruthy();
		expect(
			screen.getByText(t("sidebar.plugins.contributionLoadFailed")),
		).toBeTruthy();
		expect(
			screen.getByText("example.broken · dure.installed · broken"),
		).toBeTruthy();

		expect(screen.getByText("dure.installed · unreadable")).toBeTruthy();
		expect(
			screen.getByText(t("sidebar.plugins.sourcePolicyUnavailable")),
		).toBeTruthy();

		expect(screen.getByText("example.duplicate")).toBeTruthy();
		expect(screen.getByText(t("sidebar.plugins.duplicateTitle"))).toBeTruthy();
		expect(screen.getByText("dure.installed · first · v1.0.0")).toBeTruthy();
		expect(screen.getByText("dure.installed · second · v2.0.0")).toBeTruthy();
		expect(mocks.get).not.toHaveBeenCalled();
	});
});
