// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	renderHook,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setLang, t } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import type { ClientLinkConsentsV1 } from "@/lib/ipc/dureClientLinkConsents";
import {
	askClientLinkConsent,
	putClientLinkConsent,
	readClientLinkConsents,
	removeClientLinkConsent,
	waitClientLinkConsent,
} from "@/lib/ipc/dureClientLinkConsents";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import {
	noteMessagesStopped,
	useStoppedMessagesStore,
} from "@/lib/settings/stoppedMessages";
import {
	BackendMessages,
	type ClientLinkConsentsRead,
	useClientLinkConsents,
} from "./BackendMessages";

vi.mock("@/lib/ipc/dureClientLinkConsents", async (importOriginal) => ({
	...(await importOriginal<
		typeof import("@/lib/ipc/dureClientLinkConsents")
	>()),
	readClientLinkConsents: vi.fn(),
	askClientLinkConsent: vi.fn(),
	waitClientLinkConsent: vi.fn(),
	putClientLinkConsent: vi.fn(),
	removeClientLinkConsent: vi.fn(),
}));

const backend = {
	profileId: "build-box",
	remote: { host: "build.example.test", port: 22, user: "dev" },
	kind: "current",
	version: "0.2.130",
} as BackendStatus;

const consents = (
	asks: ClientLinkConsentsV1["asks"],
	entries: ClientLinkConsentsV1["consents"] = [],
	keyUsable = true,
): ClientLinkConsentsV1 => ({
	asks,
	keyUsable,
	consents: entries,
	relays: null,
});

const given = {
	profileId: "build-box",
	scope: "introduced" as const,
	grantedVia: "presence" as const,
	grantedAtMs: Date.UTC(2026, 11, 15, 9, 0),
	holds: true,
	link: {
		phase: "reading" as const,
		lastReadAtMs: Date.UTC(2026, 11, 15, 9, 5),
		delivered: 5,
		notDelivered: 1,
		held: 0,
		failuresInARow: 0,
		lastFailure: null,
	},
};

function show(
	read: ClientLinkConsentsV1 | ClientLinkConsentsRead,
	shown: BackendStatus = backend,
) {
	const onChanged = vi.fn(async () => {});
	render(
		<BackendMessages
			backend={shown}
			read={"kind" in read ? read : { kind: "read", consents: read }}
			nameOf={(profileId) =>
				profileId === "build-box-lan" ? "Build LAN" : profileId
			}
			onChanged={onChanged}
		/>,
	);
	return onChanged;
}

const refused = (code: string) =>
	new DureBackendRequestError(code, code, {
		kind: "operation",
		disposition: "terminal",
	});

const lost = () =>
	new DureBackendRequestError("client_link_transport_failed", "lost", {
		kind: "transport",
	});

beforeEach(() => setLang("en"));
afterEach(() => {
	cleanup();
	vi.mocked(readClientLinkConsents).mockReset();
	vi.mocked(askClientLinkConsent).mockReset();
	vi.mocked(waitClientLinkConsent).mockReset();
	vi.mocked(putClientLinkConsent).mockReset();
	vi.mocked(removeClientLinkConsent).mockReset();
});

describe("BackendMessages", () => {
	it("says which other Host has this backend's messages on, and turns them off from here too", async () => {
		vi.mocked(removeClientLinkConsent).mockResolvedValue({ othersStopped: false });
		const twin = { ...given, profileId: "build-box-lan", alsoFor: ["build-box"] };
		// Its own consent that lapsed isn't what counts.
		for (const own of [[], [{ ...given, holds: false }]]) {
			show(consents("presence", [...own, twin]));
			const line = document.querySelector("[data-backend-messages]");
			expect(line?.getAttribute("data-backend-messages")).toBe("through");
			const said = [...(line?.querySelectorAll("p > span") ?? [])];
			expect(said.map((span) => span.textContent)).toEqual([
				"Messages from this backend are on, through Build LAN.",
				"Agents there may message your agents that started a Run or sent a message there.",
				"Turning them off here turns them off for Build LAN too. They also stop if Build LAN is removed.",
			]);
			expect(line?.querySelector(".whitespace-nowrap")?.textContent).toBe("Build LAN");
			expect(screen.getAllByRole("button").map((button) => button.textContent)).toEqual([
				t("settings.backends.messages.turnOff"),
			]);
			await act(async () => fireEvent.click(screen.getByRole("button")));
			expect(removeClientLinkConsent).toHaveBeenLastCalledWith("build-box");
			cleanup();
		}
	});

	it("names every other Host of the backend, and that removing one of two that have them on stops nothing", () => {
		const of = (profileId: string, ...alsoFor: string[]) => ({ ...given, profileId, alsoFor });
		const said = (...entries: ClientLinkConsentsV1["consents"]) => {
			show(consents("presence", entries));
			const text = document.querySelector("[data-backend-messages]")?.textContent;
			cleanup();
			return text;
		};
		const three = said(of("build-box-lan", "build-box", "build-box-vpn"));
		expect(three).toContain(
			"Turning them off here turns them off for Build LAN, build-box-vpn too. They also stop if Build LAN is removed.",
		);
		const two = said(
			of("build-box-lan", "build-box", "build-box-vpn"),
			of("build-box-vpn", "build-box", "build-box-lan"),
		);
		expect(two).toContain("Messages from this backend are on, through Build LAN, build-box-vpn.");
		expect(two).toContain("Turning them off here turns them off for Build LAN, build-box-vpn too.");
		expect(two).not.toContain("is removed");
	});

	it("names the other Hosts that its own messages are on for", () => {
		const said = (alsoFor: readonly string[]) => {
			show(consents("presence", [{ ...given, alsoFor }]));
			const text = document.querySelector("[data-backend-messages]")?.textContent;
			cleanup();
			return text;
		};
		expect(said([])).not.toContain("same backend");
		expect(said(["build-box-lan"])).toContain(
			"Also on for Build LAN (same backend). Turning them off here turns them off there too.",
		);
		expect(said(["build-box-lan", "build-box-vpn"])).toContain(
			"Also on for Build LAN, build-box-vpn (same backend).",
		);
	});

	it("says that another Host has them on where a backend doesn't name it", async () => {
		vi.mocked(askClientLinkConsent).mockRejectedValue(
			refused("client_link_consent_same_backend"),
		);
		show(consents("presence"));
		fireEvent.click(screen.getByRole("button", { name: t("settings.backends.messages.turnOn") }));
		await act(async () =>
			fireEvent.click(
				screen.getByRole("button", { name: t("settings.backends.messages.presence.continue") }),
			),
		);
		expect(screen.getByRole("dialog").textContent).toContain(
			"Messages from this backend are already on for another Host. Turn them off there first. Nothing was changed. Dure opened no prompt. If this Mac shows one, cancel it.",
		);
	});

	it.each([
		["busy with another request", () => refused("client_link_consent_busy"), () => t("settings.backends.messages.failed.busy")],
		["lost", lost, () => `${t("settings.backends.messages.failed.transport")} If this Mac shows a prompt, cancel it.`],
	])("doesn't say that no prompt opened when the answer is %s", async (_why, failure, said) => {
		vi.mocked(askClientLinkConsent).mockRejectedValue(failure());
		show(consents("presence"));
		fireEvent.click(screen.getByRole("button", { name: t("settings.backends.messages.turnOn") }));
		await act(async () =>
			fireEvent.click(
				screen.getByRole("button", { name: t("settings.backends.messages.presence.continue") }),
			),
		);
		const error = [...(screen.getByRole("dialog").querySelectorAll("*") ?? [])].find(
			(element) => element.textContent === said(),
		);
		expect(error).toBeTruthy();
	});

	it("says why messages stopped when the Host they were on through was removed, until they are on again", async () => {
		noteMessagesStopped(["build-box"], "Build LAN");
		const line = () => document.querySelector("[data-backend-messages]")?.textContent;
		show(consents("presence"));
		expect(line()).toBe(
			"Messages stopped when Build LAN was removed. Agents there can't message your agents.Turn on…",
		);
		cleanup();
		// On through a third Host, whose consent is for this one too.
		vi.mocked(readClientLinkConsents).mockResolvedValue(
			consents("presence", [
				{ ...given, profileId: "build-box-vpn", alsoFor: ["build-box"] },
			]),
		);
		const { result } = renderHook(() => useClientLinkConsents());
		await waitFor(() => expect(result.current.read.kind).toBe("read"));
		expect(useStoppedMessagesStore.getState().hosts).toEqual({});
		show(consents("presence"));
		expect(line()).toContain(t("settings.backends.messages.off"));
		expect(line()).not.toContain("Build LAN");
	});

	it.each([
		["presence", askClientLinkConsent, "settings.backends.messages.presence.continue"],
		["terminal", putClientLinkConsent, "settings.backends.messages.terminal.confirm"],
	] as const)("names the Host a second consent is refused for, asked at the %s", async (asks, ask, confirm) => {
		vi.mocked(ask).mockRejectedValue(
			new DureBackendRequestError(
				"client_link_consent_same_backend",
				"refused",
				{ kind: "operation", disposition: "terminal" },
				{ throughProfileId: "build-box-lan" },
			),
		);
		show(consents(asks));
		fireEvent.click(screen.getByRole("button", { name: t("settings.backends.messages.turnOn") }));
		const host = document.querySelector("[data-backend-messages-host]");
		if (host) fireEvent.change(host, { target: { value: "build.example.test" } });
		await act(async () => fireEvent.click(screen.getByRole("button", { name: t(confirm) })));
		expect(screen.getByRole("dialog").textContent).toContain(
			"Messages from this backend are already on, through Build LAN. Turn them off there first. Nothing was changed.",
		);
	});

	it("says when agents there can't message yours, and offers to turn it on", () => {
		show(consents("presence"));
		expect(screen.getByText(t("settings.backends.messages.off"))).toBeTruthy();
		expect(
			screen.getByRole("button", {
				name: t("settings.backends.messages.turnOn"),
			}),
		).toBeTruthy();
	});

	it("says what a consent that holds opens up, how it was given and what its link did, and turns it off", async () => {
		vi.mocked(removeClientLinkConsent).mockResolvedValue({
			othersStopped: false,
		});
		const onChanged = show(consents("presence", [given]));
		expect(
			screen.getByText(t("settings.backends.messages.on.introduced")),
		).toBeTruthy();
		expect(
			screen.getByText(
				t("settings.backends.messages.link.reading", {
					delivered: 5,
					notDelivered: 1,
					held: 0,
				}),
			),
		).toBeTruthy();
		await act(async () =>
			fireEvent.click(
				screen.getByRole("button", {
					name: t("settings.backends.messages.turnOff"),
				}),
			),
		);
		expect(removeClientLinkConsent).toHaveBeenCalledWith("build-box");
		expect(onChanged).toHaveBeenCalled();
	});

	it("says the one reason a consent no longer holds, and offers it again", () => {
		show(
			consents("presence", [{ ...given, holds: false, lapsed: "terminal" }]),
		);
		expect(
			screen.getByText(t("settings.backends.messages.lapsed.terminal")),
		).toBeTruthy();
		cleanup();
		// Its record of removed backends can't be read: the repair is named
		// (#2202).
		show(
			consents("presence", [
				{ ...given, holds: false, lapsed: "removals_unreadable" },
			]),
		);
		expect(
			screen.getByText(
				t("settings.backends.messages.lapsed.removals_unreadable"),
			),
		).toBeTruthy();
		expect(
			t("settings.backends.messages.lapsed.removals_unreadable"),
		).toContain("dure profiles messages --reset");
		cleanup();
		// A backend that doesn't say which.
		show(consents("presence", [{ ...given, holds: false }]));
		expect(
			screen.getByText(t("settings.backends.messages.lapsed.unknown")),
		).toBeTruthy();
		expect(
			screen.getByRole("button", {
				name: t("settings.backends.messages.turnOnAgain"),
			}),
		).toBeTruthy();
	});

	it("says when this computer's backend can't keep the consent", () => {
		show({ kind: "unsupported" });
		expect(
			screen.getByText(t("settings.backends.messages.unsupported")),
		).toBeTruthy();
	});

	it("on a Mac, asks at the system's prompt and shows the code only once it shows", async () => {
		let answer: (given: { othersDropped: boolean }) => void = () => {};
		vi.mocked(askClientLinkConsent).mockResolvedValue({
			askId: "a".repeat(32),
			code: "4821",
		});
		vi.mocked(waitClientLinkConsent).mockImplementation(
			() => new Promise((resolve) => (answer = resolve)),
		);
		const onChanged = show(consents("presence"));
		fireEvent.click(
			screen.getByRole("button", {
				name: t("settings.backends.messages.turnOn"),
			}),
		);
		// No host to type on a Mac: only the person at the prompt can answer.
		expect(document.querySelector("[data-backend-messages-host]")).toBeNull();
		expect(document.querySelector("[data-backend-messages-code]")).toBeNull();
		await act(async () =>
			fireEvent.click(
				screen.getByRole("button", {
					name: t("settings.backends.messages.presence.continue"),
				}),
			),
		);
		expect(askClientLinkConsent).toHaveBeenCalledWith(
			"build-box",
			"introduced",
		);
		expect(
			screen.getByText(
				t("settings.backends.messages.presence.code", { code: "4821" }),
			),
		).toBeTruthy();
		await act(async () => answer({ othersDropped: false }));
		await waitFor(() => expect(onChanged).toHaveBeenCalled());
	});

	it("on a Mac, says what the backend said of the prompt, and that a prompt it didn't hear of may still be open", async () => {
		vi.mocked(askClientLinkConsent).mockResolvedValue({
			askId: "a".repeat(32),
			code: "4821",
		});
		vi.mocked(waitClientLinkConsent).mockRejectedValueOnce(
			refused("client_link_consent_declined"),
		);
		show(consents("presence"));
		fireEvent.click(
			screen.getByRole("button", {
				name: t("settings.backends.messages.turnOn"),
			}),
		);
		const go = () =>
			act(async () =>
				fireEvent.click(
					screen.getByRole("button", {
						name: t("settings.backends.messages.presence.continue"),
					}),
				),
			);
		await go();
		expect(
			screen.getByText(t("settings.backends.messages.failed.declined")),
		).toBeTruthy();
		// Only the answers `dure profiles messages` reads as the prompt's end
		// say nothing changed; any other may leave the prompt open.
		for (const code of [
			"backend_transport_timeout",
			"client_link_consent_busy",
		]) {
			vi.mocked(waitClientLinkConsent).mockRejectedValueOnce(refused(code));
			await go();
			expect(
				screen.getByText(
					t("settings.backends.messages.failed.outcomeUnknown", {
						code: "4821",
					}),
				),
			).toBeTruthy();
		}
	});

	it("on a Mac, says no prompt opened from here when the ask fails, and that a prompt declined at once closed", async () => {
		show(consents("presence"));
		fireEvent.click(
			screen.getByRole("button", {
				name: t("settings.backends.messages.turnOn"),
			}),
		);
		const go = () =>
			act(async () =>
				fireEvent.click(
					screen.getByRole("button", {
						name: t("settings.backends.messages.presence.continue"),
					}),
				),
			);
		vi.mocked(askClientLinkConsent).mockRejectedValueOnce(
			refused("client_link_consent_paused"),
		);
		await go();
		expect(
			screen.getByText(
				`${t("settings.backends.messages.failed.paused")} ${t("settings.backends.messages.failed.noPrompt")}`,
			),
		).toBeTruthy();
		vi.mocked(askClientLinkConsent).mockRejectedValueOnce(
			refused("client_link_consent_declined"),
		);
		await go();
		expect(
			screen.getByText(t("settings.backends.messages.failed.closedAtOnce")),
		).toBeTruthy();
		expect(waitClientLinkConsent).not.toHaveBeenCalled();
	});

	it("elsewhere, gives it only with the host typed, as the CLI asks", async () => {
		vi.mocked(putClientLinkConsent).mockResolvedValue({
			othersDropped: true,
		});
		const onChanged = show(consents("terminal"));
		fireEvent.click(
			screen.getByRole("button", {
				name: t("settings.backends.messages.turnOn"),
			}),
		);
		const field = document.querySelector<HTMLInputElement>(
			"[data-backend-messages-host]",
		) as HTMLInputElement;
		// Nothing is filled in for the person, and the dialog says what the
		// typed host does and doesn't stop.
		expect(field.value).toBe("");
		expect(
			screen.getByText(t("settings.backends.messages.terminal.disclosure")),
		).toBeTruthy();
		const confirm = () =>
			screen.getByRole("button", {
				name: t("settings.backends.messages.terminal.confirm"),
			});
		expect((confirm() as HTMLButtonElement).disabled).toBe(true);
		fireEvent.change(field, { target: { value: "build-box" } });
		await act(async () => fireEvent.click(confirm()));
		expect(
			screen.getByText(t("settings.backends.messages.failed.hostMismatch")),
		).toBeTruthy();
		expect(putClientLinkConsent).not.toHaveBeenCalled();
		fireEvent.click(
			screen.getByRole("radio", {
				name: t("settings.backends.messages.scope.any"),
			}),
		);
		fireEvent.change(field, { target: { value: "build.example.test" } });
		await act(async () => fireEvent.click(confirm()));
		expect(putClientLinkConsent).toHaveBeenCalledWith(
			"build-box",
			"any",
			"build.example.test",
		);
		await waitFor(() => expect(onChanged).toHaveBeenCalled());
		// Keeping it ended a retired key's retirement, as the backend said.
		expect(
			screen.getByText(t("settings.backends.messages.othersDropped")),
		).toBeTruthy();
	});

	it("describes a parked unreachable link without promising a short wait", () => {
		show(
			consents("presence", [
				{
					...given,
					link: {
						...given.link,
						phase: "parked",
						lastFailure: "unreachable",
						failuresInARow: 9,
					},
				},
			]),
		);
		const why = t("settings.backends.messages.link.why.unreachable");
		expect(
			screen.getByText(t("settings.backends.messages.link.notLinked", { why })),
		).toBeTruthy();
	});

	it("is linking until the first read of a new link lands, not unreachable", () => {
		show(
			consents("presence", [
				{ ...given, link: { ...given.link, lastReadAtMs: null } },
			]),
		);
		expect(
			screen.getByText(t("settings.backends.messages.link.linking")),
		).toBeTruthy();
	});

	it("offers nothing to turn on without the host the person would type", () => {
		show(consents("terminal"), { ...backend, remote: null } as BackendStatus);
		expect(screen.getByText(t("settings.backends.messages.off"))).toBeTruthy();
		expect(screen.queryByRole("button")).toBeNull();
	});

	it("stays open while this Mac's prompt shows, until the backend says how it ended", async () => {
		let answer: (given: { othersDropped: boolean }) => void = () => {};
		vi.mocked(askClientLinkConsent).mockResolvedValue({
			askId: "a".repeat(32),
			code: "4821",
		});
		vi.mocked(waitClientLinkConsent).mockImplementation(
			() => new Promise((resolve) => (answer = resolve)),
		);
		show(consents("presence"));
		fireEvent.click(
			screen.getByRole("button", {
				name: t("settings.backends.messages.turnOn"),
			}),
		);
		await act(async () =>
			fireEvent.click(
				screen.getByRole("button", {
					name: t("settings.backends.messages.presence.continue"),
				}),
			),
		);
		fireEvent.keyDown(document.activeElement ?? document.body, {
			key: "Escape",
		});
		expect(document.querySelector("[data-backend-messages-code]")).toBeTruthy();
		await act(async () => answer({ othersDropped: false }));
		await waitFor(() =>
			expect(
				document.querySelector("[data-backend-messages-dialog]"),
			).toBeNull(),
		);
	});

	it("says it can't tell whether a change was made when the backend's answer is lost, and reads the line again", async () => {
		vi.mocked(putClientLinkConsent).mockRejectedValue(lost());
		vi.mocked(removeClientLinkConsent).mockRejectedValue(lost());
		const onChanged = show(consents("terminal", [given]));
		await act(async () =>
			fireEvent.click(
				screen.getByRole("button", {
					name: t("settings.backends.messages.turnOff"),
				}),
			),
		);
		expect(
			screen.getByText(t("settings.backends.messages.failed.transport")),
		).toBeTruthy();
		expect(onChanged).toHaveBeenCalledTimes(1);
	});
});

describe("useClientLinkConsents", () => {
	it("keeps what it read when a later read fails, and only the latest read started counts", async () => {
		const first = consents("presence", [given]);
		const second = consents("presence");
		let late: (read: ClientLinkConsentsV1) => void = () => {};
		vi.mocked(readClientLinkConsents)
			.mockResolvedValueOnce(first)
			.mockRejectedValueOnce(lost())
			.mockImplementationOnce(() => new Promise((resolve) => (late = resolve)))
			.mockResolvedValueOnce(second);
		const { result } = renderHook(() => useClientLinkConsents());
		await waitFor(() =>
			expect(result.current.read).toEqual({ kind: "read", consents: first }),
		);
		await act(() => result.current.reload());
		expect(result.current.read).toEqual({ kind: "read", consents: first });
		// A read that started before a change ends after the read that
		// followed it: what it read is left out.
		let stale: Promise<void> = Promise.resolve();
		act(() => {
			stale = result.current.reload();
		});
		await act(() => result.current.reload());
		await act(async () => {
			late(first);
			await stale;
		});
		expect(result.current.read).toEqual({ kind: "read", consents: second });
	});

	it("says whether this computer's backend predates consent or can't be read now", async () => {
		vi.mocked(readClientLinkConsents).mockRejectedValueOnce(
			new DureBackendRequestError(
				"backend_operation_unsupported",
				"unsupported",
				{ kind: "operation", disposition: "terminal" },
			),
		);
		const older = renderHook(() => useClientLinkConsents());
		await waitFor(() =>
			expect(older.result.current.read).toEqual({ kind: "unsupported" }),
		);
		vi.mocked(readClientLinkConsents).mockRejectedValueOnce(lost());
		const away = renderHook(() => useClientLinkConsents());
		await waitFor(() =>
			expect(away.result.current.read).toEqual({ kind: "unreadable" }),
		);
	});
});
