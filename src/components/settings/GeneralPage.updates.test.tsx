// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AppUpdatesSection } from "@/components/settings/AppUpdatesSection";
import { Toaster } from "@/components/Toaster";
import { setLang } from "@/lib/i18n";
import { startUpdateChecks } from "@/lib/platform/updater";
import {
	closeUpdateCard,
	openUpdateCard,
	resetUpdateNotices,
	upsertUpdateNotice,
} from "@/lib/updates/updateNotice";
import type { WhatsNewEntry } from "@/lib/updates/whatsNew";
import { useStore } from "@/store";

const mocks = vi.hoisted(() => ({
	check: vi.fn(),
	download: vi.fn(),
	relaunch: vi.fn(),
	backendCapabilities: vi.fn(),
}));
// The app reads its feed through the Tauri adapter (#2865).
vi.mock("@/lib/ipc/appUpdateFeed", async (original) => ({
	...(await original<typeof import("@/lib/ipc/appUpdateFeed")>()),
	checkAppUpdateFeed: mocks.check,
}));
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: mocks.relaunch }));
vi.mock("@/lib/workspace/window/appRestart", async (original) => ({
	...(await original<typeof import("@/lib/workspace/window/appRestart")>()),
	withPreparedAppRestart: (commit: (verify: () => Promise<void>) => Promise<void>) =>
		commit(async () => {}),
}));
vi.mock("@/lib/ipc/core", async (original) => ({
	...(await original<typeof import("@/lib/ipc/core")>()),
	backendCapabilities: mocks.backendCapabilities,
}));

const built = vi.hoisted(() => ({ whatsNewEntries: [] as WhatsNewEntry[] }));
vi.mock("@/lib/updates/whatsNewEntries", () => built);

function deferred<T>() {
	let resolve!: (value: T) => void;
	const promise = new Promise<T>((done) => {
		resolve = done;
	});
	return { promise, resolve };
}

describe("General app updates", () => {
	beforeEach(() => {
		setLang("en");
		mocks.check.mockReset().mockResolvedValue(null);
		mocks.download.mockReset().mockResolvedValue(undefined);
		mocks.relaunch.mockReset().mockResolvedValue(undefined);
		mocks.backendCapabilities
			.mockReset()
			.mockResolvedValue({ packageVersion: "91.2.3" });
	});
	afterEach(() => {
		cleanup();
		built.whatsNewEntries = [];
		useStore.getState().setUiPrefs({ appUpdateBeta: undefined });
		resetUpdateNotices();
		vi.useRealTimers();
		vi.unstubAllEnvs();
		setLang("ko");
	});

	it("shows the running app version and confirms current only after a manual check", async () => {

		const pending = deferred<null>();
		mocks.check.mockReturnValue(pending.promise);
		await act(async () => {
			render(<AppUpdatesSection />);
		});
		const button = screen.getByRole("button", { name: "Check for updates" });
		expect(screen.getByText("91.2.3")).toBeTruthy();
		expect(screen.queryByText("Dure is up to date.")).toBeNull();
		expect(mocks.check).not.toHaveBeenCalled();
		await act(async () => {
			fireEvent.click(button);
		});
		expect(
			(
				screen.getByRole("button", {
					name: "Checking for updates…",
				}) as HTMLButtonElement
			).disabled,
		).toBe(true);
		expect(screen.queryByText("Dure is up to date.")).toBeNull();
		await act(async () => {
			pending.resolve(null);
		});
		expect(screen.getByRole("status").textContent).toBe("Dure is up to date.");
		expect(mocks.check).toHaveBeenCalledOnce();
		expect(mocks.download).not.toHaveBeenCalled();
		expect(mocks.relaunch).not.toHaveBeenCalled();
	});

	it("offers What's new beside the version, with the list that began at the last update", async () => {
		const entry = (version: string, pr: number): WhatsNewEntry => ({ version, pr, area: "work", text: `Change ${pr}` });
		built.whatsNewEntries = [entry("91.2.3", 3), entry("91.2.2", 2), entry("91.2.1", 1)];
		useStore.getState().setUiPrefs({ appUpdateReminder: { version: "91.2.3", firstSeenAt: 1, since: "91.2.1" } });
		render(<AppUpdatesSection />);
		await act(() => vi.dynamicImportSettled());
		fireEvent.click(screen.getByRole("button", { name: "What's new" }));
		await act(() => vi.dynamicImportSettled());
		const dialog = screen.getByRole("dialog", { name: "What's new" });
		expect(within(dialog).getAllByRole("link").map((link) => link.textContent)).toEqual(["Change 3", "Change 2"]);
		useStore.getState().setUiPrefs({ appUpdateReminder: undefined });
	});

	it("offers no What's new in a build without a list", async () => {
		render(<AppUpdatesSection />);
		await act(() => vi.dynamicImportSettled());
		expect(screen.getByText("91.2.3")).toBeTruthy();
		expect(screen.queryByRole("button", { name: "What's new" })).toBeNull();
	});

	it("keeps a failed check local and retries without claiming the 404 feed is current", async () => {
		mocks.check.mockRejectedValueOnce(new Error("HTTP 404 latest.json"));
		await act(async () => {
			render(<AppUpdatesSection />);
		});
		await act(async () => {
			fireEvent.click(
				screen.getByRole("button", { name: "Check for updates" }),
			);
		});
		expect(screen.getByRole("alert").textContent).toBe(
			"Could not check for updates. Try again.",
		);
		expect(screen.queryByText("Dure is up to date.")).toBeNull();
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: "Try again" }));
		});
		expect(screen.queryByRole("alert")).toBeNull();
		expect(screen.getByRole("status").textContent).toBe("Dure is up to date.");
		expect(mocks.check).toHaveBeenCalledTimes(2);
		expect(mocks.relaunch).not.toHaveBeenCalled();
	});

	it("leaves an unavailable running version unknown instead of using the frontend version", async () => {
		mocks.backendCapabilities.mockResolvedValue(null);
		await act(async () => {
			render(<AppUpdatesSection />);
		});
		expect(screen.getByText("Version unavailable")).toBeTruthy();
		expect(mocks.check).not.toHaveBeenCalled();
	});

	it("keeps the app action in Updates whether the update card is closed or open", async () => {
		const toolingAction = vi.fn();
		upsertUpdateNotice({
			sourceRef: "tooling",
			revision: "1",
			title: "Tooling update",
			description: "Tooling ready",
			impact: "Tooling impact",
			primaryAction: {
				label: "Update tooling",
				progressLabel: "Updating tooling",
				completion: "retain",
				run: toolingAction,
			},
		});
		mocks.check.mockResolvedValue({
			currentVersion: "91.2.3",
			version: "91.2.4",
			body: "Release notes",
			download: mocks.download,
			install: vi.fn().mockResolvedValue(undefined),
			close: vi.fn().mockResolvedValue(undefined),
		});
		let page!: ReturnType<typeof render>;
		await act(async () => {
			page = render(<AppUpdatesSection />);
			render(<Toaster />);
		});
		await act(async () => {
			fireEvent.click(
				within(page.container).getByRole("button", {
					name: "Check for updates",
				}),
			);
		});
		// The new version shows in Settings while the card stays closed (#4105).
		expect(screen.getAllByRole("heading", { name: "Update available" })).toHaveLength(1);
		act(openUpdateCard);
		expect(screen.getAllByRole("heading", { name: "Update available" })).toHaveLength(2);
		expect(
			within(page.container).getByText("Dure 91.2.4 is ready."),
		).toBeTruthy();
		expect(
			within(page.container).queryByRole("button", { name: "Close" }),
		).toBeNull();
		expect(mocks.download).not.toHaveBeenCalled();
		expect(mocks.relaunch).not.toHaveBeenCalled();
		act(closeUpdateCard);
		expect(screen.getAllByRole("heading", { name: "Update available" })).toHaveLength(1);
		await act(async () => {
			fireEvent.click(
				within(page.container).getByRole("button", {
					name: "Check for updates",
				}),
			);
		});
		await act(async () => {
			fireEvent.click(
				within(page.container).getByRole("button", { name: "Install and restart" }),
			);
		});
		expect(mocks.download).toHaveBeenCalledOnce();
		expect(mocks.relaunch).toHaveBeenCalledOnce();
		expect(within(page.container).getByRole("button", { name: "Restart Dure" })).toBeTruthy();
		expect(toolingAction).not.toHaveBeenCalled();
	});

	it("coalesces a manual request with the existing automatic check and keeps its result after remount", async () => {
		vi.useFakeTimers();
		const pending = deferred<null>();
		mocks.check.mockReturnValue(pending.promise);
		const stop = startUpdateChecks();
		try {
			let page!: ReturnType<typeof render>;
			await act(async () => {
				page = render(<AppUpdatesSection />);
			});
			await act(async () => {
				fireEvent.click(
					screen.getByRole("button", { name: "Check for updates" }),
				);
			});
			await act(async () => {
				await vi.advanceTimersByTimeAsync(30_000);
			});
			expect(mocks.check).toHaveBeenCalledOnce();
			page.unmount();
			await act(async () => {
				pending.resolve(null);
			});
			await act(async () => {
				render(<AppUpdatesSection />);
			});
			expect(screen.getByRole("status").textContent).toBe(
				"Dure is up to date.",
			);
			expect(mocks.check).toHaveBeenCalledOnce();
		} finally {
			stop();
		}
	});

	// Last: the check status it leaves behind is module state.
	it("turns Beta versions off and on and checks the chosen feed each time (#2865)", async () => {
		await act(async () => {
			render(<AppUpdatesSection />);
		});
		const beta = screen.getByRole("switch", { name: "Get Beta versions" });
		expect(beta.getAttribute("aria-checked")).toBe("true");
		// The version stands alone: the build can't know which feed it came from.
		expect(screen.getByText("91.2.3")).toBeTruthy();
		expect(
			screen.getByText(
				"New versions as soon as they're built. Off: only versions proven on Beta; Dure keeps this version until Stable has a newer one.",
			),
		).toBeTruthy();

		await act(async () => {
			fireEvent.click(beta);
		});
		expect(useStore.getState().uiPrefs.appUpdateBeta).toBe(false);
		expect(beta.getAttribute("aria-checked")).toBe("false");
		expect(screen.getByText("91.2.3")).toBeTruthy();
		expect(mocks.check).toHaveBeenLastCalledWith(false);

		await act(async () => {
			fireEvent.click(beta);
		});
		expect(useStore.getState().uiPrefs.appUpdateBeta).toBe(true);
		expect(mocks.check).toHaveBeenLastCalledWith(true);
	});
});
