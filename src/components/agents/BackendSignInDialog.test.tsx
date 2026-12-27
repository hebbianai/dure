// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { act } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
	BackendSignInDialog,
	type BackendSignInDialogTarget,
} from "@/components/agents/BackendSignInDialog";
import type {
	BackendSignInState,
	BackendSignInTarget,
} from "@/lib/agents/backendSignIn";
import { setLang, t } from "@/lib/i18n";

const mocks = vi.hoisted(() => ({
	run: vi.fn(),
	openUrl: vi.fn(async () => {}),
	copy: vi.fn(async () => {}),
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
	writeText: mocks.copy,
}));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: mocks.openUrl }));
vi.mock("@/lib/agents/backendSignIn", async (original) => ({
	...(await original<typeof import("@/lib/agents/backendSignIn")>()),
	runBackendSignIn: mocks.run,
}));

const PAGE = "https://auth.example.com/device";
const server = "build-box";
const provider = "Codex";
let say: (state: BackendSignInState) => void;
const answer = vi.fn(async () => {});
const cancel = vi.fn();

beforeEach(() => {
	setLang("en");
	vi.clearAllMocks();
	mocks.run.mockImplementation(
		(_target: BackendSignInTarget, onState: typeof say) => {
			say = onState;
			return { answer, cancel };
		},
	);
});
afterEach(cleanup);

function open(target: Partial<BackendSignInDialogTarget> = {}) {
	const onClose = vi.fn();
	const onSignedIn = vi.fn();
	const view = render(
		<BackendSignInDialog
			target={{
				profileId: "build-box",
				server,
				provider: "codex",
				accounts: [{ id: "codex-work", name: "work" }],
				...target,
			}}
			onClose={onClose}
			onSignedIn={onSignedIn}
		/>,
	);
	return { ...view, onClose, onSignedIn };
}
const button = (name: string) => screen.getByRole("button", { name });
const again = { account: { name: "work", directory: "codex-work" } };

it("names a new account, then shows its page and code", async () => {
	open();
	expect(screen.getByRole("dialog").textContent).toContain(
		t("agents.signIn.addTitle", { provider: provider, server }),
	);
	expect(mocks.run).not.toHaveBeenCalled();
	const name = screen.getByLabelText(t("agents.signIn.name"));
	fireEvent.change(name, { target: { value: "work" } });
	fireEvent.click(button(t("common.login")));
	expect(screen.getByRole("alert").textContent).toBe(
		t("agents.signIn.nameTaken", { server }),
	);
	fireEvent.change(name, { target: { value: "side" } });
	fireEvent.click(button(t("common.login")));
	expect(mocks.run.mock.calls[0][0]).toEqual({
		profileId: "build-box",
		provider: "codex",
		directory: "codex-side",
		again: false,
	});
	act(() =>
		say({ kind: "waiting", url: PAGE, code: "ABCD-12345", asksForCode: false }),
	);
	expect(screen.getByText(PAGE)).toBeTruthy();
	expect(screen.getByText("ABCD-12345")).toBeTruthy();
	expect(button(t("common.copyLink"))).toBeTruthy();
	expect(button(t("common.copyCode"))).toBeTruthy();
	expect(screen.getByText(t("agents.signIn.caution"))).toBeTruthy();
	expect(document.activeElement).toBe(button(t("agents.signIn.openPage")));
	fireEvent.click(button(t("agents.signIn.openPage")));
	expect(mocks.openUrl).toHaveBeenCalledExactlyOnceWith(PAGE);
});

it("shows a long page by its host and path, and copies and opens all of it", () => {
	open(again);
	const url = "https://claude.ai/oauth/authorize?client_id=1&state=abc";
	act(() => say({ kind: "waiting", url, asksForCode: true }));
	expect(screen.getByText("https://claude.ai/oauth/authorize")).toBeTruthy();
	fireEvent.click(button(t("common.copyLink")));
	expect(mocks.copy).toHaveBeenCalledExactlyOnceWith(url);
	fireEvent.click(button(t("agents.signIn.openPage")));
	expect(mocks.openUrl).toHaveBeenCalledExactlyOnceWith(url);
});

it("sends nothing to the form it was opened from", () => {
	const submit = vi.fn();
	render(
		<form onSubmit={submit}>
			<BackendSignInDialog
				target={{ profileId: "build-box", server, provider: "codex", accounts: [] }}
				onClose={vi.fn()}
			/>
		</form>,
	);
	fireEvent.click(button(t("common.login")));
	act(() => say({ kind: "waiting", url: PAGE, asksForCode: true }));
	fireEvent.change(screen.getByLabelText(t("agents.signIn.pasteCode")), {
		target: { value: "ABCD-12345" },
	});
	fireEvent.click(button(t("agents.signIn.sendCode")));
	expect(answer).toHaveBeenCalledExactlyOnceWith("ABCD-12345");
	expect(submit).not.toHaveBeenCalled();
});

it("cancels the sign-in when its window closes", () => {
	open(again);
	expect(cancel).not.toHaveBeenCalled();
	window.dispatchEvent(new Event("pagehide"));
	expect(cancel).toHaveBeenCalledOnce();
});

it("needs no name for a new account", () => {
	open();
	fireEvent.click(button(t("common.login")));
	expect(mocks.run.mock.calls[0][0].directory).toBeUndefined();
});

it("signs a registered account in again at once, and says when it is done", () => {
	const { onSignedIn, onClose } = open(again);
	expect(mocks.run.mock.calls[0][0]).toMatchObject({
		directory: "codex-work",
		again: true,
	});
	// Nothing Enter would cancel has the focus while it starts.
	expect(document.activeElement).toBe(screen.getByRole("dialog"));
	act(() => say({ kind: "finishing" }));
	expect(screen.queryByRole("button", { name: t("common.cancel") })).toBeNull();
	act(() => say({ kind: "done", name: "work" }));
	expect(onSignedIn).toHaveBeenCalledOnce();
	expect(screen.getByRole("status").textContent).toBe(
		t("agents.signIn.done", { account: "work", server }),
	);
	expect(document.activeElement).toBe(button(t("common.done")));
	fireEvent.click(button(t("common.done")));
	expect(onClose).toHaveBeenCalledOnce();
});

it("cancels the sign-in however it closes", () => {
	const view = open(again);
	fireEvent.click(button(t("common.cancel")));
	expect(view.onClose).toHaveBeenCalledOnce();
	view.unmount();
	expect(cancel).toHaveBeenCalledOnce();
	const escaped = open(again);
	fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
	expect(escaped.onClose).toHaveBeenCalledOnce();
});

it("sends back the code the page shows", async () => {
	open(again);
	act(() => say({ kind: "waiting", url: PAGE, asksForCode: true }));
	const field = screen.getByLabelText<HTMLInputElement>(
		t("agents.signIn.pasteCode"),
	);
	fireEvent.change(field, { target: { value: "two words" } });
	fireEvent.click(button(t("agents.signIn.sendCode")));
	expect(answer).not.toHaveBeenCalled();
	expect(screen.getByRole("alert").textContent).toBe(
		t("agents.signIn.codeInvalid"),
	);
	fireEvent.change(field, { target: { value: " code#state " } });
	fireEvent.click(button(t("agents.signIn.sendCode")));
	await waitFor(() => expect(field.value).toBe(""));
	expect(answer).toHaveBeenCalledExactlyOnceWith("code#state");
});

it("says what went wrong in a sentence, keeps the codes behind the button and tries the same folder again", () => {
	open();
	fireEvent.click(button(t("common.login")));
	act(() =>
		say({
			kind: "failed",
			reason: "expired",
			detail: "provider_sign_in_expired",
			directory: "codex-2",
		}),
	);
	expect(screen.getByRole("alert").textContent).toBe(
		t("agents.signIn.failed.expired"),
	);
	expect(screen.queryByText("provider_sign_in_expired")).toBeNull();
	fireEvent.click(button(t("common.viewErrorDetails")));
	expect(screen.getByText("provider_sign_in_expired")).toBeTruthy();
	fireEvent.click(button(t("common.retry")));
	expect(mocks.run.mock.calls[1][0]).toMatchObject({ directory: "codex-2" });
});

it("uses local copy for profileId local and opens the full Google OAuth URL", async () => {
	const url =
		"https://accounts.google.com/o/oauth2/auth?client_id=test&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&state=abc";
	const { onSignedIn } = open({
		profileId: "local",
		server: undefined,
		provider: "antigravity",
		account: { name: "work", directory: "antigravity-work" },
		accounts: [],
	});
	expect(
		screen.getByRole("dialog", {
			name: t("common.loginWithName", { provider: "Antigravity", name: "work" }),
		}),
	).toBeTruthy();
	expect(screen.getByText(t("agents.signIn.local.intro", { provider: "Antigravity" }))).toBeTruthy();
	expect(screen.getByText(t("agents.signIn.local.starting"))).toBeTruthy();
	expect(mocks.run.mock.calls[0][0]).toEqual({
		profileId: "local",
		provider: "antigravity",
		directory: "antigravity-work",
		again: true,
	});

	act(() => say({ kind: "waiting", url, asksForCode: true }));
	expect(screen.getByText("https://accounts.google.com/o/oauth2/auth")).toBeTruthy();
	fireEvent.click(button(t("common.copyLink")));
	expect(mocks.copy).toHaveBeenCalledExactlyOnceWith(url);
	fireEvent.click(button(t("agents.signIn.openPage")));
	expect(mocks.openUrl).toHaveBeenCalledExactlyOnceWith(url);

	fireEvent.change(screen.getByLabelText(t("agents.signIn.pasteCode")), {
		target: { value: "4/0A-auth-code" },
	});
	fireEvent.click(button(t("agents.signIn.sendCode")));
	await waitFor(() => expect(answer).toHaveBeenCalledExactlyOnceWith("4/0A-auth-code"));

	act(() => say({ kind: "finishing" }));
	expect(screen.getByText(t("agents.signIn.local.finishing"))).toBeTruthy();
	act(() => say({ kind: "done", name: "work" }));
	expect(onSignedIn).toHaveBeenCalledOnce();
	expect(screen.getByRole("status").textContent).toBe(
		t("agents.signIn.local.done", { account: "work" }),
	);
});

it("uses local failure copy for profileId local", () => {
	open({
		profileId: "local",
		server: undefined,
		provider: "antigravity",
		account: { name: "work", directory: "antigravity-work" },
		accounts: [],
	});
	act(() =>
		say({
			kind: "failed",
			reason: "unreachable",
			detail: "backend_transport_timeout",
			directory: "antigravity-work",
		}),
	);
	expect(screen.getByRole("alert").textContent).toBe(
		t("agents.signIn.local.failed.unreachable"),
	);
});
