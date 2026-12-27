// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { Toaster } from "@/components/Toaster";
import * as phones from "@/components/settings/usePhonesToAllow";
import * as folders from "@/lib/agents/folderQuestions";
import { setLang } from "@/lib/i18n";
import { AppUpdate } from "@/lib/ipc/appUpdateFeed";
import { AppUpdateSession } from "@/lib/platform/appUpdateSession";
import { classifyAppCompatibility } from "@/lib/platform/backendCompatibility";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { frontendRuntimeObservation } from "@/lib/platform/frontendRuntimeObservation";
import { registerOpenModal } from "@/lib/ui/modalPresence";
import { RESTART_WOULD_INTERRUPT } from "@/lib/workspace/window/appRestartProtocol";
import {
	closeUpdateCard, openUpdateCard, resetUpdateNotices, updateNoticeSnapshot, upsertUpdateNotice,
} from "@/lib/updates/updateNotice";
import * as windows from "@/lib/workspace/window/windows";
import { DEFAULT_UI_PREFS, useStore } from "@/store";

const day = 86_400_000;
vi.mock("@/lib/workspace/window/appRestart", async (original) => ({
	...(await original<typeof import("@/lib/workspace/window/appRestart")>()),
	withPreparedAppRestart: async () => { throw new Error(RESTART_WOULD_INTERRUPT); },
}));
const now = Date.UTC(2026, 11, 27, 23);
const version = "0.3.77";
const saved = { version, firstSeenAt: now - day };
const prefs = () => useStore.getState().uiPrefs.appUpdateReminder;
const line = () => screen.queryByText(/^Dure .* is ready$/);
const offer = (next = "0.3.78", run = vi.fn()) => {
	const update = new AppUpdate({ rid: 1, currentVersion: version, version: next });
	new AppUpdateSession("dure.app", update, run).publish();
};

beforeEach(() => {
	vi.useFakeTimers({ now });
	vi.spyOn(folders, "useFolderQuestions").mockReturnValue([]);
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
	expect(prefs()).toEqual({ version, firstSeenAt: now });
	act(offer);
	expect(line()).toBeNull();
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

it("closes until exactly a day from showing, even with newer offers and no further check", () => {
	offer();
	render(<Toaster />);
	vi.setSystemTime(now + day - 100);
	fireEvent.click(screen.getByRole("button", { name: "Close" }));
	act(() => offer("0.3.79"));
	act(() => offer("0.3.80"));
	act(() => vi.advanceTimersByTime(99));
	expect(line()).toBeNull();
	act(() => vi.advanceTimersByTime(1));
	expect(line()?.textContent).toBe("Dure 0.3.80 is ready");
	expect(prefs()?.shownAt).toBe(now + day);
});

it("can close a line that stayed up longer than a day without immediately showing it again", () => {
	offer();
	render(<Toaster />);
	vi.setSystemTime(now + day + 1000);
	act(() => offer("0.3.79"));
	expect(line()?.textContent).toBe("Dure 0.3.79 is ready");
	expect(prefs()?.shownAt).toBe(now);
	fireEvent.click(screen.getByRole("button", { name: "Close" }));
	expect(line()).toBeNull();
	expect(prefs()?.shownAt).toBe(now);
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
	fireEvent.click(screen.getByRole("button", { name: "Install and restart" }));
	expect(run).toHaveBeenCalledOnce();
	expect(line()).toBeNull();
	expect(screen.getByRole("heading", { name: "Update available" })).toBeTruthy();
	expect(updateNoticeSnapshot().notices[0].phase).toBe("running");
	act(closeUpdateCard);
	expect(line()).toBeNull();
});

it("uses the card's restart words once downloaded", async () => {
	const update = new AppUpdate({ rid: 1, currentVersion: version, version: "0.3.78" });
	vi.spyOn(update, "download").mockResolvedValue();
	await new AppUpdateSession("dure.app", update, vi.fn()).advance();
	render(<Toaster />);
	expect(screen.getByText("Ready to restart")).toBeTruthy();
	expect(screen.getByRole("button", { name: "Restart Dure" })).toBeTruthy();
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
