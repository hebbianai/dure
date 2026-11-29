import { afterEach, describe, expect, it, vi } from "vitest";
import { paneActionPending } from "@/lib/workspace/pane/paneActionRegistry";
import { rehostPaneOnCurrentBuild, runPaneRehost } from "./paneRehost";

const mocks = vi.hoisted(() => ({ rehost: vi.fn() }));
vi.mock("@/lib/sessions/managed/managedBuildRehostWorkflow", () => ({
	rehostManagedBuild: mocks.rehost,
}));

afterEach(() => vi.clearAllMocks());

function deferred() {
	let resolve!: () => void;
	let reject!: (error: unknown) => void;
	const promise = new Promise<void>((done, fail) => {
		resolve = done;
		reject = fail;
	});
	return { promise, resolve, reject };
}

describe("rehosting the runtime a pane presents", () => {
	it("shows the pane in progress until the replacement settles", async () => {
		const replacement = deferred();
		const running = runPaneRehost("pane-1", () => replacement.promise);
		expect(paneActionPending("pane-1", "rehost")).toBe(true);
		replacement.resolve();
		await running;
		expect(paneActionPending("pane-1", "rehost")).toBe(false);
	});

	it("runs one replacement per pane, whichever control asked", async () => {
		const replacement = deferred();
		const first = runPaneRehost("pane-1", () => replacement.promise);
		const second = vi.fn(async () => {});
		await expect(runPaneRehost("pane-1", second)).rejects.toThrow(
			"already running",
		);
		expect(second).not.toHaveBeenCalled();
		// Another pane is not held up.
		await runPaneRehost("pane-2", async () => {});
		replacement.reject(new Error("rehost failed"));
		await expect(first).rejects.toThrow("rehost failed");
		expect(paneActionPending("pane-1", "rehost")).toBe(false);
	});

	it("rehosts an Agent on the current build through its pane", async () => {
		mocks.rehost.mockImplementationOnce(async () => {
			expect(paneActionPending("pane-1", "rehost")).toBe(true);
		});
		await rehostPaneOnCurrentBuild("agent-1", "pane-1");
		expect(mocks.rehost).toHaveBeenCalledExactlyOnceWith("agent-1", "pane-1");
		expect(paneActionPending("pane-1", "rehost")).toBe(false);
	});
});
