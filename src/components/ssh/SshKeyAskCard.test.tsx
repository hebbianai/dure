// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { SshKeyAsk } from "@/lib/ipc";
import { t } from "@/lib/i18n";
import type { SshHostConfig } from "@/types";

const answers = vi.hoisted(() => ({
	answer: vi.fn(async (..._args: unknown[]): Promise<unknown> => ({ outcome: "accepted", at: "2026-12-14T10:00:00Z" })),
	toast: vi.fn(),
	errorToast: vi.fn(),
}));
vi.mock("@/lib/ssh/sshHostTrust", () => ({ answerSshHostKeyAsk: answers.answer }));
vi.mock("@/lib/toast", () => ({ showToast: answers.toast, showErrorToast: answers.errorToast }));

const { SshKeyAskCard } = await import("@/components/ssh/SshKeyAskCard");

const host: SshHostConfig = {
	id: "host-1",
	name: "Build box (from the agent)",
	host: "db.example",
	port: 2222,
	user: "dev",
	auth: "key",
	sshConfigAlias: "db",
	knownHostsName: "db-key",
};

const ask = (overrides: Partial<SshKeyAsk> = {}): SshKeyAsk => ({
	name: "db-key",
	hostId: "host-1",
	keyType: "ssh-ed25519",
	fingerprint: `SHA256:${"a".repeat(43)}`,
	state: "waiting",
	since: "2026-12-14T10:00:00Z",
	earlier: [],
	replaces: [],
	changedBefore: [],
	...overrides,
});

const letItStand = () => act(() => vi.advanceTimersByTime(500));
const press = (button: HTMLElement) => {
	fireEvent.pointerDown(button);
	fireEvent.click(button, { detail: 1 });
};
const accept = () => screen.getByRole("button", { name: t("ssh.keyAsk.accept") });
const decline = () => screen.getByRole("button", { name: t("ssh.keyAsk.decline") });

beforeEach(() => {
	vi.useFakeTimers({ shouldAdvanceTime: true });
	answers.answer.mockClear();
	answers.toast.mockClear();
	answers.errorToast.mockClear();
});
afterEach(() => {
	cleanup();
	vi.useRealTimers();
});

describe("the card that asks about a server's key", () => {
	it("leads with the address Dure dials, then the Host's name, the key and where it is filed", () => {
		render(<SshKeyAskCard ask={ask()} host={host} more={2} />);
		const card = screen.getByRole("region", { name: t("ssh.keyAsk.title") });
		const text = card.textContent ?? "";
		// The address alone, then the Host's name and its alias.
		expect(text.indexOf("dev@db.example:2222")).toBeLessThan(text.indexOf(host.name));
		expect(text).toContain(`${host.name} · ${t("ssh.keyAsk.alias", { alias: "db" })}`);
		expect(accept().getAttribute("data-variant")).toBe("default");
		expect(text).toContain(`ssh-ed25519 SHA256:${"a".repeat(43)}`);
		expect(text).toContain(t("ssh.keyAsk.filedUnder", { name: "db-key" }));
		expect(text).toContain(t("ssh.keyAsk.more", { count: 2 }));
		const described = document.getElementById(card.getAttribute("aria-describedby") ?? "");
		expect(described?.textContent).toBe(t("ssh.keyAsk.effect"));
	});

	it("names the Agent that asked, once the CLI said so and the app lists it", async () => {
		const { useStore } = await import("@/store");
		const { forgetSshKeyCardState, noteSshKeyAsker } = await import("@/lib/ssh/sshKeyCardState");
		const agents = useStore.getState().agents;
		const asker = { ...(agents[0] ?? {}), id: "agent-asker", name: "builder", sessionId: "session-asker" };
		useStore.setState({ agents: [...agents, asker as (typeof agents)[number]] });
		render(<SshKeyAskCard ask={ask()} host={host} more={0} />);
		const said = t("ssh.keyAsk.askedBy", { name: "builder" });
		expect(screen.queryByText(said)).toBeNull();
		// The asker can come after the card: the check answers after it asks.
		act(() => noteSshKeyAsker(ask(), "agent-asker"));
		expect(screen.getByText(said)).toBeTruthy();
		// After the Host and its key, as context.
		const text = screen.getByRole("region").textContent ?? "";
		expect(text.indexOf(said)).toBeGreaterThan(text.indexOf(ask().fingerprint));
		cleanup();
		// The same key asked again later is a card of its own, which names
		// nobody.
		render(<SshKeyAskCard ask={ask({ since: "2026-12-15T05:00:00Z" })} host={host} more={0} />);
		expect(screen.queryByText(said)).toBeNull();
		cleanup();
		// Another key of the Host names nobody; nor does an Agent the app no
		// longer lists.
		act(() => noteSshKeyAsker(ask({ fingerprint: `SHA256:${"b".repeat(43)}` }), "agent-asker"));
		render(<SshKeyAskCard ask={ask()} host={host} more={0} />);
		expect(screen.getByText(said)).toBeTruthy();
		act(() => useStore.setState({ agents }));
		expect(screen.queryByText(said)).toBeNull();
		act(() => forgetSshKeyCardState());
	});

	it("answers the same whoever asked: the asker changes no button, default or hold", async () => {
		const { useStore } = await import("@/store");
		const { forgetSshKeyCardState, noteSshKeyAsker } = await import("@/lib/ssh/sshKeyCardState");
		const agents = useStore.getState().agents;
		const asker = { ...(agents[0] ?? {}), id: "agent-asker", name: "builder", sessionId: "session-asker" };
		const buttons = () =>
			screen.getAllByRole("button").map((button) => ({
				name: button.textContent,
				variant: button.getAttribute("data-variant"),
				disabled: (button as HTMLButtonElement).disabled,
				focused: button === document.activeElement,
			}));
		for (const shown of [ask(), ask({ replaces: [`SHA256:${"r".repeat(43)}`] })]) {
			render(<SshKeyAskCard ask={shown} host={host} more={1} />);
			const unnamed = buttons();
			cleanup();
			useStore.setState({ agents: [...agents, asker as (typeof agents)[number]] });
			noteSshKeyAsker(shown, "agent-asker");
			render(<SshKeyAskCard ask={shown} host={host} more={1} />);
			expect(screen.getByText(t("ssh.keyAsk.askedBy", { name: "builder" }))).toBeTruthy();
			expect(buttons()).toEqual(unnamed);
			// The hold stands as for any card: an early press answers nothing.
			press(accept());
			press(decline());
			expect(answers.answer).not.toHaveBeenCalled();
			cleanup();
			useStore.setState({ agents });
			forgetSshKeyCardState();
		}
	});

	it("answers nothing for a press that began in its first moments", async () => {
		render(<SshKeyAskCard ask={ask()} host={host} more={0} />);
		press(accept());
		press(decline());
		expect(answers.answer).not.toHaveBeenCalled();
		await letItStand();
		press(decline());
		expect(answers.answer).toHaveBeenCalledWith(host, ask().fingerprint, false);
	});

	it("accepts the key it shows, for its Host", async () => {
		render(<SshKeyAskCard ask={ask()} host={host} more={0} />);
		await letItStand();
		await act(async () => press(accept()));
		expect(answers.answer).toHaveBeenCalledWith(host, ask().fingerprint, true);
		expect(answers.toast).not.toHaveBeenCalled();
	});

	it("names an earlier key, a fingerprint that didn't match, a key it replaces and refused keys, and asks once more", async () => {
		const warned = ask({
			earlier: [
				{ fingerprint: "SHA256:shown-before", how: "shown" },
				{ fingerprint: "SHA256:given-on-cli", how: "given" },
			],
			replaces: ["SHA256:trusted-before"],
			changedBefore: ["SHA256:refused-before", ask().fingerprint],
		});
		render(<SshKeyAskCard ask={warned} host={host} more={0} />);
		// Each reason, with its fingerprint on a line of its own.
		const lines = [...screen.getByRole("note").querySelectorAll("li")].map((line) => [
			line.firstChild?.textContent,
			line.querySelector("span")?.textContent,
		]);
		expect(lines).toEqual([
			[t("ssh.keyAsk.earlierShown"), "SHA256:shown-before"],
			[t("ssh.keyAsk.earlierGiven"), "SHA256:given-on-cli"],
			[t("ssh.keyAsk.replaces"), "SHA256:trusted-before"],
			[t("ssh.keyAsk.changedOther"), "SHA256:refused-before"],
			[t("ssh.keyAsk.changedThis"), undefined],
		]);
		// Nothing draws the eye to accepting it.
		expect(accept().getAttribute("data-variant")).toBe("outline");
		await letItStand();
		await act(async () => press(accept()));
		expect(answers.answer).not.toHaveBeenCalled();
		const anyway = screen.getByRole("button", { name: t("ssh.keyAsk.acceptAnyway") });
		expect(document.activeElement).toBe(anyway);
		fireEvent.click(screen.getByRole("button", { name: t("common.cancel") }));
		expect(screen.queryByRole("button", { name: t("ssh.keyAsk.acceptAnyway") })).toBeNull();
		// Back to its answers, the card holds again.
		await letItStand();
		await act(async () => press(accept()));
		// The second press of a double press lands where Accept stood, on
		// Accept anyway, while the confirm still holds.
		await act(async () => press(screen.getByRole("button", { name: t("ssh.keyAsk.acceptAnyway") })));
		expect(answers.answer).not.toHaveBeenCalled();
		await letItStand();
		await act(async () => press(screen.getByRole("button", { name: t("ssh.keyAsk.acceptAnyway") })));
		expect(answers.answer).toHaveBeenCalledWith(host, warned.fingerprint, true);
	});

	it("says what became of an answer that didn't land, in the reader's words", async () => {
		const outcomes: [unknown, ReturnType<typeof vi.fn>, string][] = [
			[{ outcome: "stale" }, answers.toast, t("ssh.keyAsk.stale")],
			[{ outcome: "alreadyTrusted" }, answers.toast, t("ssh.keyAsk.alreadyTrusted")],
			[{ outcome: "notUnknown", advice: "app words" }, answers.errorToast, t("ssh.keyAsk.notUnknown")],
			[{ outcome: "refused", advice: "app words" }, answers.errorToast, t("ssh.keyAsk.refused")],
		];
		const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
		for (const [outcome, toast, text] of outcomes) {
			answers.answer.mockResolvedValueOnce(outcome);
			const { unmount } = render(<SshKeyAskCard ask={ask()} host={host} more={0} />);
			await letItStand();
			await act(async () => press(accept()));
			expect(toast).toHaveBeenLastCalledWith(text);
			unmount();
		}
		warn.mockRestore();
	});
});
