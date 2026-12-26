import { afterEach, expect, it, vi } from "vitest";
import { QUICK_MESSAGE_WINDOW } from "@/lib/quickMessage/quickMessageProtocol";
import { withPreparedAppRestart } from "@/lib/workspace/window/appRestart";
import type { RestartRequest } from "@/lib/workspace/window/appRestartProtocol";

const mocks = vi.hoisted(() => ({
	labels: [] as string[],
	answer: undefined as ((event: { payload: unknown }) => void) | undefined,
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getCurrentWebviewWindow: () => ({ label: "main" }),
	getAllWebviewWindows: async () => mocks.labels.map((label) => ({ label })),
}));
// Only the main window answers, as only full windows take part.
vi.mock("@/lib/platform/tauriBridge", () => ({
	listenWhenReady: async (
		_name: string,
		heard: (event: { payload: unknown }) => void,
	) => {
		mocks.answer = heard;
		return () => {};
	},
	emitWhenReady: async (_name: string, request: RestartRequest) => {
		if (request.phase !== "release")
			mocks.answer?.({
				payload: { ...request, window: "main", realm: "main", drafts: [] },
			});
	},
}));

afterEach(() => {
	vi.unstubAllGlobals();
	vi.useRealTimers();
});

it("restarts while the quick message box is built, which answers no request (#4105)", async () => {
	vi.useFakeTimers();
	vi.stubGlobal("navigator", {
		locks: {
			request: (_name: string, _options: unknown, run: (lock: object) => unknown) =>
				run({}),
		},
	});
	mocks.labels = ["main", QUICK_MESSAGE_WINDOW];
	const restart = vi.fn();
	const outcome = withPreparedAppRestart(async (verify) => {
		await verify();
		restart();
	}).then(
		() => "restarted",
		(error: Error) => error.message,
	);
	await vi.advanceTimersByTimeAsync(30_000);
	expect(await outcome).toBe("restarted");
	expect(restart).toHaveBeenCalledOnce();
});
