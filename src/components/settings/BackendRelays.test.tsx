// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setLang, t } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import {
	askClientLinkRelay,
	type ClientLinkConsentsV1,
	type ClientLinkConsentViewV1,
	type ClientLinkRelayViewV1,
	putClientLinkRelay,
	removeClientLinkRelay,
	waitClientLinkConsent,
} from "@/lib/ipc/dureClientLinkConsents";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import { BackendRelays } from "./BackendRelays";

vi.mock("@/lib/ipc/dureClientLinkConsents", async (importOriginal) => ({
	...(await importOriginal<
		typeof import("@/lib/ipc/dureClientLinkConsents")
	>()),
	askClientLinkRelay: vi.fn(),
	waitClientLinkConsent: vi.fn(),
	putClientLinkRelay: vi.fn(),
	removeClientLinkRelay: vi.fn(),
}));

const backend = (profileId: string, host: string): BackendStatus =>
	({
		profileId,
		remote: { host, port: 22, user: "dev" },
		kind: "current",
		version: "0.2.134",
	}) as BackendStatus;

const BUILD = backend("build-box", "build.example.test");
const GPU = backend("gpu-box", "gpu.example.test");
const CI = backend("ci-box", "ci.example.test");

const on = (profileId: string, holds = true): ClientLinkConsentViewV1 => ({
	profileId,
	scope: "any",
	grantedVia: "presence",
	grantedAtMs: 1,
	holds,
});
const relay = (
	from: string,
	to: string,
	holds = true,
): ClientLinkRelayViewV1 => ({
	from,
	to,
	grantedVia: "presence",
	grantedAtMs: 2,
	holds,
});
const consents = (
	extra: Partial<ClientLinkConsentsV1> = {},
): ClientLinkConsentsV1 => ({
	asks: "presence",
	keyUsable: true,
	consents: [on("build-box"), on("gpu-box")],
	relays: [],
	...extra,
});

function show(
	read: ClientLinkConsentsV1,
	shown: BackendStatus = BUILD,
	backends: readonly BackendStatus[] = [BUILD, GPU],
) {
	const onChanged = vi.fn(async () => {});
	const at = (consents: ClientLinkConsentsV1) => (
		<BackendRelays
			backend={shown}
			backends={backends}
			read={{ kind: "read", consents }}
			onChanged={onChanged}
		/>
	);
	const { container, rerender } = render(at(read));
	// What a later read shows, the page staying open.
	const reread = (next: ClientLinkConsentsV1) => rerender(at(next));
	return { onChanged, container, reread };
}

const button = (name: string) => screen.getByRole("button", { name });
const add = () => button(t("settings.backends.relays.add"));

const refused = (code: string) =>
	new DureBackendRequestError(code, code, {
		kind: "operation",
		disposition: "terminal",
	});

beforeEach(() => setLang("en"));
afterEach(() => {
	cleanup();
	vi.mocked(askClientLinkRelay).mockReset();
	vi.mocked(waitClientLinkConsent).mockReset();
	vi.mocked(putClientLinkRelay).mockReset();
	vi.mocked(removeClientLinkRelay).mockReset();
});

describe("BackendRelays", () => {
	it("shows nothing where this computer's backend passes no relays", () => {
		const { container } = show(consents({ relays: null }));
		expect(container.innerHTML).toBe("");
	});

	it("shows a relay on both backends' cards, each from its own side, and turns it off from either", async () => {
		vi.mocked(removeClientLinkRelay).mockResolvedValue({
			othersStopped: false,
		});
		const read = consents({ relays: [relay("build-box", "gpu-box")] });
		show(read, BUILD);
		expect(
			screen.getByText(t("settings.backends.relays.from", { to: "gpu-box" })),
		).toBeTruthy();
		cleanup();
		const { onChanged } = show(read, GPU);
		expect(
			screen.getByText(t("settings.backends.relays.to", { from: "build-box" })),
		).toBeTruthy();
		await act(async () =>
			fireEvent.click(button(t("settings.backends.messages.turnOff"))),
		);
		expect(removeClientLinkRelay).toHaveBeenCalledWith("build-box", "gpu-box");
		await waitFor(() => expect(onChanged).toHaveBeenCalled());
	});

	it("says quietly that a relay no longer passes, offers it again while both backends' messages are on, and removes it", async () => {
		vi.mocked(removeClientLinkRelay).mockResolvedValue({
			othersStopped: false,
		});
		const lapsed = [relay("build-box", "gpu-box", false)];
		show(consents({ relays: lapsed }), GPU);
		const line = screen.getByText(
			t("settings.backends.relays.lapsed", {
				from: "build-box",
				to: "gpu-box",
			}),
		);
		expect(line.className).toContain("text-muted-foreground");
		expect(button(t("settings.backends.messages.turnOnAgain"))).toBeTruthy();
		expect(
			screen.queryByRole("button", {
				name: t("settings.backends.messages.turnOff"),
			}),
		).toBeNull();
		await act(async () =>
			fireEvent.click(button(t("settings.backends.relays.remove"))),
		);
		expect(removeClientLinkRelay).toHaveBeenCalledWith("build-box", "gpu-box");
		cleanup();
		show(
			consents({
				relays: lapsed,
				consents: [on("build-box"), on("gpu-box", false)],
			}),
			GPU,
		);
		expect(
			screen.queryByRole("button", {
				name: t("settings.backends.messages.turnOnAgain"),
			}),
		).toBeNull();
	});

	it("offers a new relay only from a backend whose messages are on, to another whose messages are on", () => {
		show(consents(), BUILD);
		expect(add()).toBeTruthy();
		cleanup();
		show(
			consents({ consents: [on("build-box"), on("gpu-box", false)] }),
			BUILD,
		);
		expect(
			screen.queryByRole("button", { name: t("settings.backends.relays.add") }),
		).toBeNull();
	});

	it("offers one on the row of a Host whose backend's messages are on through another, for that one", async () => {
		vi.mocked(askClientLinkRelay).mockResolvedValue({ askId: "a".repeat(32), code: "4821" });
		vi.mocked(waitClientLinkConsent).mockReturnValue(new Promise(() => {}));
		show(
			consents({
				consents: [{ ...on("gpu-box"), alsoFor: ["build-box"] }, on("ci-box")],
			}),
			BUILD,
			[BUILD, GPU, CI],
		);
		fireEvent.click(add());
		await act(async () =>
			fireEvent.click(
				screen.getByRole("button", {
					name: t("settings.backends.messages.presence.continue"),
				}),
			),
		);
		expect(askClientLinkRelay).toHaveBeenCalledWith("gpu-box", "ci-box");
	});

	it("names the one backend a relay can go to, and asks at this Mac's prompt for it", async () => {
		let answer: (given: { othersDropped: boolean }) => void = () => {};
		vi.mocked(askClientLinkRelay).mockResolvedValue({
			askId: "a".repeat(32),
			code: "4821",
		});
		vi.mocked(waitClientLinkConsent).mockImplementation(
			() => new Promise((resolve) => (answer = resolve)),
		);
		const { onChanged } = show(consents(), BUILD);
		fireEvent.click(add());
		expect(
			screen.getByText(
				t("settings.backends.relays.dialog.titleTo", {
					from: "build-box",
					to: "gpu-box",
				}),
			),
		).toBeTruthy();
		expect(document.querySelector("[data-backend-relay-targets]")).toBeNull();
		// One way, and untrusted text.
		expect(
			screen.getByText(
				t("settings.backends.relays.dialog.direction", { to: "gpu-box" }),
			),
		).toBeTruthy();
		await act(async () =>
			fireEvent.click(
				button(t("settings.backends.messages.presence.continue")),
			),
		);
		expect(askClientLinkRelay).toHaveBeenCalledWith("build-box", "gpu-box");
		expect(
			document.querySelector('[data-backend-messages-code="4821"]'),
		).toBeTruthy();
		await act(async () => answer({ othersDropped: false }));
		await waitFor(() => expect(onChanged).toHaveBeenCalled());
	});

	it("chooses among a few backends with pills, and gives the relay with the host of the one chosen", async () => {
		vi.mocked(putClientLinkRelay).mockResolvedValue({ othersDropped: false });
		show(
			consents({
				asks: "terminal",
				consents: [on("build-box"), on("gpu-box"), on("ci-box")],
			}),
			BUILD,
			[BUILD, GPU, CI],
		);
		fireEvent.click(add());
		expect(
			screen.getByText(
				t("settings.backends.relays.dialog.title", { from: "build-box" }),
			),
		).toBeTruthy();
		expect(
			document.querySelector('[data-backend-relay-targets="pills"]'),
		).toBeTruthy();
		fireEvent.click(screen.getByRole("radio", { name: "gpu-box" }));
		const field = document.querySelector<HTMLInputElement>(
			"[data-backend-messages-host]",
		) as HTMLInputElement;
		const confirm = () =>
			button(t("settings.backends.messages.terminal.confirm"));
		// The host typed is the one messages go to, not the one they come from.
		fireEvent.change(field, { target: { value: "build.example.test" } });
		await act(async () => fireEvent.click(confirm()));
		expect(putClientLinkRelay).not.toHaveBeenCalled();
		expect(
			screen.getByText(
				t("settings.backends.relays.dialog.hostMismatch", { to: "gpu-box" }),
			),
		).toBeTruthy();
		fireEvent.change(field, { target: { value: "gpu.example.test" } });
		await act(async () => fireEvent.click(confirm()));
		expect(putClientLinkRelay).toHaveBeenCalledWith(
			"build-box",
			"gpu-box",
			"gpu.example.test",
		);
	});

	it("chooses among many backends from a menu", () => {
		const many = ["a-box", "b-box", "c-box", "d-box", "e-box"].map((id) =>
			backend(id, `${id}.example.test`),
		);
		show(
			consents({
				consents: [
					on("build-box"),
					...many.map(({ profileId }) => on(profileId)),
				],
			}),
			BUILD,
			[BUILD, ...many],
		);
		fireEvent.click(add());
		expect(
			document.querySelector('[data-backend-relay-targets="menu"]'),
		).toBeTruthy();
		expect(screen.queryByRole("radio")).toBeNull();
	});

	it("turns a relay on again from the card it goes to, for the same two backends", async () => {
		vi.mocked(askClientLinkRelay).mockRejectedValue(
			refused("client_link_relay_needs_consents"),
		);
		show(consents({ relays: [relay("build-box", "gpu-box", false)] }), GPU);
		fireEvent.click(button(t("settings.backends.messages.turnOnAgain")));
		expect(
			screen.getByText(
				t("settings.backends.relays.dialog.titleTo", {
					from: "build-box",
					to: "gpu-box",
				}),
			),
		).toBeTruthy();
		await act(async () =>
			fireEvent.click(
				button(t("settings.backends.messages.presence.continue")),
			),
		);
		expect(askClientLinkRelay).toHaveBeenCalledWith("build-box", "gpu-box");
		expect(
			screen.getByText(
				t("settings.backends.messages.failed.relayNeedsConsents"),
				{ exact: false },
			),
		).toBeTruthy();
	});

	it("keeps an open dialog's backend through a read that no longer offers it, and asks for that one", async () => {
		vi.mocked(askClientLinkRelay).mockResolvedValue({
			askId: "a".repeat(32),
			code: "4821",
		});
		vi.mocked(waitClientLinkConsent).mockImplementation(
			() => new Promise(() => {}),
		);
		const { reread } = show(consents(), BUILD);
		fireEvent.click(add());
		// The relay was given elsewhere meanwhile: gpu-box is no longer offered.
		reread(consents({ relays: [relay("build-box", "gpu-box")] }));
		expect(
			screen.getByText(
				t("settings.backends.relays.dialog.titleTo", {
					from: "build-box",
					to: "gpu-box",
				}),
			),
		).toBeTruthy();
		await act(async () =>
			fireEvent.click(
				button(t("settings.backends.messages.presence.continue")),
			),
		);
		expect(askClientLinkRelay).toHaveBeenCalledWith("build-box", "gpu-box");
	});

	it("stays open through a read that leaves nothing about relays to show", () => {
		const { reread } = show(consents(), BUILD);
		fireEvent.click(add());
		reread(consents({ keyUsable: false }));
		expect(
			document.querySelector("[data-backend-messages-dialog]"),
		).toBeTruthy();
	});

	it("says which backend's host to type when another is typed", async () => {
		show(consents({ asks: "terminal" }), BUILD);
		fireEvent.click(add());
		const field = document.querySelector<HTMLInputElement>(
			"[data-backend-messages-host]",
		) as HTMLInputElement;
		fireEvent.change(field, { target: { value: "build.example.test" } });
		await act(async () =>
			fireEvent.click(button(t("settings.backends.messages.terminal.confirm"))),
		);
		expect(
			screen.getByText(
				t("settings.backends.relays.dialog.hostMismatch", { to: "gpu-box" }),
			),
		).toBeTruthy();
		expect(putClientLinkRelay).not.toHaveBeenCalled();
	});

	it("removes two relays at once, each until its own answer", async () => {
		const answers: Array<() => void> = [];
		vi.mocked(removeClientLinkRelay).mockImplementation(
			() =>
				new Promise((resolve) =>
					answers.push(() => resolve({ othersStopped: false })),
				),
		);
		show(
			consents({
				consents: [on("build-box"), on("gpu-box"), on("ci-box")],
				relays: [relay("build-box", "gpu-box"), relay("build-box", "ci-box")],
			}),
			BUILD,
			[BUILD, GPU, CI],
		);
		for (const off of screen.getAllByRole("button", {
			name: t("settings.backends.messages.turnOff"),
		})) {
			fireEvent.click(off);
		}
		const turningOff = () =>
			screen.queryAllByRole("button", {
				name: t("settings.backends.messages.turningOff"),
			});
		expect(turningOff()).toHaveLength(2);
		await act(async () => answers[0]());
		expect(turningOff()).toHaveLength(1);
		await act(async () => answers[1]());
		expect(turningOff()).toHaveLength(0);
	});
});
