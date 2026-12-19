// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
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
		// It can be reached by keyboard, with a ring where it has focus.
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
		expect(mark.className).toContain("focus-visible:ring");
		const front = () => screen.getByRole("status").textContent;
		fireEvent.keyDown(mark, { key: "Tab" });
		expect(front()).toBe("none");
		for (const key of ["Enter", " "]) {
			act(() => forgetSshKeyCardState());
			fireEvent.keyDown(mark, { key });
			expect(front(), key).toBe(`host-web ${waiting.fingerprint}`);
		}
		act(() => forgetSshKeyCardState());
		fireEvent.click(mark);
		expect(front()).toBe(`host-web ${waiting.fingerprint}`);
		expect(row).not.toHaveBeenCalled();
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

describe("a Host's accepted key mark", () => {
	const accepted = (pinnedByProfiles: string[]) => ({
		name: "db.example.com",
		keyType: "ssh-ed25519",
		fingerprint: `SHA256:${"d".repeat(43)}`,
		via: "app",
		at: "2026-12-14T10:00:00Z",
		hostId: "host-db",
		pinnedByProfiles,
		onlyKeyOfProfiles: [],
	});

	it.each([
		[[], null],
		[["db-backend"], t("ssh.acceptedKey.profiles.one", { profile: "db-backend" })],
		[
			["db-backend", "db-staging"],
			t("ssh.acceptedKey.profiles.other", { profiles: "db-backend, db-staging" }),
		],
	])("names the profiles %j that lose it when it is taken back", (profiles, line) => {
		render(<SshHostKeyMark state={{ kind: "accepted", keys: [accepted(profiles)] }} />);
		fireEvent.click(screen.getByRole("button", { name: t("ssh.acceptedKey.title") }));
		const facts = screen.getByRole("dialog", { name: t("ssh.acceptedKey.title") });
		if (line !== null) expect(facts.textContent).toContain(line);
		// With none, neither sentence starts.
		for (const [key, name] of [
			["ssh.acceptedKey.profiles.one", "profile"],
			["ssh.acceptedKey.profiles.other", "profiles"],
		]) {
			const opening = t(key, { [name]: "|" }).split("|")[0];
			if (line === null) expect(facts.textContent).not.toContain(opening);
		}
	});
});
