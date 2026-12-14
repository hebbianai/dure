// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import type { SshKeyAsk } from "@/lib/ipc";

const windows = vi.hoisted(() => ({ main: vi.fn(() => true) }));
vi.mock("@/lib/workspace/window/windows", async (original) => ({
	...(await original<typeof import("@/lib/workspace/window/windows")>()),
	isMainWindow: windows.main,
}));

const { SshHostKeyMark } = await import("@/components/ssh/SshHostKeyMark");
const { forgetSshKeyCardState, useSshKeyCardInFront } = await import("@/lib/ssh/sshKeyCardState");

const waiting: SshKeyAsk = {
	name: "web.example.com",
	hostId: "host-web",
	keyType: "ssh-ed25519",
	fingerprint: `SHA256:${"w".repeat(43)}`,
	state: "waiting",
	since: "2026-12-15T04:00:00Z",
	earlier: [],
	replaces: [],
	changedBefore: [],
};

function InFront() {
	const front = useSshKeyCardInFront();
	return <output>{front ? `${front.hostId} ${front.fingerprint}` : "none"}</output>;
}

afterEach(() => {
	cleanup();
	forgetSshKeyCardState();
	windows.main.mockReturnValue(true);
});

describe("a Host's waiting key mark", () => {
	it("brings its card to the front on a click, Enter or Space, and never opens the row", () => {
		const row = vi.fn();
		render(
			<>
				<div onClick={row} onKeyDown={row}>
					<SshHostKeyMark state={{ kind: "waiting", ask: waiting }} />
				</div>
				<InFront />
			</>,
		);
		const mark = screen.getByRole("button", { name: t("ssh.keyAsk.waitingMark") });
		fireEvent.keyDown(mark, { key: "Enter" });
		fireEvent.keyDown(mark, { key: " " });
		expect(row).not.toHaveBeenCalled();
		fireEvent.click(mark);
		expect(row).not.toHaveBeenCalled();
		expect(screen.getByRole("status").textContent).toBe(`host-web ${waiting.fingerprint}`);
	});

	it("only marks the key in a window without the corner's card", () => {
		windows.main.mockReturnValue(false);
		render(
			<>
				<SshHostKeyMark state={{ kind: "waiting", ask: waiting }} />
				<InFront />
			</>,
		);
		expect(screen.queryByRole("button", { name: t("ssh.keyAsk.waitingMark") })).toBeNull();
		fireEvent.click(screen.getByRole("img", { name: t("ssh.keyAsk.waitingMark") }));
		expect(screen.getByRole("status").textContent).toBe("none");
	});
});
