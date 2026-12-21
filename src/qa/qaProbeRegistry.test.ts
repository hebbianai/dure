import { beforeEach, describe, expect, it, vi } from "vitest";
import { parseQaFlag } from "@/lib/qa/qaFlag";

const mocks = vi.hoisted(() => ({
	prepareQaAutorun: vi.fn(),
	runDiffPaneProbe: vi.fn(),
	runDeskSwitchProbe: vi.fn(),
	runDesignModeProbe: vi.fn(),
	runWorkFileLinksProbe: vi.fn(),
	runChatLargeWindowProbe: vi.fn(),
	runFeedbackPaneProbe: vi.fn(),
}));

vi.mock("@/lib/qa/qaAutorunSetup", () => ({
	prepareQaAutorun: mocks.prepareQaAutorun,
}));
vi.mock("./diffPaneProbe", () => ({
	runDiffPaneProbe: mocks.runDiffPaneProbe,
}));
vi.mock("./deskSwitchProbe", () => ({
	runDeskSwitchProbe: mocks.runDeskSwitchProbe,
}));
vi.mock("./designModeProbe", () => ({
	runDesignModeProbe: mocks.runDesignModeProbe,
}));
vi.mock("./workFileLinks", () => ({
	runWorkFileLinksProbe: mocks.runWorkFileLinksProbe,
}));
vi.mock("./chatLargeWindow", () => ({
	runChatLargeWindowProbe: mocks.runChatLargeWindowProbe,
}));
vi.mock("./feedbackPanes", () => ({
	runFeedbackPaneProbe: mocks.runFeedbackPaneProbe,
}));

import { dispatchQaFlagProbes, dispatchQaUrlProbes } from "./qaProbeRegistry";

describe("unified QA probe registry", () => {
	beforeEach(() => {
		vi.clearAllMocks();
		mocks.prepareQaAutorun.mockResolvedValue("ready");
		mocks.runDiffPaneProbe.mockResolvedValue(undefined);
		mocks.runDeskSwitchProbe.mockResolvedValue(undefined);
		mocks.runDesignModeProbe.mockResolvedValue(undefined);
		mocks.runWorkFileLinksProbe.mockResolvedValue(undefined);
		mocks.runChatLargeWindowProbe.mockResolvedValue(undefined);
		mocks.runFeedbackPaneProbe.mockResolvedValue(undefined);
	});

	it("dispatches diffpane, deskswitch, and designmode only on exact flag matches", async () => {
		const log = vi.fn();

		await dispatchQaFlagProbes(parseQaFlag("diffpane\n"), log);
		expect(mocks.runDiffPaneProbe).toHaveBeenCalledOnce();
		expect(mocks.runDeskSwitchProbe).not.toHaveBeenCalled();

		vi.clearAllMocks();
		mocks.prepareQaAutorun.mockResolvedValue("ready");
		await dispatchQaFlagProbes(parseQaFlag("deskswitch\n"), log);
		expect(mocks.runDeskSwitchProbe).toHaveBeenCalledOnce();
		expect(mocks.runDiffPaneProbe).not.toHaveBeenCalled();

		vi.clearAllMocks();
		mocks.prepareQaAutorun.mockResolvedValue("ready");
		const designFlag = parseQaFlag("designmode:http://localhost:1443");
		await dispatchQaFlagProbes(designFlag, log);
		expect(mocks.runDesignModeProbe).toHaveBeenCalledExactlyOnceWith(designFlag);
	});

	it("does not trigger any flag probe for JSON fixtures whose paths contain probe names", async () => {
		const flag = parseQaFlag(
			JSON.stringify({
				runId: "r1",
				home: "/tmp/diffpane/deskswitch/designmode/full",
			}),
		);
		await dispatchQaFlagProbes(flag, vi.fn());
		expect(mocks.runDiffPaneProbe).not.toHaveBeenCalled();
		expect(mocks.runDeskSwitchProbe).not.toHaveBeenCalled();
		expect(mocks.runDesignModeProbe).not.toHaveBeenCalled();
	});

	it("stops before launching flag probes when autorun setup triggers a reload", async () => {
		mocks.prepareQaAutorun.mockResolvedValue("reloading");
		await expect(
			dispatchQaFlagProbes(parseQaFlag("onboardingimport diffpane"), vi.fn()),
		).resolves.toBe("reloading");
		expect(mocks.runDiffPaneProbe).not.toHaveBeenCalled();
	});

	it("dispatches URL probes with their window-role and CLI observer guards", async () => {
		const baseContext = {
			windowRoleKind: "main",
			cliServer: Promise.resolve(() => {}),
			restartParticipant: Promise.resolve(() => {}),
		};

		await Promise.all(
			dispatchQaUrlProbes(
				new URLSearchParams("qaWorkFileLinks=proof&qaChatLargeWindow=1"),
				baseContext,
			),
		);
		expect(mocks.runWorkFileLinksProbe).toHaveBeenCalledOnce();
		expect(mocks.runChatLargeWindowProbe).toHaveBeenCalledOnce();

		vi.clearAllMocks();
		await Promise.all(
			dispatchQaUrlProbes(new URLSearchParams("qaChatLargeWindow=1"), {
				...baseContext,
				windowRoleKind: "sessionWindow",
			}),
		);
		expect(mocks.runChatLargeWindowProbe).not.toHaveBeenCalled();

		await expect(
			Promise.all(
				dispatchQaUrlProbes(new URLSearchParams("qaFeedbackPanes=1"), {
					...baseContext,
					cliServer: Promise.resolve(undefined),
				}),
			),
		).rejects.toThrow("Feedback QA requires CLI observers");
	});
});
