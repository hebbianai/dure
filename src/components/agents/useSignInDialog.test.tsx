// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

const { close, openStartSignIn } = vi.hoisted(() => {
	const close = vi.fn(async () => {});
	return {
		close,
		openStartSignIn: vi.fn(async (_action: unknown) => ({ sessionId: "shell-1", ownerId: "owner-1", close })),
	};
});
vi.mock("@/lib/work/startSignIn", () => ({ openStartSignIn }));
vi.mock("@/components/terminal/TerminalView", () => ({
	TerminalView: ({ onHmuxSessionExit, onFirstPaint }: { onHmuxSessionExit: (receipt: { exitCode?: number }) => void; onFirstPaint?: () => void }) => (
		<>
			<textarea aria-label="terminal" data-terminal-input="" />
			<button type="button" onClick={onFirstPaint}>paint</button>
			<button type="button" onClick={() => onHmuxSessionExit({ exitCode: 0 })}>exit 0</button>
			<button type="button" onClick={() => onHmuxSessionExit({ exitCode: 1 })}>exit 1</button>
		</>
	),
}));

import { useSignInDialog } from "@/components/agents/useSignInDialog";
import { t } from "@/lib/i18n";

const worked = vi.fn();
const ended = vi.fn();
let openLater: ReturnType<typeof useSignInDialog>["open"];
function Page({ finishesAlone }: { finishesAlone?: boolean }) {
	const { open, dialog } = useSignInDialog();
	openLater = open;
	const run = () =>
		void open({ label: "Sign in", action: { kind: "command", command: "claude auth login" }, onSignedIn: worked, onExit: ended, finishesAlone });
	return (
		<>
			<button type="button" onClick={run}>run</button>
			{dialog}
		</>
	);
}

afterEach(() => {
	cleanup();
	vi.clearAllMocks();
});

it("closes by itself once the command worked, and only then says so", async () => {
	render(<Page />);
	fireEvent.click(screen.getByText("run"));
	fireEvent.click(await screen.findByText("exit 1"));
	expect(screen.getByRole("dialog", { name: "Sign in" })).toBeTruthy();
	expect(worked).not.toHaveBeenCalled();
	expect(ended).toHaveBeenCalledOnce();
	fireEvent.click(screen.getByText("exit 0"));
	await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
	expect(worked).toHaveBeenCalledOnce();
});

it("gives the terminal the keyboard and Escape, and ends the command when closed", async () => {
	render(<Page />);
	fireEvent.click(screen.getByText("run"));
	fireEvent.click(await screen.findByText("paint"));
	const terminal = screen.getByRole("textbox", { name: "terminal" });
	expect(document.activeElement).toBe(terminal);
	fireEvent.keyDown(terminal, { key: "Escape" });
	expect(screen.getByRole("dialog")).toBeTruthy();
	expect(close).not.toHaveBeenCalled();
	fireEvent.click(screen.getByRole("button", { name: t("common.close") }));
	expect(screen.queryByRole("dialog")).toBeNull();
	expect(close).toHaveBeenCalledOnce();
	expect(worked).not.toHaveBeenCalled();
});

it("lets an installer go on when the page goes away, and ends a sign-in", async () => {
	const installer = render(<Page finishesAlone />);
	fireEvent.click(screen.getByText("run"));
	await screen.findByText("exit 0");
	installer.unmount();
	expect(close).not.toHaveBeenCalled();
	const signIn = render(<Page />);
	fireEvent.click(screen.getByText("run"));
	await screen.findByText("exit 0");
	signIn.unmount();
	expect(close).toHaveBeenCalledOnce();
});

it("ends a sign-in as its window closes or reloads", async () => {
	render(<Page />);
	fireEvent.click(screen.getByText("run"));
	await screen.findByText("exit 0");
	fireEvent(window, new Event("pagehide"));
	expect(close).toHaveBeenCalledOnce();
});

const another = { label: "Remove", action: { kind: "command", command: "dure accounts remove" } } as const;

it("runs nothing once the page that asked is gone", async () => {
	render(<Page />).unmount();
	expect(await openLater(another)).toBe(false);
	expect(openStartSignIn).not.toHaveBeenCalled();
});

it("leaves a running sign-in alone when an earlier request is ready only now", async () => {
	render(<Page />);
	fireEvent.click(screen.getByText("run"));
	await screen.findByText("exit 0");
	expect(await openLater(another)).toBe(false);
	expect(openStartSignIn).toHaveBeenCalledOnce();
	expect(close).not.toHaveBeenCalled();
	expect(screen.getByRole("dialog", { name: "Sign in" })).toBeTruthy();
});

it("gives the keyboard back to the button that opened it", async () => {
	render(<Page />);
	const run = screen.getByText("run");
	run.focus();
	fireEvent.click(run);
	fireEvent.click(await screen.findByText("paint"));
	expect(document.activeElement).not.toBe(run);
	fireEvent.click(screen.getByRole("button", { name: t("common.close") }));
	await waitFor(() => expect(document.activeElement).toBe(run));
});

it("says a removal started when its page went away before its terminal was there", async () => {
	const starting = async (finishesAlone: boolean) => {
		let created = () => {};
		openStartSignIn.mockImplementationOnce(
			(_action) => new Promise((resolve) => {
				created = () => resolve({ sessionId: "shell-1", ownerId: "owner-1", close });
			}),
		);
		const page = render(<Page />);
		let started: Promise<boolean> = Promise.resolve(false);
		act(() => {
			started = openLater({ ...another, finishesAlone });
		});
		page.unmount();
		created();
		return started;
	};
	expect(await starting(true)).toBe(true);
	expect(close).not.toHaveBeenCalled();
	expect(await starting(false)).toBe(false);
	expect(close).toHaveBeenCalledOnce();
});
