// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { WorkSignInPlace } from "@/components/work/useWorkSignIn";
import { resetGeminiExtensionsForTest } from "@/lib/agents/geminiExtension";
import { setLang } from "@/lib/i18n";
import { remoteHmuxManagedBinding } from "@/lib/terminal/terminalBinding";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { GeminiExtensionNotice } from "./GeminiExtension";

const mocks = vi.hoisted(() => ({ request: vi.fn(), open: vi.fn() }));
vi.mock("@/lib/ipc/dureBackend", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureBackend")>()),
	createDureBackendRequester: () => mocks.request,
}));

const source = "/Dure's files/gemini-extensions/dure-lifecycle-v2";
const own = { key: "a".repeat(64), directory: null, home: "/home/me", dismissed: false };
const work = { key: "b".repeat(64), directory: "gemini-work", home: "/data/accounts/gemini-work", dismissed: false };
const local = managedAgentFixture({ provider: "gemini" });
const host = { id: "studio", name: "Studio", host: "backend.example.test", port: 22, user: "dure", auth: "auto" } as const;
const remote = managedAgentFixture({
	provider: "gemini",
	runtimeBinding: remoteHmuxManagedBinding("session-1", "desk", "studio", "nonce", "one", undefined,
		"acc-1", ".dure/accounts/gemini-work", "studio"),
});
function answer(profileId = "local", homes = [own, work]) {
	return { routeAuthority: testDureBackendRouteAuthority("server", "one", profileId),
		result: { schemaVersion: 1, source, homes } };
}
function show(agent = local) {
	return render(<WorkSignInPlace.Provider value={mocks.open}><GeminiExtensionNotice agent={agent} /></WorkSignInPlace.Provider>);
}

beforeEach(() => {
	setLang("en");
	useStore.setState({ sshHosts: [host], accounts: [] });
	mocks.request.mockResolvedValue(answer());
});
afterEach(() => {
	cleanup();
	resetGeminiExtensionsForTest();
	vi.resetAllMocks();
});

it("sends Not now for just this version and home on the observed backend", async () => {
	show();
	expect(await screen.findByText("Dure doesn't see when this agent works, finishes or asks for approval. For that, Gemini needs Dure's extension.")).toBeTruthy();
	mocks.request.mockResolvedValue(answer("local", [{ ...own, dismissed: true }, work]));
	fireEvent.click(screen.getByText("Not now"));
	await waitFor(() => expect(screen.queryByText("Install extension")).toBeNull());
	expect(mocks.request).toHaveBeenCalledWith("provider_extension.gemini", { schemaVersion: 1, dismiss: own.key },
		{ kind: "exact", authority: answer().routeAuthority });
	expect(mocks.open).not.toHaveBeenCalled();
});

it("keeps a valid offer through a timeout, a failed dismissal and a remount", async () => {
	const first = show();
	await screen.findByText("Install extension");
	const callsAfterMount = mocks.request.mock.calls.length;
	await act(async () => { fireEvent(window, new Event("focus")); });
	expect(mocks.request).toHaveBeenCalledTimes(callsAfterMount);
	const now = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 2 * 60 * 1000 + 1);
	try {
		mocks.request.mockRejectedValue(new Error("timeout"));
		await act(async () => { fireEvent(window, new Event("focus")); });
		expect(screen.getByText("Install extension")).toBeTruthy();
		await act(async () => { fireEvent.click(screen.getByText("Not now")); });
		expect(screen.getByText("Not now")).toBeTruthy();
		first.unmount();
		mocks.request.mockReturnValue(new Promise(() => {}));
		show();
		expect(screen.getByText("Install extension")).toBeTruthy();
	} finally {
		now.mockRestore();
	}
});

it("uses the local setup terminal and verifies installation again after exit zero", async () => {
	show();
	fireEvent.click(await screen.findByText("Install extension"));
	await waitFor(() => expect(mocks.open).toHaveBeenCalledOnce());
	const [target] = mocks.open.mock.calls[0];
	expect(target.label).toBe("Install Dure's Gemini extension");
	expect(target.action).toEqual({ kind: "command", command:
		"exec env GEMINI_CLI_HOME='/home/me' gemini extensions install '/Dure'\\''s files/gemini-extensions/dure-lifecycle-v2'" });
	expect(screen.getByText("Not now")).toBeTruthy();
	mocks.request.mockResolvedValue(answer("local", [work]));
	await act(async () => {
		expect(await target.verify()).toBe(true);
		target.onSignedIn();
	});
	expect(mocks.request).toHaveBeenLastCalledWith("provider_extension.gemini", { schemaVersion: 1 },
		{ kind: "exact", authority: answer().routeAuthority });
	expect(await screen.findByText("Installed. This agent reports to Dure from its next start, and new ones do from now on.")).toBeTruthy();
	const now = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 2 * 60 * 1000 + 1);
	try {
		mocks.request.mockResolvedValue(answer());
		await act(async () => { fireEvent(window, new Event("focus")); });
		expect(screen.getByText("Install extension")).toBeTruthy();
		expect(screen.queryByRole("status")).toBeNull();
	} finally {
		now.mockRestore();
	}
});

it("does not confirm a declined install or an unreadable version probe even if Gemini exits zero", async () => {
	show();
	fireEvent.click(await screen.findByText("Install extension"));
	const [target] = mocks.open.mock.calls[0];
	await act(async () => { expect(await target.verify()).toBe(false); });
	expect(screen.getByText("Not now")).toBeTruthy();
	expect(screen.queryByRole("status")).toBeNull();
	mocks.request.mockResolvedValue({
		routeAuthority: testDureBackendRouteAuthority("server", "one", "local"),
		result: { schemaVersion: 1, homes: [] },
	});
	await act(async () => { expect(await target.verify()).toBe(false); });
	expect(screen.getByText("Not now")).toBeTruthy();
	expect(screen.queryByRole("status")).toBeNull();
});

it.each(["\\'", "!"])("rejects unsafe shell characters %s in the home or staged source", async (unsafe) => {
	for (const field of ["home", "source"]) {
		const result = answer();
		if (field === "home") result.result.homes = [{ ...own, home: `/home/a${unsafe}b` }];
		else result.result.source = `/home/a${unsafe}b${source}`;
		mocks.request.mockResolvedValue(result);
		await act(async () => { show(); });
		expect(screen.queryByText("Install extension")).toBeNull();
		cleanup();
	}
});

it("keeps an SSH agent on its bound host and dedicated Gemini home", async () => {
	mocks.request.mockResolvedValue(answer("studio"));
	show(remote);
	fireEvent.click(await screen.findByText("Install extension"));
	expect(screen.getByText(/on Studio\./)).toBeTruthy();
	await waitFor(() => expect(mocks.open).toHaveBeenCalledOnce());
	expect(mocks.open.mock.calls[0][0]).toMatchObject({
		label: "Install Dure's Gemini extension on Studio",
		action: { kind: "host_terminal", host, commandLine: expect.stringContaining("exec env GEMINI_CLI_HOME='/data/accounts/gemini-work' gemini extensions install ") },
	});
});

it("ignores a stale SSH account directory for a provider-default launch", async () => {
	mocks.request.mockResolvedValue(answer("studio"));
	show({ ...remote, executionProfile: { kind: "provider_default" } });
	fireEvent.click(await screen.findByText("Install extension"));
	expect(mocks.open.mock.calls[0][0].action.commandLine).toContain("GEMINI_CLI_HOME='/home/me'");
});

it.each(["unsupported", "mismatched route", "installed", "dismissed", "unsafe path"])("offers nothing for %s", async (reason) => {
	if (reason === "unsupported") mocks.request.mockRejectedValue(new Error("unsupported"));
	if (reason === "mismatched route") mocks.request.mockResolvedValue(answer("studio"));
	if (reason === "installed") mocks.request.mockResolvedValue(answer("local", [work]));
	if (reason === "dismissed") mocks.request.mockResolvedValue(answer("local", [{ ...own, dismissed: true }]));
	if (reason === "unsafe path") mocks.request.mockResolvedValue(answer("local", [{ ...own, home: "/home/me\nexit" }]));
	await act(async () => { show(); });
	expect(mocks.request).toHaveBeenCalled();
	expect(screen.queryByText("Install extension")).toBeNull();
});
