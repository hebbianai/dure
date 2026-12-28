// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useWorkSignIn, WorkSignInPlace } from "@/components/work/useWorkSignIn";
import { WorkSignInPanel } from "@/components/work/WorkSignInPanel";
import { quickDispatchFailureMessage } from "@/lib/agents/quickDispatch/quickDispatchFailure";
import { startFailureDetails } from "@/lib/agents/startStepFailure";
import { t } from "@/lib/i18n";
import { DureAgentRunError } from "@/lib/ipc/dureAgentRun";
import type { useWorkNew } from "./useWorkNew";
import { WorkNewRecovery } from "./WorkNewRecovery";

const calls = vi.hoisted(() => ({
	exit: (_code: number) => {},
	local: vi.fn(),
	remote: vi.fn(),
	end: vi.fn(),
	refresh: vi.fn(),
	space: vi.fn(),
}));
vi.mock("@/lib/workspace/desktop/desktopPlatform", async (original) => ({
	...(await original<typeof import("@/lib/workspace/desktop/desktopPlatform")>()),
	detectDesktopPlatform: () => "linux",
}));
vi.mock("@/lib/workspace/dock/standaloneShellTerminal", () => ({ createHmuxStandaloneShellSession: calls.local }));
vi.mock("@/lib/hmux/remote/remoteHmuxTerminalSession", () => ({ createRemoteHmuxShellSession: calls.remote }));
vi.mock("@/lib/ipc/hmux", async (original) => {
	const actual = await original<typeof import("@/lib/ipc/hmux")>();
	return { ...actual, hmux: { ...actual.hmux, terminateStandalone: calls.end } };
});
vi.mock("@/lib/agents/agentInstalls", async (original) => ({
	...(await original<typeof import("@/lib/agents/agentInstalls")>()),
	refreshInstalledProviders: calls.refresh,
}));
vi.mock("@/lib/workspace/dock/openCommandTerminal", async (original) => ({
	...(await original<typeof import("@/lib/workspace/dock/openCommandTerminal")>()),
	openCommandTerminalPanel: calls.space,
}));
vi.mock("@/components/terminal/TerminalView", () => ({
	TerminalView: ({ sessionId, onHmuxSessionExit }: {
		sessionId: string; onHmuxSessionExit?: (receipt: { exitCode: number }) => void;
	}) => {
		calls.exit = (exitCode) => onHmuxSessionExit?.({ exitCode });
		return <div>{sessionId}</div>;
	},
}));

const missing = new DureAgentRunError("agent_spawn_provider_preflight_failed", "provider preflight check failed", {
	reasonCode: "provider_executable_unavailable",
});
const installed = vi.fn();
function New({ hostId = null, inWork = true, cause = missing }: { hostId?: string | null; inWork?: boolean; cause?: Error }) {
	const setup = useWorkSignIn(() => {});
	const state = {
		hosts: [{ id: "host-1", name: "Build box" }],
		choices: { provider: "kimi", hostId },
		activeSpaceId: "space-1",
	} as unknown as ReturnType<typeof useWorkNew>;
	const details = startFailureDetails(cause);
	const failure = details ? { text: quickDispatchFailureMessage(cause, hostId ? "Build box" : null), details } : undefined;
	return (
		<WorkSignInPlace.Provider value={inWork ? setup.open : null}>
			<WorkNewRecovery
				terminal={{ intents: [], waiting: undefined, disabled: true, start: vi.fn() }}
				state={state}
				cause={cause}
				failure={failure}
				onInstalled={installed}
			/>
			<WorkSignInPanel signIn={setup} behind={false} />
		</WorkSignInPlace.Provider>
	);
}
const install = () => fireEvent.click(screen.getByRole("button", { name: t("agents.install.action", { provider: "Kimi Code" }) }));

beforeEach(() => {
	calls.local.mockResolvedValue({ created: { sessionId: "install-1", workspaceId: "ws-1" }, binding: {} });
	calls.remote.mockResolvedValue({ session: { sessionId: "install-there" }, binding: {}, depart: calls.end });
	calls.end.mockResolvedValue(undefined);
});
afterEach(() => {
	cleanup();
	vi.resetAllMocks();
});

it("keeps the refused check in the details beside the installer", () => {
	const { container } = render(<New />);
	expect(container.textContent).not.toContain("provider_executable_unavailable");
	fireEvent.click(screen.getByRole("button", { name: t("common.viewErrorDetails") }));
	expect(container.querySelector("pre")?.textContent).toBe("agent_spawn_provider_preflight_failed\nprovider_executable_unavailable");
});

it("installs a missing CLI beside New, and the start can be tried again once it worked (#4173)", async () => {
	render(<New />);
	expect(screen.getByText(t("agents.install.missingHere", { provider: "Kimi Code" }))).toBeTruthy();
	install();
	expect((await screen.findByText("install-1")).closest("aside")?.getAttribute("aria-label")).toBe(
		t("agents.install.running", { provider: "Kimi Code" }),
	);
	expect(JSON.stringify(calls.local.mock.calls)).toContain("https://code.kimi.com/kimi-code/install.sh");
	act(() => calls.exit(1));
	expect(screen.getByText("install-1")).toBeTruthy();
	expect(installed).not.toHaveBeenCalled();
	act(() => calls.exit(0));
	expect(screen.queryByText("install-1")).toBeNull();
	expect(installed).toHaveBeenCalledOnce();
	expect(calls.refresh).toHaveBeenCalledOnce();
	expect(calls.space).not.toHaveBeenCalled();
});

it("lets an installer on this computer finish when Work goes away, and ends a server's terminal", async () => {
	const here = render(<New />);
	install();
	await screen.findByText("install-1");
	here.unmount();
	expect(calls.end).not.toHaveBeenCalled();
	const there = render(<New hostId="host-1" />);
	expect(there.container.textContent).toContain(t("agents.install.missingOn", { provider: "Kimi Code", server: "Build box" }));
	install();
	await screen.findByText("install-there");
	expect(calls.remote).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ hostId: "host-1" }));
	there.unmount();
	await waitFor(() => expect(calls.end).toHaveBeenCalledOnce());
});

it("lets an installer whose terminal is still opening go on when Work goes away", async () => {
	let opened = (_session: unknown) => {};
	calls.local.mockReturnValue(new Promise((resolve) => {
		opened = resolve;
	}));
	const here = render(<New />);
	install();
	await waitFor(() => expect(calls.local).toHaveBeenCalledOnce());
	here.unmount();
	await act(async () => opened({ created: { sessionId: "install-1", workspaceId: "ws-1" }, binding: {} }));
	expect(calls.end).not.toHaveBeenCalled();
});

it.each([
	["another reason", <New key="new" cause={new Error("The folder is gone")} />],
	["the CLI missing on a server", <New key="new" hostId="host-1" />],
])("keeps what a later start failed with when the installer ends: %s", async (_name, cause) => {
	const view = render(<New key="new" />);
	install();
	await screen.findByText("install-1");
	view.rerender(cause);
	act(() => calls.exit(0));
	expect(calls.refresh).toHaveBeenCalledOnce();
	expect(installed).not.toHaveBeenCalled();
});

it("installs in the Space where New is a pane of it", () => {
	render(<New inWork={false} />);
	install();
	expect(calls.space).toHaveBeenCalledOnce();
	expect(calls.local).not.toHaveBeenCalled();
});

it("shows running hint, non-zero exit status, and retries the installer from the WorkSignInPanel footer", async () => {
	render(<New />);
	install();
	const terminal = await screen.findByText("install-1");
	const aside = terminal.closest("aside") as HTMLElement;
	const footer = () => aside.querySelector('[data-slot="sign-in-terminal-footer"]') as HTMLElement;

	expect(within(footer()).getByText(t("agents.signIn.terminal.closesWhenFinished"))).toBeTruthy();
	expect(within(footer()).getByRole("button", { name: t("common.cancel") })).toBeTruthy();

	act(() => calls.exit(127));
	expect(within(footer()).getByRole("alert").textContent).toBe(
		t("agents.signIn.terminal.exitedWithCode", { code: 127 }),
	);
	expect(within(footer()).getByRole("button", { name: t("common.close") })).toBeTruthy();

	calls.local.mockResolvedValueOnce({ created: { sessionId: "install-2", workspaceId: "ws-2" }, binding: {} });
	fireEvent.click(within(footer()).getByRole("button", { name: t("common.retry") }));
	expect(await screen.findByText("install-2")).toBeTruthy();
	expect(calls.end).toHaveBeenCalledExactlyOnceWith("install-1", "ws-1");
	expect(within(footer()).queryByRole("alert")).toBeNull();
	expect(within(footer()).getByText(t("agents.signIn.terminal.closesWhenFinished"))).toBeTruthy();

	act(() => calls.exit(0));
	expect(screen.queryByText("install-2")).toBeNull();
	expect(installed).toHaveBeenCalledOnce();
	expect(calls.refresh).toHaveBeenCalledOnce();
});
