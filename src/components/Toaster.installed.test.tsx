// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { Toaster } from "@/components/Toaster";
import * as telemetry from "@/components/common/useTelemetryState";
import * as folders from "@/lib/agents/folderQuestions";
import { setLang } from "@/lib/i18n";
import { AppUpdate } from "@/lib/ipc/appUpdateFeed";
import * as folderEvents from "@/lib/ipc/dureFolderQuestions";
import { normalizePersistedState, persistedSlice } from "@/lib/persistence/persistedAppState";
import { AppUpdateSession } from "@/lib/platform/appUpdateSession";
import { classifyAppCompatibility } from "@/lib/platform/backendCompatibility";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { NO_PREVIOUS_BACKEND, usePreviousBackendStore } from "@/lib/platform/previousBackend";
import { frontendRuntimeObservation } from "@/lib/platform/frontendRuntimeObservation";
import { resetUpdateNotices } from "@/lib/updates/updateNotice";
import type { WhatsNewEntry } from "@/lib/updates/whatsNew";
import * as windows from "@/lib/workspace/window/windows";
import { DEFAULT_UI_PREFS, useStore } from "@/store";

const built = vi.hoisted(() => ({ whatsNewEntries: [] as WhatsNewEntry[] }));
vi.mock("@/lib/updates/whatsNewEntries", () => built);

const quietStart = 10 * 60_000;
const now = Date.UTC(2027, 0, 2, 9);
const entry = (version: string, pr: number, text: string): WhatsNewEntry => ({ version, pr, area: "work", text });
const prefs = () => useStore.getState().uiPrefs.appUpdateReminder;
const line = () => screen.queryByText((_, element) =>
	element?.getAttribute("data-slot") === "alert-description" && /^Dure /.test(element.textContent ?? ""))?.textContent ?? null;
const button = (name: string) => screen.queryByRole("button", { name });
const QUESTION: folderEvents.FolderQuestion = {
	operationId: "run", folder: "/repo", provider: "claude", account: null, agentName: "review",
	askedBy: null, askedAtMs: 1, accountGone: false, schedule: null,
};
const settle = () => act(async () => {
	await vi.dynamicImportSettled();
	await vi.advanceTimersByTimeAsync(0);
});

/** Starts Dure `version`: a new window over the settings as they were saved. */
async function start(version: string, { loading = false } = {}) {
	cleanup();
	sessionStorage.clear();
	resetUpdateNotices();
	const saved = JSON.parse(JSON.stringify(persistedSlice(useStore.getState())));
	useStore.setState({ uiPrefs: normalizePersistedState(saved).uiPrefs });
	running(version);
	const view = render(<Toaster />);
	if (!loading) await settle();
	return view;
}
function running(version: string) {
	useBackendCompatibilityStore.setState({
		compatibility: classifyAppCompatibility(frontendRuntimeObservation, {
			name: "Dure", protocolVersion: 1, buildId: version, packageVersion: version, features: [],
		}),
	});
}
function ranBefore(version: string | undefined, prefs = {}) {
	useStore.setState({
		projects: [], agents: [], sshHosts: [],
		uiPrefs: {
			...DEFAULT_UI_PREFS, onboardingDismissed: true,
			appUpdateReminder: version ? { version } : undefined, ...prefs,
		},
	});
}

const backend = (shown: Partial<typeof NO_PREVIOUS_BACKEND>) =>
	act(() => usePreviousBackendStore.setState({ shown: { ...NO_PREVIOUS_BACKEND, ...shown } }));

beforeEach(() => {
	vi.useFakeTimers({ now });
	backend({ start: "up" });
	vi.spyOn(folders, "useFolderQuestions").mockReturnValue([]);
	vi.spyOn(folderEvents, "onFolderTrustedOnPhone").mockResolvedValue(vi.fn());
	setLang("en");
	built.whatsNewEntries = [
		entry("0.3.179", 5673, "Go straight to unanswered questions under newer messages"),
		entry("0.3.178", 5655, "A desktop push says first that a private address would become public"),
		entry("0.3.177", 5662, "Say when an agent's turn has shown no output for an hour"),
		entry("0.3.176", 5653, "A paired phone gets its servers"),
	];
	ranBefore("0.3.176");
});

afterEach(() => {
	cleanup();
	resetUpdateNotices();
	sessionStorage.clear();
	vi.unstubAllEnvs();
	vi.restoreAllMocks();
	vi.useRealTimers();
	useBackendCompatibilityStore.setState({ compatibility: null });
	usePreviousBackendStore.setState({ shown: NO_PREVIOUS_BACKEND });
	useStore.setState({ uiPrefs: DEFAULT_UI_PREFS });
	setLang("ko");
});

it("says once what is installed and shows what changed since the version before, over three versions", async () => {
	await start("0.3.179");
	expect(line()).toBe("Dure 0.3.179 is installed");
	expect(screen.getByText("0.3.179").closest("[aria-live]")?.getAttribute("aria-live")).toBe("polite");
	fireEvent.click(button("What's new")!);
	await settle();
	// The line stays as long as its list does.
	expect(line()).toBe("Dure 0.3.179 is installed");
	const dialog = screen.getByRole("dialog", { name: "What's new" });
	expect(within(dialog).getByText("Since 0.3.176")).toBeTruthy();
	expect(within(dialog).getAllByRole("link").map((link) => link.textContent)).toEqual(
		built.whatsNewEntries.slice(0, 3).map(({ text }) => text),
	);
	fireEvent.keyDown(dialog, { key: "Escape" });
	await settle();
	expect(screen.queryByRole("dialog")).toBeNull();
	expect(line()).toBeNull();
	await start("0.3.179");
	expect(line()).toBeNull();
	// Settings still begins its list there.
	expect(prefs()?.since).toBe("0.3.176");
});

it("is over after a close, and after a restart while it was open", async () => {
	await start("0.3.179");
	fireEvent.click(button("Close")!);
	expect(line()).toBeNull();
	await start("0.3.179");
	expect(line()).toBeNull();

	await start("0.3.180");
	expect(line()).toBe("Dure 0.3.180 is installed");
	await start("0.3.180");
	expect(line()).toBeNull();
});

it("comes back silently after a reload of the window while it was open", async () => {
	const view = await start("0.3.179");
	view.unmount();
	render(<Toaster />);
	await settle();
	expect(line()).toBe("Dure 0.3.179 is installed");
	expect(screen.getByText("0.3.179").closest("[aria-live]")?.getAttribute("aria-live")).toBe("off");
});

it("is over once its list was opened, also after a reload", async () => {
	const view = await start("0.3.179");
	fireEvent.click(button("What's new")!);
	await settle();
	view.unmount();
	render(<Toaster />);
	await settle();
	expect(line()).toBeNull();
});

it("keeps its list behind another window and gives the corner to an agent's question for good", async () => {
	const visibility = vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
	const questions = vi.mocked(folders.useFolderQuestions);
	const view = await start("0.3.179");
	fireEvent.click(button("What's new")!);
	await settle();
	visibility.mockReturnValue("hidden");
	act(() => void document.dispatchEvent(new Event("visibilitychange")));
	expect(screen.getByRole("dialog", { name: "What's new" })).toBeTruthy();
	visibility.mockReturnValue("visible");
	act(() => void document.dispatchEvent(new Event("visibilitychange")));
	questions.mockReturnValue([QUESTION]);
	view.rerender(<Toaster />);
	await settle();
	expect(screen.queryByRole("dialog", { name: "What's new" })).toBeNull();
	questions.mockReturnValue([]);
	view.rerender(<Toaster />);
	await settle();
	expect(line()).toBeNull();
});

it("waits until this computer's backend is up and stays through a later restart of it", async () => {
	for (const shown of [{}, { start: "starting" }, { start: "up", updatingData: true }, { start: "failed" }] as const) {
		backend(shown);
		await start("0.3.179");
		expect(line(), JSON.stringify(shown)).toBeNull();
		expect(prefs()?.unsaid).toBe(true);
	}
	backend({ start: "up" });
	await settle();
	expect(line()).toBe("Dure 0.3.179 is installed");
	backend({ start: "starting" });
	expect(line()).toBe("Dure 0.3.179 is installed");
});

it("gives the keyboard back to where the person was", async () => {
	const composer = document.body.appendChild(document.createElement("textarea"));
	await start("0.3.179");
	composer.focus();
	act(() => button("What's new")!.focus());
	fireEvent.click(button("What's new")!);
	await settle();
	fireEvent.keyDown(screen.getByRole("dialog", { name: "What's new" }), { key: "Escape" });
	await settle();
	expect(document.activeElement).toBe(composer);
	composer.remove();
});

it("survives a restart before it was seen", async () => {
	await start("0.3.179", { loading: true });
	expect(line()).toBeNull();
	expect(prefs()).toMatchObject({ version: "0.3.179", since: "0.3.176", unsaid: true });
	await start("0.3.179");
	expect(line()).toBe("Dure 0.3.179 is installed");
});

it("shows in the main window only, and another window spends nothing", async () => {
	const main = vi.spyOn(windows, "isMainWindow").mockReturnValue(false);
	await start("0.3.179");
	expect(line()).toBeNull();
	expect(prefs()).toEqual({ version: "0.3.176" });
	main.mockReturnValue(true);
	await start("0.3.179");
	expect(line()).toBe("Dure 0.3.179 is installed");
});

it("waits behind an agent's question without being spent", async () => {
	const questions = vi.mocked(folders.useFolderQuestions).mockReturnValue([QUESTION]);
	const view = await start("0.3.179");
	expect(line()).toBeNull();
	expect(prefs()?.unsaid).toBe(true);
	questions.mockReturnValue([]);
	view.rerender(<Toaster />);
	await settle();
	expect(line()).toBe("Dure 0.3.179 is installed");
	expect(prefs()?.unsaid).toBeUndefined();
});

it("has the corner before the telemetry question, also while its list loads", async () => {
	vi.spyOn(telemetry, "useTelemetryState").mockReturnValue({
		state: { effective: "pending", choice: null }, busy: false, choose: vi.fn(),
	});
	const question = () => screen.queryByRole("heading", { name: "Anonymous usage data" });
	await start("0.3.179", { loading: true });
	expect(question()).toBeNull();
	await settle();
	expect(question()).toBeNull();
	fireEvent.click(button("Close")!);
	expect(question()).toBeTruthy();
});

it("says nothing on a first install, after going back and in a worktree build", async () => {
	ranBefore(undefined, { onboardingDismissed: false });
	const view = await start("0.3.179", { loading: true });
	// A first run that adds something later has still not updated.
	act(() => useStore.getState().setUiPrefs({ onboardingDismissed: true }));
	await settle();
	view.rerender(<Toaster />);
	expect(line()).toBeNull();

	ranBefore("0.3.180");
	await start("0.3.179");
	expect(line()).toBeNull();
	expect(prefs()).toMatchObject({ version: "0.3.179" });
	expect(prefs()).not.toHaveProperty("since");

	ranBefore("0.3.176");
	vi.stubEnv("VITE_DURE_WORKTREE_RELEASE_PROFILE", JSON.stringify({
		sourceChannel: "dev-a-0123456789", targetChannel: "release-a-0123456789",
		identifier: "io.hebbian.ade.release.0123456789", dataStoreIdentifier: Array(16).fill(1),
	}));
	await start("0.3.179");
	expect(line()).toBeNull();
});

it("shows an existing user with nothing remembered the installed version only", async () => {
	ranBefore(undefined);
	await start("0.3.179");
	expect(line()).toBe("Dure 0.3.179 is installed");
	fireEvent.click(button("What's new")!);
	await settle();
	expect(screen.getByText("Dure 0.3.179")).toBeTruthy();
	expect(screen.getAllByRole("link")).toHaveLength(1);
});

it("says so in the list when nothing in it is for the person, and offers none in a build without", async () => {
	built.whatsNewEntries = built.whatsNewEntries.slice(3);
	await start("0.3.179");
	expect(line()).toBe("Dure 0.3.179 is installed");
	fireEvent.click(button("What's new")!);
	await settle();
	expect(screen.getByText("Only internal changes since 0.3.176.")).toBeTruthy();
	built.whatsNewEntries = [];
	await start("0.3.180");
	expect(line()).toBe("Dure 0.3.180 is installed");
	expect(button("What's new")).toBeNull();
});

it("gives way to a newer version that is ready and doesn't come back after it", async () => {
	await start("0.3.179");
	expect(line()).toBe("Dure 0.3.179 is installed");
	act(() => {
		new AppUpdateSession("dure.app", new AppUpdate({ rid: 1, currentVersion: "0.3.179", version: "0.3.180" }), vi.fn()).publish();
	});
	await settle();
	expect(line()).toBe("Dure 0.3.179 is installed");
	fireEvent.click(button("What's new")!);
	await settle();
	// Somebody who reads the list keeps it.
	act(() => vi.advanceTimersByTime(quietStart));
	await settle();
	expect(screen.getByRole("dialog", { name: "What's new" })).toBeTruthy();
	fireEvent.keyDown(screen.getByRole("dialog", { name: "What's new" }), { key: "Escape" });
	await settle();
	expect(line()).toBe("Dure 0.3.180 is ready");
	expect(screen.queryByText(/is installed/)).toBeNull();
	fireEvent.click(button("Close")!);
	await settle();
	expect(line()).toBeNull();
});

it("comes before a newer version that is ready, however long the corner was taken", async () => {
	const questions = vi.mocked(folders.useFolderQuestions).mockReturnValue([QUESTION]);
	const view = await start("0.3.179");
	act(() => {
		new AppUpdateSession("dure.app", new AppUpdate({ rid: 1, currentVersion: "0.3.179", version: "0.3.180" }), vi.fn()).publish();
		vi.advanceTimersByTime(2 * quietStart);
	});
	expect(line()).toBeNull();
	questions.mockReturnValue([]);
	view.rerender(<Toaster />);
	await settle();
	expect(line()).toBe("Dure 0.3.179 is installed");
	act(() => vi.advanceTimersByTime(quietStart - 1));
	expect(line()).toBe("Dure 0.3.179 is installed");
	act(() => vi.advanceTimersByTime(1));
	await settle();
	expect(line()).toBe("Dure 0.3.180 is ready");
});

it("uses the Korean words that fit every number", async () => {
	setLang("ko");
	await start("0.3.179");
	expect(line()).toBe("Dure 0.3.179 설치됨");
	expect(button("변경 사항")).toBeTruthy();
});
