// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { BACKEND_WAIT_MS } from "@/lib/ipc/dureBackend";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useWorkNewAttachments } from "./useWorkNewAttachments";

afterEach(cleanup);

it.each(["same", "changed", "cancelled"])("resumes a dictated Send only on the same target (%s)", (scenario) => {
	const submit = vi.fn();
	const { result, rerender } = renderHook((submitTarget: string) => useWorkNewAttachments({
		files: [], submitTarget, refusedBy: undefined, submit, onError: vi.fn(),
	}), { initialProps: "one" });
	const finish = result.current.holdSubmit();
	expect(finish).toBeDefined();
	if (scenario === "changed") rerender("two");
	act(() => finish?.(scenario !== "cancelled"));
	if (scenario === "same") expect(submit.mock.calls).toEqual([[undefined]]);
	else expect(submit).not.toHaveBeenCalled();
});

it("expires a held Send without starting when the profile finally arrives", () => {
	vi.useFakeTimers();
	const submit = vi.fn();
	useWorkNewStore.setState({ open: true });
	try {
		const { result, rerender } = renderHook((ready: boolean) => useWorkNewAttachments({
			files: [], submitTarget: "local", refusedBy: undefined, submit, onError: vi.fn(),
			profile: ready ? "ready" : "checking",
		}), { initialProps: false });
		act(() => { expect(result.current.deferSubmit()).toBe(true); });
		act(() => vi.advanceTimersByTime(BACKEND_WAIT_MS));
		expect(result.current.timedOut).toBe(true);
		expect(result.current.waitingForProfile).toBe(false);
		rerender(true);
		expect(submit).not.toHaveBeenCalled();
	} finally {
		useWorkNewStore.setState({ open: false });
		vi.useRealTimers();
	}
});
