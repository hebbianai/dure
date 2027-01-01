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
import { AgentMenuEntry } from "./AgentMenuEntry";
import { DropdownMenu, DropdownMenuTrigger, DropdownMenuContent } from "@/components/ui/dropdown-menu";
import { AgentProjectMove } from "@/components/agents/AgentProjectMove";
import { t } from "@/lib/i18n";
import {
	PROJECT_ACCOUNTS_MOVE_WIDENS_CODE,
	PROJECT_ACCOUNTS_NOT_ALLOWED_CODE,
} from "@/lib/ipc/dureProjectAccounts";
import * as dureProjectAccounts from "@/lib/ipc/dureProjectAccounts";
import * as windows from "@/lib/workspace/window/windows";
import {
	AgentSessionWindowCommandError,
	agentSessionWindowCommandRefusal,
} from "@/lib/workspace/window/agentSessionWindowCommandRefusal";

const f = vi.hoisted(() => ({
	prepare: vi.fn(),
	preview: vi.fn(),
	apply: vi.fn(),
	status: vi.fn(),
	repair: vi.fn(),
}));
// The dialog runs every step through the port its surface passes; the pane's
// local port and the large window's bridge port are covered by their own tests.
const port = { prepare: f.prepare };
vi.mock("@/components/ui/select-field", () => ({
	SelectField: ({
		value,
		onValueChange,
		children,
		disabled,
		...props
	}: {
		value: string;
		onValueChange(value: string): void;
		children: React.ReactNode;
		disabled: boolean;
		"aria-label": string;
	}) => (
		<select
			aria-label={props["aria-label"]}
			value={value}
			disabled={disabled}
			onChange={(e) => onValueChange(e.target.value)}
		>
			<option value="" />
			{children}
		</select>
	),
	SelectOption: ({
		value,
		children,
	}: {
		value: string;
		children: React.ReactNode;
	}) => <option value={value}>{children}</option>,
}));
const plan = {
	workspaceMove: {
		sourceWorkspace: { rootPath: "/old" },
		targetProject: { projectId: "new" },
		targetWorkspace: { rootPath: "/new" },
	},
};
beforeEach(() => {
	vi.clearAllMocks();
	f.prepare.mockResolvedValue({
		projects: [{ id: "new", displayName: "New" }],
		complete: true,
		preview: f.preview,
		apply: f.apply,
		status: f.status,
		repair: f.repair,
	});
	f.preview.mockResolvedValue(plan);
	f.apply.mockResolvedValue(undefined);
	f.repair.mockResolvedValue(undefined);
});
afterEach(cleanup);
async function preview() {
	render(<AgentProjectMove port={port} />);
	fireEvent.click(
		screen.getByRole("button", { name: t("agents.projectMove.title") }),
	);
	await screen.findByRole("option", { name: "New" });
	fireEvent.change(screen.getByRole("combobox"), { target: { value: "new" } });
	fireEvent.click(
		screen.getByRole("button", { name: t("agents.projectMove.preview") }),
	);
	await screen.findByText("/new");
}
describe("a move that can't work whatever its destination (#3893)", () => {
	const VERSION = "agent_project_move_provider_version_unsupported";
	const entry = () =>
		screen.getByRole("button", {
			name: t("agents.projectMove.title"),
		}) as HTMLButtonElement;
	const refused = () => entry().getAttribute("aria-disabled") === "true";

	it("asks as the pointer reaches the entry, then says why and opens nothing", async () => {
		const readRefusal = vi.fn().mockResolvedValue(VERSION);
		render(<AgentProjectMove port={port} readRefusal={readRefusal} />);
		expect(readRefusal).not.toHaveBeenCalled();
		fireEvent.pointerEnter(entry());
		await waitFor(() => expect(refused()).toBe(true));
		fireEvent.pointerMove(entry());
		expect((await screen.findByRole("tooltip")).textContent).toBe(
			t("agents.projectMove.versionRequired"),
		);
		fireEvent.click(entry());
		expect(f.prepare).not.toHaveBeenCalled();
		expect(screen.queryByRole("dialog")).toBeNull();
	});

	it("keeps the keyboard's focus, and offers the move again once the backend gives no reason", async () => {
		const readRefusal = vi
			.fn()
			.mockResolvedValueOnce(VERSION)
			.mockResolvedValue(null);
		render(<AgentProjectMove port={port} readRefusal={readRefusal} />);
		act(() => entry().focus());
		await waitFor(() => expect(refused()).toBe(true));
		expect(document.activeElement).toBe(entry());
		act(() => entry().blur());
		act(() => entry().focus());
		await waitFor(() => expect(refused()).toBe(false));
	});

	it("keeps the caller's own reason and doesn't ask while it is disabled", () => {
		const readRefusal = vi.fn();
		render(
			<AgentProjectMove
				port={port}
				disabled
				disabledTitle="source pane missing"
				readRefusal={readRefusal}
			/>,
		);
		fireEvent.pointerEnter(entry());
		expect(readRefusal).not.toHaveBeenCalled();
		focusByKeyboard(entry());
		expect(readRefusal).not.toHaveBeenCalled();
		expect(screen.getByRole("tooltip").textContent).toBe("source pane missing");
	});
});
describe("a preview refused for the Claude Code version (#3893)", () => {
	const confirm = () =>
		screen.getByRole("button", {
			name: t("agents.projectMove.preview"),
		}) as HTMLButtonElement;
	async function refusedPreview(code: string, details?: object) {
		f.preview.mockRejectedValue(
			Object.assign(new Error(code), { code, details }),
		);
		f.prepare.mockResolvedValue({
			projects: [
				{ id: "new", displayName: "New" },
				{ id: "other", displayName: "Other" },
			],
			complete: true,
			preview: f.preview,
		});
		render(<AgentProjectMove port={port} />);
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.projectMove.title") }),
		);
		await screen.findByRole("option", { name: "New" });
		fireEvent.change(screen.getByRole("combobox"), {
			target: { value: "new" },
		});
		fireEvent.click(confirm());
	}

	it("states an unsupported version as a limit, with no preview to try, whatever the destination", async () => {
		await refusedPreview("agent_project_move_provider_version_unsupported");
		const words = t("agents.projectMove.versionRequired");
		expect((await screen.findByRole("status")).textContent).toBe(words);
		expect(screen.queryByRole("alert")).toBeNull();
		expect(confirm().disabled).toBe(true);
		fireEvent.change(screen.getByRole("combobox"), {
			target: { value: "other" },
		});
		expect(screen.getByRole("status").textContent).toBe(words);
		expect(confirm().disabled).toBe(true);
	});

	it("says a version it couldn't check as an error, and lets the preview be tried again", async () => {
		await refusedPreview("agent_project_move_provider_version_unavailable");
		expect((await screen.findByRole("alert")).textContent).toBe(
			t("agents.projectMove.versionUnchecked"),
		);
		expect(confirm().disabled).toBe(false);
		fireEvent.click(confirm());
		await waitFor(() => expect(f.preview).toHaveBeenCalledTimes(2));
	});

	it.each([
		["1a2b3c4d", "agents.projectMove.backgroundSessionStop", ["stop 1a2b3c4d"]],
		[
			undefined,
			"agents.projectMove.backgroundSession",
			["agents --json --all", "stop <ID>"],
		],
	])("states a background session (%s) as something to end, with its commands to copy", async (backgroundSessionId, words, commands) => {
		await refusedPreview("agent_project_move_background_session", {
			backgroundSessionId,
			accountFolder: "/home/ada/accounts/claude-ada",
			agentFolder: "my-project",
		});
		expect((await screen.findByRole("status")).textContent).toBe(
			t(words, { folder: "my-project" }),
		);
		expect(screen.queryByRole("alert")).toBeNull();
		for (const rest of commands) {
			const command = `CLAUDE_CONFIG_DIR=/home/ada/accounts/claude-ada claude ${rest}`;
			expect(
				screen.getByRole("button", {
					name: t("onboarding.checklist.copyCommand", { command }),
				}).textContent,
			).toBe(command);
		}
		expect(confirm().disabled).toBe(false);
	});
});
describe("project move confirmation", () => {
	it("requires a separate confirmation after displaying the exact folders", async () => {
		await preview();
		expect(f.apply).not.toHaveBeenCalled();
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.projectMove.confirm") }),
		);
		await waitFor(() => expect(f.apply).toHaveBeenCalledWith(plan));
	});
	it("says what a move the backend already admitted waits on, and keeps its plan (#2662)", async () => {
		f.apply.mockRejectedValue(
			Object.assign(new Error("provider_credential_profile_unavailable"), {
				code: "provider_credential_profile_unavailable",
				details: { pendingCheck: "provider_account_login_exposed" },
			}),
		);
		await preview();
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.projectMove.confirm") }),
		);
		await screen.findByText(
			t("agents.projectMove.underWay", {
				project: "New",
				pending: t("agents.accountPending.loginExposed"),
			}),
		);
		expect(
			screen.queryByText(
				t("agents.projectMove.unconfirmed", { project: "New" }),
			),
		).toBeNull();
		expect(screen.queryByRole("alert")).toBeNull();
		// It isn't applied again; the plan stays, with its status check.
		expect(
			(
				screen.getByRole("button", {
					name: t("agents.projectMove.confirm"),
				}) as HTMLButtonElement
			).disabled,
		).toBe(true);
		expect(screen.getByText("/new")).toBeTruthy();
		expect(
			screen.getByRole("button", { name: t("agents.projectMove.status") }),
		).toBeTruthy();
		expect(f.preview).toHaveBeenCalledOnce();
		// A status check that finds it still under way keeps saying so.
		f.status.mockResolvedValue("under_way");
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.projectMove.status") }),
		);
		await waitFor(() => expect(f.status).toHaveBeenCalledOnce());
		await screen.findByText(
			t("agents.projectMove.underWay", {
				project: "New",
				pending: t("agents.accountPending.loginExposed"),
			}),
		);
		expect(
			screen.queryByText(
				t("agents.projectMove.unconfirmed", { project: "New" }),
			),
		).toBeNull();
	});
	it("says a move a status check finds still driven is under way, and doesn't apply it again (#2662)", async () => {
		f.apply.mockRejectedValue(new Error("response lost"));
		f.status.mockResolvedValue("under_way");
		await preview();
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.projectMove.confirm") }),
		);
		await screen.findByText(
			t("agents.projectMove.unconfirmed", { project: "New" }),
		);
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.projectMove.status") }),
		);
		await screen.findByText(
			t("agents.projectMove.underWay", {
				project: "New",
				pending: t("agents.changeUnderWay.keepsTrying"),
			}),
		);
		expect(
			(
				screen.getByRole("button", {
					name: t("agents.projectMove.confirm"),
				}) as HTMLButtonElement
			).disabled,
		).toBe(true);
		expect(f.apply).toHaveBeenCalledOnce();
	});
	it("retains an uncertain plan and offers repair only after an exact status check", async () => {
		f.apply.mockRejectedValue(new Error("response lost"));
		f.status.mockResolvedValue("repair_required");
		await preview();
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.projectMove.confirm") }),
		);
		await screen.findByText(
			t("agents.projectMove.unconfirmed", { project: "New" }),
		);
		expect(f.preview).toHaveBeenCalledOnce();
		expect(
			screen.queryByRole("button", { name: t("agents.projectMove.repair") }),
		).toBeNull();
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.projectMove.status") }),
		);
		fireEvent.click(
			await screen.findByRole("button", {
				name: t("agents.projectMove.repair"),
			}),
		);
		await waitFor(() => expect(f.repair).toHaveBeenCalledWith(plan));
	});
});

it("recovers durable repair controls after the pane remounts without another preview", async () => {
	await preview();
	cleanup();
	f.prepare.mockResolvedValue({
		projects: [],
		complete: true,
		recoveredPlan: plan,
		recoveredStatus: "repair_required",
		preview: f.preview,
		apply: f.apply,
		status: f.status,
		repair: f.repair,
	});
	render(<AgentProjectMove port={port} />);
	fireEvent.click(
		screen.getByRole("button", { name: t("agents.projectMove.title") }),
	);
	fireEvent.click(
		await screen.findByRole("button", { name: t("agents.projectMove.repair") }),
	);
	await waitFor(() => expect(f.repair).toHaveBeenCalledWith(plan));
	expect(f.preview).toHaveBeenCalledOnce();
});
it("says a working conversation must finish before it can move", async () => {
	f.preview.mockRejectedValueOnce(
		Object.assign(new Error("busy"), { code: "agent_runtime_source_busy" }),
	);
	render(<AgentProjectMove port={port} />);
	fireEvent.click(
		screen.getByRole("button", { name: t("agents.projectMove.title") }),
	);
	await screen.findByRole("option", { name: "New" });
	fireEvent.change(screen.getByRole("combobox"), { target: { value: "new" } });
	fireEvent.click(
		screen.getByRole("button", { name: t("agents.projectMove.preview") }),
	);
	await screen.findByText(t("agents.projectMove.sourceBusy"));
	expect(screen.queryByText(t("agents.projectMove.failed"))).toBeNull();
	fireEvent.click(screen.getByRole("button", { name: t("common.retry") }));
	await waitFor(() => expect(f.prepare).toHaveBeenCalledTimes(2));
	expect(screen.queryByText(t("agents.projectMove.sourceBusy"))).toBeNull();
	expect(f.apply).not.toHaveBeenCalled();
});

/** The backend's refusal of an apply after which the Agent's runtime read as
 * it was: nothing started (`prepareAgentProjectMove`). */
const startedNothing = (code: string) =>
	Object.assign(new Error(code), { code, submitted: false as const });
const kept = (reasonCode: string) =>
	Object.assign(new Error("agent_runtime_source_retained"), {
		code: "agent_runtime_source_retained",
		details: { reasonCode },
	});
it.each([
	[
		"its own login",
		kept("managed_provider_credential_stale"),
		() =>
			t("agents.projectMove.loginRefused", {
				reason: t("agents.runtime.keptLogin.stale"),
			}),
	],
	[
		"its own login, from the Agent's large window",
		// What the large window rejects with once the refusal crossed.
		new AgentSessionWindowCommandError(
			"agent_runtime_source_retained",
			agentSessionWindowCommandRefusal(
				kept("codex_app_server_credential_unavailable"),
			),
		),
		() =>
			t("agents.projectMove.loginRefused", {
				reason: t("agents.runtime.keptLogin.signedOut"),
			}),
	],
	[
		"a stop that found it busy",
		kept("agent_working"),
		() => t("agents.projectMove.sourceBusy"),
	],
	[
		"its own login, refused while the runtime read as it was",
		startedNothing("provider_credential_profile_unavailable"),
		() =>
			t("agents.projectMove.loginRefused", {
				reason: t("agents.runtime.keptLogin.unavailable"),
			}),
	],
	[
		"the same, from the Agent's large window",
		new AgentSessionWindowCommandError(
			"provider_credential_profile_unavailable",
			agentSessionWindowCommandRefusal(
				startedNothing("provider_credential_profile_unavailable"),
			),
		),
		() =>
			t("agents.projectMove.loginRefused", {
				reason: t("agents.runtime.keptLogin.unavailable"),
			}),
	],
])(
	"says why a move kept the conversation where it was: %s (#2662)",
	async (_case, refusal, message) => {
		f.apply.mockRejectedValueOnce(refusal);
		await preview();
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.projectMove.confirm") }),
		);
		expect((await screen.findByRole("alert")).textContent).toBe(message());
		// Nothing moved, so the dialog starts over instead of offering a repair.
		expect(
			screen.queryByText(
				t("agents.projectMove.unconfirmed", { project: "New" }),
			),
		).toBeNull();
		// The chosen project still reads, held until the move is prepared again.
		const select = screen.getByRole("combobox") as HTMLSelectElement;
		expect(select.disabled).toBe(true);
		expect(select.selectedOptions[0]?.textContent).toBe("New");
		expect(
			screen.getByRole("button", { name: t("common.retry") }),
		).toBeTruthy();
		expect(f.apply).toHaveBeenCalledOnce();
	},
);

it("names the agent's own login when the move is refused before anything stops (#2662)", async () => {
	f.preview.mockRejectedValueOnce(
		Object.assign(new Error("provider_credential_profile_unavailable"), {
			code: "provider_credential_profile_unavailable",
		}),
	);
	render(<AgentProjectMove port={port} />);
	fireEvent.click(
		screen.getByRole("button", { name: t("agents.projectMove.title") }),
	);
	await screen.findByRole("option", { name: "New" });
	fireEvent.change(screen.getByRole("combobox"), { target: { value: "new" } });
	fireEvent.click(
		screen.getByRole("button", { name: t("agents.projectMove.preview") }),
	);
	expect((await screen.findByRole("alert")).textContent).toBe(
		t("agents.projectMove.loginRefused", {
			reason: t("agents.runtime.keptLogin.unavailable"),
		}),
	);
	// Once the folder is back, the same preview runs again.
	fireEvent.click(
		screen.getByRole("button", { name: t("agents.projectMove.preview") }),
	);
	await screen.findByText("/new");
	expect(f.prepare).toHaveBeenCalledOnce();
	expect(f.apply).not.toHaveBeenCalled();
});

it("lets a person choose again when the chosen project is gone (#2662)", async () => {
	f.preview.mockRejectedValueOnce(
		Object.assign(new Error("agent_project_move_project_not_registered"), {
			code: "agent_project_move_project_not_registered",
		}),
	);
	render(<AgentProjectMove port={port} />);
	fireEvent.click(
		screen.getByRole("button", { name: t("agents.projectMove.title") }),
	);
	await screen.findByRole("option", { name: "New" });
	fireEvent.change(screen.getByRole("combobox"), { target: { value: "new" } });
	fireEvent.click(
		screen.getByRole("button", { name: t("agents.projectMove.preview") }),
	);
	expect(
		await screen.findByText(t("agents.projectMove.projectNotRegistered")),
	).toBeTruthy();
	// Found first, so a missing Retry leaves no answer queued for later tests.
	const retry = screen.getByRole("button", { name: t("common.retry") });
	f.prepare.mockResolvedValueOnce({
		projects: [{ id: "other", displayName: "Other" }],
		complete: true,
		preview: f.preview,
		apply: f.apply,
		status: f.status,
		repair: f.repair,
	});
	fireEvent.click(retry);
	await screen.findByRole("option", { name: "Other" });
	expect((screen.getByRole("combobox") as HTMLSelectElement).value).toBe("");
	expect(
		(
			screen.getByRole("button", {
				name: t("agents.projectMove.preview"),
			}) as HTMLButtonElement
		).disabled,
	).toBe(true);
	expect(f.preview).toHaveBeenCalledOnce();
});

it("keeps the exact plan when an apply's refusal has no confirmed outcome (#2662)", async () => {
	f.apply.mockRejectedValueOnce(
		Object.assign(new Error("agent_project_move_source_unavailable"), {
			code: "agent_project_move_source_unavailable",
		}),
	);
	await preview();
	fireEvent.click(
		screen.getByRole("button", { name: t("agents.projectMove.confirm") }),
	);
	expect(
		await screen.findByText(
			t("agents.projectMove.unconfirmed", { project: "New" }),
		),
	).toBeTruthy();
	expect(screen.getByText("/new")).toBeTruthy();
	expect(
		screen.getByRole("button", { name: t("agents.projectMove.status") }),
	).toBeTruthy();
	expect(f.prepare).toHaveBeenCalledOnce();
});

it("refreshes a locally stale preparation without closing the dialog", async () => {
	f.preview.mockRejectedValueOnce(
		Object.assign(new Error("client_project_move_preview_stale"), {
			code: "client_project_move_preview_stale",
			submitted: false,
		}),
	);
	render(<AgentProjectMove port={port} />);
	fireEvent.click(
		screen.getByRole("button", { name: t("agents.projectMove.title") }),
	);
	await screen.findByRole("option", { name: "New" });
	fireEvent.change(screen.getByRole("combobox"), { target: { value: "new" } });
	fireEvent.click(
		screen.getByRole("button", { name: t("agents.projectMove.preview") }),
	);
	fireEvent.click(
		await screen.findByRole("button", { name: t("common.retry") }),
	);
	await waitFor(() => expect(f.prepare).toHaveBeenCalledTimes(2));
	fireEvent.click(
		screen.getByRole("button", { name: t("agents.projectMove.preview") }),
	);
	await screen.findByText("/new");
	expect(f.apply).not.toHaveBeenCalled();
});

it("keeps Retry usable after a local repair refusal", async () => {
	f.prepare.mockResolvedValue({
		projects: [],
		complete: true,
		recoveredPlan: plan,
		recoveredStatus: "repair_required",
		preview: f.preview,
		apply: f.apply,
		status: f.status,
		repair: f.repair,
	});
	f.repair.mockRejectedValueOnce(
		Object.assign(new Error("client_project_move_pending_input"), {
			code: "client_project_move_pending_input",
			submitted: false,
		}),
	);
	render(<AgentProjectMove port={port} />);
	fireEvent.click(
		screen.getByRole("button", { name: t("agents.projectMove.title") }),
	);
	fireEvent.click(
		await screen.findByRole("button", { name: t("agents.projectMove.repair") }),
	);
	const retry = await screen.findByRole("button", { name: t("common.retry") });
	expect((retry as HTMLButtonElement).disabled).toBe(false);
	fireEvent.click(retry);
	await waitFor(() => expect(f.prepare).toHaveBeenCalledTimes(2));
	expect(f.apply).not.toHaveBeenCalled();
	expect(f.preview).not.toHaveBeenCalled();
});

it.each(["apply", "status", "repair"])(
	"prepares a fresh move after confirmed %s without remounting the Chat pane",
	async (completion) => {
		if (completion !== "apply")
			f.apply.mockRejectedValueOnce(new Error("response lost"));
		f.status.mockResolvedValue(
			completion === "repair" ? "repair_required" : "completed",
		);
		await preview();
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.projectMove.confirm") }),
		);
		if (completion !== "apply") {
			await screen.findByText(
				t("agents.projectMove.unconfirmed", { project: "New" }),
			);
			fireEvent.click(
				screen.getByRole("button", { name: t("agents.projectMove.status") }),
			);
			if (completion === "repair")
				fireEvent.click(
					await screen.findByRole("button", {
						name: t("agents.projectMove.repair"),
					}),
				);
		}
		await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.projectMove.title") }),
		);
		await waitFor(() => expect(f.prepare).toHaveBeenCalledTimes(2));
		expect(screen.queryByText("/new")).toBeNull();
		expect(
			screen.getByRole("button", { name: t("agents.projectMove.preview") }),
		).toBeTruthy();
	},
);

it("confirms in place and authorizes manual override when project move widens or leaves allowed accounts (#4643)", async () => {
	const mainSpy = vi.spyOn(windows, "isMainWindow").mockReturnValue(true);
	const runSpy = vi
		.spyOn(dureProjectAccounts, "runWithManualMoveOverride")
		.mockImplementation(async (_profileId, _agentId, _target, action) =>
			action({ kind: "local_permit", token: "tok-move" }),
		);
	try {
		f.prepare.mockResolvedValue({
			agentId: "agent-1",
			backendProfileId: "local",
			agentName: "Planner",
			currentProjectName: "Client App",
			currentAccountLabel: "Personal",
			projects: [{ id: "new", displayName: "Open Repo" }],
			complete: true,
			preview: f.preview,
			apply: f.apply,
			status: f.status,
			repair: f.repair,
		});
		f.preview
			.mockRejectedValueOnce(
				Object.assign(new Error("widens"), {
					code: PROJECT_ACCOUNTS_MOVE_WIDENS_CODE,
				}),
			)
			.mockResolvedValueOnce(plan);

		render(<AgentProjectMove port={port} />);
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.projectMove.title") }),
		);
		const select = await screen.findByLabelText(
			t("agents.projectMove.destination"),
		);
		fireEvent.change(select, { target: { value: "new" } });
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.projectMove.preview") }),
		);

		expect(
			await screen.findByText(
				t("agents.projectAccounts.moveWidens", {
					target: "Open Repo",
					current: "Client App",
					agent: "Planner",
				}),
			),
		).toBeTruthy();
		fireEvent.click(
			screen.getByRole("button", {
				name: t("agents.projectAccounts.moveButton", { target: "Open Repo" }),
			}),
		);
		await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
		expect(runSpy).toHaveBeenCalledWith(
			"local",
			"agent-1",
			{ kind: "project", projectId: "new" },
			expect.any(Function),
			{ replace: false },
		);
		expect(f.preview).toHaveBeenLastCalledWith("new", {
			kind: "local_permit",
			token: "tok-move",
		});
		expect(f.apply).toHaveBeenCalledWith(plan, {
			kind: "local_permit",
			token: "tok-move",
		});

		// Secondary window refuses without showing override confirmation.
		mainSpy.mockReturnValue(false);
		f.preview.mockRejectedValueOnce(
			Object.assign(new Error("not allowed"), {
				code: PROJECT_ACCOUNTS_NOT_ALLOWED_CODE,
			}),
		);
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.projectMove.title") }),
		);
		fireEvent.change(
			await screen.findByLabelText(t("agents.projectMove.destination")),
			{ target: { value: "new" } },
		);
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.projectMove.preview") }),
		);
		expect(
			await screen.findByText(t("agents.projectAccounts.mainWindowOnly")),
		).toBeTruthy();
		expect(
			screen.queryByRole("button", {
				name: t("agents.projectAccounts.moveButton", { target: "Open Repo" }),
			}),
		).toBeNull();
	} finally {
		mainSpy.mockRestore();
		runSpy.mockRestore();
	}
});

it("asks once about the keep when moving to a project outside the keep", async () => {
	const main = vi.spyOn(windows, "isMainWindow").mockReturnValue(true);
	try {
		f.prepare.mockResolvedValue({
			agentId: "agent-1",
			backendProfileId: "local",
			agentName: "Planner",
			currentProjectName: "Notes",
			currentAccountLabel: "Personal",
			projects: [{ id: "new", displayName: "Open Repo" }],
			complete: true,
			preview: f.preview,
		});
		f.preview.mockRejectedValueOnce(Object.assign(new Error("Personal is kept for Notes."), {
			code: PROJECT_ACCOUNTS_NOT_ALLOWED_CODE,
			details: { account: "Personal", keptFor: ["Notes"] },
		}));
		render(<AgentProjectMove port={port} />);
		fireEvent.click(screen.getByRole("button", { name: t("agents.projectMove.title") }));
		fireEvent.change(await screen.findByLabelText(t("agents.projectMove.destination")), {
			target: { value: "new" },
		});
		fireEvent.click(screen.getByRole("button", { name: t("agents.projectMove.preview") }));
		expect(await screen.findByText(t("settings.accountKeep.move", {
			account: "Personal", projects: "Notes", agent: "Planner",
		}))).toBeTruthy();
	} finally {
		main.mockRestore();
	}
});

it.each([null, "agent_project_move_provider_version_unsupported"])("moves from the pane menu with the same refusal check (%s)", async (code) => {
	const readRefusal = vi.fn().mockResolvedValue(code);
	render(<>
		<AgentProjectMove menuId="agent:a" port={port} readRefusal={readRefusal} />
		<DropdownMenu>
			<DropdownMenuTrigger>More</DropdownMenuTrigger>
			<DropdownMenuContent><AgentMenuEntry menuId="agent:a" action="move" /></DropdownMenuContent>
		</DropdownMenu>
	</>);
	expect(screen.queryByRole("button", { name: t("agents.projectMove.title") })).toBeNull();
	fireEvent.pointerDown(screen.getByText("More"), { button: 0 });
	const item = await screen.findByRole("menuitem");
	expect(readRefusal).toHaveBeenCalledOnce();
	if (code) {
		await waitFor(() => expect(item.getAttribute("aria-disabled")).toBe("true"));
		expect(item.textContent).not.toBe(t("agents.projectMove.title"));
		expect(f.prepare).not.toHaveBeenCalled();
	} else {
		fireEvent.click(item);
		await screen.findByRole("option", { name: "New" });
		expect(f.prepare).toHaveBeenCalledOnce();
	}
});
