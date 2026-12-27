// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import type {
	HmuxAgentRuntimeState,
	HmuxHeldPrompts,
} from "@/lib/ipc/hmuxContracts";
import {
	type HeldDraftOutcome,
	type HeldDraftResolver,
	publishPaneHeldDraft,
	registerPaneHeldDraftResolver,
	requestHeldDraftReview,
} from "@/lib/workspace/pane/paneHeldDraft";
import { HeldPromptsBadge } from "./HeldPromptsBadge";

const NOW = Date.UTC(2026, 10, 25, 9, 0);
const PANE = "main:space:agent-1";

function runtime(
	heldPrompts: HmuxHeldPrompts | undefined,
	lifecycle: HmuxAgentRuntimeState["lifecycle"] = "running",
): HmuxAgentRuntimeState {
	return {
		terminalEpoch: "terminal-1",
		revision: "4",
		observedThroughOutputSeq: "9",
		lifecycle,
		activity: "waiting",
		attention: "none",
		source: "provider_event",
		...(heldPrompts ? { heldPrompts } : {}),
	};
}

const SIX_HELD = { count: 6, sinceUnixMs: NOW - 18 * 3_600_000 };

function openPopover(count = 6) {
	fireEvent.click(
		screen.getByRole("button", {
			name: t("agents.heldPrompts.status.other", { n: count }),
		}),
	);
}

describe("HeldPromptsBadge", () => {
	const cleanups: (() => void)[] = [];
	afterEach(() => {
		cleanup();
		for (const dispose of cleanups.splice(0)) dispose();
		publishPaneHeldDraft(PANE, undefined);
		vi.useRealTimers();
	});

	function paneCan(resolve: HeldDraftResolver, preview = "fix the flaky test") {
		publishPaneHeldDraft(PANE, { revision: 7n, preview });
		cleanups.push(registerPaneHeldDraftResolver(PANE, resolve));
	}

	it("opens the unsent text, how many messages it holds and since when", () => {
		vi.useFakeTimers({ now: NOW });
		paneCan(vi.fn());
		render(<HeldPromptsBadge runtime={runtime(SIX_HELD)} paneId={PANE} />);
		openPopover();
		const popover = screen.getByRole("dialog");
		expect(popover.textContent).toContain(
			t("agents.row.heldPrompts.other", { n: 6 }),
		);
		expect(popover.textContent).toContain(
			t("agents.heldPrompts.description", {
				age: t("common.time.hoursAgo", { n: 18 }),
			}),
		);
		expect(
			screen.getByLabelText(t("agents.heldPrompts.draftLabel")).textContent,
		).toBe("fix the flaky test");
		expect(
			screen.getByRole("button", { name: t("agents.heldPrompts.send") }),
		).toBeTruthy();
		expect(
			screen.getByRole("button", { name: t("agents.heldPrompts.clear") }),
		).toBeTruthy();
	});

	it("says to close what the person's Enter opened, with no text to decide about", () => {
		vi.useFakeTimers({ now: NOW });
		paneCan(vi.fn());
		render(
			<HeldPromptsBadge
				runtime={runtime({ ...SIX_HELD, openedByEnter: true })}
				paneId={PANE}
			/>,
		);
		openPopover();
		expect(screen.getByRole("dialog").textContent).toBe(
			t("agents.heldPrompts.opened.other", { n: 6 }) +
				t("agents.heldPrompts.opened.description", {
					age: t("common.time.hoursAgo", { n: 18 }),
				}),
		);
		expect(
			screen.queryByRole("button", { name: t("agents.heldPrompts.send") }),
		).toBeNull();
	});

	it.each([
		["send", "submit", "confirmSend", "confirmSendAction"],
		["clear", "clear", "confirmClear", "confirmClearAction"],
	] as const)(
		"%s asks once in place, then decides about the text shown",
		async (action, resolution, question, confirm) => {
			const resolve = vi.fn<HeldDraftResolver>(async () => "written");
			paneCan(resolve);
			render(<HeldPromptsBadge runtime={runtime(SIX_HELD)} paneId={PANE} />);
			openPopover();
			fireEvent.click(
				screen.getByRole("button", { name: t(`agents.heldPrompts.${action}`) }),
			);
			expect(resolve).not.toHaveBeenCalled();
			expect(
				screen.getByRole("alertdialog", {
					name: t(`agents.heldPrompts.${question}`),
				}),
			).toBeTruthy();
			fireEvent.click(
				screen.getByRole("button", {
					name: t(`agents.heldPrompts.${confirm}`),
				}),
			);
			await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
			expect(resolve).toHaveBeenCalledExactlyOnceWith(7n, resolution);
		},
	);

	it("cancelling the confirmation decides nothing", () => {
		const resolve = vi.fn<HeldDraftResolver>();
		paneCan(resolve);
		render(<HeldPromptsBadge runtime={runtime(SIX_HELD)} paneId={PANE} />);
		openPopover();
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.heldPrompts.clear") }),
		);
		fireEvent.click(screen.getByRole("button", { name: t("common.cancel") }));
		expect(resolve).not.toHaveBeenCalled();
		expect(
			screen.getByRole("button", { name: t("agents.heldPrompts.clear") }),
		).toBeTruthy();
	});

	it.each([
		["changed", "agents.heldPrompts.changed"],
		["unavailable", "agents.heldPrompts.unavailable"],
	] as const)(
		"a decision that was %s says so and keeps the text",
		async (outcome: HeldDraftOutcome, message) => {
			paneCan(async () => outcome);
			render(<HeldPromptsBadge runtime={runtime(SIX_HELD)} paneId={PANE} />);
			openPopover();
			fireEvent.click(
				screen.getByRole("button", { name: t("agents.heldPrompts.send") }),
			);
			fireEvent.click(
				screen.getByRole("button", {
					name: t("agents.heldPrompts.confirmSendAction"),
				}),
			);
			expect((await screen.findByRole("status")).textContent).toBe(t(message));
			expect(screen.getByRole("dialog")).toBeTruthy();
			expect(
				screen.getByLabelText(t("agents.heldPrompts.draftLabel")).textContent,
			).toBe("fix the flaky test");
		},
	);

	it("a new draft takes back a confirmation made about the old one", () => {
		paneCan(vi.fn());
		render(<HeldPromptsBadge runtime={runtime(SIX_HELD)} paneId={PANE} />);
		openPopover();
		fireEvent.click(
			screen.getByRole("button", { name: t("agents.heldPrompts.send") }),
		);
		act(() =>
			publishPaneHeldDraft(PANE, { revision: 8n, preview: "fix it now" }),
		);
		expect(screen.queryByRole("alertdialog")).toBeNull();
		expect(
			screen.getByLabelText(t("agents.heldPrompts.draftLabel")).textContent,
		).toBe("fix it now");
	});

	it("text the Host could not follow is not shown and offers no action", () => {
		render(<HeldPromptsBadge runtime={runtime(SIX_HELD)} paneId={PANE} />);
		openPopover();
		expect(screen.getByRole("dialog").textContent).toContain(
			t("agents.heldPrompts.unreadable"),
		);
		expect(
			screen.queryByRole("button", { name: t("agents.heldPrompts.send") }),
		).toBeNull();
	});

	it("a pane that cannot write shows the text and points at the terminal", () => {
		publishPaneHeldDraft(PANE, { revision: 7n, preview: "fix the flaky test" });
		render(<HeldPromptsBadge runtime={runtime(SIX_HELD)} paneId={PANE} />);
		openPopover();
		expect(screen.getByRole("dialog").textContent).toContain(
			t("agents.heldPrompts.readOnly"),
		);
		expect(
			screen.queryByRole("button", { name: t("agents.heldPrompts.clear") }),
		).toBeNull();
	});

	it("a row's request opens the popover once the agent's pane shows it", () => {
		paneCan(vi.fn());
		requestHeldDraftReview("agent-1");
		render(
			<HeldPromptsBadge
				runtime={runtime(SIX_HELD)}
				paneId={PANE}
				agentId="agent-1"
			/>,
		);
		expect(screen.getByRole("dialog")).toBeTruthy();
		cleanup();
		render(
			<HeldPromptsBadge
				runtime={runtime(SIX_HELD)}
				paneId={PANE}
				agentId="agent-1"
			/>,
		);
		expect(screen.queryByRole("dialog"), "a request opens it once").toBeNull();
	});

	it("names who sent the most on the badge and every sender in the popover", () => {
		vi.useFakeTimers({ now: NOW });
		useStore.setState({
			agents: [agentFixture({ id: "agent-lead", displayName: "dure lead" })],
		});
		render(
			<HeldPromptsBadge
				runtime={runtime({
					count: 12,
					sinceUnixMs: NOW - 3_600_000,
					senders: [
						{ agentId: "agent-lead", messages: 8 },
						{ label: "nightly", messages: 3 },
					],
				})}
				paneId={PANE}
			/>,
		);
		const badge = screen.getByRole("button");
		expect(badge.textContent).toBe(
			`${t("agents.heldPrompts.status.other", { n: 12 })}${t(
				"agents.heldPrompts.badgeSenders",
				{ sender: "dure lead", n: 2 },
			)}`,
		);
		fireEvent.click(badge);
		const from = screen
			.getByRole("dialog")
			.querySelector('[data-slot="held-prompts-from"]');
		expect(from?.textContent).toBe(
			t("agents.heldPrompts.from", {
				senders: [
					t("agents.heldPrompts.senderCount", { sender: "dure lead", n: 8 }),
					t("agents.heldPrompts.senderCount", {
						sender: t("agents.heldPrompts.labelSender", { label: "nightly" }),
						n: 3,
					}),
					t("agents.heldPrompts.otherSenders", { n: 1 }),
				].join(t("agents.heldPrompts.senderSeparator")),
			}),
		);
		useStore.setState({ agents: [] });
	});

	it("says nothing about senders when the Host named none", () => {
		vi.useFakeTimers({ now: NOW });
		render(<HeldPromptsBadge runtime={runtime(SIX_HELD)} paneId={PANE} />);
		expect(
			document.querySelector('[data-slot="held-prompts-senders"]'),
		).toBeNull();
		openPopover();
		expect(
			screen
				.getByRole("dialog")
				.querySelector('[data-slot="held-prompts-from"]'),
		).toBeNull();
	});

	it("uses the singular label for one message", () => {
		render(
			<HeldPromptsBadge runtime={runtime({ count: 1, sinceUnixMs: NOW })} />,
		);
		expect(
			screen.getByRole("button", { name: t("agents.heldPrompts.status.one") }),
		).toBeTruthy();
	});

	it("shows nothing when no message is held or the agent is not running", () => {
		const { container, rerender } = render(
			<HeldPromptsBadge runtime={runtime(undefined)} />,
		);
		expect(container.textContent).toBe("");
		rerender(
			<HeldPromptsBadge
				runtime={runtime({ count: 2, sinceUnixMs: NOW }, "exited")}
			/>,
		);
		expect(container.textContent).toBe("");
		rerender(<HeldPromptsBadge runtime={undefined} />);
		expect(container.textContent).toBe("");
	});
});
