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

it("guards delayed verification against a closed or replaced terminal", async () => {
	close.mockResolvedValue(undefined);
	let finish!: (ok: boolean) => void;
	const verify = vi.fn(() => new Promise<boolean>((resolve) => { finish = resolve; }));
	const onSignedIn = vi.fn();
	const { result } = renderHook(() => useWorkSignIn(() => {}));
	await act(async () => {
		await result.current.open({ label: "First", action: { kind: "command", command: "first" }, verify, onSignedIn });
	});
	const id = result.current.panel?.attemptId;
	act(() => {
		result.current.exited(0, id);
		result.current.exited(0, id);
	});
	expect(verify).toHaveBeenCalledOnce();
	expect(close).not.toHaveBeenCalled();
	await act(async () => {
		await result.current.open({ label: "Second", action: { kind: "command", command: "second" } });
		finish(true);
	});
	expect(result.current.panel?.title).toBe("Second");
	expect(onSignedIn).not.toHaveBeenCalled();
	expect(close).toHaveBeenCalledOnce();
});

it("retains terminal output when verification is unavailable", async () => {
	close.mockResolvedValue(undefined);
	const onSignedIn = vi.fn();
	const { result } = renderHook(() => useWorkSignIn(() => {}));
	await act(async () => {
		await result.current.open({
			label: "Install", action: { kind: "command", command: "install" },
			verify: async () => { throw new Error("timeout"); }, onSignedIn,
		});
		result.current.exited(0);
	});
	expect(result.current.panel?.failed).toEqual({ exitCode: 0 });
	expect(close).not.toHaveBeenCalled();
	expect(onSignedIn).not.toHaveBeenCalled();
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
