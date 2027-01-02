// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { Toaster } from "@/components/Toaster";
import * as agents from "@/components/agents/useAgentUpdate";
import * as telemetry from "@/components/common/useTelemetryState";
import * as phones from "@/components/settings/usePhonesToAllow";
import * as folders from "@/lib/agents/folderQuestions";
import { setLang } from "@/lib/i18n";
import { AppUpdate } from "@/lib/ipc/appUpdateFeed";
import * as feed from "@/lib/ipc/appUpdateFeed";
import * as folderEvents from "@/lib/ipc/dureFolderQuestions";
import { AppUpdateSession } from "@/lib/platform/appUpdateSession";
import { classifyAppCompatibility } from "@/lib/platform/backendCompatibility";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { frontendRuntimeObservation } from "@/lib/platform/frontendRuntimeObservation";
import { checkForAppUpdates } from "@/lib/platform/updater";
import * as reclaim from "@/lib/scm/worktrees/worktreeReclaimStore";
import { registerOpenModal } from "@/lib/ui/modalPresence";
import { withPreparedAppRestart } from "@/lib/workspace/window/appRestart";
import { RESTART_WOULD_INTERRUPT } from "@/lib/workspace/window/appRestartProtocol";
import {
	clearUpdateNotice, closeUpdateCard, openUpdateCard, resetUpdateNotices, updateNoticeSnapshot, upsertUpdateNotice,
} from "@/lib/updates/updateNotice";
import * as windows from "@/lib/workspace/window/windows";
import { DEFAULT_UI_PREFS, useStore } from "@/store";

const day = 86_400_000;
vi.mock("@/lib/workspace/window/appRestart", async (original) => ({
	...(await original<typeof import("@/lib/workspace/window/appRestart")>()),
	withPreparedAppRestart: vi.fn(async () => { throw new Error(RESTART_WOULD_INTERRUPT); }),
}));
const now = Date.UTC(2026, 11, 27, 23);
const version = "0.3.77";
const quietStart = 10 * 60_000;
const saved = { version };
const prefs = () => useStore.getState().uiPrefs.appUpdateReminder;
const line = (pattern = /^Dure .* is ready$/) => screen.queryByText((_, element) =>
	element?.getAttribute("data-slot") === "alert-description" && pattern.test(element.textContent ?? ""),
);
const offer = (next = "0.3.78", run = vi.fn()) => {
	const update = new AppUpdate({ rid: 1, currentVersion: version, version: next });
	new AppUpdateSession("dure.app", update, run).publish();
};

beforeEach(() => {
	// Dure started ten minutes ago, the time its line stays away.
	vi.useFakeTimers({ now: now - quietStart });
	vi.advanceTimersByTime(quietStart);
	vi.spyOn(folders, "useFolderQuestions").mockReturnValue([]);
	vi.spyOn(folderEvents, "onFolderTrustedOnPhone").mockResolvedValue(vi.fn());
	setLang("en");
	useStore.setState({ projects: [], uiPrefs: { ...DEFAULT_UI_PREFS, onboardingDismissed: true, appUpdateReminder: saved } });
	useBackendCompatibilityStore.setState({
		compatibility: classifyAppCompatibility(frontendRuntimeObservation, {
			name: "Dure", protocolVersion: 1, buildId: version, packageVersion: version, features: [],
		}),
	});
});

afterEach(() => {
	cleanup();
	resetUpdateNotices();
	sessionStorage.clear();
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
	vi.useRealTimers();
	useBackendCompatibilityStore.setState({ compatibility: null });
	useStore.setState({ uiPrefs: DEFAULT_UI_PREFS });
	setLang("ko");
});

it("records the running version before any release is offered, only in main", () => {
	useStore.getState().setUiPrefs({ appUpdateReminder: undefined });
	const main = vi.spyOn(windows, "isMainWindow").mockReturnValue(false);
	const view = render(<Toaster />);
	expect(prefs()).toBeUndefined();
	main.mockReturnValue(true);
	view.rerender(<Toaster />);
	// The guide was closed earlier, so this person updated to it (#5714).
	expect(prefs()).toEqual({ version, unsaid: true });
});

it("comes ten minutes after Dure started and then a day after it was shown, not after an update", () => {
	vi.useFakeTimers({ now });
	useStore.getState().setUiPrefs({ appUpdateReminder: { version, shownAt: now - day } });
	offer();
	render(<Toaster />);
	act(() => vi.advanceTimersByTime(quietStart - 1));
	expect(line()).toBeNull();
	act(() => vi.advanceTimersByTime(1));
	expect(line()).toBeTruthy();
	expect(prefs()).toMatchObject({ version, shownAt: now + quietStart });
});

it("keeps one showing across midnight, replacements and reload, but not an app restart", () => {
	offer();
	const view = render(<><input /><Toaster /></>);
	const input = screen.getByRole("textbox");
	input.focus();
	expect(line()?.textContent).toBe("Dure 0.3.78 is ready");
	vi.setSystemTime(now + 2 * 3_600_000);
	for (const next of ["0.3.79", "0.3.80"]) {
		act(() => offer(next));
		expect(line()?.textContent).toBe(`Dure ${next} is ready`);
		expect(prefs()?.shownAt).toBe(now);
		expect(document.activeElement).toBe(input);
	}
	view.unmount();
	const reload = render(<Toaster />);
	expect(line()?.textContent).toBe("Dure 0.3.80 is ready");
	expect(line()?.closest("[aria-live]")?.getAttribute("aria-live")).toBe("off");
	expect(prefs()?.shownAt).toBe(now);
	reload.unmount();
	sessionStorage.clear();
	render(<Toaster />);
	expect(line()).toBeNull();
	vi.setSystemTime(now + day);
	fireEvent.focus(window);
	expect(line()).toBeTruthy();
});

function expectQuietDay(ended: number, next = "0.3.78") {
	expect(line()).toBeNull();
	expect(prefs()?.shownAt).toBe(ended);
	act(() => vi.advanceTimersByTime(day - 1));
	expect(line()).toBeNull();
	act(() => vi.advanceTimersByTime(1));
	expect(line()?.textContent).toBe(`Dure ${next} is ready`);
	expect(prefs()?.shownAt).toBe(ended + day);
}

it("waits a full day from a close just before the first day ends, even with newer offers", () => {
	offer();
	render(<Toaster />);
	const ended = now + day - 100;
	vi.setSystemTime(ended);
	fireEvent.click(screen.getByRole("button", { name: "Close" }));
	act(() => offer("0.3.79"));
	act(() => offer("0.3.80"));
	expectQuietDay(ended, "0.3.80");
});

it("remembers a close after two days across a restart", () => {
	offer();
	const view = render(<Toaster />);
	const ended = now + 2 * day;
	vi.setSystemTime(ended);
	act(() => offer("0.3.79"));
	expect(line()?.textContent).toBe("Dure 0.3.79 is ready");
	expect(prefs()?.shownAt).toBe(now);
	fireEvent.click(screen.getByRole("button", { name: "Close" }));
	expect(line()).toBeNull();
	view.unmount();
	sessionStorage.clear();
	resetUpdateNotices();
	offer("0.3.79");
	render(<Toaster />);
	expectQuietDay(ended, "0.3.79");
});

it("can show again on restart if the line stayed open for two days without a close", () => {
	offer();
	const view = render(<Toaster />);
	vi.setSystemTime(now + 2 * day);
	view.unmount();
	sessionStorage.clear();
	expect(prefs()?.shownAt).toBe(now);
	render(<Toaster />);
	expect(line()?.closest('[aria-live="polite"]')).toBeTruthy();
	expect(prefs()?.shownAt).toBe(now + 2 * day);
});

it("keeps the full day after a close across a language remount", () => {
	offer();
	const view = render(<Toaster key="en" />);
	const ended = now + 2 * day;
	vi.setSystemTime(ended);
	fireEvent.click(screen.getByRole("button", { name: "Close" }));
	setLang("ko");
	view.rerender(<Toaster key="ko" />);
	expect(line(/^Dure 0\.3\.78 준비됨$/)).toBeNull();
	setLang("en");
	view.rerender(<Toaster key="en" />);
	expectQuietDay(ended);
});

it("ends the showing when the rail card starts a download even if it is canceled", async () => {
	const update = new AppUpdate({ rid: 1, currentVersion: version, version: "0.3.78" });
	let cancel!: () => void;
	vi.spyOn(update, "download").mockImplementation(() => new Promise<void>((resolve) => { cancel = resolve; }));
	vi.spyOn(update, "cancelDownload").mockImplementation(async () => cancel());
	const session = new AppUpdateSession("dure.app", update, () => session.advance());
	session.publish();
	render(<Toaster />);
	expect(line()).toBeTruthy();
	act(openUpdateCard);
	const ended = now + 2 * day;
	vi.setSystemTime(ended);
	fireEvent.click(screen.getByRole("button", { name: "Install and restart" }));
	expect(prefs()?.shownAt).toBe(ended);
	await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Cancel" })); });
	expect(update.cancelDownload).toHaveBeenCalledOnce();
	expect(updateNoticeSnapshot().notices[0].phase).toBe("ready");
	act(closeUpdateCard);
	expectQuietDay(ended);
});

it("treats a later release after withdrawal as a new showing", () => {
	offer();
	render(<Toaster />);
	expect(line()).toBeTruthy();
	act(() => clearUpdateNotice("dure.app"));
	expect(line()).toBeNull();
	vi.setSystemTime(now + 2 * day);
	act(() => offer("0.3.79"));
	expect(line()?.closest('[aria-live="polite"]')).toBeTruthy();
	expect(prefs()?.shownAt).toBe(now + 2 * day);
});

it("waits for the first check after a reload before silently resuming the showing", async () => {
	offer();
	const view = render(<Toaster />);
	view.unmount();
	resetUpdateNotices();
	const release = new AppUpdate({ rid: 2, currentVersion: version, version: "0.3.79" });
	release.close = vi.fn().mockResolvedValue(undefined);
	vi.spyOn(feed, "checkAppUpdateFeed").mockResolvedValue(release);
	const firstCheck = checkForAppUpdates();
	render(<Toaster />);
	act(() => vi.advanceTimersByTime(30_000));
	expect(line()).toBeNull();
	await act(async () => { expect(await firstCheck).toBe("available"); });
	expect(line()?.textContent).toBe("Dure 0.3.79 is ready");
	expect(line()?.closest('[aria-live="off"]')).toBeTruthy();
	expect(prefs()?.shownAt).toBe(now);
});

it("forgets the open line when the first check after a reload confirms no offer", async () => {
	offer();
	const view = render(<Toaster />);
	view.unmount();
	resetUpdateNotices();
	vi.spyOn(feed, "checkAppUpdateFeed").mockResolvedValue(null);
	const firstCheck = checkForAppUpdates();
	render(<Toaster />);
	await act(async () => { expect(await firstCheck).toBe("current"); });
	vi.setSystemTime(now + 2 * day);
	act(() => offer("0.3.79"));
	expect(line()?.closest('[aria-live="polite"]')).toBeTruthy();
	expect(prefs()?.shownAt).toBe(now + 2 * day);
});

it("does not spend the day when a dialog takes the corner before the first paint", () => {
	let intersect = () => {};
	vi.stubGlobal("IntersectionObserver", class {
		constructor(private report: (entries: { isIntersecting: boolean }[]) => void) {}
		observe() { intersect = () => this.report([{ isIntersecting: true }]); }
		disconnect() {}
	});
	offer();
	render(<Toaster />);
	let release!: () => void;
	act(() => { release = registerOpenModal(); });
	try {
		act(intersect);
		expect(prefs()?.shownAt).toBeUndefined();
		vi.setSystemTime(now + 30_000);
	} finally {
		act(release);
	}
	act(intersect);
	expect(prefs()?.shownAt).toBe(now + 30_000);
});

it("waits for the window to become visible and resumes after a temporary interruption", () => {
	const visibility = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
	offer();
	render(<Toaster />);
	expect(prefs()?.shownAt).toBeUndefined();
	visibility.mockReturnValue("visible");
	vi.setSystemTime(now + 1000);
	fireEvent(document, new Event("visibilitychange"));
	expect(line()?.closest('[aria-live="polite"]')).toBeTruthy();
	act(openUpdateCard);
	expect(line()).toBeNull();
	vi.setSystemTime(now + 2000);
	act(closeUpdateCard);
	expect(line()).toBeTruthy();
	expect(line()?.closest("[aria-live]")?.getAttribute("aria-live")).toBe("off");
	expect(prefs()?.shownAt).toBe(now + 1000);
});

it("counts only after the agent, phone, dialog, guide and open card release the corner", () => {
	const questions = vi.mocked(folders.useFolderQuestions).mockReturnValue([{
		operationId: "run", folder: "/repo", provider: "claude", account: null, agentName: "review",
		askedBy: null, askedAtMs: 1, accountGone: false, schedule: null,
	}]);
	const waiting = vi.spyOn(phones, "usePhonesToAllow").mockReturnValue({
		phones: [], answered: vi.fn(), failed: vi.fn(),
	});
	offer();
	const view = render(<Toaster />);
	const held = () => {
		expect(line()).toBeNull();
		expect(prefs()?.shownAt).toBeUndefined();
	};
	held();
	waiting.mockReturnValue({
		phones: [{ device_id: "device", label: "Phone", answers_allowed: false }],
		answered: vi.fn(), failed: vi.fn(),
	});
	questions.mockReturnValue([]);
	view.rerender(<Toaster />);
	held();
	let release!: () => void;
	act(() => { release = registerOpenModal(); });
	waiting.mockReturnValue({ phones: [], answered: vi.fn(), failed: vi.fn() });
	view.rerender(<Toaster />);
	held();
	act(() => useStore.getState().setUiPrefs({ onboardingDismissed: false }));
	act(release);
	held();
	act(openUpdateCard);
	act(() => useStore.getState().setUiPrefs({ onboardingDismissed: true }));
	held();
	vi.setSystemTime(now + 5000);
	act(closeUpdateCard);
	expect(line()).toBeTruthy();
	expect(prefs()?.shownAt).toBe(now + 5000);
});

it("hands a press to the card once and leaves it in charge", () => {
	const run = vi.fn(() => new Promise<void>(() => {}));
	offer("0.3.78", run);
	render(<Toaster />);
	vi.setSystemTime(now + 2 * day);
	fireEvent.click(screen.getByRole("button", { name: "Install and restart" }));
	expect(prefs()?.shownAt).toBe(now + 2 * day);
	expect(run).toHaveBeenCalledOnce();
	expect(line()).toBeNull();
	expect(screen.getByRole("heading", { name: "Update available" })).toBeTruthy();
	expect(updateNoticeSnapshot().notices[0].phase).toBe("running");
	act(closeUpdateCard);
	expect(line()).toBeNull();
});

function pendingTelemetry() {
	vi.spyOn(telemetry, "useTelemetryState").mockReturnValue({
		state: { effective: "pending", choice: null }, busy: false, choose: vi.fn(),
	});
	return () => screen.queryByRole("heading", { name: "Anonymous usage data" });
}

it("gives low disk space and older agents the corner before Dure, then asks about telemetry", () => {
	const question = pendingTelemetry();
	const disk = vi.spyOn(reclaim, "lowDiskOffer").mockReturnValue({
		freeBytes: 1024, projectPaths: ["/repo"], count: 1, bytes: 4096,
	});
	const older = vi.spyOn(agents, "useOlderAgents").mockReturnValue([]);
	offer();
	const view = render(<Toaster />);
	expect(screen.getByRole("heading", { name: /Low disk space/ })).toBeTruthy();
	expect(line()).toBeNull();
	expect(question()).toBeNull();
	expect(prefs()?.shownAt).toBeUndefined();
	disk.mockReturnValue(null);
	older.mockReturnValue([{
		agentId: "a", sessionId: "s", name: "Agent", profileId: "local",
		fromVersion: "0.3.76", toVersion: version,
	}]);
	view.rerender(<Toaster />);
	expect(screen.getByRole("heading", { name: "1 agent still runs an older Dure" })).toBeTruthy();
	expect(line()).toBeNull();
	expect(question()).toBeNull();
	expect(prefs()?.shownAt).toBeUndefined();
	older.mockReturnValue([]);
	vi.setSystemTime(now + 5000);
	view.rerender(<Toaster />);
	expect(line()).toBeTruthy();
	expect(question()).toBeNull();
	expect(prefs()?.shownAt).toBe(now + 5000);
	fireEvent.click(screen.getByRole("button", { name: "Close" }));
	expect(question()).toBeTruthy();
});

it("keeps telemetry out of the reminder's corner while the window is hidden", () => {
	const question = pendingTelemetry();
	const visibility = vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
	offer();
	render(<Toaster />);
	expect(line()).toBeTruthy();
	visibility.mockReturnValue("hidden");
	fireEvent(document, new Event("visibilitychange"));
	expect(line()).toBeNull();
	expect(question()).toBeNull();
	visibility.mockReturnValue("visible");
	fireEvent(document, new Event("visibilitychange"));
	expect(line()).toBeTruthy();
	expect(question()).toBeNull();
});

it("gives only the version medium weight and keeps the action at the toast's text size", () => {
	offer();
	render(<Toaster />);
	const number = screen.getByText("0.3.78");
	expect(number.classList.contains("font-medium")).toBe(true);
	expect(line()?.textContent).toBe("Dure 0.3.78 is ready");
	const action = screen.getByRole("button", { name: "Install and restart" });
	expect(action.classList.contains("text-meta")).toBe(true);
	expect(action.classList.contains("font-normal")).toBe(true);
});

it("still offers installation after a download while the card keeps its restart words", async () => {
	const update = new AppUpdate({ rid: 1, currentVersion: version, version: "0.3.78" });
	vi.spyOn(update, "download").mockResolvedValue();
	await new AppUpdateSession("dure.app", update, vi.fn()).advance();
	render(<Toaster />);
	expect(line()?.textContent).toBe("Dure 0.3.78 is ready");
	expect(screen.getByRole("button", { name: "Install and restart" })).toBeTruthy();
	act(openUpdateCard);
	expect(screen.getByText("Ready to restart")).toBeTruthy();
	// The rail's button says what the card says.
	expect(updateNoticeSnapshot().notices[0].appRelease).toMatchObject({ installed: false, restarts: true });
	expect(screen.getByRole("button", { name: "Restart Dure" })).toBeTruthy();
});

it.each([
	["en", "Dure 0.3.78 is installed", "Restart Dure"],
	["ko", "Dure 0.3.78 설치됨", "Dure 다시 시작"],
] as const)("names the installed release while a restart is pending in %s", async (lang, message, action) => {
	setLang(lang);
	const update = new AppUpdate({ rid: 1, currentVersion: version, version: "0.3.78" });
	vi.spyOn(update, "download").mockResolvedValue();
	vi.spyOn(update, "install").mockResolvedValue();
	vi.mocked(withPreparedAppRestart).mockImplementationOnce(async (commit) => {
		await commit(async () => { throw new Error(RESTART_WOULD_INTERRUPT); });
	});
	await new AppUpdateSession("dure.app", update, vi.fn()).advance();
	expect(update.install).toHaveBeenCalledOnce();
	render(<Toaster />);
	expect(line(/^Dure /)?.textContent).toBe(message);
	expect(screen.getByRole("button", { name: action })).toBeTruthy();
});

it("leaves provider updates in the mark", () => {
	upsertUpdateNotice({
		sourceRef: "tool", revision: "1", title: "Tool", description: "", impact: "",
		primaryAction: { label: "Update", progressLabel: "Working", run: vi.fn(), completion: "retain" },
	});
	render(<Toaster />);
	expect(document.querySelector('[data-slot="alert"]')).toBeNull();
	expect(prefs()?.shownAt).toBeUndefined();
});

const offerWithList = (whatsNew: unknown, run = vi.fn()) => {
	const update = new AppUpdate({ rid: 1, currentVersion: version, version: "0.3.78", whatsNew });
	new AppUpdateSession("dure.app", update, run).publish();
};
const change = { version: "0.3.78", pr: 5747, area: "work", text: "A change that is not here yet" };
const whatsNewButton = () => screen.queryByRole("button", { name: "What's new" });

it("shows what the newer version brings, and stays for the decision (#5714)", async () => {
	const run = vi.fn(async () => {});
	offerWithList([change, { ...change, version, pr: 1, text: "Here already" }], run);
	render(<Toaster />);
	fireEvent.click(whatsNewButton() as HTMLElement);
	const list = screen.getByRole("dialog", { name: "What's new" });
	expect(list.textContent).toContain(`Since ${version}`);
	expect(list.textContent).toContain(change.text);
	expect(list.textContent).not.toContain("Here already");
	fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
	expect(screen.queryByRole("dialog")).toBeNull();
	expect(line()).toBeTruthy();
	fireEvent.click(screen.getByRole("button", { name: "Install and restart" }));
	await act(async () => {});
	expect(run).toHaveBeenCalledOnce();
});

it("keeps its list open behind a pull request, and closes it for what comes first", () => {
	offerWithList([change]);
	render(<Toaster />);
	fireEvent.click(whatsNewButton() as HTMLElement);
	const visibility = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
	fireEvent(document, new Event("visibilitychange"));
	expect(screen.getByRole("dialog")).toBeTruthy();
	visibility.mockReturnValue("visible");
	fireEvent(document, new Event("visibilitychange"));
	let close = () => {};
	act(() => {
		close = registerOpenModal();
	});
	expect(screen.queryByRole("dialog")).toBeNull();
	act(() => close());
	expect(line()).toBeTruthy();
	expect(screen.queryByRole("dialog")).toBeNull();
});

it("returns to the button after the keyboard, and to the text after a click", () => {
	offerWithList([change]);
	render(<><input /><Toaster /></>);
	const input = screen.getByRole("textbox");
	const button = whatsNewButton() as HTMLElement;
	const pressEscape = () => fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
	input.focus();
	button.focus();
	fireEvent.keyDown(button, { key: "Enter" });
	fireEvent.click(button);
	pressEscape();
	act(() => vi.advanceTimersByTime(1));
	expect(document.activeElement).toBe(button);
	input.focus();
	// WebKit leaves the focus where it is when a button is pressed.
	fireEvent.pointerDown(button);
	fireEvent.click(button, { detail: 1 });
	pressEscape();
	act(() => vi.advanceTimersByTime(1));
	expect(document.activeElement).toBe(input);
});

it("doesn't open its list again after an offer without one", () => {
	offerWithList([change]);
	render(<Toaster />);
	fireEvent.click(whatsNewButton() as HTMLElement);
	act(() => offer("0.3.79"));
	expect(screen.queryByRole("dialog")).toBeNull();
	act(() => offerWithList([change]));
	expect(whatsNewButton()).toBeTruthy();
	expect(screen.queryByRole("dialog")).toBeNull();
});

it("says so when a newer version has only internal changes, and nothing when the feed doesn't tell", () => {
	offerWithList([{ ...change, version }]);
	const view = render(<Toaster />);
	fireEvent.click(whatsNewButton() as HTMLElement);
	expect(screen.getByRole("dialog").textContent).toBe(`Only internal changes since ${version}.`);
	view.unmount();
	act(() => resetUpdateNotices());
	offer();
	render(<Toaster />);
	expect(line()).toBeTruthy();
	expect(whatsNewButton()).toBeNull();
});

it("has the same list in the update card", () => {
	offerWithList([change]);
	render(<Toaster />);
	act(() => openUpdateCard());
	const list = screen.getByText("What's new").closest("details");
	expect(list?.open).toBe(true);
	expect(list?.textContent).toContain(change.text);
	expect(screen.queryByText("Details")).toBeNull();
});
