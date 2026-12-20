// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AgentChatSurface } from "@/components/agents/chat/AgentChatSurface";
import { useChatLaunchSelectionOwner } from "@/components/agents/chat/useChatLaunchSelectionOwner";
import type { ChatTurnFailureRecovery } from "@/components/agents/chat/ChatTurnFailureActions";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationContract";
import type { TurnFailureReason } from "@/lib/agents/chat/turnFailureReason";
import { currentLang, t } from "@/lib/i18n";
import { clockTimeLabel } from "@/lib/ui/clockTime";
import { useStore } from "@/store";
import { agentLaunchSelectionFixture } from "@/test/agentLaunchSelectionFixture";
import { chatComposerSessionFixture as session } from "@/test/chatComposerSessionFixture";

const mocks = vi.hoisted(() => ({
	checkForAppUpdatesInSettings: vi.fn(),
}));

vi.mock("@/lib/platform/updater", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/platform/updater")>()),
	checkForAppUpdatesInSettings: mocks.checkForAppUpdatesInSettings,
}));

const TOO_NEW =
	"API Error: 400 Claude Code 2.1.234 does not support this model; version 2.1.290 or newer is required.";

function row(
	sequence: number,
	clientMessageId: string,
	body: AgentTimelineRowV1["item"]["body"],
): AgentTimelineRowV1 {
	return {
		cursor: { epoch: "timeline-1", sequence },
		item: {
			itemId: `item-${sequence}`,
			turnId: null,
			clientMessageId,
			providerMessageId: null,
			body,
			createdAtMs: sequence,
		},
	};
}

/** One failed turn per entry, in order, each with the prompt that opened it
 * and the cause rows the backend records before its failure. */
function failedTurns(
	...turns: {
		reason: TurnFailureReason | null;
		cause?: object;
		words?: string;
	}[]
): AgentTimelineRowV1[] {
	let sequence = 0;
	return turns.flatMap(({ reason, cause, words }, index) => {
		const message = `message-${index + 1}`;
		return [
			row(++sequence, message, {
				type: "provider_evidence",
				namespace: "provider.claude",
				kind: "provider_catalog",
				value: { models: [{ value: "claude-qa", displayName: "QA" }] },
			}),
			row(++sequence, message, {
				type: "lifecycle",
				state: "turn_started",
				detail: null,
			}),
			row(++sequence, message, {
				type: "message",
				role: "user",
				markdown: "finish the report",
			}),
			...(cause
				? [
						row(++sequence, message, {
							type: "provider_evidence",
							namespace: "provider.claude",
							kind: "turn_failure_cause",
							value: cause,
						}),
					]
				: []),
			...(words
				? [
						row(++sequence, message, {
							type: "error",
							code: "provider_assistant_error",
							message: words,
						}),
					]
				: []),
			row(++sequence, message, {
				type: "lifecycle",
				state: "turn_failed",
				detail: reason,
			}),
		];
	});
}

function failedSession(rows: AgentTimelineRowV1[]) {
	const value = session("claude");
	const failure = rows[rows.length - 1]!;
	const reason =
		failure.item.body.type === "lifecycle" && failure.item.body.detail;
	value.page = {
		...value.page!,
		rows,
		recovery: null,
		latestFailure: reason
			? {
					itemId: failure.item.itemId,
					createdAtMs: failure.item.createdAtMs,
					reason: reason as TurnFailureReason,
					userInput: "finish the report",
				}
			: null,
	};
	return value;
}

function recoveryHandlers(withTarget = true): ChatTurnFailureRecovery {
	return {
		...(withTarget
			? { switchAccount: { targetName: "work", run: vi.fn() } }
			: {}),
		manageAccounts: vi.fn(),
		signIn: vi.fn(),
	};
}

const button = (name: string) => screen.queryByRole("button", { name });

describe("a failed turn's actions", () => {
	beforeEach(() => {
		// jsdom has no layout; expose a visible viewport to the real virtualizer.
		vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(
			function (this: HTMLElement) {
				return this.hasAttribute("data-index") ? 32 : 600;
			},
		);
		useStore.setState((state) => ({
			chatDrafts: {},
			uiPrefs: { ...state.uiPrefs, interfaceMode: "basic" },
		}));
		mocks.checkForAppUpdatesInSettings.mockClear();
	});

	afterEach(() => {
		cleanup();
		vi.restoreAllMocks();
	});

	it("sit under the failure's sentence, quiet, and nowhere else", () => {
		const recovery = recoveryHandlers();
		render(
			<AgentChatSurface
				session={failedSession(failedTurns({ reason: "usage_limit" }))}
				recovery={recovery}
			/>,
		);
		const footer = document.querySelector("[data-agent-turn-footer]");
		const switchTo = button(
			t("agents.chat.recovery.switchTo", { name: "work" }),
		);
		expect(footer?.contains(switchTo)).toBe(true);
		// Neutral, sized with the text it sits under; only the sentence is red.
		expect(switchTo?.className).toContain("border-border");
		expect(switchTo?.className).toContain("text-[1em]");
		expect(switchTo?.closest(".text-destructive")).toBeNull();
		// The sentence is said once, in the transcript.
		expect(
			screen.getAllByText(t("agents.chat.turnFailure.usageLimit")),
		).toHaveLength(1);
		fireEvent.click(switchTo!);
		expect(recovery.switchAccount?.run).toHaveBeenCalledOnce();
		// A usage limit is not a sign-in problem.
		expect(button(t("agents.chat.recovery.signIn"))).toBeNull();
	});

	it("are offered by the latest failure only, and not while a turn runs", () => {
		const rows = failedTurns(
			{ reason: "rate_limit" },
			{ reason: "rate_limit" },
		);
		const value = failedSession(rows);
		const view = render(
			<AgentChatSurface session={value} recovery={recoveryHandlers(false)} />,
		);
		expect(
			screen.getAllByRole("button", {
				name: t("agents.chat.recovery.manageAccounts"),
			}),
		).toHaveLength(1);
		view.rerender(
			<AgentChatSurface
				session={{
					...value,
					page: {
						...value.page!,
						activeTurn: { turnId: "turn-3", clientMessageId: "message-3" },
					},
					activeTurn: { turnId: "turn-3", clientMessageId: "message-3" },
				}}
				recovery={recoveryHandlers(false)}
			/>,
		);
		expect(button(t("agents.chat.recovery.manageAccounts"))).toBeNull();
	});

	it("say when the failed turn continues after its limit resets", () => {
		const continuesAtMs = new Date(2026, 10, 26, 3, 10).getTime();
		render(
			<AgentChatSurface
				session={failedSession(failedTurns({ reason: "usage_limit" }))}
				recovery={{ ...recoveryHandlers(false), continuesAtMs }}
			/>,
		);
		expect(
			screen.getByText(
				t("agents.chat.recovery.continuesAt", {
					time: clockTimeLabel(continuesAtMs, currentLang()),
				}),
			),
		).toBeTruthy();
	});

	it("say why recovery keeps a waiting conversation on its own account", () => {
		const continuesAtMs = new Date(2026, 10, 26, 3, 10).getTime();
		render(
			<AgentChatSurface
				session={failedSession(failedTurns({ reason: "usage_limit" }))}
				recovery={{
					...recoveryHandlers(false),
					continuesAtMs,
					held: { reason: "other_organization", account: "personal" },
				}}
			/>,
		);
		const actions = document.querySelector("[data-turn-failure-actions]");
		expect(actions?.textContent).toContain(
			t("agents.chat.recovery.heldOtherOrganization", { account: "personal" }) +
				t("agents.chat.recovery.continuesAt", {
					time: clockTimeLabel(continuesAtMs, currentLang()),
				}),
		);
	});

	it("name each move on the turn it answered, with both organizations", () => {
		const rows = failedTurns(
			{ reason: "usage_limit" },
			{ reason: "usage_limit" },
		);
		const failures = rows.filter(
			(row) =>
				row.item.body.type === "lifecycle" &&
				row.item.body.state === "turn_failed",
		);
		const moves = new Map(
			[
				// Within one organization, named once.
				{
					failureItemId: failures[0]!.item.itemId,
					from: { account: "personal", organization: "Example Co" },
					to: { account: "work", organization: "Example Co" },
					sharedOrganization: "Example Co",
				},
				// Across organizations, each named.
				{
					failureItemId: failures[1]!.item.itemId,
					from: { account: "work", organization: "Example Co" },
					to: { account: "spare", organization: null },
					sharedOrganization: null,
				},
			].map((move) => [move.failureItemId, move]),
		);
		render(
			<AgentChatSurface
				session={failedSession(rows)}
				recovery={{
					manageAccounts: vi.fn(),
					handedOff: { fromName: "work", toName: "spare", resend: vi.fn() },
					moves,
				}}
			/>,
		);
		const side = (account: string, organization: string) =>
			t("agents.chat.recovery.moveSide", { account, organization });
		expect(
			[...document.querySelectorAll("[data-recovery-move]")].map(
				(move) => move.textContent,
			),
		).toEqual([
			t("agents.chat.recovery.movedWithin", {
				from: "personal",
				to: "work",
				organization: "Example Co",
			}),
			t("agents.chat.recovery.moved", {
				from: side("work", "Example Co"),
				to: t("agents.chat.recovery.moveSideUnknown", { account: "spare" }),
			}),
		]);
		// The named move says where it went; the handoff adds no second line.
		expect(
			screen.queryByText(
				t("agents.chat.recovery.handedOff", { from: "work", to: "spare" }),
			),
		).toBeNull();
		expect(button(t("agents.chat.recovery.resend"))).toBeTruthy();
	});

	it("offer sign-in and switch for an expired sign-in, and nothing for a generic failure", () => {
		const recovery = recoveryHandlers();
		render(
			<AgentChatSurface
				session={failedSession(
					failedTurns({ reason: "authentication_failed" }),
				)}
				recovery={recovery}
			/>,
		);
		fireEvent.click(button(t("agents.chat.recovery.signIn"))!);
		expect(recovery.signIn).toHaveBeenCalledOnce();
		cleanup();

		render(
			<AgentChatSurface
				session={failedSession(failedTurns({ reason: "provider_error" }))}
				recovery={recovery}
			/>,
		);
		expect(document.querySelector("[data-turn-failure-actions]")).toBeNull();
	});

	// The shared table offers to send a transient failure's message again; a
	// surface offers only what it performs, and this one has no retry yet.
	it("offer nothing of their own for a transient failure the desktop cannot retry", () => {
		render(
			<AgentChatSurface
				session={failedSession(
					failedTurns({
						reason: "provider_error",
						cause: { error: "server_error", status: 529 },
						words: "API Error: 529 Overloaded.",
					}),
				)}
				recovery={recoveryHandlers()}
			/>,
		);
		expect(
			screen.getByText(t("agents.chat.turnFailure.providerUnavailable")),
		).toBeTruthy();
		expect(document.querySelector("[data-turn-failure-actions]")).toBeNull();
	});

	it("say where a handoff moved the conversation and resend the failed message on request", async () => {
		const resend = vi
			.fn()
			.mockRejectedValueOnce(new Error("agent_chat_turn_already_pending"));
		const value = failedSession(failedTurns({ reason: "usage_limit" }));
		render(
			<AgentChatSurface
				session={value}
				recovery={{
					manageAccounts: vi.fn(),
					handedOff: { fromName: "personal", toName: "work", resend },
				}}
			/>,
		);
		expect(
			screen.getByText(
				t("agents.chat.recovery.handedOff", { from: "personal", to: "work" }),
			),
		).toBeTruthy();
		// A handled failure offers no account action of its own.
		expect(button(t("agents.chat.recovery.manageAccounts"))).toBeNull();
		// A rejected resend settles without submitting another request.
		await act(async () => {
			fireEvent.click(button(t("agents.chat.recovery.resend"))!);
		});
		expect(resend).toHaveBeenCalledOnce();
		expect(value.send).not.toHaveBeenCalled();
	});

	const runtimeOutdated = () =>
		failedSession(
			failedTurns({
				reason: "provider_error",
				cause: {
					error: "unknown",
					status: 400,
					requiredRuntimeVersion: "2.1.290",
				},
				words: TOO_NEW,
			}),
		);

	it("name Dure's runtime for a model it is too old for, and offer another model or an update", () => {
		const launch = agentLaunchSelectionFixture();
		// The pane's own surface, which owns the launch selection.
		function PaneSurface({ value }: { value: AgentChatSessionView }) {
			const { launchSelection } = useChatLaunchSelectionOwner(value, {
				agentId: value.draftIdentity.agentId,
				launch,
				busy: false,
			});
			return <AgentChatSurface session={value} launchSelection={launchSelection} />;
		}
		render(<PaneSurface value={runtimeOutdated()} />);
		expect(
			screen.getByText(t("agents.chat.turnFailure.runtimeOutdated")),
		).toBeTruthy();
		// Claude's own words stay beneath it, as Claude wrote them.
		expect(screen.getByText(TOO_NEW)).toBeTruthy();
		// Its action opens the composer's model picker.
		fireEvent.click(button(t("agents.chat.recovery.chooseModel"))!);
		expect(screen.getByRole("option", { name: "QA" })).toBeTruthy();
		fireEvent.keyDown(screen.getByRole("listbox"), { key: "Escape" });

		// The model picker's own update check: Settings > General reports it.
		fireEvent.click(button(t("settings.general.appUpdates.check"))!);
		expect(mocks.checkForAppUpdatesInSettings).toHaveBeenCalledOnce();
	});

	it("offer no model where the surface does not own the Agent's launch selection", () => {
		// The large window, the Work view and a shared conversation: nothing
		// there could apply a model choice.
		render(<AgentChatSurface session={runtimeOutdated()} />);
		expect(
			screen.getByText(t("agents.chat.turnFailure.runtimeOutdated")),
		).toBeTruthy();
		expect(button(t("agents.chat.recovery.chooseModel"))).toBeNull();
		expect(
			screen.queryByRole("combobox", { name: t("agents.chat.modelLabel") }),
		).toBeNull();
		expect(button(t("settings.general.appUpdates.check"))).toBeTruthy();
	});
});
