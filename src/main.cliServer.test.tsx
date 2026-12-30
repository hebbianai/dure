// @vitest-environment jsdom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	createRoot: vi.fn(() => ({ render: vi.fn() })),
	startCliServer: vi.fn(() => Promise.resolve(vi.fn())),
	installAppRestartParticipant: vi.fn(() => Promise.resolve(vi.fn())),
	startSpaceWindowActions: vi.fn(() => Promise.resolve(vi.fn())),
}));

vi.mock("@/lib/platform/reactDomClient", () => ({
	default: { createRoot: mocks.createRoot },
}));
vi.mock("./App", () => ({ default: () => null }));
vi.mock("./components/AppErrorBoundary", () => ({
	AppErrorBoundary: ({ children }: { children: unknown }) => children,
	RenderFailure: () => null,
}));
// The rest stays real: stores the entry's imports create at load use it.
vi.mock("@/lib/persistence/persistStorage", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/persistence/persistStorage")>()),
	removeRetiredInteractionInboxProjection: vi.fn(),
}));
vi.mock("@/lib/platform/staleModuleReload", () => ({
	autoReloadForStaleModule: vi.fn(),
}));
vi.mock("@/lib/workspace/performance/windowPerformanceReporter", () => ({
	installWindowPerformanceReporter: vi.fn(() => Promise.resolve(vi.fn())),
}));
vi.mock("./qa", () => ({ installQa: vi.fn() }));
vi.mock("./qa/hmuxWindowFocusRoots", () => ({
	HmuxWindowFocusQaRoot: () => null,
}));
vi.mock("./qa/qaProbeRegistry", () => ({
	dispatchQaUrlProbes: vi.fn(),
}));
vi.mock("./qa/noticeShowcase", () => ({
	installNoticeShowcase: vi.fn(),
}));
vi.mock("@/lib/cli/cliServer", () => ({
	startCliServer: mocks.startCliServer,
}));
vi.mock("@/lib/team/teamWindowServices", () => ({
	attachTeamWindowServices: vi.fn(() => () => {}),
}));
vi.mock("./components/quickMessage/QuickMessageRoot", () => ({
	QuickMessageRoot: () => null,
}));
vi.mock("@/lib/workspace/window/appRestart", () => ({
	installAppRestartParticipant: mocks.installAppRestartParticipant,
}));
vi.mock("@/lib/workspace/window/spaceWindowActions", () => ({
	startSpaceWindowActions: mocks.startSpaceWindowActions,
}));
vi.mock("./components/workspace/PopoutWindow", () => ({
	PopoutWindowRoot: () => null,
}));

describe("WebView entry services", () => {
	beforeEach(() => {
		vi.resetModules();
		vi.clearAllMocks();
		document.body.innerHTML = '<div id="root"></div>';
	});

	// The entry starts its lazy imports and does not wait for them. One still
	// loading when this file ends fails the whole run with an error no test
	// owns (#3900), so each test waits until they have all loaded.
	afterEach(() => vi.dynamicImportSettled());

	it.each([
		["the normal app", "/"],
		["the bare Hmux QA controller", "/?qaWindowSmokeController=1"],
	])("starts one CLI receipt authority for %s", async (_surface, url) => {
		window.history.replaceState(null, "", url);

		const { appMainReady } = await import("./main");
		await appMainReady;

		expect(mocks.startCliServer).toHaveBeenCalledOnce();
		expect(mocks.startSpaceWindowActions).not.toHaveBeenCalled();
	});

	it("listens for what other windows ask only in the window of a Space that is in its own window", async () => {
		window.history.replaceState(null, "", "/?popout=held");

		const { appMainReady } = await import("./main");
		await appMainReady;

		expect(mocks.startSpaceWindowActions).toHaveBeenCalledExactlyOnceWith("held");
		expect(mocks.startCliServer).toHaveBeenCalledOnce();
	});

	it("starts none of a full window's services in the quick message box", async () => {
		window.history.replaceState(null, "", "/?quickMessage=1");
		const { removeRetiredInteractionInboxProjection } = await import("@/lib/persistence/persistStorage");
		const { installWindowPerformanceReporter } = await import(
			"@/lib/workspace/performance/windowPerformanceReporter"
		);
		const { installQa } = await import("./qa");

		const { appMainReady } = await import("./main");
		await appMainReady;

		expect(mocks.startCliServer).not.toHaveBeenCalled();
		expect(mocks.installAppRestartParticipant).not.toHaveBeenCalled();
		expect(removeRetiredInteractionInboxProjection).not.toHaveBeenCalled();
		expect(installWindowPerformanceReporter).not.toHaveBeenCalled();
		expect(installQa).not.toHaveBeenCalled();
	});
});
