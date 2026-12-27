// @vitest-environment jsdom
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	prepareLogin: vi.fn(),
	share: vi.fn(),
	open: vi.fn(),
	showErrorToast: vi.fn(),
}));
vi.mock("@/lib/agents/remoteAccountOverlay", () => ({
	prepareRemoteAccountLogin: mocks.prepareLogin,
	shareSignInWithServer: mocks.share,
}));
vi.mock("@/components/agents/useSignInDialog", () => ({
	useSignInDialog: () => ({ open: mocks.open, dialog: null }),
}));
vi.mock("@/lib/toast", () => ({ showErrorToast: mocks.showErrorToast }));

import { askServerSignIn } from "@/components/agents/ServerSignInQuestion";
import { StructuredTerminalRecoveryStatus } from "@/components/terminal/structured/StructuredTerminalRecoveryStatus";
import { ServerSignInNeededError } from "@/lib/agents/serverSignIn";
import { t } from "@/lib/i18n";
import { paneActionSnapshot } from "@/lib/workspace/pane/paneActionRegistry";

const target = {
	host: { id: "host-1", name: "build-box", host: "build.example", port: 22, user: "dev", auth: "auto" as const },
	account: { id: "acc-work", provider: "claude" as const, name: "Work", dir: "/accounts/claude-work" },
	cwd: "/srv/repo",
};
const refusal = new ServerSignInNeededError("Work", "build-box").message;
const startSession = vi.fn(async () => true);

const show = (error = refusal) =>
	render(
		<StructuredTerminalRecoveryStatus
			paneId="agent:asks"
			error={error}
			attachRecovery={{
				intent: "resume",
				ownerKey: "fixture-runtime",
				context: "pane=agent:asks",
				resume: async () => {},
				startSession,
				askServerSignIn: askServerSignIn(target),
			}}
		/>,
	);
const button = (name: string) => screen.getByRole("button", { name });
const signIn = () => button(t("agents.serverSignIn.signIn", { host: "build-box" }));
const copy = () => button(t("agents.serverSignIn.copy"));
const press = (control: HTMLElement) => act(async () => control.click());

beforeEach(() => {
	vi.resetAllMocks();
	startSession.mockResolvedValue(true);
	mocks.prepareLogin.mockResolvedValue({ commandLine: "claude auth login", signedIn: false });
	mocks.share.mockResolvedValue(undefined);
});
afterEach(cleanup);

it("asks where the agent was to appear, and copies nothing by itself", () => {
	show();
	expect(screen.getByText(t("agents.serverSignIn.question", { account: "Work", host: "build-box" }))).toBeTruthy();
	expect(screen.getByText(t("agents.serverSignIn.shared"))).toBeTruthy();
	expect(screen.getAllByRole("button")).toEqual([signIn(), copy()]);
	expect(mocks.share).not.toHaveBeenCalled();
	expect(mocks.prepareLogin).not.toHaveBeenCalled();
});

it("offers other agents no pane action that answers for the person", () => {
	show();
	const names = paneActionSnapshot("agent:asks")?.actions ?? [];
	expect(names).not.toContain(t("agents.serverSignIn.copy"));
	expect(names).not.toContain(t("agents.serverSignIn.signIn", { host: "build-box" }));
});

it("signs in on the server and starts once that is done", async () => {
	show();
	await press(signIn());
	expect(mocks.prepareLogin).toHaveBeenCalledExactlyOnceWith(target);
	const [request] = mocks.open.mock.calls[0];
	expect(request.action).toEqual({ kind: "host_terminal", host: target.host, commandLine: "claude auth login" });
	expect(startSession).not.toHaveBeenCalled();
	await act(async () => request.onSignedIn());
	expect(startSession).toHaveBeenCalledOnce();
	expect(mocks.share).not.toHaveBeenCalled();
});

it("just starts when somebody signed in there meanwhile", async () => {
	mocks.prepareLogin.mockResolvedValue({ commandLine: "claude auth login", signedIn: true });
	show();
	await press(signIn());
	expect(mocks.open).not.toHaveBeenCalled();
	expect(startSession).toHaveBeenCalledOnce();
});

it("copies when that is chosen, then starts", async () => {
	show();
	await press(copy());
	expect(mocks.share).toHaveBeenCalledExactlyOnceWith(target);
	expect(startSession).toHaveBeenCalledOnce();
});

it("says why a copy failed, starts nothing and still asks", async () => {
	mocks.share.mockRejectedValue(new Error("Permission denied"));
	show();
	await press(copy());
	expect(mocks.showErrorToast).toHaveBeenCalledWith("Permission denied");
	expect(startSession).not.toHaveBeenCalled();
	expect((copy() as HTMLButtonElement).disabled).toBe(false);
});

it("asks nothing after any other failure", () => {
	show("Permission denied (publickey)");
	expect(screen.queryByText(t("agents.serverSignIn.shared"))).toBeNull();
});
