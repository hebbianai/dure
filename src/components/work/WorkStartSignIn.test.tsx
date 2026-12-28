// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { StrictMode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { providerDefaultRemoteLoginCmd } from "@/lib/agents/providers";
import { WorkConversationArea } from "@/components/work/WorkConversationArea";
import { WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import { WorkFailedStart } from "@/components/work/WorkFailedStart";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { t } from "@/lib/i18n";
import type { FailedStart } from "@/lib/work/failedStart";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { startSignIn } from "@/lib/work/startSignIn";
import type { BackendSignInState } from "@/lib/agents/backendSignIn";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";
import type { SshHostConfig } from "@/types";

const calls = vi.hoisted(() => ({
	exit: (_code: number) => {}, signIn: vi.fn(), cancel: vi.fn(), confirm: vi.fn(), retry: vi.fn(), remote: vi.fn(), local: vi.fn(), depart: vi.fn(), toast: vi.fn(),
}));
vi.mock("@/lib/work/failedStart", () => ({ confirmStartLogin: calls.confirm, retryStart: calls.retry }));
vi.mock("@/lib/workspace/dock/standaloneShellTerminal", () => ({ createHmuxStandaloneShellSession: calls.local }));
vi.mock("@/lib/hmux/remote/remoteHmuxTerminalSession", () => ({ createRemoteHmuxShellSession: calls.remote }));
vi.mock("@/lib/agents/backendSignIn", async (original) => ({
	...(await original<typeof import("@/lib/agents/backendSignIn")>()),
	runBackendSignIn: calls.signIn,
}));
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
	step: { stage: "structured_launch", errorCode: "codex_app_server_credential_unavailable", providerId: "codex", sameAccount: true },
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
		hostId: host.id, ownerId: expect.any(String), commandLine: `${providerDefaultRemoteLoginCmd("codex")} && exit`,
	});
	expect(calls.local).not.toHaveBeenCalled();
	act(() => calls.exit(0));
	expect(useFailedStarts.getState().starts.get("row")).toBe(start);
	expect(screen.queryByText("login-1")).toBeNull();
	expect(calls.depart).toHaveBeenCalledOnce();
	expect(calls.retry).not.toHaveBeenCalled();
});

it("replaces the old login failure only for the start whose sign-in finished", async () => {
	const other = { ...start, operationId: "start-b", agentId: "agent-b" };
	useFailedStarts.getState().keep("other", other);
	show();
	click();
	await screen.findByText("login-1");
	act(() => calls.exit(0));
	const signedIn = t("agents.startFailure.signedIn", { retry: t("common.retry") });
	expect(screen.getByRole("status").textContent).toContain(signedIn);
	expect(screen.queryByRole("button", { name: /Build/ })).toBeNull();
	expect(useFailedStarts.getState().answered.has("other")).toBe(false);
	expect(calls.retry).not.toHaveBeenCalled();

	// A repeated reading of this failure is still answered. A new one is not.
	act(() => useFailedStarts.getState().keep("row", { ...start }));
	expect(screen.getByRole("status").textContent).toContain(signedIn);
	for (const later of [
		{ ...start, lastSequence: 2 },
		other,
		{ ...start, login: { provider: "codex" as const, referenceId: "codex-team" } },
		{ ...start, authority: { ...start.authority, revision: "next" } },
	]) {
		act(() => useFailedStarts.getState().keep("row", later));
		expect(screen.getByRole("status").textContent).not.toContain(signedIn);
		expect(screen.getByRole("button", { name: /Build/ })).toBeTruthy();
	}
});

it("does not clear a newer failure that arrived while the sign-in was open", async () => {
	show();
	click();
	await screen.findByText("login-1");
	act(() => useFailedStarts.getState().keep("row", { ...start, lastSequence: 2 }));
	act(() => calls.exit(0));
	expect(screen.getByRole("button", { name: /Build/ })).toBeTruthy();
	expect(useFailedStarts.getState().answered.has("row")).toBe(false);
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
		kind: "backend", directory: "codex-team",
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

describe("a named login on a remote backend (#3940)", () => {
	const named: FailedStart = { ...start, login: { provider: "codex", referenceId: "codex-team" } };
	const unlisted = { ...named, unlisted: { profile: "build", sinceMs: 1 }, onlyRemove: true } as const;
	let say: (state: BackendSignInState) => void;
	beforeEach(() => {
		calls.signIn.mockImplementation((_target, onState) => {
			say = onState;
			return { answer: vi.fn(), cancel: calls.cancel };
		});
	});
	const present = async (failed: FailedStart) => {
		useFailedStarts.getState().keep("row", failed);
		const view = render(
			<WorkConversationArea rowKey={row.key} sideOpen={false}><WorkFailedStart row={row} name="review" line={null} /></WorkConversationArea>,
		);
		click();
		await screen.findByRole("dialog");
		return view;
	};

	it("signs in again in the dialog, with no terminal, and the start can be tried again", async () => {
		await present(named);
		expect(calls.confirm).toHaveBeenCalledExactlyOnceWith(named);
		expect(screen.getByRole("dialog").textContent).toContain(
			t("agents.signIn.againTitle", { account: "team", provider: "Codex", server: "Build" }),
		);
		expect(calls.signIn.mock.calls.map(([target]) => target)).toEqual([
			{ profileId: "build", provider: "codex", directory: "codex-team", again: true },
		]);
		expect(calls.local).not.toHaveBeenCalled();
		expect(calls.remote).not.toHaveBeenCalled();
		expect(document.querySelector("aside")).toBeNull();
		act(() => say({ kind: "done", name: "team" }));
		fireEvent.click(screen.getByRole("button", { name: t("common.done") }));
		expect(screen.queryByRole("dialog")).toBeNull();
		expect(screen.getByRole("status").textContent).toContain(t("agents.startFailure.signedIn", { retry: t("common.retry") }));
		expect(calls.retry).not.toHaveBeenCalled();
		fireEvent.click(screen.getByRole("button", { name: t("common.retry") }));
		expect(calls.retry).toHaveBeenCalledExactlyOnceWith("build", named);
	});

	it("answers a child's start only once its login is signed in", async () => {
		await present(unlisted);
		fireEvent.click(screen.getByRole("button", { name: t("common.cancel") }));
		expect(calls.cancel).toHaveBeenCalledOnce();
		expect(screen.queryByRole("dialog")).toBeNull();
		expect(useFailedStarts.getState().starts.has("row")).toBe(true);
		click();
		await screen.findByRole("dialog");
		act(() => say({ kind: "done", name: "team" }));
		// Its row goes with the answer: not before the person read it.
		expect(screen.getByRole("dialog").textContent).toContain(
			t("agents.signIn.done", { account: "team", server: "Build" }),
		);
		expect(useFailedStarts.getState().starts.has("row")).toBe(true);
		fireEvent.click(screen.getByRole("button", { name: t("common.done") }));
		expect(useFailedStarts.getState().starts.has("row")).toBe(false);
	});

	it("answers a child's start whose conversation closes after its login is signed in", async () => {
		const view = await present(unlisted);
		act(() => say({ kind: "done", name: "team" }));
		view.unmount();
		expect(useFailedStarts.getState().starts.has("row")).toBe(false);
	});

	it("names the server it can't reach", async () => {
		calls.confirm.mockRejectedValue(
			new DureBackendRequestError("backend_transport_unavailable", "the backend request failed", { kind: "transport" }),
		);
		useFailedStarts.getState().keep("row", named);
		show();
		click();
		await waitFor(() => expect(calls.toast).toHaveBeenCalledExactlyOnceWith(
			t("agents.signIn.failed.unreachable", { server: "Build" }),
		));
		expect(screen.queryByRole("dialog")).toBeNull();
	});

	it("cancels when the conversation closes", async () => {
		const view = await present(named);
		expect(calls.cancel).not.toHaveBeenCalled();
		view.unmount();
		expect(calls.cancel).toHaveBeenCalledOnce();
	});

	it("opens nothing if the Run has changed, and says why", async () => {
		calls.confirm.mockRejectedValue(new Error("changed"));
		useFailedStarts.getState().keep("row", named);
		show();
		click();
		await waitFor(() => expect(calls.toast).toHaveBeenCalledExactlyOnceWith("changed"));
		expect(calls.signIn).not.toHaveBeenCalled();
		expect(screen.queryByRole("dialog")).toBeNull();
	});

	it("says a backend too old for it needs an update", async () => {
		await present(named);
		act(() => say({ kind: "failed", reason: "outdated", detail: "provider_sign_in_unsupported" }));
		expect(screen.getByRole("alert").textContent).toContain(
			t("agents.signIn.failed.outdated", { provider: "Codex", server: "Build" }),
		);
		expect(calls.local).not.toHaveBeenCalled();
	});
});
