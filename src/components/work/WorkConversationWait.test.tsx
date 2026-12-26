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
