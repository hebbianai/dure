// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { StrictMode } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { WorkConversationArea } from "@/components/work/WorkConversationArea";
import { WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import { WorkFailedStart } from "@/components/work/WorkFailedStart";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { t } from "@/lib/i18n";
import type { FailedStart } from "@/lib/work/failedStart";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { startSignIn } from "@/lib/work/startSignIn";
import { useStore } from "@/store";
import type { SshHostConfig } from "@/types";

const calls = vi.hoisted(() => ({
	exit: (_code: number) => {}, confirm: vi.fn(), retry: vi.fn(), remote: vi.fn(), local: vi.fn(), depart: vi.fn(), toast: vi.fn(),
}));
vi.mock("@/lib/work/failedStart", () => ({ confirmStartLogin: calls.confirm, retryStart: calls.retry }));
vi.mock("@/lib/workspace/dock/standaloneShellTerminal", () => ({ createHmuxStandaloneShellSession: calls.local }));
vi.mock("@/lib/hmux/remote/remoteHmuxTerminalSession", () => ({ createRemoteHmuxShellSession: calls.remote }));
vi.mock("@/lib/toast", () => ({ showErrorToast: calls.toast }));
vi.mock("@/components/terminal/TerminalView", () => ({
	TerminalView: ({ sessionId, onHmuxSessionExit }: {
		sessionId: string; onHmuxSessionExit?: (receipt: { exitCode: number }) => void;
	}) => {
		calls.exit = (exitCode) => onHmuxSessionExit?.({ exitCode });
		return <div>{sessionId}</div>;
	},
}));
vi.mock("@/lib/team/direct/appDirectConversations", () => {
	const state = { rows: [], sources: [] };
	return { directConversations: () => ({ subscribe: () => () => {}, getState: () => state }) };
});

const remote = { host: "build.example", port: 22, user: "dev" };
const host = { ...remote, id: "host-a", name: "Build" } as SshHostConfig;
const start = {
	operationId: "start-a", agentId: "agent-a", name: "review", lastSequence: 1, planToken: "plan-a",
	authority: {
		schemaVersion: 1, profileId: "build", revision: "rev", backend: { id: "server", generation: "one" },
		target: { source: "ssh", hostId: "build", remote },
	},
	step: { stage: "structured_launch", errorCode: "codex_app_server_credential_unavailable", providerId: "codex" },
	login: { provider: "codex" },
} satisfies FailedStart;
const row = { key: "row", direct: { source: { profile: "build" } } } as WorkRow;
const shell = { session: { sessionId: "login-1" }, binding: {}, depart: calls.depart };
const show = () => render(
	<StrictMode>
		<WorkConversationArea rowKey={row.key} sideOpen={false}>
			<section><WorkFailedStart row={row} name="review" line={null} /></section>
		</WorkConversationArea>
	</StrictMode>,
);
const click = () => fireEvent.click(screen.getByRole("button", { name: /Build/ }));

beforeEach(() => {
	useStore.setState({ sshHosts: [host] });
	useFailedStarts.setState({ ...useFailedStarts.getInitialState(), starts: new Map([["row", start]]) }, true);
	calls.remote.mockResolvedValue(shell);
	calls.depart.mockResolvedValue(undefined);
});
afterEach(() => {
	cleanup();
	useStore.setState({ sshHosts: [] });
	useFailedStarts.setState(useFailedStarts.getInitialState(), true);
	vi.resetAllMocks();
});

it("opens the login of a child with no conversation, without offering to retry", async () => {
	const unlisted = { profile: "build", sinceMs: 1 };
	useFailedStarts.getState().keep("row", { ...start, unlisted, onlyRemove: true });
	render(<WorkDirectConversation row={{
		key: "row", child: { agentId: "agent-a", name: "review", profile: "build" }, waits: true, startWaits: true,
	}} />);
	expect(screen.queryByRole("button", { name: t("common.retry") })).toBeNull();
	click();
	expect(await screen.findByText("login-1")).toBeTruthy();
	expect(calls.remote).toHaveBeenCalledOnce();
	act(() => calls.exit(1));
	expect(useFailedStarts.getState().starts.has("row")).toBe(true);
	act(() => calls.exit(0));
	expect(useFailedStarts.getState().starts.has("row")).toBe(false);
	expect(calls.retry).not.toHaveBeenCalled();
});

it("opens one separate terminal beside the conversation on the Run's host and never retries", async () => {
	show();
	expect(calls.remote).not.toHaveBeenCalled();
	click();
	click();
	const terminal = await screen.findByText("login-1");
	expect(terminal.closest("aside")).not.toBeNull();
	expect(terminal.closest("section")).toBeNull();
	expect(calls.remote).toHaveBeenCalledExactlyOnceWith({
		hostId: host.id, ownerId: expect.any(String), commandLine: "env -u CODEX_HOME codex login --device-auth",
	});
	expect(calls.local).not.toHaveBeenCalled();
	act(() => calls.exit(0));
	expect(useFailedStarts.getState().starts.get("row")).toBe(start);
	expect(screen.queryByText("login-1")).toBeNull();
	expect(calls.depart).toHaveBeenCalledOnce();
	expect(calls.retry).not.toHaveBeenCalled();
});

it("keeps a sign-in that failed to be read, until it is closed or tried again", async () => {
	show();
	click();
	await screen.findByText("login-1");
	act(() => calls.exit(1));
	expect(screen.getByText("login-1")).toBeTruthy();
	calls.remote.mockResolvedValue({ ...shell, session: { sessionId: "login-2" } });
	click();
	expect(await screen.findByText("login-2")).toBeTruthy();
	expect(calls.depart).toHaveBeenCalledOnce();
	fireEvent.click(screen.getByRole("button", { name: t("common.close") }));
	expect(screen.queryByText("login-2")).toBeNull();
	expect(calls.depart).toHaveBeenCalledTimes(2);
});

it("departs a late shell after the conversation closes", async () => {
	let finish!: (value: typeof shell) => void;
	calls.remote.mockReturnValue(new Promise<typeof shell>((resolve) => { finish = resolve; }));
	const view = show();
	click();
	await waitFor(() => expect(calls.remote).toHaveBeenCalledOnce());
	view.unmount();
	finish(shell);
	await waitFor(() => expect(calls.depart).toHaveBeenCalledOnce());
});

it("does not start a shell if the Run has changed", async () => {
	calls.confirm.mockRejectedValue(new Error("changed"));
	show();
	click();
	await waitFor(() => expect(calls.toast).toHaveBeenCalledOnce());
	expect(calls.remote).not.toHaveBeenCalled();
	expect(calls.local).not.toHaveBeenCalled();
});

it("never falls back from another computer or missing named login to the local default", () => {
	expect(startSignIn(start, "other", [], [host])).toBeUndefined();
	expect(startSignIn(start, "build", [], [])).toBeUndefined();
	expect(startSignIn(start, "build", [], [host, { ...host, id: "same" }])).toBeUndefined();
	const named: FailedStart = { ...start, login: { provider: "codex", referenceId: "codex-team" } };
	expect(startSignIn(named, "build", [], [host])?.action).toEqual({
		kind: "command", command: "dure accounts add codex --backend build --name team",
	});
	const here = { ...start.authority, profileId: "local", target: { source: "local", hostId: "local" } } as const;
	expect(startSignIn({ ...named, authority: here }, "local", [], [])).toBeUndefined();
	expect(startSignIn({ ...start, authority: here }, "local", [], [])?.action.kind).toBe("command");
});

it("signs in the account whose folder a Run's login is named for (#3930)", () => {
	const here = { ...start.authority, profileId: "local", target: { source: "local", hostId: "local" } } as const;
	const named: FailedStart = { ...start, authority: here, login: { provider: "codex", referenceId: "codex-team" } };
	const team = { id: "acc-team", provider: "codex" as const, name: "Team", dir: "/accounts/codex-team" };
	const target = startSignIn(named, "local", [team], []);
	expect(target?.action).toMatchObject({ kind: "command", command: expect.stringContaining("/accounts/codex-team") });
	expect(target?.label).toContain("Team");
});
