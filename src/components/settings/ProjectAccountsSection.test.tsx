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
import { afterEach, describe, expect, it, vi } from "vitest";
import { ProjectAccountsSection } from "@/components/settings/ProjectAccountsSection";
import type { ProjectAccountsPlaceState } from "@/components/settings/useProjectAccountsSettings";
import { t } from "@/lib/i18n";
import { PROJECT_ACCOUNTS_OTHER_APP_CODE } from "@/lib/ipc/dureProjectAccounts";
import {
	DEFAULT_ACCOUNT_ID,
	type SelectableProjectAccount,
} from "@/lib/settings/projectAccountsModel";

afterEach(cleanup);

const AVAILABLE: readonly SelectableProjectAccount[] = [
	{
		providerId: "claude",
		accountId: "work",
		label: "Work",
		providerIdentity: "u-work:org-1",
	},
	{
		providerId: "claude",
		accountId: "personal",
		label: "Personal",
		providerIdentity: "u-pers:org-2",
		status: { kind: "signed_out" as const, text: "signed out" },
	},
	{
		providerId: "codex",
		accountId: DEFAULT_ACCOUNT_ID,
		label: "System default",
		providerIdentity: "c-def:ws-1",
	},
];

function samplePlaces(): ProjectAccountsPlaceState[] {
	return [
		{
			profileId: "local",
			projects: [
				{
					projectId: "any-proj",
					projectName: "Any Project",
					restricted: false,
					accounts: [],
					outsideAgents: [],
				},
				{
					projectId: "chosen-proj",
					projectName: "Client App",
					restricted: true,
					accounts: [
						{ providerId: "claude", accountId: "work" },
						{ providerId: "claude", accountId: "personal" },
						{ providerId: "claude", accountId: "gone" },
					],
					outsideAgents: [
						{
							agentId: "a1",
							displayName: "Reviewer",
							providerId: "claude",
							accountId: "other",
						},
					],
				},
				{
					projectId: "empty-proj",
					projectName: "Locked Repo",
					restricted: true,
					accounts: [],
					outsideAgents: [],
				},
				{
					projectId: "bad-proj",
					projectName: "Broken Config",
					restricted: true,
					accounts: [],
					outsideAgents: [],
					unreadable: true,
				},
			],
			availableAccounts: AVAILABLE,
			loading: false,
		},
		{
			profileId: "build-box",
			server: { profileId: "build-box", name: "Build Box" },
			projects: [
				{
					projectId: "srv-proj",
					projectName: "Server API",
					restricted: false,
					accounts: [],
					outsideAgents: [],
				},
			],
			availableAccounts: AVAILABLE,
			loading: false,
		},
	];
}

describe("ProjectAccountsSection", () => {
	it("renders every row state and server sub-headings", () => {
		render(
			<ProjectAccountsSection
				places={samplePlaces()}
				mainWindow
				onSave={vi.fn()}
				onClear={vi.fn()}
			/>,
		);

		expect(screen.getByText(t("settings.projectAccounts.title"))).toBeTruthy();
		expect(screen.getByText(t("common.backend.thisComputer"))).toBeTruthy();
		expect(screen.getByText("Build Box")).toBeTruthy();

		// Any account
		expect(screen.getByText("Any Project")).toBeTruthy();
		expect(
			screen.getAllByText(t("settings.projectAccounts.anyAccount")).length,
		).toBeGreaterThanOrEqual(2);

		// Chosen + signed out + removed + outside agent
		expect(screen.getByText("Client App")).toBeTruthy();
		expect(screen.getByText("Work")).toBeTruthy();
		expect(
			screen.getByText(
				t("settings.projectAccounts.signedOutTag", { name: "Personal" }),
			),
		).toBeTruthy();
		expect(
			screen.getByText(
				t("settings.projectAccounts.removedTag", { name: "gone" }),
			),
		).toBeTruthy();
		expect(
			screen.getByText(
				t("settings.projectAccounts.outsideAgentsOne", {
					agents: "Reviewer (other)",
				}),
			),
		).toBeTruthy();

		// Empty restricted set
		expect(screen.getByText(t("settings.projectAccounts.empty"))).toBeTruthy();

		// Unreadable record uses one Change… button (no one-click Allow any account)
		expect(
			screen.getByText(t("settings.projectAccounts.unreadable")),
		).toBeTruthy();
		expect(
			screen.getAllByRole("button", {
				name: t("settings.projectAccounts.change"),
			}).length,
		).toBe(5);
	});

	it("opens the in-place editor, warns on empty list, and saves with providerIdentity", async () => {
		const onSave = vi.fn().mockResolvedValue(undefined);
		const onClear = vi.fn().mockResolvedValue(undefined);
		render(
			<ProjectAccountsSection
				places={[samplePlaces()[0]]}
				mainWindow
				onSave={onSave}
				onClear={onClear}
			/>,
		);

		// Open editor on "Any Project"
		const changeButtons = screen.getAllByRole("button", {
			name: t("settings.projectAccounts.change"),
		});
		fireEvent.click(changeButtons[0]);

		// Switch to "Only these accounts" with none selected -> prompts empty save confirm
		fireEvent.click(
			screen.getByLabelText(t("settings.projectAccounts.onlyThese")),
		);
		fireEvent.click(screen.getByRole("button", { name: t("common.save") }));
		expect(onSave).not.toHaveBeenCalled();
		expect(
			screen.getByRole("button", {
				name: t("settings.projectAccounts.emptySaveConfirm"),
			}),
		).toBeTruthy();

		// Check "Work" and save -> calls onSave with providerIdentity
		fireEvent.click(screen.getByLabelText("Work"));
		fireEvent.click(screen.getByRole("button", { name: t("common.save") }));
		await waitFor(() =>
			expect(onSave).toHaveBeenCalledWith(
				"local",
				"any-proj",
				[
					{
						providerId: "claude",
						accountId: "work",
						providerIdentity: "u-work:org-1",
					},
				],
				false,
			),
		);
	});

	it("shows main-window-only note and hides edit controls in secondary windows", () => {
		render(
			<ProjectAccountsSection
				places={[samplePlaces()[0]]}
				mainWindow={false}
				onSave={vi.fn()}
				onClear={vi.fn()}
			/>,
		);

		expect(
			screen.getByText(t("settings.projectAccounts.mainWindowOnly")),
		).toBeTruthy();
		expect(
			screen.queryByRole("button", {
				name: t("settings.projectAccounts.change"),
			}),
		).toBeNull();
	});

	it("offers Replace and save when a remote server goes by another app", async () => {
		const onSave = vi
			.fn()
			.mockRejectedValueOnce({ code: PROJECT_ACCOUNTS_OTHER_APP_CODE })
			.mockResolvedValueOnce(undefined);
		render(
			<ProjectAccountsSection
				places={[samplePlaces()[1]]}
				mainWindow
				initialEditingProjectId="srv-proj"
				onSave={onSave}
				onClear={vi.fn()}
			/>,
		);

		fireEvent.click(
			screen.getByLabelText(t("settings.projectAccounts.onlyThese")),
		);
		fireEvent.click(screen.getByLabelText("Work"));
		vi.useFakeTimers();
		try {
			await act(async () => {
				fireEvent.click(screen.getByRole("button", { name: t("common.save") }));
			});
			expect(screen.getByRole("status").textContent).toBe(
				t("settings.projectAccounts.otherApp", {
					server: "Build Box",
				}),
			);
			await act(async () => {
				await vi.advanceTimersByTimeAsync(600);
			});
			await act(async () => {
				fireEvent.click(
					screen.getByRole("button", {
						name: t("settings.projectAccounts.replaceAndSave"),
					}),
				);
			});
		} finally {
			vi.useRealTimers();
		}
		await waitFor(() =>
			expect(onSave).toHaveBeenLastCalledWith(
				"build-box",
				"srv-proj",
				[
					{
						providerId: "claude",
						accountId: "work",
						providerIdentity: "u-work:org-1",
					},
				],
				true,
			),
		);
	});

	it("leaves a re-signed slot unticked and keeps the saved identity when saving without choosing the new login (#4643)", async () => {
		const onSave = vi.fn().mockResolvedValue(undefined);
		render(
			<ProjectAccountsSection
				places={[
					{
						profileId: "local",
						projects: [
							{
								projectId: "resigned-proj",
								projectName: "Resigned Project",
								restricted: true,
								accounts: [
									{
										providerId: "claude",
										accountId: "work",
										providerIdentity: "u-old:org-old",
									},
								],
								outsideAgents: [],
							},
						],
						availableAccounts: AVAILABLE,
						loading: false,
					},
				]}
				mainWindow
				initialEditingProjectId="resigned-proj"
				onSave={onSave}
				onClear={vi.fn()}
			/>,
		);

		const liveBox = screen.getByLabelText("Work") as HTMLInputElement;
		expect(liveBox.checked).toBe(false);
		const removedBox = screen.getByLabelText(
			`Claude Code: ${t("settings.projectAccounts.removedTag", { name: "work" })}`,
		) as HTMLInputElement;
		expect(removedBox.checked).toBe(true);

		fireEvent.click(screen.getByRole("button", { name: t("common.save") }));
		await waitFor(() =>
			expect(onSave).toHaveBeenCalledWith(
				"local",
				"resigned-proj",
				[
					{
						providerId: "claude",
						accountId: "work",
						providerIdentity: "u-old:org-old",
					},
				],
				false,
			),
		);
	});

	it("preserves a saved providerIdentity when availableAccounts lacks identity readings (#4643)", async () => {
		const onSave = vi.fn().mockResolvedValue(undefined);
		render(
			<ProjectAccountsSection
				places={[
					{
						profileId: "local",
						projects: [
							{
								projectId: "fallback-proj",
								projectName: "Fallback Project",
								restricted: true,
								accounts: [
									{
										providerId: "claude",
										accountId: "work",
										providerIdentity: "u-work:org-1",
									},
								],
								outsideAgents: [],
							},
						],
						availableAccounts: [
							{ providerId: "claude", accountId: "work", label: "Work" },
							{
								providerId: "claude",
								accountId: "personal",
								label: "Personal",
							},
						],
						loading: false,
					},
				]}
				mainWindow
				initialEditingProjectId="fallback-proj"
				onSave={onSave}
				onClear={vi.fn()}
			/>,
		);

		fireEvent.click(screen.getByLabelText("Personal"));
		fireEvent.click(screen.getByRole("button", { name: t("common.save") }));
		await waitFor(() =>
			expect(onSave).toHaveBeenCalledWith(
				"local",
				"fallback-proj",
				[
					{
						providerId: "claude",
						accountId: "work",
						providerIdentity: "u-work:org-1",
					},
					{
						providerId: "claude",
						accountId: "personal",
					},
				],
				false,
			),
		);
	});

	it("shows loadFailed rows as not read and never allows saving or clearing them (#4643)", () => {
		render(
			<ProjectAccountsSection
				places={[
					{
						profileId: "local",
						projects: [
							{
								projectId: "unread-proj",
								projectName: "Unread Project",
								restricted: true,
								accounts: [],
								outsideAgents: [],
								loadFailed: true,
							},
						],
						availableAccounts: AVAILABLE,
						loading: false,
					},
				]}
				mainWindow
				initialEditingProjectId="unread-proj"
				onSave={vi.fn()}
				onClear={vi.fn()}
			/>,
		);

		expect(
			screen.getByText(t("settings.projectAccounts.loadFailed")),
		).toBeTruthy();
		expect(
			screen.queryByText(t("settings.projectAccounts.anyAccount")),
		).toBeNull();
		expect(
			screen.queryByRole("button", {
				name: t("settings.projectAccounts.change"),
			}),
		).toBeNull();
		expect(screen.queryByRole("button", { name: t("common.save") })).toBeNull();
	});
});

it("shows keeps only on capable backends and warns before saving over a project choice", async () => {
	const { setLang } = await import("@/lib/i18n");
	setLang("en");
	const place = samplePlaces()[0]!;
	const onKeep = vi.fn().mockResolvedValue(undefined);
	const view = render(
		<ProjectAccountsSection places={[place]} mainWindow onKeep={onKeep} />,
	);
	expect(screen.queryByText("Keep for projects…")).toBeNull();
	const places = [
		{
			...place,
			keeps: {
				records: [],
				unreadable: [],
				schedules: [
					{
						providerId: "claude",
						accountId: "work",
						projectId: "chosen-proj",
						name: "Nightly",
					},
				],
				agents: [],
			},
		},
	];
	view.rerender(
		<ProjectAccountsSection
			places={places}
			mainWindow={false}
			onKeep={onKeep}
		/>,
	);
	expect(screen.queryByText("Keep for projects…")).toBeNull();
	view.rerender(
		<ProjectAccountsSection places={places} mainWindow onKeep={onKeep} />,
	);
	fireEvent.click(screen.getAllByText("Keep for projects…")[0]!);
	fireEvent.click(screen.getByRole("checkbox", { name: "Any Project" }));
	fireEvent.click(screen.getByRole("button", { name: "Save" }));
	expect(onKeep).not.toHaveBeenCalled();
	expect(
		screen.getByText(
			/Client App's accounts include Work\. While Work is kept for Any Project, Client App's agents can't use it\./,
		),
	).toBeTruthy();
	expect(
		screen.getByText(
			"These schedules start on Work and won't run: Nightly. Choose another account for them.",
		),
	).toBeTruthy();
	fireEvent.click(screen.getByRole("button", { name: "Save" }));
	await waitFor(() =>
		expect(onKeep).toHaveBeenCalledWith(
			"local",
			expect.objectContaining({ accountId: "work" }),
			["any-proj"],
			false,
		),
	);
});

it("does not replace another app's key until a second answer when taking back a keep", async () => {
	const place = {
		...samplePlaces()[1]!,
		keeps: {
			records: [{ account: AVAILABLE[0]!, projectIds: ["srv-proj"] }],
			agents: [],
			schedules: [],
			unreadable: [],
		},
	};
	const onKeep = vi
		.fn()
		.mockRejectedValueOnce({ code: PROJECT_ACCOUNTS_OTHER_APP_CODE })
		.mockResolvedValueOnce(undefined);
	render(
		<ProjectAccountsSection places={[place]} mainWindow onKeep={onKeep} />,
	);
	expect(
		screen.getByText(
			t("settings.accountKeep.state", { projects: "Server API" }),
		),
	).toBeTruthy();
	fireEvent.click(screen.getAllByText(t("settings.accountKeep.button"))[0]!);
	fireEvent.click(screen.getByRole("checkbox", { name: "Server API" }));
	vi.useFakeTimers();
	try {
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: t("common.save") }));
		});
		expect(screen.getByRole("status").textContent).toBe(
			t("settings.projectAccounts.otherApp", { server: "Build Box" }),
		);
		expect(onKeep).toHaveBeenCalledExactlyOnceWith(
			"build-box",
			AVAILABLE[0],
			[],
			false,
		);
		await act(async () => {
			await vi.advanceTimersByTimeAsync(600);
		});
		await act(async () => {
			fireEvent.click(
				screen.getByRole("button", {
					name: t("settings.projectAccounts.replaceAndSave"),
				}),
			);
		});
		expect(onKeep).toHaveBeenLastCalledWith(
			"build-box",
			AVAILABLE[0],
			[],
			true,
		);
	} finally {
		vi.useRealTimers();
	}
});

it("keeps a removed account editable and preserves it when the project set is saved", async () => {
	const { setLang } = await import("@/lib/i18n");
	setLang("en");
	const base = samplePlaces()[0]!;
	const account = { providerId: "claude", accountId: "forgotten" };
	const place = {
		...base,
		projects: base.projects.map((p) =>
			p.projectId === "chosen-proj" ? { ...p, accounts: [account] } : p,
		),
		keeps: {
			records: [{ account, projectIds: ["any-proj"] }],
			agents: [],
			schedules: [],
			unreadable: [],
		},
	};
	const onSave = vi.fn().mockResolvedValue(undefined);
	const onKeep = vi.fn().mockResolvedValue(undefined);
	render(
		<ProjectAccountsSection
			places={[place]}
			mainWindow
			initialEditingProjectId="chosen-proj"
			onSave={onSave}
			onKeep={onKeep}
		/>,
	);
	expect(screen.getByText("forgotten is kept for Any Project.")).toBeTruthy();
	fireEvent.click(screen.getByRole("button", { name: "Save" }));
	await waitFor(() =>
		expect(onSave).toHaveBeenCalledWith(
			"local",
			"chosen-proj",
			[account],
			false,
		),
	);
	expect(screen.getByText("Kept for Any Project")).toBeTruthy();
	fireEvent.click(screen.getAllByText("Keep for projects…").slice(-1)[0]!);
	fireEvent.click(screen.getByRole("checkbox", { name: "Any Project" }));
	fireEvent.click(screen.getByRole("button", { name: "Save" }));
	await waitFor(() =>
		expect(onKeep).toHaveBeenCalledWith("local", account, [], false),
	);
});

it("names the account whose keep can't be read and lets the person clear it", async () => {
	const { setLang } = await import("@/lib/i18n");
	setLang("en");
	const place = {
		...samplePlaces()[0]!,
		keeps: {
			records: [],
			agents: [],
			schedules: [],
			unreadable: [
				{
					fileName: "3f9a.json",
					error: "corrupt",
					account: { providerId: "claude", accountId: "work" },
				},
			],
		},
	};
	const onKeep = vi.fn().mockResolvedValue(undefined);
	render(
		<ProjectAccountsSection places={[place]} mainWindow onKeep={onKeep} />,
	);
	const line = screen.getByText(
		"Dure can't read which projects Work is kept for, so no agent moves onto it by itself. Choose them again.",
	);
	expect(screen.queryByText(/3f9a/)).toBeNull();
	const row = line.closest<HTMLElement>("[data-slot=account-keep]")!;
	expect(within(row).queryByText("Keep for projects…")).toBeNull();
	fireEvent.click(within(row).getByText("Choose again…"));
	fireEvent.click(within(row).getByRole("button", { name: "Save" }));
	await waitFor(() =>
		expect(onKeep).toHaveBeenCalledWith(
			"local",
			expect.objectContaining({ accountId: "work" }),
			[],
			false,
		),
	);
});
