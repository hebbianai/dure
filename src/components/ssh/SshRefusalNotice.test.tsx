// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setLang } from "@/lib/i18n";

const mocks = vi.hoisted(() => ({
	refusal: vi.fn(), write: vi.fn(), typed: vi.fn(), open: vi.fn(), noteRetry: vi.fn(),
	main: vi.fn(() => true), card: vi.fn(async (_host: unknown): Promise<{ state: string; fingerprint?: string }> => ({ state: "waiting", fingerprint: "SHA256:k" })), toast: vi.fn(), errorToast: vi.fn(),
}));
vi.mock("@/lib/workspace/window/windows", async (original) => ({
	...(await original<typeof import("@/lib/workspace/window/windows")>()),
	isMainWindow: mocks.main,
}));
vi.mock("@/lib/ssh/sshHostTrust", async (original) => ({
	...(await original<typeof import("@/lib/ssh/sshHostTrust")>()),
	askOnSshKeyCard: mocks.card,
}));
vi.mock("@/lib/toast", () => ({ showToast: mocks.toast, showErrorToast: mocks.errorToast }));
vi.mock("@/lib/workspace/dock/typedCommandTerminal", () => ({ typedCommandTerminal: mocks.typed }));
vi.mock("@/lib/ssh/sshHostRefusal", async (original) => ({
	...(await original<typeof import("@/lib/ssh/sshHostRefusal")>()),
	sshRefusalOf: mocks.refusal,
	noteSshRetry: mocks.noteRetry,
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: mocks.write }));

import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";
import type { SshHostConfig } from "@/types";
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

describe("a refused unknown key of a Host the app lists", () => {
	const db: SshHostConfig = { id: "host-db", name: "DB", host: "db.corp", port: 22, user: "dev", auth: "auto" };
	const checkInDure = () => screen.queryByRole("button", { name: t("ssh.refusal.checkInDure") });
	beforeEach(() => {
		mocks.refusal.mockResolvedValue({
			message: "No trusted key.",
			steps: [{ text: "Run this.", command: COMMAND }],
			askName: "db.corp",
		});
		mocks.main.mockReset().mockReturnValue(true);
		mocks.card.mockReset().mockResolvedValue({ state: "waiting", fingerprint: "SHA256:k" });
		mocks.toast.mockReset();
		mocks.errorToast.mockReset();
		useStore.setState({ sshHosts: [db] });
	});
	afterEach(() => useStore.setState({ sshHosts: [] }));

	it("offers the card beside the command, and says why where none came up", async () => {
		render(<SshFailure error={TEXT}>{TEXT}</SshFailure>);
		await screen.findByRole("button", { name: `Copy ${COMMAND}` });
		const button = checkInDure();
		expect(button).toBeTruthy();
		// The sentence leads with the button that comes first.
		expect(screen.getByText(t("ssh.refusal.acceptInDure"))).toBeTruthy();
		expect(screen.queryByText("Run this.")).toBeNull();
		await act(async () => fireEvent.click(button as HTMLElement));
		expect(mocks.card).toHaveBeenCalledWith(db);
		expect(mocks.toast).not.toHaveBeenCalled();
		for (const [offer, said] of [
			["trusted", "ssh.keyAsk.alreadyTrusted"],
			["declined", "ssh.refusal.cardDeclined"],
			["otherwise", "ssh.refusal.cardOtherwise"],
			["unread", "ssh.refusal.cardUnread"],
		]) {
			mocks.card.mockResolvedValueOnce({ state: offer });
			await act(async () => fireEvent.click(checkInDure() as HTMLElement));
			expect(mocks.toast).toHaveBeenLastCalledWith(t(said));
		}
		mocks.card.mockRejectedValueOnce(new Error("backend gone"));
		await act(async () => fireEvent.click(checkInDure() as HTMLElement));
		expect(mocks.errorToast).toHaveBeenLastCalledWith(t("ssh.refusal.cardUnread"));
	});

	it("offers no card for a name no Host, or more than one, is filed under without hostId, nor outside the main window", async () => {
		const second = { ...db, id: "host-db-2", name: "DB again" };
		useStore.setState({ sshHosts: [db, second] });
		const { unmount } = render(<SshFailure error={TEXT}>{TEXT}</SshFailure>);
		await screen.findByRole("button", { name: `Copy ${COMMAND}` });
		expect(checkInDure()).toBeNull();
		expect(screen.getByText("Run this.")).toBeTruthy();
		unmount();
		useStore.setState({ sshHosts: [db] });
		mocks.main.mockReturnValue(false);
		render(<SshFailure error={TEXT}>{TEXT}</SshFailure>);
		await screen.findByRole("button", { name: `Copy ${COMMAND}` });
		expect(checkInDure()).toBeNull();
	});

	it("offers the card for the exact Host being opened when several Hosts share an address", async () => {
		const second: SshHostConfig = { ...db, id: "host-db-2", name: "DB two", user: "ops" };
		useStore.setState({ sshHosts: [db, second] });
		const { unmount } = render(
			<SshFailure error={TEXT} hostId={second.id}>{TEXT}</SshFailure>,
		);
		await screen.findByRole("button", { name: `Copy ${COMMAND}` });
		const button = checkInDure();
		expect(button).toBeTruthy();
		await act(async () => fireEvent.click(button as HTMLElement));
		expect(mocks.card).toHaveBeenCalledWith(second);
		unmount();

		// An explicit hostId that is not filed under the refused name never falls back to another Host.
		render(<SshFailure error={TEXT} hostId="host-other">{TEXT}</SshFailure>);
		await screen.findByRole("button", { name: `Copy ${COMMAND}` });
		expect(checkInDure()).toBeNull();
	});

	it("leaves a dialog once the card waits, and offers none behind a dialog that has to stay", async () => {
		const { unmount } = render(inDialog());
		await screen.findByRole("button", { name: `Copy ${COMMAND}` });
		expect(checkInDure()).toBeNull();
		unmount();
		const leave = vi.fn();
		render(inDialog(leave));
		await screen.findByRole("button", { name: `Copy ${COMMAND}` });
		await act(async () => fireEvent.click(checkInDure() as HTMLElement));
		expect(leave).toHaveBeenCalledOnce();
	});
});
