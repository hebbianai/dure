// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { useWorkSignIn } from "./useWorkSignIn";

const { close, error } = vi.hoisted(() => ({ close: vi.fn(), error: vi.fn() }));
vi.mock("@/lib/work/startSignIn", () => ({ openStartSignIn: async () => ({ close }) }));
vi.mock("@/lib/toast", () => ({ showErrorToast: error }));

afterEach(() => {
	cleanup();
	vi.clearAllMocks();
});

it.each(["resolve", "reject"] as const)("rereads only after closing the shell settles (%s)", async (outcome) => {
	let resolve!: () => void;
	let reject!: (reason: Error) => void;
	close.mockReturnValueOnce(new Promise<void>((done, fail) => {
		resolve = done;
		reject = fail;
	}));
	const reread = vi.fn();
	const { result } = renderHook(() => useWorkSignIn(() => {}));
	await act(async () => {
		await result.current.open({
			label: "Finish setup",
			action: { kind: "antigravity_setup", directory: "/work" },
			onTerminalClose: reread,
		});
	});
	act(() => result.current.close());
	expect(close).toHaveBeenCalledOnce();
	expect(reread).not.toHaveBeenCalled();
	if (outcome === "resolve") resolve();
	else reject(new Error("unavailable"));
	await waitFor(() => expect(reread).toHaveBeenCalledOnce());
	expect(error).toHaveBeenCalledTimes(outcome === "reject" ? 1 : 0);
});
