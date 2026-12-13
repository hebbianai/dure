// @vitest-environment jsdom

import { act, renderHook } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import {
	DureBackendAnswers,
	useDureBackendAnsweredSince,
} from "@/lib/ipc/dureBackendAnswers";

describe("DureBackendAnswers", () => {
	it("knows per profile whether its backend answered after a moment", () => {
		const answers = new DureBackendAnswers();
		expect(answers.answeredSince("local", 100)).toBe(false);
		answers.note("local", 100);
		// Not after the failure it is compared with.
		expect(answers.answeredSince("local", 100)).toBe(false);
		answers.note("local", 150);
		expect(answers.answeredSince("local", 100)).toBe(true);
		expect(answers.answeredSince("remote", 100)).toBe(false);
		// A late answer from earlier never moves it back.
		answers.note("local", 120);
		expect(answers.answeredSince("local", 140)).toBe(true);
	});

	it("tells its listeners of newer answers only", () => {
		const answers = new DureBackendAnswers();
		const listener = vi.fn();
		const stop = answers.subscribe(listener);
		answers.note("local", 100);
		answers.note("local", 100);
		answers.note("local", 90);
		expect(listener).toHaveBeenCalledTimes(1);
		stop();
		answers.note("local", 200);
		expect(listener).toHaveBeenCalledTimes(1);
	});
});

describe("useDureBackendAnsweredSince", () => {
	it("turns true once the profile's backend answers after the moment", () => {
		const answers = new DureBackendAnswers();
		const { result, rerender } = renderHook(
			({ since }: { since?: number }) =>
				useDureBackendAnsweredSince("local", since, answers),
			{ initialProps: { since: undefined as number | undefined } },
		);
		expect(result.current).toBe(false);
		act(() => answers.note("local", 50));
		expect(result.current).toBe(false);
		rerender({ since: 100 });
		expect(result.current).toBe(false);
		act(() => answers.note("other", 150));
		expect(result.current).toBe(false);
		act(() => answers.note("local", 150));
		expect(result.current).toBe(true);
	});
});
