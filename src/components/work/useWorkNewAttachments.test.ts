// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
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
