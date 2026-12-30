// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, renderHook, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AgentChatSurface } from "@/components/agents/chat/AgentChatSurface";
import { AgentChatTranscript } from "@/components/agents/chat/AgentChatTranscript";
import { useChatLaunchSelectionOwner } from "@/components/agents/chat/useChatLaunchSelectionOwner";
import {
	ChatTurnFailureActions,
	type ChatTurnFailureRecovery,
	ChatTurnFailureSurfaceProvider,
	TurnFailureDetailLine,
	useLatestTurnFailure,
} from "@/components/agents/chat/ChatTurnFailureActions";
import { useGoOn } from "@/components/agents/chat/useGoOn";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationContract";
import { presentTurnFailure, type TurnFailureReason } from "@/lib/agents/chat/turnFailureReason";
import { noteLoginSignedIn } from "@/lib/agents/loginIdentity";
import { currentLang, t } from "@/lib/i18n";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { dayAndClockIn, unbrokenMomentIn } from "@/lib/ui/clockMoment";
import { clockTimeLabel } from "@/lib/ui/clockTime";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import { agentLaunchSelectionFixture } from "@/test/agentLaunchSelectionFixture";
import { heldLiveText } from "@/test/chatLiveTextFixture";
import { chatComposerSessionFixture as session } from "@/test/chatComposerSessionFixture";
import type { Agent } from "@/types";

const mocks = vi.hoisted(() => ({
	checkForAppUpdatesInSettings: vi.fn(),
	openExternalUrl: vi.fn(async () => {}),
	writeFirst: vi.fn(async () => ({ taken: true })),
	readCloudStep: vi.fn(),
}));

vi.mock("@/lib/work/cloudPlace", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/work/cloudPlace")>()),
	readCloudStep: mocks.readCloudStep,
}));

vi.mock("@/lib/work/writeFirst", () => ({ writeFirst: mocks.writeFirst }));

vi.mock("@/lib/platform/externalOpen", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/platform/externalOpen")>()),
	openExternalUrl: mocks.openExternalUrl,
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
		signIn: { label: "Sign in to work on build-box again…", run: vi.fn() },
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
		const footer = document.querySelector("[data-agent-failed-turn]");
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
		expect(button(recovery.signIn!.label)).toBeNull();
	});

	it("offer choosing any account alongside a recommended switch on a quiet neutral box (#5178)", () => {
		const switchRun = vi.fn();
		const chooseAccount = vi.fn();
		const manageAccounts = vi.fn();
		const value = failedSession(failedTurns({ reason: "usage_limit" }));
		const view = render(
			<AgentChatSurface
				session={value}
				recovery={{
					switchAccount: { targetName: "work", run: switchRun },
					chooseAccount,
					manageAccounts,
				}}
			/>,
		);
		const box = document.querySelector("[data-slot=chat-failed-turn] [data-tone=attention]");
		expect(box).toBeTruthy();
		expect(box?.className).toContain("border-glass-hairline");
		expect(box?.className).toContain("bg-glass-chrome");
		expect(box?.className).not.toContain("border-status-warn");
		expect(box?.className).not.toContain("bg-status-warn");
		expect(box?.querySelector("[data-slot=wait-bar-icon]")?.getAttribute("class")).toContain("text-status-warn");
		const headline = box?.querySelector("[role=status]");
		expect(headline?.className).toContain("text-foreground");
		expect(headline?.className).not.toContain("text-status-warn");

		const buttons = [...document.querySelectorAll("[data-turn-failure-actions] button")];
		expect(buttons.map((action) => action.textContent)).toEqual([
			t("agents.chat.recovery.switchTo", { name: "work" }),
			t("agents.chat.recovery.chooseAccount"),
		]);
		fireEvent.click(buttons[0]!);
		expect(switchRun).toHaveBeenCalledOnce();
		fireEvent.click(buttons[1]!);
		expect(chooseAccount).toHaveBeenCalledOnce();
		expect(manageAccounts).not.toHaveBeenCalled();

		// Once an account switch already answers the failure, both buttons clear.
		view.rerender(
			<AgentChatSurface
				session={value}
				recovery={{
					switchAccount: { targetName: "work", run: switchRun },
					chooseAccount,
					manageAccounts,
					answered: true,
				}}
			/>,
		);
		expect(document.querySelector("[data-turn-failure-actions]")).toBeNull();

		// A real failure keeps the same neutral box with danger only on its icon.
		view.rerender(
			<AgentChatSurface
				session={failedSession(failedTurns({ reason: "provider_error" }))}
			/>,
		);
		const dangerBox = document.querySelector("[data-slot=chat-failed-turn] [data-tone=danger]");
		expect(dangerBox).toBeTruthy();
		expect(dangerBox?.className).toContain("border-glass-hairline");
		expect(dangerBox?.className).toContain("bg-glass-chrome");
		expect(dangerBox?.className).not.toContain("border-status-error");
		expect(dangerBox?.className).not.toContain("bg-status-error");
		expect(dangerBox?.querySelector("[data-slot=wait-bar-icon]")?.getAttribute("class")).toContain("text-status-error");
		expect(dangerBox?.querySelector("[role=status]")?.className).toContain("text-foreground");
		expect(dangerBox?.querySelector("[role=status]")?.className).not.toContain("text-status-error");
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

	it("give way to the wait and its two choices while the backend repairs the turn (#4529)", () => {
		const rows = failedTurns({ reason: "provider_error", cause: { error: "server_error", status: null }, words: "API Error: Connection dropped" });
		const atMs = Date.now() + 60_000;
		const fault = { agentId: "agent-1", attemptId: "attempt-1", cause: "connection_lost" } as const;
		useStore.setState({ agents: [agentFixture({ id: "agent-1" })] });
		const surface = (repairs: ChatTurnFailureRecovery["repairs"], boxed = true) => (
			boxed
				? <AgentChatSurface session={failedSession(rows)} recovery={{ repairs }} />
				: <AgentChatTranscript session={failedSession(rows)} typography={{ fontSize: 14, lineHeight: 1.5 }} recovery={{ repairs }} />
		);
		const view = render(surface({ atMs, fault }));
		const said = t("agents.recovery.afterCause", {
			cause: t("agents.recovery.fault.connectionLost"),
			when: t("agents.recovery.goesOnAt", { time: clockTimeLabel(atMs, currentLang()) }),
		});
		expect(screen.getByText(said)).toBeTruthy();
		expect(button(t("agents.recovery.goOnNow"))).toBeTruthy();
		expect(button(t("agents.recovery.leaveStopped"))).toBeTruthy();
		expect(document.querySelector("[data-agent-failed-turn]")).toBeNull();
		expect(document.querySelector("[data-turn-failure-actions]")).toBeNull();
		expect(document.querySelector(".text-destructive")).toBeNull();
		// Before the backend set the wait, and where Work's own line says it.
		for (const quiet of [surface({}), surface({ atMs, fault }, false)]) {
			view.rerender(quiet);
			expect(screen.queryByText(said)).toBeNull();
			expect(screen.getByText(t("agents.recovery.fault.connectionLost")).className).not.toContain("text-destructive");
			expect(screen.queryByText(t("agents.chat.turnFailure.connectionLost"))).toBeNull();
			expect(button(t("common.retry"))).toBeNull();
		}
		// It gave up.
		view.rerender(surface(undefined));
		expect(document.querySelector("[data-agent-failed-turn]")).not.toBeNull();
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

	it("say where the agent goes on when both providers are at their limits (#2857)", () => {
		const continuesAtMs = new Date(2026, 10, 26, 3, 10).getTime();
		render(
			<AgentChatSurface
				session={failedSession(failedTurns({ reason: "usage_limit" }))}
				recovery={{ ...recoveryHandlers(false), continuesAtMs, continuesOn: { from: "claude", to: "codex" } }}
			/>,
		);
		expect(
			screen.getByText(
				t("agents.chat.recovery.continuesOn", {
					from: "Claude Code",
					to: "Codex",
					time: unbrokenMomentIn(currentLang(), continuesAtMs, Date.now()),
				}),
				{ normalizer: String },
			),
		).toBeTruthy();
		const own = t("agents.chat.recovery.continuesAt", { time: clockTimeLabel(continuesAtMs, currentLang()) });
		expect(screen.queryByText(own)).toBeNull();
	});

	it("say one time: when it goes on by itself, else when the limit resets (#4621)", () => {
		const resetsAtMs = new Date(2026, 10, 26, 3, 8).getTime();
		const continuesAtMs = resetsAtMs + 120_000;
		const surface = (goesOn: boolean) => (
			<AgentChatSurface
				session={failedSession(failedTurns({ reason: "usage_limit" }))}
				recovery={{ ...recoveryHandlers(false), limit: { resetsAtMs }, ...(goesOn && { continuesAtMs }) }}
			/>
		);
		const resets = t("agents.chat.turnFailure.resets", { time: dayAndClockIn(currentLang(), resetsAtMs, Date.now()) });
		const goesOn = t("agents.chat.recovery.continuesAt", { time: clockTimeLabel(continuesAtMs, currentLang()) });
		const view = render(surface(false));
		expect(screen.getByText(resets)).toBeTruthy();
		expect(screen.queryByText(goesOn)).toBeNull();
		view.rerender(surface(true));
		expect(screen.queryByText(resets)).toBeNull();
		// The buttons start below the sentence.
		expect(screen.getByText(goesOn).className).toContain("basis-full");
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

	it("names recovery group boundary and group accounts when held outside a group", () => {
		const continuesAtMs = new Date(2026, 10, 26, 3, 10).getTime();
		const detail =
			"Account C isn't in a group with Account A. Accounts in its group: Account B (not on the recovery list).";
		render(
			<AgentChatSurface
				session={failedSession(failedTurns({ reason: "usage_limit" }))}
				recovery={{
					...recoveryHandlers(false),
					continuesAtMs,
					held: {
						reason: "outside_group",
						account: "Account A",
						detail,
					},
				}}
			/>,
		);
		const actions = document.querySelector("[data-turn-failure-actions]");
		expect(actions?.textContent).toContain(
			`${t("agents.chat.recovery.heldOutsideGroup", { account: "Account A" })} ${detail}`,
		);
	});

	it("shows project accounts hold text with and without reset time and links to Settings (#4643)", () => {
		const continuesAtMs = new Date(2026, 10, 26, 3, 10).getTime();
		const view = render(
			<AgentChatSurface
				session={failedSession(failedTurns({ reason: "usage_limit" }))}
				recovery={{
					...recoveryHandlers(false),
					continuesAtMs,
					held: {
						reason: "project_accounts",
						account: "Work",
						project: "Client App",
						projectId: "proj-client",
						profileId: "local",
					},
				}}
			/>,
		);
		expect(
			screen.getByText(
				t("agents.chat.recovery.heldProjectAccountsAt", {
					project: "Client App",
					time: clockTimeLabel(continuesAtMs, currentLang()),
				}),
			),
		).toBeTruthy();
		expect(
			screen.getByRole("button", {
				name: t("settings.projectAccounts.link"),
			}),
		).toBeTruthy();

		view.rerender(
			<AgentChatSurface
				session={failedSession(failedTurns({ reason: "usage_limit" }))}
				recovery={{
					...recoveryHandlers(false),
					held: {
						reason: "project_accounts",
						account: "Work",
						project: "Client App",
						projectId: "proj-client",
						profileId: "local",
					},
				}}
			/>,
		);
		expect(
			screen.getByText(
				t("agents.chat.recovery.heldProjectAccounts", {
					project: "Client App",
				}),
			),
		).toBeTruthy();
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
	});

	it("offer sign-in and switch for an expired sign-in, and only Go on for a generic failure", () => {
		const recovery = recoveryHandlers();
		render(
			<AgentChatSurface
				session={failedSession(
					failedTurns({ reason: "authentication_failed" }),
				)}
				recovery={recovery}
			/>,
		);
		fireEvent.click(button(recovery.signIn!.label)!);
		expect(recovery.signIn!.run).toHaveBeenCalledOnce();
		cleanup();

		render(
			<AgentChatSurface
				session={failedSession(failedTurns({ reason: "provider_error" }))}
				recovery={recovery}
			/>,
		);
		expect(
			[...document.querySelectorAll("[data-turn-failure-actions] button")].map((action) => action.textContent),
		).toEqual([t("agents.chat.recovery.goOn")]);
	});

	it("keep managing accounts as the way on where the pane can't sign the login in", () => {
		const recovery: ChatTurnFailureRecovery = { manageAccounts: vi.fn() };
		render(
			<AgentChatSurface
				session={failedSession(
					failedTurns({ reason: "authentication_failed" }),
				)}
				recovery={recovery}
			/>,
		);
		const offered = document.querySelectorAll(
			"[data-turn-failure-actions] button",
		);
		expect([...offered].map((action) => action.textContent)).toEqual([
			t("agents.chat.recovery.manageAccounts"),
		]);
		fireEvent.click(offered[0]!);
		expect(recovery.manageAccounts).toHaveBeenCalledOnce();
	});

	const overloaded = { error: "server_error", status: 529 };

	it.each([
		["the provider is unavailable", overloaded, "providerUnavailable"],
		[
			"the connection was lost",
			{ error: "server_error", status: null },
			"connectionLost",
		],
	])("offer to send the message again when %s", (_name, cause, copy) => {
		const value = failedSession(
			failedTurns({ reason: "provider_error", cause }),
		);
		const view = render(<AgentChatSurface session={value} />);
		expect(
			screen.getByText(t(`agents.chat.turnFailure.${copy}`)),
		).toBeTruthy();
		const again = button(t("common.retry"));
		expect(again?.closest("[data-turn-failure-actions]")).toBeTruthy();
		// Only the person's press sends it.
		expect(value.resendFailedTurn).not.toHaveBeenCalled();
		fireEvent.click(again!);
		expect(value.resendFailedTurn).toHaveBeenCalledOnce();
		// The session says it was sent, for every surface that shows it.
		view.rerender(
			<AgentChatSurface
				session={{
					...value,
					resentFailureItemId: value.page!.latestFailure!.itemId,
				}}
			/>,
		);
		expect(button(t("common.retry"))).toBeNull();
	});

	it.each([
		["was answered", { reason: null, answered: true }],
		[
			"failed on something nobody can send again",
			{ reason: "context_window_exceeded" as const, answered: false },
		],
	])("never offer to send an older message again once a newer turn %s", (_name, newer) => {
		const rows = failedTurns(
			{ reason: "provider_error", cause: overloaded },
			{ reason: newer.reason },
		);
		if (newer.answered)
			rows[rows.length - 1]!.item.body = {
				type: "lifecycle",
				state: "turn_completed",
				detail: null,
			};
		const older = t("agents.chat.turnFailure.providerUnavailable");
		// Opened, then opened again as after a reload: a new view and a session
		// that remembers no press.
		for (let opened = 0; opened < 2; opened++) {
			render(<AgentChatSurface session={failedSession(rows)} />);
			expect(screen.getByText(older)).toBeTruthy();
			expect(button(t("common.retry"))).toBeNull();
			cleanup();
		}
	});

	it("do not offer to send it again beside an answer the failure cut off", () => {
		const value = failedSession(
			failedTurns({ reason: "provider_error", cause: overloaded }),
		);
		const liveText = heldLiveText([
			{
				streamId: "stream-1",
				itemId: "stream-1",
				kind: "assistant",
				text: "Reading",
				turnId: null,
				clientMessageId: "message-1",
				providerMessageId: "answer-1",
				updatedAtMs: 3,
			},
		]);
		render(<AgentChatSurface session={{ ...value, liveText }} />);
		expect(screen.getByText("Reading")).toBeTruthy();
		expect(button(t("common.retry"))).toBeNull();
	});

	it("do not offer to send it again while the surface closes its composer", () => {
		const value = failedSession(
			failedTurns({ reason: "provider_error", cause: overloaded }),
		);
		const view = render(<AgentChatSurface session={value} disabled />);
		expect(button(t("common.retry"))).toBeNull();
		view.rerender(<AgentChatSurface session={value} replacing />);
		expect(button(t("common.retry"))).toBeNull();
		view.rerender(<AgentChatSurface session={value} />);
		expect(button(t("common.retry"))).toBeTruthy();
	});

	it("offer another provider first, saying who picks up the conversation, once no account has room", () => {
		const run = vi.fn();
		const manageAccounts = vi.fn();
		const surface = (recovery: ChatTurnFailureRecovery) => (
			<AgentChatSurface
				session={failedSession(failedTurns({ reason: "usage_limit" }))}
				recovery={recovery}
			/>
		);
		const view = render(
			surface({
				manageAccounts,
				goOnWith: { provider: "codex", moving: false, run },
			}),
		);
		const goOn = button(
			t("agents.chat.recovery.goOnWith", { provider: "Codex" }),
		);
		const manage = button(t("agents.chat.recovery.manageAccounts"));
		const actions = document.querySelector("[data-turn-failure-actions]");
		expect(actions?.contains(goOn)).toBe(true);
		// The move is the step that works now, so it comes first.
		expect(goOn?.nextElementSibling).toBe(manage);
		// The line after the row's buttons says who picks the conversation up.
		expect(manage?.nextElementSibling?.textContent).toBe(
			t("agents.chat.recovery.goOnWithNote", { provider: "Codex" }),
		);
		fireEvent.click(goOn!);
		expect(run).toHaveBeenCalledOnce();

		// While it moves, every action on the line waits for its receipt.
		view.rerender(
			surface({
				manageAccounts,
				goOnWith: { provider: "codex", moving: true, run },
			}),
		);
		const movingButton = button(
			t("agents.chat.recovery.goOnWithMoving", { provider: "Codex" }),
		);
		expect(movingButton).toBeTruthy();
		expect((movingButton as HTMLButtonElement).disabled).toBe(true);
		expect(
			(button(t("agents.chat.recovery.manageAccounts")) as HTMLButtonElement)
				.disabled,
		).toBe(true);

		// A move that didn't happen says why above the buttons, which come
		// back.
		const reason = "Work moves to another provider only between personal logins.";
		const failed = t("agents.chat.recovery.goOnWithFailed", {
			provider: "Codex",
			reason,
		});
		view.rerender(
			surface({
				manageAccounts,
				goOnWith: { provider: "codex", moving: false, run },
				moveFailure: { provider: "codex", reason, failed: true },
			}),
		);
		const again = button(
			t("agents.chat.recovery.goOnWith", { provider: "Codex" }),
		) as HTMLButtonElement;
		expect(again.disabled).toBe(false);
		expect(
			(button(t("agents.chat.recovery.manageAccounts")) as HTMLButtonElement)
				.disabled,
		).toBe(false);
		const line = document.querySelector("[data-turn-failure-actions]");
		expect(line?.firstElementChild?.textContent).toBe(failed);
		expect(line?.lastElementChild?.tagName).toBe("BUTTON");
		expect(line?.textContent).not.toContain(
			t("agents.chat.recovery.goOnWithNote", { provider: "Codex" }),
		);

		// Another login than the refused one is named before the press.
		view.rerender(
			surface({
				manageAccounts,
				goOnWith: { provider: "codex", account: "Spare", moving: false, run },
				moveFailure: { provider: "codex", reason, failed: true },
			}),
		);
		expect(button(t("agents.chat.recovery.goOnWithAccount", { provider: "Codex", account: "Spare" }))).toBeTruthy();

		// Where the offer no longer holds, the reason stays on the line.
		view.rerender(
			surface({
				manageAccounts,
				moveFailure: { provider: "codex", reason, failed: true },
			}),
		);
		expect(
			document.querySelector("[data-turn-failure-actions]")?.textContent,
		).toContain(failed);

		// A move under way, or one Dure couldn't learn of in time, didn't fail:
		// its sentence stands alone (#2662).
		const underWay =
			"The switch to “Work” is under way. It waits for the old session to stop, and finishes on its own once that session has.";
		view.rerender(
			surface({
				manageAccounts,
				moveFailure: { provider: "codex", reason: underWay, failed: false },
			}),
		);
		const pending = document.querySelector(
			"[data-turn-failure-actions]",
		)?.textContent;
		expect(pending).toContain(underWay);
		expect(pending).not.toContain(
			t("agents.chat.recovery.goOnWithFailed", {
				provider: "Codex",
				reason: "",
			}).trim(),
		);

		// One Dure couldn't learn of in time is offered again: after its
		// sentence, which says to check first (#2662), and where it stood, so
		// that no button moves under a press (#2857).
		const unsure =
			"Dure couldn't tell in time whether the switch to “Work” went ahead. Check the account it runs on before choosing again.";
		view.rerender(
			surface({
				manageAccounts,
				goOnWith: { provider: "codex", moving: false, run },
				moveFailure: { provider: "codex", reason: unsure, failed: false },
			}),
		);
		const unsureLine = document.querySelector("[data-turn-failure-actions]");
		expect(unsureLine?.firstElementChild?.textContent).toBe(unsure);
		const goOnAgain = button(
			t("agents.chat.recovery.goOnWith", { provider: "Codex" }),
		);
		const manageAgain = button(t("agents.chat.recovery.manageAccounts"));
		expect(goOnAgain?.nextElementSibling).toBe(manageAgain);
		expect(manageAgain?.nextElementSibling).toBeNull();
		expect(unsureLine?.textContent?.split(unsure)).toHaveLength(2);
		expect(unsureLine?.textContent).not.toContain(
			t("agents.chat.recovery.goOnWithNote", { provider: "Codex" }),
		);
		fireEvent.click(goOnAgain!);
		expect(run).toHaveBeenCalledTimes(2);
		cleanup();

		// Once a move answered the failure, it is gone with the rest.
		render(
			surface({
				manageAccounts,
				answered: true,
				goOnWith: { provider: "codex", moving: false, run },
				moveFailure: { provider: "codex", reason, failed: true },
			}),
		);
		expect(document.querySelector("[data-turn-failure-actions]")).toBeNull();
	});

	it("stand in one box with the provider's words once, and Go on where nothing else can be pressed", () => {
		const words = "stream disconnected before completion";
		const rows = failedTurns({ reason: "provider_error", words });
		const said = rows[rows.length - 2]!.item;
		// Codex and the agents behind ACP name the failure's reason, or their own
		// error, as the row's code.
		said.body = { type: "error", code: "codex_app_server_error", message: words };
		const value = failedSession(rows);
		const view = render(<AgentChatSurface session={value} />);
		const box = document.querySelector("[data-agent-failed-turn]");
		expect(screen.getAllByText(words)).toHaveLength(1);
		expect(box?.contains(screen.getByText(words))).toBe(true);
		expect(document.querySelector("[data-slot=alert]")).toBeNull();
		const goOn = button(t("agents.chat.recovery.goOn"));
		expect(box?.contains(goOn)).toBe(true);
		fireEvent.click(goOn!);
		expect(value.resendFailedTurn).toHaveBeenCalledExactlyOnceWith(t("agents.chat.recovery.goOnMessage"));
		view.rerender(
			<AgentChatSurface session={{ ...value, resentFailureItemId: value.page!.latestFailure!.itemId }} />,
		);
		expect(button(t("agents.chat.recovery.goOn"))).toBeNull();
	});

	it("offer no second Go on once the person pressed it in Work", () => {
		const failed = failedSession(failedTurns({ reason: "provider_error" }));
		// Work remembers the press by its agent and failure.
		const value = { ...failed, draftIdentity: { ...failed.draftIdentity, agentId: "told-in-work" } };
		render(<AgentChatSurface session={value} />);
		expect(button(t("agents.chat.recovery.goOn"))).toBeTruthy();
		const agent = { id: value.draftIdentity.agentId } as Agent;
		const work = renderHook(() => useGoOn(agent, value.page!.latestFailure!.itemId));
		act(() => void work.result.current!.run());
		expect(mocks.writeFirst).toHaveBeenCalledOnce();
		expect(button(t("agents.chat.recovery.goOn"))).toBeNull();
	});

	it("leave Go on out where the message can be sent again or an account switched", () => {
		render(<AgentChatSurface session={failedSession(failedTurns({ reason: "provider_error", cause: overloaded }))} />);
		expect(button(t("common.retry"))).toBeTruthy();
		expect(button(t("agents.chat.recovery.goOn"))).toBeNull();
		cleanup();
		render(
			<AgentChatSurface
				session={failedSession(failedTurns({ reason: "usage_limit" }))}
				recovery={{ manageAccounts: vi.fn() }}
			/>,
		);
		expect(document.querySelector("[data-slot=chat-failed-turn] [data-tone=attention]")).toBeTruthy();
		expect(button(t("agents.chat.recovery.goOn"))).toBeNull();
	});

	it("say why the turn can't be tried again once the message it held was deleted (#5119)", () => {
		const rows = failedTurns({ reason: "provider_error", cause: overloaded });
		const message = rows.find(({ item }) => item.body.type === "message")!.item;
		// The backend gives the message's own row as the fact, and keeps no
		// message of the turn to send again.
		message.body = {
			type: "provider_evidence",
			namespace: "dure.delivery",
			kind: "deleted",
			value: { clientMessageId: message.clientMessageId, message: true },
		};
		const value = failedSession(rows);
		value.page = { ...value.page!, latestFailure: { ...value.page!.latestFailure!, userInput: null } };
		render(<AgentChatSurface session={value} />);
		const box = document.querySelector("[data-agent-failed-turn]");
		const why = t("agents.chat.turnFailure.heldDeleted");
		expect(box?.contains(screen.getByText(why))).toBe(true);
		expect(button(t("common.retry"))).toBeNull();
		expect(box?.contains(button(t("agents.chat.recovery.goOn")))).toBe(true);
		cleanup();
		// A turn whose message stands offers the button, and no such line.
		render(<AgentChatSurface session={failedSession(failedTurns({ reason: "provider_error", cause: overloaded }))} />);
		expect(button(t("common.retry"))).toBeTruthy();
		expect(screen.queryByText(why)).toBeNull();
	});

	it("say so in the box of that turn alone, and not once the failure was answered (#5119)", () => {
		const why = t("agents.chat.turnFailure.heldDeleted");
		const box = (clientMessageId: string, recovery?: ChatTurnFailureRecovery) => (
			<ChatTurnFailureSurfaceProvider heldDeleted="message-2" recovery={recovery}>
				<ChatTurnFailureActions failure={{ recoveries: [] }} clientMessageId={clientMessageId} />
			</ChatTurnFailureSurfaceProvider>
		);
		const view = render(box("message-2"));
		expect(screen.getByText(why)).toBeTruthy();
		view.rerender(box("message-1"));
		expect(screen.queryByText(why)).toBeNull();
		view.rerender(box("message-2", { answered: true }));
		expect(screen.queryByText(why)).toBeNull();
	});

	it("offer Go on at a limit where the agent has no account to switch, unless it goes on by itself", () => {
		const session = failedSession(failedTurns({ reason: "rate_limit" }));
		const view = render(<AgentChatSurface session={session} />);
		expect(button(t("agents.chat.recovery.goOn"))).toBeTruthy();
		view.rerender(
			<AgentChatSurface session={session} recovery={{ continuesAtMs: Date.now() + 3_600_000 }} />,
		);
		expect(button(t("agents.chat.recovery.goOn"))).toBeNull();
	});

	it("offer nothing more once a move to another account answered the failure", () => {
		render(
			<AgentChatSurface
				session={failedSession(failedTurns({ reason: "usage_limit" }))}
				recovery={{ manageAccounts: vi.fn(), answered: true }}
			/>,
		);
		expect(document.querySelector("[data-turn-failure-actions]")).toBeNull();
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

	describe("of a cloud start that waits for a step of the person's", () => {
		const cloudSession = (code: string, reason: TurnFailureReason, message: string) => {
			const rows = failedTurns({ reason, words: message });
			const error = rows[rows.length - 2]!.item;
			error.body = { type: "error", code, message };
			const value = failedSession(rows);
			value.page!.binding = { ...value.page!.binding, providerConversationRef: null };
			return value;
		};
		const environment = () =>
			cloudSession("cloud_environment_unavailable", "provider_error", "Fallback");
		const offered = () =>
			[...document.querySelectorAll("[data-turn-failure-actions] button")].map(
				(action) => action.textContent,
			);

		beforeEach(() => {
			localStorage.clear();
			useStore.setState({ agents: [] });
		});

		it("ask for the environment, open its page and send the task again", () => {
			const value = environment();
			render(<AgentChatSurface session={value} />);
			expect(screen.getByText(t("agents.chat.cloudStep.environment"))).toBeTruthy();
			expect(screen.queryByText(t("agents.chat.turnFailure.providerError"))).toBeNull();
			expect(offered()).toEqual([
				t("agents.chat.cloudStep.setUp"),
				t("common.retry"),
				t("agents.chat.cloudQuestion.notNow"),
			]);
			fireEvent.click(button(t("agents.chat.cloudStep.setUp"))!);
			expect(mocks.openExternalUrl).toHaveBeenCalledExactlyOnceWith(
				"https://chatgpt.com/cloud-environments/new",
			);
			expect(value.resendFailedTurn).not.toHaveBeenCalled();
			fireEvent.click(button(t("common.retry"))!);
			expect(value.resendFailedTurn).toHaveBeenCalledOnce();
		});

		it("ask for the sign-in with the surface's own way to it", () => {
			const recovery = recoveryHandlers();
			render(
				<AgentChatSurface
					session={cloudSession("cloud_sign_in", "authentication_failed", "Fallback")}
					recovery={recovery}
				/>,
			);
			expect(screen.getByText(t("agents.chat.cloudStep.signIn"))).toBeTruthy();
			expect(offered()).toEqual([
				recovery.signIn!.label,
				t("common.retry"),
				t("agents.chat.cloudQuestion.notNow"),
			]);
		});

		describe("once its button was pressed", () => {
			const mine = { id: "asenvcfg_mine", name: "Mine" };
			const other = { id: "asenvcfg_other", name: "Other" };
			const old = { id: "asenvcfg_old", name: "Old" };
			const agent = { id: "agent-1", provider: "codex", projectId: "project-1" } as Agent;
			let turns = 0;
			const asked = (value = environment()) => {
				// A failed turn of its own: what Dure waits for is kept by it.
				const itemId = `cloud-step-${++turns}`;
				value.page!.rows[value.page!.rows.length - 1]!.item.itemId = itemId;
				value.page!.latestFailure = { ...value.page!.latestFailure!, itemId };
				value.page!.binding = {
					...value.page!.binding,
					executionProfile: {
						kind: "credential_reference",
						reference_id: "work",
						credential_generation: "1",
					},
				};
				return { ...value, draftIdentity: { ...value.draftIdentity, agentId: agent.id } };
			};
			const published = (...catalog: { id: string; name: string }[]) =>
				mocks.readCloudStep.mockResolvedValue({ catalog, environmentId: mine.id });
			const press = async (name: string) => {
				await act(async () => void fireEvent.click(button(name)!));
			};
			const pass = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
			const says = (key: string, vars?: Record<string, string>) =>
				screen.queryByText(t(key, vars)) !== null;

			beforeEach(() => {
				vi.useFakeTimers({ now: 1_800_000_000_000 });
				mocks.readCloudStep.mockReset();
				useStore.setState({ agents: [agent] });
			});
			afterEach(() => {
				cleanup();
				vi.useRealTimers();
			});

			it("looks for nothing before the press, then sends the message once the environment is published", async () => {
				published(old);
				const value = asked();
				const { rerender } = render(<AgentChatSurface session={value} />);
				await pass(60_000);
				expect(mocks.readCloudStep).not.toHaveBeenCalled();

				await press(t("agents.chat.cloudStep.setUp"));
				expect(says("agents.chat.cloudStep.waiting")).toBe(true);
				await pass(15_000);
				expect(value.resendFailedTurn).not.toHaveBeenCalled();

				published(old, mine);
				await act(async () => void window.dispatchEvent(new Event("focus")));
				expect(value.resendFailedTurn).toHaveBeenCalledOnce();
				rerender(
					<AgentChatSurface session={{ ...value, resentFailureItemId: value.page!.latestFailure!.itemId }} />,
				);
				expect(says("agents.chat.cloudStep.sent")).toBe(true);
				await pass(60_000);
				expect(value.resendFailedTurn).toHaveBeenCalledOnce();

				// The send failed: the question is there again, and nothing sends by itself.
				rerender(<AgentChatSurface session={value} />);
				expect(says("agents.chat.cloudStep.environment")).toBe(true);
				await pass(60_000);
				expect(value.resendFailedTurn).toHaveBeenCalledOnce();
			});

			it("doesn't send for an environment the cloud refused already", async () => {
				published(mine);
				const value = asked();
				render(<AgentChatSurface session={value} />);
				await press(t("agents.chat.cloudStep.setUp"));
				await pass(60_000);
				expect(says("agents.chat.cloudStep.waiting")).toBe(true);
				expect(value.resendFailedTurn).not.toHaveBeenCalled();
			});

			it("names another environment that was published, and opens New with it", async () => {
				published(old);
				const value = asked();
				render(<AgentChatSurface session={value} />);
				await press(t("agents.chat.cloudStep.setUp"));
				published(old, other);
				await pass(15_000);
				expect(says("agents.chat.cloudStep.other", { name: "Other" })).toBe(true);
				expect(value.resendFailedTurn).not.toHaveBeenCalled();
				await press(t("agents.chat.cloudStep.newAgent", { name: "Other" }));
				expect(useWorkNewStore.getState()).toMatchObject({
					open: true,
					choices: {
						projectId: "project-1",
						provider: "codex",
						accountId: "work",
						hostId: null,
						cloud: { kind: "cloud", environmentId: other.id },
					},
				});
			});

			it("stops after ten minutes, and at Not now", async () => {
				published(old);
				const value = asked();
				render(<AgentChatSurface session={value} />);
				await press(t("agents.chat.cloudStep.setUp"));
				await pass(10 * 60_000);
				expect(says("agents.chat.cloudStep.environment")).toBe(true);
				await press(t("agents.chat.cloudStep.setUp"));
				await press(t("agents.chat.cloudQuestion.notNow"));
				published(old, mine);
				await pass(60_000);
				expect(value.resendFailedTurn).not.toHaveBeenCalled();
			});

			it("waits for the agent's own environment after another one was named", async () => {
				published(old);
				const value = asked();
				render(<AgentChatSurface session={value} />);
				await press(t("agents.chat.cloudStep.setUp"));
				published(old, other);
				await pass(15_000);
				await press(t("agents.chat.cloudStep.setUp"));
				expect(says("agents.chat.cloudStep.waiting")).toBe(true);
				published(old, other, mine);
				await pass(15_000);
				expect(value.resendFailedTurn).toHaveBeenCalledOnce();
			});

			it("says that it waits only once it knows what was published before", async () => {
				mocks.readCloudStep.mockRejectedValue(new Error("offline"));
				render(<AgentChatSurface session={asked()} />);
				await press(t("agents.chat.cloudStep.setUp"));
				expect(says("agents.chat.cloudStep.environment")).toBe(true);
				published(old);
				await pass(15_000);
				expect(says("agents.chat.cloudStep.waiting")).toBe(true);
			});

			it("sends nothing in a Chat that opens again after the ten minutes", async () => {
				const value = asked(cloudSession("cloud_sign_in", "authentication_failed", "Fallback"));
				const recovery = recoveryHandlers();
				const { unmount } = render(<AgentChatSurface session={value} recovery={recovery} />);
				await press(recovery.signIn!.label);
				unmount();
				act(() => noteLoginSignedIn({ provider: "codex" }));
				await pass(10 * 60_000);
				render(<AgentChatSurface session={value} recovery={recovery} />);
				await pass(1_000);
				expect(value.resendFailedTurn).not.toHaveBeenCalled();
				expect(says("agents.chat.cloudStep.signIn")).toBe(true);
			});

			it("sends the message once the sign-in worked, not for an earlier one", async () => {
				noteLoginSignedIn({ provider: "codex" });
				await pass(1_000);
				const value = asked(cloudSession("cloud_sign_in", "authentication_failed", "Fallback"));
				const recovery = recoveryHandlers();
				render(<AgentChatSurface session={value} recovery={recovery} />);
				await press(recovery.signIn!.label);
				expect(says("agents.chat.cloudStep.waiting")).toBe(true);
				await pass(60_000);
				expect(value.resendFailedTurn).not.toHaveBeenCalled();
				act(() => noteLoginSignedIn({ provider: "codex" }));
				expect(value.resendFailedTurn).toHaveBeenCalledOnce();
				expect(mocks.readCloudStep).not.toHaveBeenCalled();
			});
		});

		it("say only what failed once the cloud has the task", () => {
			const value = cloudSession("cloud_sign_in", "authentication_failed", "Fallback");
			value.page!.binding.providerConversationRef = "thread-1";
			const recovery = recoveryHandlers();
			render(<AgentChatSurface session={value} recovery={recovery} />);
			expect(screen.queryByText(t("agents.chat.cloudStep.signIn"))).toBeNull();
			expect(screen.getByText(t("agents.chat.turnFailure.authenticationFailed"))).toBeTruthy();
			expect(offered()).toEqual([
				recovery.signIn!.label,
				t("agents.chat.recovery.switchTo", { name: "work" }),
				t("common.retry"),
			]);
		});

		it("follow a Not now said later in another window", () => {
			vi.useFakeTimers({ now: 1_800_000_000_000, toFake: ["Date"] });
			try {
				const asks = () => screen.queryByText(t("agents.chat.cloudStep.environment")) !== null;
				const saved = vi.spyOn(localStorage, "setItem");
				render(<AgentChatSurface session={environment()} />);
				fireEvent.click(button(t("agents.chat.cloudQuestion.notNow"))!);
				const [key] = saved.mock.calls.find(([name]) => name.includes("cloud-step-not-now"))!;
				vi.setSystemTime(Date.now() + 25 * 60 * 60 * 1000);
				cleanup();
				render(<AgentChatSurface session={environment()} />);
				expect(asks()).toBe(true);
				localStorage.setItem(key, String(Date.now()));
				cleanup();
				render(<AgentChatSurface session={environment()} />);
				expect(asks()).toBe(false);
			} finally {
				vi.useRealTimers();
			}
		});

		it("leave the plain line and its buttons for a day after Not now, for that account and project", () => {
			vi.useFakeTimers({ now: 1_800_000_000_000, toFake: ["Date"] });
			try {
				const agent = { id: "agent-1", provider: "codex", projectId: "project-1" } as Agent;
				const other = { ...agent, id: "agent-2" };
				const elsewhere = { ...agent, id: "agent-3", projectId: "project-2" };
				useStore.setState({ agents: [agent, other, elsewhere] });
				const show = ({ id }: Agent) => {
					cleanup();
					const value = environment();
					render(
						<AgentChatSurface
							session={{ ...value, draftIdentity: { ...value.draftIdentity, agentId: id } }}
						/>,
					);
				};
				const asks = () => screen.queryByText(t("agents.chat.cloudStep.environment")) !== null;
				show(agent);
				expect(asks()).toBe(true);
				fireEvent.click(button(t("agents.chat.cloudQuestion.notNow"))!);
				expect(asks()).toBe(false);
				expect(screen.getByText(t("agents.chat.turnFailure.providerError"))).toBeTruthy();
				expect(offered()).toEqual([t("agents.chat.cloudStep.setUp"), t("common.retry")]);
				show(other);
				expect(asks()).toBe(false);
				show(elsewhere);
				expect(asks()).toBe(true);
				vi.setSystemTime(Date.now() + 24 * 60 * 60 * 1000);
				show(other);
				expect(asks()).toBe(true);
			} finally {
				vi.useRealTimers();
			}
		});
	});

	it("say the limit of one model on the latest failure alone, and open the picker for another (#4493)", () => {
		const launch = agentLaunchSelectionFixture();
		const recovery = { ...recoveryHandlers(), limit: { model: "Opus" } };
		function PaneSurface({ value }: { value: AgentChatSessionView }) {
			const { launchSelection } = useChatLaunchSelectionOwner(value, {
				agentId: value.draftIdentity.agentId,
				launch,
				busy: false,
			});
			return <AgentChatSurface session={value} launchSelection={launchSelection} recovery={recovery} />;
		}
		render(
			<PaneSurface value={failedSession(failedTurns({ reason: "usage_limit" }, { reason: "usage_limit" }))} />,
		);
		expect(screen.getAllByText(t("agents.chat.turnFailure.usageLimit"))).toHaveLength(1);
		expect(screen.getAllByText(t("agents.chat.turnFailure.modelLimit", { model: "Opus" }))).toHaveLength(1);
		expect(button(t("agents.chat.recovery.switchTo", { name: "work" }))).toBeTruthy();
		fireEvent.click(button(t("agents.chat.recovery.chooseModel"))!);
		expect(screen.getByRole("option", { name: "QA" })).toBeTruthy();
	});

	it("says when the limit resets, and keeps the provider's words in its tooltip (#4493)", () => {
		const resetsAtMs = new Date(2030, 0, 2, 18).getTime();
		const failure = { ...presentTurnFailure("usage_limit"), detail: "You've hit your weekly limit" };
		function Latest() {
			const latest = useLatestTurnFailure(failure);
			return latest ? <TurnFailureDetailLine failure={latest} className="" /> : null;
		}
		render(
			<ChatTurnFailureSurfaceProvider recovery={{ limit: { resetsAtMs } }}>
				<Latest />
			</ChatTurnFailureSurfaceProvider>,
		);
		const time = dayAndClockIn(currentLang(), resetsAtMs, Date.now());
		expect(screen.getByText(t("agents.chat.turnFailure.resets", { time })).title).toBe(failure.detail);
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
