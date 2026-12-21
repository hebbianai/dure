// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
	within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setLang } from "@/lib/i18n";
import {
	checkPreviousBackend,
	endPreviousBackend,
	type PreviousBackend,
} from "@/lib/ipc/durePreviousBackend";
import {
	NO_PREVIOUS_BACKEND,
	usePreviousBackendStore,
} from "@/lib/platform/previousBackend";
import { previousBackendFixture } from "@/test/previousBackendFixture";
import { ThisComputerRow } from "./ThisComputerRow";

vi.mock("@/lib/ipc/durePreviousBackend", () => ({
	checkPreviousBackend: vi.fn(async () => {}),
	endPreviousBackend: vi.fn(async () => {}),
	followPreviousBackend: vi.fn(),
}));

const hung = previousBackendFixture().backend as PreviousBackend;
const TOKEN = hung.process;
const show = (...args: Parameters<typeof previousBackendFixture>) =>
	act(() =>
		usePreviousBackendStore.setState({
			shown: previousBackendFixture(...args),
		}),
	);
const button = (name: string) => screen.queryByRole("button", { name });

describe("this computer's row", () => {
	beforeEach(() => setLang("en"));
	afterEach(() => {
		cleanup();
		usePreviousBackendStore.setState({ shown: NO_PREVIOUS_BACKEND });
		vi.clearAllMocks();
	});

	it("is there only while an older backend is in the way", () => {
		const { container } = render(<ThisComputerRow />);
		expect(container.childElementCount).toBe(0);
		show({});
		expect(
			screen.getByText("An older Dure backend is still running"),
		).toBeTruthy();
		expect(
			screen.getByText(
				"Dure 0.2.140 is still running and doesn't answer, so 0.2.144 can't take over.",
			),
		).toBeTruthy();
		show(null);
		expect(container.childElementCount).toBe(0);
	});

	it("asks first, saying what stops before which process, then shows each stage", () => {
		render(<ThisComputerRow />);
		show({});
		fireEvent.click(button("End it…") as HTMLElement);
		const dialog = screen.getByRole("dialog");
		const said = dialog.textContent ?? "";
		expect(said.indexOf("Agents in terminals keep running")).toBeGreaterThan(0);
		expect(said.indexOf("4242")).toBeGreaterThan(
			said.indexOf("Agents in terminals keep running"),
		);
		expect(said).toContain(hung.executable);
		expect(endPreviousBackend).not.toHaveBeenCalled();

		fireEvent.click(within(dialog).getByRole("button", { name: "End it" }));
		expect(endPreviousBackend).toHaveBeenCalledWith(TOKEN);
		expect(screen.queryByRole("dialog")).toBeNull();

		for (const [end, line] of [
			["asking", "Asking the older backend once more…"],
			["ending", "Ending it…"],
			["starting", "Starting the new one…"],
			["answered", "It answered, so Dure is stopping it the usual way…"],
		] as const) {
			show({}, end);
			expect(screen.getByText(line)).toBeTruthy();
			expect(screen.queryAllByRole("button")).toHaveLength(0);
		}
	});

	it("shows the same stage when Settings opens again", () => {
		const { unmount } = render(<ThisComputerRow />);
		show({}, "asking");
		unmount();
		render(<ThisComputerRow />);
		expect(
			screen.getByText("Asking the older backend once more…"),
		).toBeTruthy();
	});

	it("closes the question once it is about another process", () => {
		render(<ThisComputerRow />);
		show({});
		fireEvent.click(button("End it…") as HTMLElement);
		show({ process: "macos-proc-unique-v3:43:1765670400:12" });
		expect(screen.queryByRole("dialog")).toBeNull();
		// And doesn't come back by itself, for the same process either: another
		// window's end of it can fail.
		show({});
		expect(screen.queryByRole("dialog")).toBeNull();
		fireEvent.click(button("End it…") as HTMLElement);
		show({}, "asking");
		show({}, "failed");
		expect(button("End it…")).not.toBeNull();
		expect(screen.queryByRole("dialog")).toBeNull();
	});

	it("names a check that failed, offers no end, and looks again under Details", async () => {
		let looked: () => void = () => {};
		vi.mocked(checkPreviousBackend).mockReturnValueOnce(
			new Promise((resolve) => {
				looked = resolve;
			}),
		);
		render(<ThisComputerRow />);
		show({
			state: "unverified",
			process: null,
			checks: [
				{ check: "start", ok: false, recorded: "1797613684487", found: null },
			],
		});
		expect(
			screen.getByText(
				"Dure can't confirm it's the same process: its start time doesn't match. So it won't end it; if it stays, restarting this computer ends it.",
			),
		).toBeTruthy();
		expect(button("End it…")).toBeNull();
		fireEvent.click(button("Details") as HTMLElement);
		expect(checkPreviousBackend).toHaveBeenCalledOnce();
		expect(screen.getByText("Looking again…")).toBeTruthy();
		// The moment it started, to the millisecond, as a person reads one.
		const compared = screen.getByText("Start time").parentElement;
		expect(compared?.textContent).toMatch(
			/^Start timeRecorded.*2026.*:\d\d\.487.*Foundnothing$/,
		);
		await act(async () => looked());
		await waitFor(() =>
			expect(screen.queryByText("Looking again…")).toBeNull(),
		);
		// Closing it looks at nothing.
		fireEvent.click(button("Details") as HTMLElement);
		expect(checkPreviousBackend).toHaveBeenCalledOnce();
	});

	it("keeps Details where nothing is offered", () => {
		render(<ThisComputerRow />);
		show({ state: "unreachable", process: null });
		expect(
			screen.getByText(
				"Dure can't connect to it, so it can't tell whether it hung, and doesn't offer to end it. If it stays, restarting this computer ends it.",
			),
		).toBeTruthy();
		expect(button("End it…")).toBeNull();
		expect(button("Details")).not.toBeNull();
		show({}, "stillRunning");
		expect(
			screen.getByText(/hasn't ended yet, so 0\.2\.144 can't take over/),
		).toBeTruthy();
		expect(button("End it…")).toBeNull();
		expect(button("Details")).not.toBeNull();
	});

	it("doesn't blame one that serves on for a new one that hasn't started", () => {
		render(<ThisComputerRow />);
		show({ state: "answers", process: null });
		expect(
			screen.getByText(
				"Dure 0.2.140 still answers, but 0.2.144 hasn't started yet. Dure keeps trying. If it stays, restarting this computer ends it.",
			),
		).toBeTruthy();
		expect(
			screen.queryByText("An older Dure backend is still running"),
		).toBeNull();
		expect(button("End it…")).toBeNull();
	});

	it("says when something else kept it from ending anything", () => {
		render(<ThisComputerRow />);
		show({}, "backendStarting");
		expect(
			screen.getByText(
				"Another backend was starting, so Dure ended nothing. Try again in a moment.",
			),
		).toBeTruthy();
		expect(button("End it…")).not.toBeNull();
	});

	it("follows an end from a terminal", () => {
		render(<ThisComputerRow />);
		show({ beingEnded: true });
		expect(
			screen.getByText(
				"It's already being ended from a terminal, so Dure didn't end it here.",
			),
		).toBeTruthy();
		expect(screen.queryAllByRole("button")).toHaveLength(0);
		show({ beingEnded: true }, "starting");
		expect(screen.getByText("Starting the new one…")).toBeTruthy();
	});

	it("no longer says it runs once it is gone", () => {
		render(<ThisComputerRow />);
		show({ release: null }, "notStarted");
		expect(
			screen.getByText(
				"An older Dure has ended, but 0.2.144 hasn't started yet. Dure keeps trying.",
			),
		).toBeTruthy();
		expect(
			screen.queryByText("An older Dure backend is still running"),
		).toBeNull();
	});

	it("shows Updating your data while a slow store upgrade runs", () => {
		render(<ThisComputerRow />);
		show(null, null, false, true);
		expect(screen.getByText("Updating your data…")).toBeTruthy();
		expect(
			screen.queryByText("An older Dure backend is still running"),
		).toBeNull();
		expect(screen.queryAllByRole("button")).toHaveLength(0);

		show({}, "starting", false, true);
		expect(screen.getByText("Updating your data…")).toBeTruthy();
		expect(screen.queryByText("Starting the new one…")).toBeNull();
	});
});
