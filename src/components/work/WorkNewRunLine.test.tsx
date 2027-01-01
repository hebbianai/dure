// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { BackendSignInState } from "@/lib/agents/backendSignIn";
import type { AccountChoice } from "@/lib/agents/registeredLoginAccounts";
import { agentTitle } from "@/lib/agents/agentTitle";
import {
	launchPermissionDescription,
	launchPermissionLabel,
} from "@/lib/agents/providerPermissions";
import { t } from "@/lib/i18n";
import { agentFixture } from "@/test/agentFixtures";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import type { NewAgentCheckout } from "@/lib/work/newAgentDraft";
import { PROVIDERS } from "@/types";
import type { useWorkNew } from "./useWorkNew";
import { useStore } from "@/store";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { effortLabel } from "@/lib/agents/providerModels";
import { closeLaunchMenu, openLaunchRow } from "@/test/launchMenu";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { momentLabel } from "@/lib/ui/moment";
import * as startClient from "@/lib/ipc/dureAgentStart";
import * as catalogs from "@/components/agents/useLaunchCatalogs";
import { WorkNewFolderMenu } from "./WorkNewFolderMenu";
import { WorkNewRunLine } from "./WorkNewRunLine";

const signIn = vi.hoisted(() => ({
	run: vi.fn(),
	cancel: vi.fn(),
	localOpen: vi.fn(),
}));
vi.mock("@/lib/agents/backendSignIn", async (original) => ({
	...(await original<typeof import("@/lib/agents/backendSignIn")>()),
	runBackendSignIn: signIn.run,
}));
vi.mock("@/components/agents/useSignInDialog", () => ({
	useSignInDialog: () => ({ open: signIn.localOpen, dialog: null }),
}));
vi.mock("@/components/agents/AccountsDialog", () => ({
	AccountsDialog: () => <div>accounts of this computer</div>,
}));
vi.mock("@/lib/agents/repoBranchLoad", () => ({
	readRepoBranchState: async () => ({ branches: [], worktrees: [] }),
}));
const cloudUse = vi.hoisted(() => ({
	allow: vi.fn(async (_repository: string, _clouds: readonly string[]) => {}),
	takeBack: vi.fn(async (_repository: string) => {}),
	main: true,
}));
vi.mock("@/lib/ipc/dureCloudUse", () => ({
	allowCloudUse: cloudUse.allow,
	takeBackCloudUse: cloudUse.takeBack,
}));
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	backendSupports: vi.fn(async () => true),
}));
vi.mock("@/lib/workspace/window/windows", async (original) => ({
	...(await original<typeof import("@/lib/workspace/window/windows")>()),
	isMainWindow: () => cloudUse.main,
}));
afterEach(() => {
	cleanup();
	cloudUse.main = true;
	cloudUse.allow.mockClear();
	cloudUse.takeBack.mockClear();
	signIn.localOpen.mockReset();
});

function newState(isRepo: boolean, checkout: NewAgentCheckout, rows: object[] = []) {
	const folder = { id: "cedar", name: "cedar", path: "/work/cedar", kind: "local", isRepo };
	return {
		choices: { provider: "codex", projectId: "cedar", permission: "inherit", hostId: null },
		change: vi.fn(),
		hosts: [],
		accountChoices: [],
		models: { options: [] },
		efforts: [],
		providers: ["codex"],
		catalog: { onOpenChange: vi.fn() },
		environments: { choices: {} },
		cloudChoice: { refresh: vi.fn(async () => undefined) },
		logins: {},
		repository: {},
		conversations: { rows },
		profile: "local",
		weeklyPercent: 42,
		folder, project: folder, projects: [folder],
		isRepo,
		checkout,
	} as unknown as ReturnType<typeof useWorkNew>;
}
it("shows the inherited Cline bypass on the run line for its own computer", ({ onTestFinished }) => {
	const { skipPermissions, providerLaunchDefaultsProfileId } = useStore.getState();
	onTestFinished(() => { useStore.setState({ skipPermissions, providerLaunchDefaultsProfileId }); });
	useStore.setState({ skipPermissions: { cline: true }, providerLaunchDefaultsProfileId: "local" });
	const state = newState(false, { kind: "own" });
	state.choices.provider = "cline";
	render(<WorkNewRunLine state={state} disabled={false} />);
	const button = screen.getByRole("button", { name: t("work.new.runSettings") });
	expect(button.parentElement?.textContent).toContain(t("agents.chat.permissionSkip"));
	expect(state.choices.permission).toBe("inherit");
});

function line(...args: Parameters<typeof newState>) {
	const state = newState(...args);
	render(<WorkNewRunLine state={state} disabled={false} />);
	const button = screen.getByRole("button", { name: t("work.new.runSettings") });
	const text = button.textContent;
	fireEvent.keyDown(button, { key: "Enter" });
	return text;
}
function openPlace(...args: Parameters<typeof newState>) {
	const state = newState(...args);
	render(<WorkNewFolderMenu state={state} disabled={false} onFolder={vi.fn()} />);
	const button = screen.getByRole("button", { name: /cedar/ });
	fireEvent.keyDown(button, { key: "Enter" });
	return button.textContent;
}

const item = (label: string) =>
	screen.queryByRole("menuitem", { name: new RegExp(`^${label}`) });

it.each([
	["windows", true, false], ["windows", false, false], ["linux", false, false],
	["macos", true, false], ["windows", false, true],
] as const)("orders launch choices on %s (installed %s, server %s)", async (platform, installed, server) => {
	setDesktopPlatform(platform);
	const state = newState(false, { kind: "own" });
	state.installed = installed ? ["antigravity", "gemini"] : ["gemini"];
	if (server) state.choices = { ...state.choices, hostId: "remote" };
	state.providers = ["claude", "codex", "kimi", "antigravity", "gemini", "qwen-code"];
	render(<WorkNewRunLine state={state} disabled={false} />);
	fireEvent.keyDown(screen.getByRole("button", { name: t("work.new.runSettings") }), { key: "Enter" });
	fireEvent.keyDown(item(t("agents.chat.modelLabel"))!, { key: "Enter" });
	const other = await screen.findByRole("menuitem", { name: t("work.new.otherAgents") });
	const unavailable = platform === "windows" && !server;
	const agy = screen.queryByText(PROVIDERS.antigravity.label);
	expect(!!agy).toBe(!unavailable || installed);
	if (agy) {
		expect(agy.closest("[role=menuitemradio]")?.hasAttribute("data-disabled")).toBe(unavailable);
		expect(!!screen.queryByText(t("work.new.noTurnEndOnWindows"))).toBe(unavailable);
	}
	expect(screen.getByText(PROVIDERS.gemini.label)).toBeTruthy();
	expect(screen.queryByText(PROVIDERS["qwen-code"].label)).toBeNull();
	fireEvent.keyDown(other, { key: "Enter" });
	fireEvent.click(await screen.findByText(PROVIDERS["qwen-code"].label));
	expect(state.change).toHaveBeenCalledWith(expect.objectContaining({ provider: "qwen-code" }));
});

it("offers the cloud if possible, and says what it leaves", async () => {
	line(true, { kind: "new" });
	const computer = item(t("work.side.terminal.computerLabel"));
	if (!computer) throw new Error("no computer menu");
	fireEvent.keyDown(computer, { key: "ArrowRight" });
	const entry = await screen.findByRole("menuitemradio", {
		name: new RegExp(t("work.place.ifPossible", { name: "Codex Cloud" })),
	});
	expect(entry.textContent).toContain(t("work.place.otherwise"));
	expect(entry.previousElementSibling?.textContent).toBe(t("work.cloud.on", { name: "Codex Cloud" }));
});

it("keeps the project and account when a start leaves the cloud for this computer", async () => {
	const state = newState(true, { kind: "new" });
	Object.assign(state.choices, { cloudIfPossible: true });
	render(<WorkNewRunLine state={state} disabled={false} />);
	fireEvent.keyDown(screen.getByRole("button", { name: t("work.new.runSettings") }), { key: "Enter" });
	const computer = item(t("work.side.terminal.computerLabel"));
	if (!computer) throw new Error("no computer menu");
	fireEvent.keyDown(computer, { key: "ArrowRight" });
	fireEvent.click(await screen.findByRole("menuitemradio", { name: t("common.backend.thisComputer") }));
	expect(state.change).toHaveBeenCalledWith({ cloud: undefined, cloudIfPossible: undefined, placeChosen: true });
});

describe("Always for a repository", () => {
	async function open(clouds: string[], cloudIfPossible = true) {
		const state = newState(true, { kind: "new" });
		Object.assign(state.choices, cloudIfPossible ? { cloudIfPossible } : {});
		state.cloudChoice.choice = { repository: "owner/name", clouds };
		render(<WorkNewRunLine state={state} disabled={false} />);
		fireEvent.keyDown(screen.getByRole("button", { name: t("work.new.runSettings") }), { key: "Enter" });
		fireEvent.keyDown(item(t("work.side.terminal.computerLabel"))!, { key: "ArrowRight" });
		await screen.findByRole("menuitemradio", { name: t("common.backend.thisComputer") });
		await act(async () => undefined);
		return state;
	}
	const always = () => screen.queryByRole("menuitemcheckbox", { name: new RegExp(t("work.place.always", { repository: "owner/name" })) });

	it("is offered below the picked entry, says what it sends, and names both clouds in the yes", async () => {
		const state = await open([]);
		useWorkNewStore.setState({ choices: state.choices });
		vi.mocked(state.cloudChoice.refresh).mockResolvedValue({ repository: "owner/name", clouds: ["codex", "claude"] });
		const entry = always();
		expect(entry?.getAttribute("aria-checked")).toBe("false");
		expect(entry?.textContent).toContain(t("work.place.alwaysDesc"));
		await act(async () => void fireEvent.click(entry!));
		expect(cloudUse.allow).toHaveBeenCalledWith("owner/name", ["codex", "claude"]);
		// The repository's choice takes over from the pick, which would go along to another project.
		expect(state.change).toHaveBeenCalledWith({ cloudIfPossible: undefined, placeChosen: undefined });
		expect(always()).not.toBeNull();
	});

	it("turns off, and asks again for a cloud that the yes didn't name", async () => {
		const state = await open(["codex"]);
		await act(async () => void fireEvent.click(always()!));
		expect(cloudUse.takeBack).toHaveBeenCalledWith("owner/name");
		expect(state.cloudChoice.refresh).toHaveBeenCalled();
		// No pick is made of it, so this start follows the choice too.
		expect(state.change).not.toHaveBeenCalled();
		cleanup();
		await open(["claude"]);
		expect(always()?.getAttribute("aria-checked")).toBe("false");
	});

	it("isn't there for another place, or outside the main window", async () => {
		await open([], false);
		expect(always()).toBeNull();
		cleanup();
		cloudUse.main = false;
		await open([]);
		expect(always()).toBeNull();
	});
});

it("offers no worktree or branch in a folder that is no repository", () => {
	const text = openPlace(false, { kind: "own" });
	expect(text).not.toContain(t("work.new.inOwnCheckout"));
	expect(item(t("work.new.chooseFolder"))).not.toBeNull();
	expect(item(t("work.new.worksIn"))).toBeNull();
	expect(item(t("work.new.startsFrom"))).toBeNull();
});

it("says where the agent works once that is not the usual new worktree", () => {
	expect(openPlace(true, { kind: "new" })).not.toContain(t("work.new.newWorktree"));
	const rows = screen.getAllByRole("menuitem").map((row) => row.textContent ?? "");
	const at = (label: string) => rows.findIndex((row) => row.startsWith(label));
	expect(at("cedar")).toBe(at(t("work.new.worksIn")) - 1);
	expect(at(t("work.new.startsFrom"))).toBe(at(t("work.new.worksIn")) + 1);
	cleanup();
	const text = openPlace(true, { kind: "existing", path: "/work/fix", branch: "agent/fix" });
	expect(text).toContain(t("work.new.inWorktree", { name: "agent/fix" }));
	expect(item(t("work.new.startsFrom"))).toBeNull();
});

it("names the agent in a place as its Work row does", async () => {
	const app = agentFixture({ name: "launch-name", worktreePath: "/work/cedar", conversationId: undefined });
	const row = { key: "one", waits: false, agent: { id: app.id, app, profile: "local", session: "live" } };
	openPlace(true, { kind: "new" }, [row]);
	fireEvent.keyDown(item(t("work.new.worksIn"))!, { key: "Enter" });
	const own = await screen.findByRole("menuitemradio", { name: new RegExp(t("work.new.ownCheckout")) });
	expect(own.textContent).toContain(
		t("work.new.agentWorksHere", { name: agentTitle(app, { sessionTitle: {}, sessionCwd: {} }) }),
	);
	expect(own.textContent).not.toContain("launch-name");
});

it("explains Goose's own rules inside the permission choice", async () => {
	const state = newState(false, { kind: "own" });
	state.choices.provider = "goose";
	render(<WorkNewRunLine state={state} disabled={false} />);
	fireEvent.keyDown(screen.getByRole("button", { name: t("work.new.runSettings") }), { key: "Enter" });
	fireEvent.keyDown(item(t("agents.chat.permissionLabel"))!, { key: "Enter" });
	const option = await screen.findByRole("menuitemradio", { name: new RegExp(launchPermissionLabel("require_approvals")) });
	const hint = t("agents.permission.withoutAsking", { agent: "Goose" });
	expect(option.textContent).toContain(hint);
	expect(option.querySelector(".whitespace-normal")?.textContent).toContain(hint);
	expect(screen.queryByText(launchPermissionLabel("bypass_approvals"))).toBeNull();
});

it("shows permission descriptions and danger tone for bypass_approvals in both trigger summary and submenu", async () => {
	const state = newState(false, { kind: "own" });
	state.choices.permission = "bypass_approvals";
	render(<WorkNewRunLine state={state} disabled={false} />);
	const triggerButton = screen.getByRole("button", {
		name: t("work.new.runSettings"),
	});
	expect(triggerButton.parentElement?.querySelector(".text-destructive")?.textContent).toBe(
		launchPermissionLabel("bypass_approvals"),
	);
	fireEvent.keyDown(triggerButton, { key: "Enter" });
	const trigger = item(t("agents.chat.permissionLabel"))!;
	expect(trigger.parentElement?.querySelector(".text-destructive")?.textContent).toBe(
		launchPermissionLabel("bypass_approvals"),
	);
	fireEvent.keyDown(trigger, { key: "Enter" });
	for (const permission of [
		"inherit",
		"require_approvals",
		"auto_edit",
		"bypass_approvals",
	] as const) {
		const radio = await screen.findByRole("menuitemradio", {
			name: new RegExp(launchPermissionLabel(permission)),
		});
		expect(radio.textContent).toContain(
			launchPermissionDescription(permission, state.choices.provider),
		);
		expect(radio.classList.contains("text-destructive")).toBe(permission === "bypass_approvals");
	}
});

describe("N6: decluttered closed run-line summary", () => {
	it("shows only the provider name when defaults apply and weekly usage is unknown, while keeping all popover options", () => {
		const state = newState(true, { kind: "new" });
		state.choices.provider = "claude";
		state.efforts = [{ value: "high", label: "High" }];
		state.choices.model = null;
		state.choices.effort = null;
		state.choices.permission = "inherit";
		state.weeklyPercent = null;
		render(<WorkNewRunLine state={state} disabled={false} />);
		const button = screen.getByRole("button", {
			name: t("work.new.runSettings"),
		});
		expect(button.textContent).toBe(PROVIDERS.claude.label);
		expect(button.textContent).not.toContain(t("common.backend.thisComputer"));
		expect(button.textContent).not.toContain(t("agents.quickDispatch.defaultAccount"));
		expect(button.textContent).not.toContain(t("usage.account.notCheckedYet"));
		expect(button.textContent).not.toContain(t("agents.quickDispatch.autoModel"));

		fireEvent.keyDown(button, { key: "Enter" });
		expect(item(t("work.side.terminal.computerLabel"))).not.toBeNull();
		expect(item(t("common.provider"))).toBeNull();
		expect(item(t("work.new.account"))).not.toBeNull();
		expect(item(t("agents.chat.modelLabel"))).not.toBeNull();
		expect(item(t("work.launch.effortLabel"))).not.toBeNull();
		expect(item(t("agents.chat.permissionLabel"))).not.toBeNull();
	});

	it("surfaces remote host, account choice, weekly usage, model, and labeled effort when non-default", () => {
		const state = newState(true, { kind: "new" });
		state.hosts = [{ id: "host-1", name: "Build" }] as typeof state.hosts;
		state.accountChoices = [
			{ id: "codex-work", name: "work" },
		] as typeof state.accountChoices;
		state.choices.accountId = "codex-work";
		state.choices.accountChoice = "fixed";
		state.choices.hostId = "host-1";
		state.choices.model = "gpt-5";
		state.models = { options: [{ value: "gpt-5", label: "GPT-5" }] } as typeof state.models;
		state.choices.effort = "high";
		state.efforts = [{ value: "high", label: "High" }] as typeof state.efforts;
		state.weeklyPercent = 18;
		render(<WorkNewRunLine state={state} disabled={false} />);
		const button = screen.getByRole("button", { name: t("work.new.runSettings") });
		expect(button.textContent).toBe(`GPT-5 ${effortLabel("high")}`);
		expect(screen.getByRole("button", { name: "Build" })).toBeTruthy();
		expect(screen.getByRole("button", { name: "work" })).toBeTruthy();
		fireEvent.keyDown(button, { key: "Enter" });
		expect(item(t("work.new.account"))?.textContent).toContain(t("work.launch.left", { percent: 82 }));
	});
});

describe("signing in on a server (#3940)", () => {
	let say: (state: BackendSignInState) => void;
	beforeEach(() => {
		vi.clearAllMocks();
		signIn.run.mockImplementation((_target, onState) => {
			say = onState;
			return { answer: vi.fn(), cancel: signIn.cancel };
		});
	});
	const work = { id: "codex-work", name: "work", reading: { signedIn: false, usage: null } };
	const state = (accountChoices: AccountChoice[], remote = true) => {
		const local = newState(false, { kind: "own" });
		return {
			...local,
			accountChoices,
			logins: { retry: vi.fn() },
			...(remote && {
				choices: { ...local.choices, hostId: "host-1" },
				hosts: [{ id: "host-1", name: "Build" }],
				profile: "build-box",
			}),
		} as unknown as ReturnType<typeof useWorkNew>;
	};
	/** The run line in its box, whose form starts the agent. */
	const box = (shown: ReturnType<typeof useWorkNew>, submit = vi.fn()) => (
		<form onSubmit={submit}>
			<WorkNewRunLine state={shown} disabled={false} />
		</form>
	);
	const openAccountMenu = () => {
		fireEvent.keyDown(screen.getByRole("button", { name: t("work.new.runSettings") }), { key: "Enter" });
		fireEvent.keyDown(item(t("work.new.account"))!, { key: "Enter" });
	};
	const openAccounts = async () => {
		openAccountMenu();
		return screen.findByRole("menuitem", { name: t("agents.account.add") });
	};

	it.each([
		["claude", true],
		["codex", true],
		["kimi", false],
	] as const)("on Windows, a local %s agent is offered Add account: %s", async (provider, offered) => {
		setDesktopPlatform("windows");
		const shown = state([], false);
		render(box({ ...shown, choices: { ...shown.choices, provider } }));
		openAccountMenu();
		expect(await screen.findByRole("menuitem", { name: t("agents.account.defaultCli") })).toBeTruthy();
		expect(!!screen.queryByRole("menuitem", { name: t("agents.account.add") })).toBe(offered);
	});

	it.each(["linux", "windows"] as const)("signs a new account in on the remote backend from %s", async (platform) => {
		setDesktopPlatform(platform);
		const submit = vi.fn();
		const shown = state([work]);
		const view = render(box(shown, submit));
		const add = await openAccounts();
		expect(document.body.textContent).not.toContain("dure accounts add");
		fireEvent.click(add);
		expect((await screen.findByRole("dialog")).textContent).toContain(
			t("agents.signIn.addTitle", { provider: "Codex", server: "Build" }),
		);
		const name = screen.getByLabelText(t("agents.signIn.name"));
		const login = () => fireEvent.click(screen.getByRole("button", { name: t("common.login") }));
		// The accounts the backend lists keep their names.
		fireEvent.change(name, { target: { value: "work" } });
		login();
		expect(signIn.run).not.toHaveBeenCalled();
		fireEvent.change(name, { target: { value: "side" } });
		login();
		expect(signIn.run.mock.calls.map(([target]) => target)).toEqual([
			{ profileId: "build-box", provider: "codex", directory: "codex-side", again: false },
		]);
		// Naming the account doesn't start the agent.
		expect(submit).not.toHaveBeenCalled();
		act(() => say({ kind: "done", name: "side" }));
		fireEvent.click(screen.getByRole("button", { name: t("common.done") }));
		// Once the backend lists it, it can be chosen.
		view.rerender(box({ ...shown, accountChoices: [work, { id: "codex-side", name: "side" }] }));
		await openAccounts();
		fireEvent.click(screen.getByRole("menuitem", { name: /side/ }));
		expect(shown.change).toHaveBeenCalledExactlyOnceWith({ accountId: "codex-side", model: null, effort: null });
	});

	it("signs an account that is signed out there in again, under its row", async () => {
		const submit = vi.fn();
		// One login under two IDs; only the second names its folder.
		const registry = {
			profiles: ["app-id", "codex-work"].map((referenceId) => ({
				schemaVersion: 1,
				providerId: "codex",
				referenceId,
				credentialGeneration: "generation-work",
			})),
		};
		const signedIn = { id: "codex-side", name: "side", reading: { signedIn: true, usage: null } };
		const shown = {
			...state([{ ...work, id: "app-id" }, signedIn]),
			logins: { retry: vi.fn(), registry },
		} as unknown as ReturnType<typeof useWorkNew>;
		render(box(shown, submit));
		await openAccounts();
		const label = (account: string) => t("agents.chat.recovery.signInTo", { account });
		expect(screen.queryByRole("menuitem", { name: label("side") })).toBeNull();
		fireEvent.click(screen.getByRole("menuitem", { name: label("work") }));
		await screen.findByRole("dialog");
		expect(signIn.run.mock.calls.map(([target]) => target)).toEqual([
			{ profileId: "build-box", provider: "codex", directory: "codex-work", again: true },
		]);
		// The row was not chosen, and nothing started.
		expect(shown.change).not.toHaveBeenCalled();
		expect(submit).not.toHaveBeenCalled();
	});

	it("cancels when the dialog or the run line closes", async () => {
		const view = render(box(state([])));
		const begin = async () => {
			fireEvent.click(await openAccounts());
			fireEvent.click(await screen.findByRole("button", { name: t("common.login") }));
		};
		await begin();
		fireEvent.click(screen.getByRole("button", { name: t("common.cancel") }));
		expect(signIn.cancel).toHaveBeenCalledOnce();
		expect(screen.queryByRole("dialog")).toBeNull();
		await begin();
		view.unmount();
		expect(signIn.cancel).toHaveBeenCalledTimes(2);
	});

	it("says a backend too old for it needs an update", async () => {
		render(box(state([])));
		fireEvent.click(await openAccounts());
		fireEvent.click(await screen.findByRole("button", { name: t("common.login") }));
		act(() => say({ kind: "failed", reason: "outdated", detail: "provider_sign_in_unsupported" }));
		expect(screen.getByRole("alert").textContent).toContain(
			t("agents.signIn.failed.outdated", { provider: "Codex", server: "Build" }),
		);
	});

	it.each(["linux", "macos"] as const)("manages this computer's own accounts on %s", async (platform) => {
		setDesktopPlatform(platform);
		render(box(state([], false)));
		fireEvent.click(await openAccounts());
		expect(await screen.findByText("accounts of this computer")).toBeTruthy();
		expect(screen.queryByRole("dialog")).toBeNull();
	});
});

it("offers Auto first only with support and uses the target preview", async () => {
	const shown = newState(false, { kind: "own" });
	shown.auto = {
		refreshPreview: vi.fn(), levels: false, queuedLevels: false, levelPick: undefined, route: undefined, enabled: true, supported: true, missing: false, pending: false, error: undefined,
		pick: { provider: "codex", profile: { kind: "provider_default" },
			notice: { reason: "room", window: "weekly", leftPercent: 77 } },
	};
	render(<WorkNewRunLine state={shown} disabled={false} />);
	const button = screen.getByRole("button", { name: t("work.new.runSettings") });
	expect(button.textContent).toContain(PROVIDERS.codex.label);
	expect(button.textContent).not.toContain("42%");
	fireEvent.keyDown(button, { key: "Enter" });
	fireEvent.keyDown(item(t("agents.chat.modelLabel"))!, { key: "Enter" });
	const options = await screen.findAllByRole("menuitemradio");
	expect(options[0].textContent).toContain(t("settings.general.defaultProvider.auto"));
	expect(options[0].textContent).toContain(t("work.new.providerWeek", { left: 77 }));
	expect(item(t("work.new.account"))).toBeNull();
});

describe("work previews in the open menu", () => {
	const suggest = vi.fn();
	const tick = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
	const row = (name: string) => screen.getByRole("menuitemradio", { name }).textContent;
	const checking = Object.assign(new Error("Checking"), { code: "agent_spawn_provider_checking" });
	beforeEach(() => {
		vi.useFakeTimers();
		suggest.mockReset();
		const client = startClient.createAgentStartClient();
		vi.spyOn(startClient, "createAgentStartClient").mockReturnValue({ ...client, suggestWorkLevel: suggest });
		vi.spyOn(catalogs, "useLaunchCatalogs").mockReturnValue([]);
	});
	afterEach(() => { vi.restoreAllMocks(); vi.useRealTimers(); });
	function open() {
		const shown = newState(false, { kind: "own" });
		shown.auto = {
			refreshPreview: vi.fn(), levels: true, queuedLevels: true, levelPick: undefined,
			route: testDureBackendRouteAuthority("desk", "one"),
			enabled: true, supported: true, missing: false, pending: false, pick: undefined, error: undefined,
		};
		const view = render(<WorkNewRunLine state={shown} disabled={false} />);
		openLaunchRow(t("work.launch.work"));
		return { shown, view };
	}

	it.each(["agent_spawn_provider_checking", "backend_transport_timeout"])(
		"retries only the waiting row across two %s replies", async (code) => {
			const reset = Date.now() + 3_600_000;
			const full = new DureBackendRequestError("agent_spawn_no_provider_room", "No room",
				{ kind: "operation", disposition: "terminal" }, { nextRoomAtMs: reset, logins: [{
					providerId: "codex", executionProfile: { kind: "provider_default" },
					reason: "limit", limit: { window: "weekly", resetsAtMs: reset },
				}] });
			let waits = 0;
			suggest.mockImplementation(async ({ workLevel: { kind } }) => {
				if (kind === "easy") throw full;
				if (kind === "medium") return { model: "Stone", notice: { leftOut: [{}] } };
				if (++waits <= 2) throw Object.assign(new Error("Waiting"), { code });
				return { model: "River" };
			});
			open();
			await tick(1000);
			expect(row(t("work.launch.hard"))).toContain(t("common.checking"));
			expect(row(t("work.launch.medium"))).toContain("Stone");
			expect(row(t("work.launch.easy"))).toContain(t("work.launch.noRoomUntil", { time: momentLabel(reset, Date.now()) }));
			await tick(1000);
			expect(row(t("work.launch.hard"))).toContain("River");
			await tick(10_000);
			expect(suggest).toHaveBeenCalledTimes(5);
			expect(suggest.mock.calls.slice(3)).toEqual([suggest.mock.calls[0], suggest.mock.calls[0]]);
		},
	);

	it.each(["back", "close", "host"])("cancels waiting rows on %s", async (exit) => {
		suggest.mockRejectedValue(checking);
		const { shown, view } = open();
		await tick(400);
		expect(suggest).toHaveBeenCalledTimes(3);
		if (exit === "host") {
			view.rerender(<WorkNewRunLine disabled={false} state={{
				...shown, choices: { ...shown.choices, hostId: "remote" }, profile: "remote",
				auto: { ...shown.auto, route: testDureBackendRouteAuthority("studio", "two", "remote") },
			}} />);
		} else if (exit === "close") closeLaunchMenu();
		else fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
		await tick(4000);
		expect(suggest.mock.calls.filter(([, route]) => route.profileId === "local")).toHaveLength(3);
	});
});

it("pins a registered account and keeps the effort on the same kind for this run", () => {
	const shown = newState(false, { kind: "own" });
	shown.choices.workLevel = { kind: "hard" };
	shown.choices.effort = "high";
	shown.auto = {
		refreshPreview: vi.fn(), levels: true, queuedLevels: false, levelPick: undefined, route: undefined,
		enabled: true, supported: true, missing: false, pending: true, pick: undefined, error: undefined,
	};
	shown.accountChoices = [{ id: "home", name: "Home" }, { id: "other", name: "Other login" }];
	shown.logins = { retry: vi.fn(), registry: {
		profiles: [{ providerId: "codex", referenceId: "home", credentialGeneration: "generation" }],
	} } as unknown as typeof shown.logins;
	render(<WorkNewRunLine state={shown} disabled={false} />);
	fireEvent.keyDown(screen.getByRole("button", { name: t("work.new.runSettings") }), { key: "Enter" });
	fireEvent.keyDown(item(t("work.new.account"))!, { key: "Enter" });
	expect(screen.getByRole("menuitem", { name: /Other login/ }).getAttribute("aria-disabled")).toBe("true");
	fireEvent.click(screen.getByRole("menuitem", { name: /Home/ }));
	expect(shown.change).toHaveBeenCalledExactlyOnceWith({
		workLevel: { kind: "hard", providerId: "codex", executionProfile: {
			kind: "credential_reference", reference_id: "home", credential_generation: "generation",
		} }, effort: "high",
	});
});

it("hides a draft's kind and pinned account on a computer without level support", () => {
	const shown = newState(false, { kind: "own" });
	shown.choices.workLevel = { kind: "hard", providerId: "codex", executionProfile: { kind: "provider_default" } };
	shown.auto = {
		refreshPreview: vi.fn(), levels: false, queuedLevels: false, levelPick: undefined, route: undefined,
		enabled: false, supported: true, missing: true, pending: false, pick: undefined, error: undefined,
	};
	render(<WorkNewRunLine state={shown} disabled={false} />);
	const button = screen.getByRole("button", { name: t("work.new.runSettings") });
	expect(button.textContent).not.toContain(t("work.launch.hard"));
	expect(screen.queryByRole("button", { name: t("agents.quickDispatch.defaultAccount") })).toBeNull();
	fireEvent.keyDown(button, { key: "Enter" });
	expect(item(t("work.launch.work"))).toBeNull();
});

it("keeps the manual provider list when room is unknown", async () => {
	const shown = newState(false, { kind: "own" });
	shown.auto = {
		refreshPreview: vi.fn(), levels: false, queuedLevels: false, levelPick: undefined, route: undefined, enabled: true, supported: true, missing: true, pending: false, pick: undefined, error: new Error(),
	};
	render(<WorkNewRunLine state={shown} disabled={false} />);
	expect(screen.getByRole("status").textContent).toBe(t("work.new.providerUnknown"));
	fireEvent.keyDown(screen.getByRole("button", { name: t("work.new.runSettings") }), { key: "Enter" });
	fireEvent.keyDown(item(t("agents.chat.modelLabel"))!, { key: "Enter" });
	const options = await screen.findAllByRole("menuitemradio");
	expect(options.map((item) => item.textContent)).not.toContain(t("settings.general.defaultProvider.auto"));
});

it("leaves Auto quiet and services pickable after a preview timeout without guessing a model", async () => {
	const shown = newState(false, { kind: "own" });
	shown.auto = {
		refreshPreview: vi.fn(), levels: false, queuedLevels: false, levelPick: undefined, route: undefined, enabled: true, supported: true, missing: false, pending: false, pick: undefined, error: new Error(),
	};
	render(<WorkNewRunLine state={shown} disabled={false} />);
	const trigger = screen.getByRole("button", { name: t("work.new.runSettings") });
	expect(trigger.textContent).toBe(t("settings.general.defaultProvider.auto"));
	expect(screen.queryByRole("status")).toBeNull();
	fireEvent.keyDown(trigger, { key: "Enter" });
	expect(item(t("agents.chat.modelLabel"))?.textContent).toContain(t("settings.general.defaultProvider.auto"));
	expect(item(t("work.launch.effortLabel"))).toBeNull();
	fireEvent.keyDown(item(t("agents.chat.modelLabel"))!, { key: "Enter" });
	expect((await screen.findAllByRole("menuitemradio")).length).toBeGreaterThan(1);
});

it("shows only Auto when the reason is already above the box", () => {
	const shown = newState(false, { kind: "own" });
	shown.auto = {
		refreshPreview: vi.fn(), levels: false, queuedLevels: false, levelPick: undefined, route: undefined, enabled: true, supported: true, missing: true, pending: false, pick: undefined, error: new Error(),
	};
	render(<WorkNewRunLine state={shown} refused disabled={false} />);
	const trigger = screen.getByRole("button", { name: t("work.new.runSettings") });
	expect(trigger.textContent).toBe(t("settings.general.defaultProvider.auto"));
	expect(screen.queryByRole("status")).toBeNull();
});

it("explains an unsupported installed version and lets the person enter a model name for a new run", async () => {
	const state = newState(false, { kind: "own" });
	state.choices.provider = "grok";
	state.choices.model = null;
	state.choices.effort = null;
	state.providers = ["grok"];
	state.catalog = {
		onOpenChange: vi.fn(),
		loading: false,
		error: true,
		failure: "version_unsupported",
		refresh: vi.fn(),
		catalog: undefined,
	};
	render(<WorkNewRunLine state={state} disabled={false} />);
	fireEvent.keyDown(
		screen.getByRole("button", { name: t("work.new.runSettings") }),
		{ key: "Enter" },
	);
	fireEvent.keyDown(item(t("agents.chat.modelLabel"))!, { key: "Enter" });
	expect(
		await screen.findByText(
			t("work.launch.catalogVersion", { provider: "Grok Build" }),
		),
	).toBeTruthy();
	const input = screen.getByRole("searchbox");
	fireEvent.change(input, { target: { value: "grok-4.5" } });
	fireEvent.click(screen.getByRole("menuitemradio", { name: t("work.launch.useModel", { model: "grok-4.5" }) }));
	expect(state.change).toHaveBeenCalledWith({
		provider: "grok", autoProvider: false, model: "grok-4.5",
		effort: null,
	});
});

it("offers provider sign-in in the Model submenu when the catalog reports a missing login", async () => {
	const state = newState(false, { kind: "own" });
	state.choices.provider = "grok";
	state.choices.model = null;
	state.choices.effort = null;
	state.providers = ["grok"];
	state.catalog = {
		onOpenChange: vi.fn(),
		loading: false,
		error: true,
		failure: "not_signed_in",
		refresh: vi.fn(),
		catalog: undefined,
	};
	render(<WorkNewRunLine state={state} disabled={false} />);
	fireEvent.keyDown(
		screen.getByRole("button", { name: t("work.new.runSettings") }),
		{ key: "Enter" },
	);
	fireEvent.keyDown(item(t("agents.chat.modelLabel"))!, { key: "Enter" });
	expect(screen.getByRole("searchbox")).toBeTruthy();
	fireEvent.click(
		screen.getByRole("menuitem", {
			name: t("agents.catalog.signInToProvider", { provider: "Grok Build" }),
		}),
	);
	expect(signIn.localOpen).toHaveBeenCalledOnce();
	expect(signIn.localOpen.mock.calls[0]?.[0]).toMatchObject({
		action: { kind: "command", command: "grok login" },
	});
});

describe("remote server effective approval mode and origin (#5222)", () => {
	function remoteState(
		backendPermission: {
			state: ReturnType<typeof useWorkNew>["backendPermission"]["state"];
			retry?: () => void;
		},
		permission: "inherit" | "require_approvals" | "auto_edit" | "bypass_approvals" = "inherit",
	) {
		const state = newState(true, { kind: "new" });
		state.choices.provider = "claude";
		state.choices.hostId = "host-1";
		state.choices.permission = permission;
		state.hosts = [{ id: "host-1", name: "Build box" }] as typeof state.hosts;
		state.profile = "build-box";
		state.weeklyPercent = null;
		state.backendPermission = {
			state: backendPermission.state,
			retry: backendPermission.retry ?? vi.fn<() => void>(),
		};
		return state;
	}

	it.each([
		["skip_permissions", "inherit", "require_approvals", true],
		["auto_edit", "inherit", "require_approvals", true],
		["default", "inherit", "require_approvals", false],
		["skip_permissions", "auto_edit", "auto_edit", false],
	] as const)("shows the actual Auto mode with a %s default and %s selected", async (mode, permission, effective, hint) => {
		const state = remoteState({
			state: { status: "ready", resolved: { mode, origin: "backend_default" } },
		}, permission);
		state.auto = {
			refreshPreview: vi.fn(), levels: false, queuedLevels: false, levelPick: undefined, route: undefined, enabled: true, supported: true, missing: false, pending: false, error: undefined,
			pick: { provider: "claude", profile: { kind: "provider_default" }, notice: { reason: "only_login" } },
		};
		render(<WorkNewRunLine state={state} disabled={false} />);
		fireEvent.keyDown(screen.getByRole("button", { name: t("work.new.runSettings") }), { key: "Enter" });
		const row = item(t("agents.chat.permissionLabel"))!;
		expect(row.textContent).toContain(launchPermissionLabel(effective));
		fireEvent.keyDown(row, { key: "Enter" });
		const options = await screen.findAllByRole("menuitemradio");
		expect(Boolean(screen.queryByText(t("work.new.autoApprovals")))).toBe(hint);
		expect(options.find((option) => option.getAttribute("aria-checked") === "true")?.textContent)
			.toContain(launchPermissionLabel(effective));
		expect(options.some((option) => option.textContent?.startsWith(launchPermissionLabel("inherit")))).toBe(false);
		expect(state.choices.permission).toBe(permission);
	});

	it("shows server fallback in both the closed run summary and Permissions submenu when inherited", async () => {
		const state = remoteState({
			state: {
				status: "ready",
				resolved: { mode: "default", origin: "backend_fallback" },
			},
		});
		render(<WorkNewRunLine state={state} disabled={false} />);
		const trigger = screen.getByRole("button", { name: t("work.new.runSettings") });
		const fallbackLabel = t("work.new.permissionOrigin.serverFallback", {
			mode: t("agents.chat.permissionDefault"),
			host: "Build box",
		});
		expect(trigger.textContent).toBe(PROVIDERS.claude.label);
		expect(screen.getByRole("button", { name: fallbackLabel })).toBeTruthy();
		expect(trigger.parentElement?.querySelector(".text-destructive")).toBeNull();

		fireEvent.keyDown(trigger, { key: "Enter" });
		const permItem = item(t("agents.chat.permissionLabel"))!;
		expect(permItem.textContent).toContain(fallbackLabel);
		fireEvent.keyDown(permItem, { key: "Enter" });
		const radio = await screen.findByRole("menuitemradio", {
			name: new RegExp(`^${launchPermissionLabel("inherit")}`),
		});
		expect(radio.textContent).toContain(
			t("agents.permission.serverFallbackHint", {
				host: "Build box",
				mode: t("agents.chat.permissionDefault"),
			}),
		);
	});

	it("shows danger tone when a server's saved default is bypass_approvals", async () => {
		const state = remoteState({
			state: {
				status: "ready",
				resolved: { mode: "skip_permissions", origin: "backend_default" },
			},
		});
		render(<WorkNewRunLine state={state} disabled={false} />);
		const trigger = screen.getByRole("button", { name: t("work.new.runSettings") });
		const expected = t("work.new.permissionOrigin.serverDefault", {
			mode: t("agents.chat.permissionSkip"),
			host: "Build box",
		});
		expect(trigger.parentElement?.querySelector(".text-destructive")?.textContent).toBe(expected);

		fireEvent.keyDown(trigger, { key: "Enter" });
		const permItem = item(t("agents.chat.permissionLabel"))!;
		expect(permItem.querySelector(".text-destructive")?.textContent).toBe(expected);
		fireEvent.keyDown(permItem, { key: "Enter" });
		const inheritRadio = await screen.findByRole("menuitemradio", {
			name: new RegExp(`^${launchPermissionLabel("inherit")}`),
		});
		expect(inheritRadio.textContent).toContain(
			t("agents.permission.serverDefaultHint", {
				host: "Build box",
				mode: t("agents.chat.permissionSkip"),
			}),
		);
		expect(inheritRadio.className).toContain("text-destructive");
	});

	it("preserves explicit overrides on a server, drops danger tone on safe overrides, and refreshes defaults on menu open", async () => {
		const retry = vi.fn<() => void>();
		const unreadable = remoteState({
			state: { status: "unreadable" },
			retry,
		});
		const { rerender } = render(
			<WorkNewRunLine state={unreadable} disabled={false} />,
		);
		const trigger = screen.getByRole("button", { name: t("work.new.runSettings") });
		const unavailableLabel = t("work.new.permissionOrigin.unavailable", {
			host: "Build box",
		});
		expect(screen.getByRole("button", { name: unavailableLabel })).toBeTruthy();
		fireEvent.keyDown(trigger, { key: "Enter" });
		expect(retry).toHaveBeenCalledTimes(1);
		const unreadablePerm = item(t("agents.chat.permissionLabel"))!;
		expect(unreadablePerm.textContent).toContain(unavailableLabel);
		fireEvent.keyDown(unreadablePerm, { key: "Enter" });
		const unreadableRadio = await screen.findByRole("menuitemradio", {
			name: new RegExp(`^${launchPermissionLabel("inherit")}`),
		});
		expect(unreadableRadio.textContent).toContain(
			t("agents.permission.serverUnavailableHint", { host: "Build box" }),
		);
		closeLaunchMenu();

		// Safe explicit override on a server whose saved default is bypass_approvals:
		// closed trigger drops danger tone while the inherit option keeps danger tone.
		const overridden = remoteState(
			{
				state: {
					status: "ready",
					resolved: { mode: "skip_permissions", origin: "backend_default" },
				},
				retry,
			},
			"auto_edit",
		);
		rerender(<WorkNewRunLine state={overridden} disabled={false} />);
		const updatedTrigger = screen.getByRole("button", {
			name: t("work.new.runSettings"),
		});
		expect(updatedTrigger.textContent).toBe(PROVIDERS.claude.label);
		expect(screen.getByRole("button", { name: t("work.new.permissionOrigin.override", {
			mode: launchPermissionLabel("auto_edit"),
		}) })).toBeTruthy();
		expect(updatedTrigger.parentElement?.querySelector(".text-destructive")).toBeNull();
		fireEvent.keyDown(updatedTrigger, { key: "Enter" });
		expect(retry).toHaveBeenCalledTimes(2);
		fireEvent.keyDown(item(t("agents.chat.permissionLabel"))!, { key: "Enter" });
		const inheritRadio = await screen.findByRole("menuitemradio", {
			name: new RegExp(`^${launchPermissionLabel("inherit")}`),
		});
		expect(inheritRadio.textContent).toContain(
			t("agents.permission.serverDefaultHint", {
				host: "Build box",
				mode: t("agents.chat.permissionSkip"),
			}),
		);
		expect(inheritRadio.className).toContain("text-destructive");
	});

	it("omits remote permission while reading and keeps terminal-only servers and cloud runs unchanged", async () => {
		const reading = remoteState({ state: { status: "reading" } });
		const { rerender } = render(
			<WorkNewRunLine state={reading} disabled={false} />,
		);
		const trigger = screen.getByRole("button", { name: t("work.new.runSettings") });
		expect(trigger.textContent).toBe(PROVIDERS.claude.label);
		expect(screen.getByRole("button", { name: "Build box" })).toBeTruthy();
		fireEvent.keyDown(trigger, { key: "Enter" });
		fireEvent.keyDown(item(t("agents.chat.permissionLabel"))!, { key: "Enter" });
		const checkingRadio = await screen.findByRole("menuitemradio", {
			name: new RegExp(launchPermissionLabel("inherit")),
		});
		expect(checkingRadio.textContent).toContain(
			t("agents.permission.serverCheckingHint", { host: "Build box" }),
		);
		closeLaunchMenu();

		// Server without a Dure backend (terminal mode, profile undefined) must not show server permission suffixes.
		const terminalOnly = remoteState({
			state: { status: "unreadable" },
		});
		terminalOnly.profile = undefined;
		rerender(<WorkNewRunLine state={terminalOnly} disabled={false} />);
		expect(
			screen.getByRole("button", { name: t("work.new.runSettings") }).textContent,
		).toBe(PROVIDERS.claude.label);
		expect(screen.getByRole("button", { name: "Build box" })).toBeTruthy();
	});
});

it("keeps Auto checked during profile discovery and never shows the placeholder while applying", async () => {
	const shown = newState(false, { kind: "own" });
	shown.choices.autoProvider = true;
	shown.auto = {
		refreshPreview: vi.fn(), levels: false, queuedLevels: false, levelPick: undefined, route: undefined, enabled: false, supported: false, checkingProfile: true,
		missing: false, pending: true, error: undefined, pick: undefined,
	};
	const view = render(<WorkNewRunLine state={shown} disabled={false} />);
	const button = screen.getByRole("button", { name: t("work.new.runSettings") });
	expect(button.textContent).toContain(t("work.new.checkingAccounts"));
	fireEvent.keyDown(button, { key: "Enter" });
	fireEvent.keyDown(item(t("agents.chat.modelLabel"))!, { key: "Enter" });
	const [first] = await screen.findAllByRole("menuitemradio");
	expect(first.textContent).toContain(t("common.checking"));
	expect(first.getAttribute("aria-checked")).toBe("true");
	view.rerender(<WorkNewRunLine state={{ ...shown, auto: { ...shown.auto, pending: false, checkingProfile: false } }}
		disabled />);
	expect(button.textContent).toBe(t("settings.general.defaultProvider.auto"));
});
