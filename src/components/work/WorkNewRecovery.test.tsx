// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import type { useWorkNew } from "./useWorkNew";
import { WorkNewRecovery } from "./WorkNewRecovery";

afterEach(cleanup);

const state = {
	hosts: [],
	choices: { provider: "claude", hostId: null },
	activeSpaceId: "space-1",
} as unknown as ReturnType<typeof useWorkNew>;
const show = (props: { cause: unknown; failure?: { text: string; details: string } }) =>
	render(
		<WorkNewRecovery
			terminal={{ intents: [], waiting: undefined, disabled: true, start: vi.fn() }}
			state={state}
			onInstalled={vi.fn()}
			{...props}
		/>,
	);

it("says a failed step once, and its code only in the details", () => {
	show({ cause: new Error("general"), failure: { text: "It didn't start.", details: "worktree\na_code" } });

	expect(screen.getByRole("status").textContent).toBe("It didn't start.");
	expect(screen.queryByText("general")).toBeNull();
	fireEvent.click(screen.getByRole("button", { name: t("common.viewErrorDetails") }));
	expect(screen.getByRole("status").textContent).toContain("a_code");
});

it("still says why another start failed", () => {
	show({ cause: new Error("No room.") });

	expect(screen.getByText("No room.")).toBeTruthy();
});
