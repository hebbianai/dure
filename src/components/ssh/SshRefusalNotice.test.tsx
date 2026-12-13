// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { setLang } from "@/lib/i18n";

const mocks = vi.hoisted(() => ({ refusal: vi.fn(), write: vi.fn(), typed: vi.fn(), open: vi.fn(), noteRetry: vi.fn() }));
vi.mock("@/lib/workspace/dock/typedCommandTerminal", () => ({ typedCommandTerminal: mocks.typed }));
vi.mock("@/lib/ssh/sshHostRefusal", async (original) => ({
	...(await original<typeof import("@/lib/ssh/sshHostRefusal")>()),
	sshRefusalOf: mocks.refusal,
	noteSshRetry: mocks.noteRetry,
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: mocks.write }));

import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";
import { SshFailure } from "./SshRefusalNotice";

const COMMAND = "ssh -o StrictHostKeyChecking=ask -- db.corp";
const TEXT = "remote_hmux_host_untrusted: db.corp has no enrolled known_hosts key";

beforeEach(() => {
	setLang("en");
	mocks.refusal.mockReset().mockResolvedValue({
		message: "No trusted key.",
		steps: [{ text: "Run this.", command: COMMAND }],
	});
	mocks.write.mockReset().mockResolvedValue(undefined);
	mocks.open.mockReset();
	mocks.typed.mockReset().mockReturnValue(mocks.open);
});
afterEach(cleanup);

it("shows the refusal with its command to copy, and never the raw text", async () => {
	const retry = vi.fn();
	render(<SshFailure error={TEXT} onRetry={retry}>{TEXT}</SshFailure>);
	expect(screen.queryByText(TEXT)).toBeNull();

	fireEvent.click(await screen.findByRole("button", { name: `Copy ${COMMAND}` }));
	expect(mocks.write).toHaveBeenCalledWith(COMMAND);
	expect(screen.queryByText(TEXT)).toBeNull();

	fireEvent.click(screen.getByRole("button", { name: "Try again" }));
	expect(retry).toHaveBeenCalledOnce();
});

it("shows its notes, and notes a retry before it asks again", async () => {
	mocks.refusal.mockResolvedValue({
		message: "Another type.",
		steps: [{ text: "Run this.", command: COMMAND }],
		notes: ["If ssh says the key has changed, ask first."],
	});
	const order: string[] = [];
	mocks.noteRetry.mockImplementation((error) => order.push(`note ${error === TEXT}`));
	render(<SshFailure error={TEXT} onRetry={() => order.push("retry")}>{TEXT}</SshFailure>);
	expect(await screen.findByText("If ssh says the key has changed, ask first.")).toBeTruthy();
	fireEvent.click(screen.getByRole("button", { name: "Try again" }));
	expect(order).toEqual(["note true", "retry"]);
});

it("leaves any other failure to the screen at once", () => {
	render(<SshFailure error="timed out">the screen's own row</SshFailure>);
	expect(screen.getByText("the screen's own row")).toBeTruthy();
	expect(mocks.refusal).not.toHaveBeenCalled();
});

it("falls back to the screen's own row when the refusal has no parts", async () => {
	mocks.refusal.mockResolvedValue(null);
	render(<SshFailure error={TEXT}>{TEXT}</SshFailure>);
	expect(await screen.findByText(TEXT)).toBeTruthy();
});

const OPEN = { name: "Open in terminal" };

it("opens its command in a terminal", async () => {
	render(<SshFailure error={TEXT}>{TEXT}</SshFailure>);
	fireEvent.click(await screen.findByRole("button", OPEN));
	expect(mocks.typed).toHaveBeenCalledWith(COMMAND);
	expect(mocks.open).toHaveBeenCalledOnce();
});

it("offers no terminal where none can be shown", async () => {
	mocks.typed.mockReturnValue(undefined);
	render(<SshFailure error={TEXT}>{TEXT}</SshFailure>);
	expect(await screen.findByRole("button", { name: `Copy ${COMMAND}` })).toBeTruthy();
	expect(screen.queryByRole("button", OPEN)).toBeNull();
});

const inDialog = (leaveDialog?: () => void) => (
	<Dialog open>
		<DialogContent>
			<DialogTitle>New agent</DialogTitle>
			<SshFailure error={TEXT} leaveDialog={leaveDialog}>{TEXT}</SshFailure>
		</DialogContent>
	</Dialog>
);

it("offers no terminal behind a dialog that has to stay", async () => {
	render(inDialog());
	expect(await screen.findByRole("button", { name: `Copy ${COMMAND}` })).toBeTruthy();
	expect(screen.queryByRole("button", OPEN)).toBeNull();
});

it("leaves a dialog before it opens the terminal", async () => {
	const order: string[] = [];
	mocks.open.mockImplementation(() => order.push("open"));
	render(inDialog(() => order.push("leave")));
	fireEvent.click(await screen.findByRole("button", OPEN));
	expect(order).toEqual(["leave", "open"]);
});
