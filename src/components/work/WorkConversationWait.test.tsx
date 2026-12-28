// @vitest-environment jsdom
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { WorkConversationWait } from "@/components/work/WorkConversationWait";
import { setLang, t } from "@/lib/i18n";
import {
	NO_PREVIOUS_BACKEND,
	usePreviousBackendStore,
} from "@/lib/platform/previousBackend";
import { previousBackendFixture } from "@/test/previousBackendFixture";

type Source = { profile: string; state: string; server?: string };

const mocks = vi.hoisted(() => ({
	snapshot: { sources: [] as readonly Source[] },
	again: vi.fn(),
	listeners: new Set<() => void>(),
}));

vi.mock("@/lib/team/direct/appDirectConversations", () => ({
	directConversations: () => ({
		subscribe(listener: () => void) {
			mocks.listeners.add(listener);
			return () => mocks.listeners.delete(listener);
		},
		getState: () => mocks.snapshot,
		again: mocks.again,
	}),
}));

function setSources(sources: readonly Source[]) {
	mocks.snapshot = { sources };
	for (const listener of mocks.listeners) listener();
}

describe("WorkConversationWait", () => {
	beforeEach(() => {
		setLang("en");
		mocks.snapshot = { sources: [] };
		mocks.again.mockReset();
		usePreviousBackendStore.setState({ shown: NO_PREVIOUS_BACKEND });
	});

	afterEach(() => {
		cleanup();
		usePreviousBackendStore.setState({ shown: NO_PREVIOUS_BACKEND });
	});

	it("keeps Reading before a local wait, then clears it automatically", () => {
		setSources([{ profile: "local", state: "waiting" }]);
		render(<WorkConversationWait profile="local" />);
		expect(screen.getByRole("status").textContent).toContain(t("work.conversation.reading"));
		expect(screen.queryByRole("button")).toBeNull();
		act(() => setSources([{ profile: "local", state: "busy" }]));
		expect(screen.getByRole("status").textContent).toContain(t("work.conversation.busyHere"));
		expect(screen.queryByRole("button")).toBeNull();
		act(() => setSources([{ profile: "local", state: "ready" }]));
		expect(screen.queryByText(t("work.conversation.busyHere"))).toBeNull();
		expect(mocks.again).not.toHaveBeenCalled();
	});

	it("shows Updating your data for local conversations across retries and retries once done", () => {
		const onAgain = vi.fn();
		render(<WorkConversationWait profile="local" onAgain={onAgain} />);
		expect(screen.getByRole("status").textContent).toContain(
			t("work.conversation.reading"),
		);

		act(() =>
			usePreviousBackendStore.setState({
				shown: previousBackendFixture(null, null, false, true),
			}),
		);
		expect(screen.getByRole("status").textContent).toContain(
			t("common.backend.updatingData"),
		);

		// A transient local unreachable state during the 15s readiness retry still
		// explains the wait as "Updating your data".
		act(() => setSources([{ profile: "local", state: "unreachable" }]));
		expect(screen.getByRole("status").textContent).toContain(
			t("common.backend.updatingData"),
		);
		expect(screen.queryByRole("button")).toBeNull();

		// Finishing the upgrade automatically triggers a retry.
		act(() =>
			usePreviousBackendStore.setState({ shown: NO_PREVIOUS_BACKEND }),
		);
		expect(mocks.again).toHaveBeenCalledWith("local");
		expect(onAgain).toHaveBeenCalledTimes(1);
	});

	it("keeps reading while this computer's backend starts, however long that takes (#4418)", () => {
		vi.useFakeTimers();
		try {
			const start = (start: "starting" | "up" | "failed") =>
				act(() =>
					usePreviousBackendStore.setState({
						shown: { ...NO_PREVIOUS_BACKEND, start },
					}),
				);
			start("starting");
			render(<WorkConversationWait profile="local" />);
			act(() => vi.advanceTimersByTime(30_000));
			act(() => setSources([{ profile: "local", state: "unreachable" }]));
			expect(screen.getByRole("status").textContent).toBe(
				t("work.conversation.reading"),
			);
			expect(screen.queryByRole("button")).toBeNull();

			// The start failed: now it says why, with the way to try again.
			start("failed");
			expect(screen.getByRole("status").textContent).toContain(
				t("agents.quickDispatch.unreachableHere"),
			);
			expect(screen.getByRole("button", { name: t("common.retry") })).toBeTruthy();
			expect(mocks.again).not.toHaveBeenCalled();

			// A later attempt worked: it is asked again by itself.
			start("up");
			expect(mocks.again).toHaveBeenCalledExactlyOnceWith("local");
		} finally {
			vi.useRealTimers();
		}
	});

	it("gives a read its whole time again once the backend is up", () => {
		vi.useFakeTimers();
		try {
			const start = (start: "starting" | "up") =>
				act(() =>
					usePreviousBackendStore.setState({
						shown: { ...NO_PREVIOUS_BACKEND, start },
					}),
				);
			start("starting");
			render(<WorkConversationWait />);
			act(() => vi.advanceTimersByTime(30_000));
			start("up");
			expect(screen.getByRole("status").textContent).toBe(
				t("work.conversation.reading"),
			);
			act(() => vi.advanceTimersByTime(10_000));
			expect(screen.getByRole("status").textContent).toContain(
				t("work.conversation.notRead"),
			);
		} finally {
			vi.useRealTimers();
		}
	});

	it("shows a server that can't be reached while this computer's backend starts", () => {
		act(() =>
			usePreviousBackendStore.setState({
				shown: { ...NO_PREVIOUS_BACKEND, start: "starting" },
			}),
		);
		setSources([{ profile: "ssh-prod", state: "unreachable", server: "prod" }]);
		render(<WorkConversationWait profile="ssh-prod" />);
		expect(screen.getByRole("status").textContent).toContain("prod");
		expect(screen.getByRole("button", { name: t("common.retry") })).toBeTruthy();
	});

	it("does not replace remote conversation wait status with local Updating your data", () => {
		act(() =>
			usePreviousBackendStore.setState({
				shown: previousBackendFixture(null, null, false, true),
			}),
		);
		render(<WorkConversationWait profile="ssh-prod" />);
		expect(screen.getByRole("status").textContent).toContain(
			t("work.conversation.reading"),
		);
	});
});
