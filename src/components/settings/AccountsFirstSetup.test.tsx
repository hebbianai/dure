// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { AccountsPage } from "./AccountsPage";
import { rereadLoginIdentity } from "@/lib/agents/loginIdentity";
import { setLang, t } from "@/lib/i18n";
import { useStore } from "@/store";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const mocks = vi.hoisted(() => ({
	get: vi.fn(),
	setup: vi.fn(),
	shell: vi.fn(),
	register: vi.fn(),
	error: vi.fn(),
}));
vi.mock("@/lib/toast", async (original) => ({
	...(await original<typeof import("@/lib/toast")>()),
	showErrorToast: mocks.error,
}));
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	accountLoginIdentity: async (id: string, dir?: string) => ({
		status: id === provider && !dir ? systemIdentity : "authenticated",
	}),
	antigravitySetupCommand: mocks.setup,
	appHomeInfo: async () => ({ appRoot: "/home/.dure" }),
	createAccountDir: async () => ({ dir: "/home/.dure/accounts/antigravity-work", created: true }),
	listDir: async () => [{ name: "antigravity-work", isDir: true }],
	codexSignInWarning: async () => null,
	hmux: { terminateStandalone: async () => {} },
}));
vi.mock("@/lib/workspace/dock/standaloneShellTerminal", async (original) => ({
	...(await original<typeof import("@/lib/workspace/dock/standaloneShellTerminal")>()),
	createHmuxStandaloneShellSession: mocks.shell,
}));
vi.mock("@/components/terminal/TerminalView", () => ({
	TerminalView: ({ onHmuxSessionExit }: { onHmuxSessionExit(receipt: { exitCode: number }): void }) =>
		<button type="button" onClick={() => onHmuxSessionExit({ exitCode: 0 })}>Exit agy</button>,
}));
vi.mock("@/lib/ipc/dureAccountRecovery", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureAccountRecovery")>()),
	createAccountRecoveryClient: (server: string) => ({ get: (provider: string) => mocks.get(server, provider) }),
}));
vi.mock("@/lib/ipc/dureBackendProfiles", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureBackendProfiles")>()),
	listDureBackendProfiles: async () => [{ id: "local", kind: "local" }, { id: "studio", kind: "ssh" }],
}));
vi.mock("@/lib/agents/registeredAccountSync", () => ({ useRegisteredAccountSync: () => undefined }));
vi.mock("@/lib/agents/accountProfilePreflight", () => ({ preflightAccountProfileCreation: async () => {} }));
vi.mock("@/lib/ipc/dureProviderCredentialProfile", () => ({ registerDureProviderCredentialProfile: mocks.register }));
vi.mock("@/lib/ipc/dureProviderSignIn", () => ({
	createProviderSignInClient: () => ({
		start: async (profileDirectoryName: string) => ({
			signIn: { signInId: "one", stage: "signed_in", profileDirectoryName },
			authority: testDureBackendRouteAuthority("here", "one"),
		}),
	}),
}));
vi.mock("@/components/usage/useRecentUsage", () => ({ useRecentUsage: () => ({ checkWhenBehind: vi.fn() }) }));

const provider = "antigravity";
const account = { id: "acc-1", provider, name: "Work", dir: "/home/.dure/accounts/antigravity-work" } as const;
const command = "env AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1 agy --gemini_dir /home/.dure/accounts/antigravity-work/.gemini";
const finish = /Finish setup/;
const note = /Finish Antigravity setup before starting a terminal agent with a task/;
let open: boolean | undefined;
let system: boolean | undefined;
let systemIdentity: "unknown" | "authenticated";
let signedIn: boolean;
let registered: boolean;

beforeEach(() => {
	setLang("en");
	open = true;
	system = false;
	systemIdentity = "authenticated";
	rereadLoginIdentity(provider, undefined);
	signedIn = true;
	registered = true;
	useStore.setState({ accounts: [account], activeAccounts: {}, installedAgents: [provider] });
	mocks.get.mockImplementation(async (server, providerId) => ({
		providerId,
		routeAuthority: testDureBackendRouteAuthority(server, "one", server),
		policy: null,
		profiles: providerId === provider && registered
			? [{ providerId, referenceId: "antigravity-work", credentialGeneration: "one" }] : [],
		defaultFirstSetupOpen: providerId === provider && system,
		logins: new Map([["one", { signedIn, usage: null, firstSetupOpen: open }]]),
	}));
	mocks.setup.mockResolvedValue(command);
	mocks.shell.mockResolvedValue({ created: { sessionId: "one", workspaceId: "desk" } });
	mocks.register.mockImplementation(async () => { registered = true; });
});
afterEach(() => {
	cleanup();
	vi.clearAllMocks();
	useStore.setState({ accounts: [], installedAgents: [] });
	setLang("ko");
});

it.each(["exit", "close"])("opens just this login without a task and rereads setup on %s", async (end) => {
	render(<AccountsPage />);
	const button = await screen.findByRole("button", { name: /Finish setup.*Work/ });
	expect(screen.getByText(note)).toBeTruthy();
	expect(button.getAttribute("aria-describedby")).toBe(screen.getByText(note).id);
	button.focus();
	fireEvent.click(button);
	await screen.findByText("Exit agy");
	const dialog = within(screen.getByRole("dialog"));
	expect(dialog.getByText("Once you have answered the questions, close this window.")).toBeTruthy();
	expect(dialog.queryByText(t("agents.signIn.terminal.closesWhenFinished"))).toBeNull();
	expect(dialog.getByRole("button", { name: t("common.done") })).toBeTruthy();
	expect(mocks.setup).toHaveBeenCalledExactlyOnceWith(account.dir);
	expect(mocks.shell).toHaveBeenCalledExactlyOnceWith({ commandLine: command });
	expect(useStore.getState().activeAccounts.antigravity).toBeUndefined();
	open = false;
	fireEvent.click(screen.getByText(end === "exit" ? "Exit agy" : t("common.done")));
	await waitFor(() => expect(screen.queryByRole("button", { name: finish })).toBeNull());
	expect(screen.queryByText(note)).toBeNull();
});

it.each([false, undefined])("keeps a completed or unknown setup quiet (%s)", async (status) => {
	open = status;
	system = true;
	render(<AccountsPage />);
	const button = await screen.findByRole("button", { name: finish });
	expect(within(screen.getByRole("radio", { name: "Work" })).queryByText(note)).toBeNull();
	expect(button.getAttribute("aria-label")).toContain(t("agents.account.defaultCli"));
	fireEvent.click(button);
	await waitFor(() => expect(mocks.shell).toHaveBeenCalledExactlyOnceWith({ commandLine: "agy" }));
	expect(mocks.setup).not.toHaveBeenCalled();
});

it("shows only Sign in when setup is open on a signed-out login", async () => {
	signedIn = false;
	system = true;
	render(<AccountsPage />);
	await screen.findByRole("button", { name: /Sign in.*Work/ });
	const row = within(screen.getByRole("radio", { name: "Work" }));
	expect(row.queryByRole("button", { name: finish })).toBeNull();
	expect(row.queryByText(note)).toBeNull();
	expect(screen.getByRole("button", { name: finish }).getAttribute("aria-label")).toContain(t("agents.account.defaultCli"));
});

it("shows setup on the new account as soon as its backend sign-in finishes", async () => {
	registered = false;
	useStore.setState({ accounts: [] });
	render(<AccountsPage initialAddingProvider={provider} />);
	const input = screen.getByPlaceholderText(t("settings.accounts.namePlaceholder"));
	fireEvent.change(input, { target: { value: "Work" } });
	fireEvent.click(screen.getByRole("button", { name: t("common.add") }));
	fireEvent.click(await screen.findByRole("button", { name: t("common.done") }));
	expect(mocks.register.mock.calls[0][0].profileDirectoryName).toBe("antigravity-work");
	await screen.findByRole("button", { name: /Finish setup.*Work/ });
	expect(mocks.shell).not.toHaveBeenCalled();
});

it("explains setup on the server without offering a local terminal or automatic recovery", async () => {
	render(<AccountsPage embedded target={{ route: "accounts", provider, server: "studio" }} />);
	await screen.findByText(/on this server without a task/);
	expect(screen.queryByRole("button", { name: finish })).toBeNull();
	expect(screen.queryByText(t("settings.recovery.title"))).toBeNull();
	expect(mocks.shell).not.toHaveBeenCalled();
});

it("never falls back to the default when the selected login is no longer available", async () => {
	mocks.setup.mockImplementationOnce(async () => {
		signedIn = false;
		return null;
	});
	render(<AccountsPage />);
	fireEvent.click(await screen.findByRole("button", { name: /Finish setup.*Work/ }));
	await waitFor(() => expect(mocks.error).toHaveBeenCalledWith(expect.stringContaining(t("agents.accountCheck.loginUnreadable"))));
	expect(mocks.shell).not.toHaveBeenCalled();
	await screen.findByRole("button", { name: /Sign in.*Work/ });
	expect(screen.queryByRole("button", { name: finish })).toBeNull();
});

it("says how to finish setup without a button when the CLI is unavailable", async () => {
	useStore.setState({ installedAgents: [] });
	render(<AccountsPage />);
	await screen.findByText("Antigravity's command (agy) wasn't found on this computer. Install it to finish the setup.");
	expect(screen.queryByRole("button", { name: finish })).toBeNull();
	expect(mocks.shell).not.toHaveBeenCalled();
});

it("names sign-in on the default setup button when the login is unknown", async () => {
	systemIdentity = "unknown";
	system = true;
	render(<AccountsPage />);
	const button = await screen.findByRole("button", { name: /Sign in and finish setup.*System login/ });
	expect(button.textContent).toBe("Sign in and finish setup");
	fireEvent.click(button);
	await screen.findByText("Exit agy");
	expect(mocks.shell).toHaveBeenCalledExactlyOnceWith({ commandLine: "agy" });
	expect(screen.getByText("Once you have answered the questions, close this window.")).toBeTruthy();
	fireEvent.click(screen.getByRole("button", { name: t("common.done") }));
});

it("rereads setup after signing in from the default login menu", async () => {
	systemIdentity = "unknown";
	open = false;
	const { container } = render(<AccountsPage />);
	const section = within(container.querySelector<HTMLElement>('[data-provider="antigravity"]')!);
	const row = within(section.getByRole("radio", { name: t("agents.account.defaultCli") }));
	const menu = await row.findByTitle(t("settings.accounts.actionsMenu"));
	fireEvent.pointerDown(menu, { button: 0, ctrlKey: false });
	fireEvent.click(await screen.findByRole("menuitem", { name: t("agents.signIn.again") }));
	await screen.findByText("Exit agy");
	expect(screen.getByText(t("agents.signIn.terminal.closesWhenFinished"))).toBeTruthy();
	expect(screen.getByRole("button", { name: t("common.cancel") })).toBeTruthy();
	system = true;
	fireEvent.click(screen.getByText("Exit agy"));
	await row.findByRole("button", { name: /Sign in and finish setup/ });
});
