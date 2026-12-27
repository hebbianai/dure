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
const refusal = new ServerSignInNeededError("Work", "build-box");
const start = vi.fn(async () => {});

/** A pane whose agent was started once, and refused with `failure`. */
const show = async (failure: Error = refusal) => {
	start.mockRejectedValueOnce(failure);
	render(
		<StructuredTerminalRecoveryStatus
			paneId="agent:asks"
			error="session_exited"
			attachRecovery={{
				intent: "resume",
				remote: true,
				ownerKey: "fixture-runtime",
				context: "pane=agent:asks",
				resume: start,
				askServerSignIn: askServerSignIn(target),
			}}
		/>,
	);
	await press(button(t("terminal.recovery.resume")));
	start.mockClear();
};
const button = (name: string) => screen.getByRole("button", { name });
const signIn = () => button(t("agents.serverSignIn.signIn", { host: "build-box" }));
const copy = () => button(t("agents.serverSignIn.copy"));
const press = (control: HTMLElement) => act(async () => control.click());

beforeEach(() => {
	vi.resetAllMocks();
	start.mockResolvedValue(undefined);
	mocks.prepareLogin.mockResolvedValue({ commandLine: "claude auth login", signedIn: false });
	mocks.share.mockResolvedValue(undefined);
});
afterEach(cleanup);

it("asks where the agent was to appear, and copies nothing by itself", async () => {
	await show();
	const status = screen.getByRole("status");
	expect(status.textContent).toBe(t("agents.serverSignIn.question", { account: "Work", host: "build-box" }));
	// No line breaks inside a name.
	const whole = (place: HTMLElement) =>
		Array.from(place.querySelectorAll(".whitespace-nowrap"), (name) => name.textContent);
	// Each language has its own order.
	expect(whole(status).sort()).toEqual(["build-box", "“Work”"]);
	expect(whole(signIn())).toEqual(["build-box"]);
	expect(screen.getByText(t("agents.serverSignIn.shared"))).toBeTruthy();
	expect(screen.getAllByRole("button")).toEqual([signIn(), copy()]);
	expect(mocks.share).not.toHaveBeenCalled();
	expect(mocks.prepareLogin).not.toHaveBeenCalled();
});

it("offers other agents no pane action that answers for the person", async () => {
	await show();
	expect(paneActionSnapshot("agent:asks")?.actions).toEqual(["resume"]);
});

it("signs in on the server and starts once that is done", async () => {
	await show();
	await press(signIn());
	expect(mocks.prepareLogin).toHaveBeenCalledExactlyOnceWith(target);
	const [request] = mocks.open.mock.calls[0];
	expect(request.action).toEqual({ kind: "host_terminal", host: target.host, commandLine: "claude auth login" });
	expect(start).not.toHaveBeenCalled();
	await act(async () => request.onSignedIn());
	expect(start).toHaveBeenCalledOnce();
	expect(mocks.share).not.toHaveBeenCalled();
});

it("just starts when somebody signed in there meanwhile", async () => {
	mocks.prepareLogin.mockResolvedValue({ commandLine: "claude auth login", signedIn: true });
	await show();
	await press(signIn());
	expect(mocks.open).not.toHaveBeenCalled();
	expect(start).toHaveBeenCalledOnce();
});

it("copies when that is chosen, then starts", async () => {
	await show();
	await press(copy());
	expect(mocks.share).toHaveBeenCalledExactlyOnceWith(target);
	expect(start).toHaveBeenCalledOnce();
});

it("says why a copy failed, starts nothing and still asks", async () => {
	mocks.share.mockRejectedValue(new Error("Permission denied"));
	await show();
	await press(copy());
	expect(mocks.showErrorToast).toHaveBeenCalledWith("Permission denied");
	expect(start).not.toHaveBeenCalled();
	expect((copy() as HTMLButtonElement).disabled).toBe(false);
});

it("offers only the server sign-in when there is nothing here to copy", async () => {
	await show(new ServerSignInNeededError("Work", "build-box", false));
	expect(screen.getAllByRole("button")).toEqual([signIn()]);
	expect(screen.queryByText(t("agents.serverSignIn.shared"))).toBeNull();
});

it("asks nothing after any other failure", async () => {
	await show(new Error("Permission denied (publickey)"));
	expect(screen.queryByText(t("agents.serverSignIn.shared"))).toBeNull();
});
