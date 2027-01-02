// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { goesOnElsewhereText } from "@/components/team/AgentContinuesLine";
import { OpenAgentWorkProvider, TeamAgentNow } from "@/components/team/TeamAgentNow";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { stopWords } from "@/components/team/useAgentNow";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { NeedsPerson } from "@/lib/agents/needsPerson";
import { currentLang, setLang, t } from "@/lib/i18n";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import type {
	TeamAgent,
	TeamConversationProgress,
	TeamListedConversation,
	TeamPrincipal,
} from "@/lib/team/teamModel";
import { validateAgentRuntimeState } from "@/lib/terminal/structuredTerminalRecordAdapter";
import { clockTimeLabel } from "@/lib/ui/clockTime";
import { compactDuration, momentLabel } from "@/lib/ui/moment";
import { formatRelativeAge } from "@/lib/ui/relativeAge";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

const resume = vi.hoisted(() => vi.fn(() => Promise.resolve()));
vi.mock("@/components/sessions/useEndedSessionRecovery", () => ({ resumeEndedAgent: resume }));
const signIn = vi.hoisted(() => ({ needed: { signIn: false, signedOut: false }, open: vi.fn(() => Promise.resolve(true)) }));
vi.mock("@/components/work/useWorkNeedsSignIn", () => ({ useWorkNeedsSignIn: () => signIn.needed }));
vi.mock("@/components/work/useWorkAgentSignIn", () => ({ useWorkAgentSignIn: () => ({ label: "", open: signIn.open }) }));
const needs = vi.hoisted(() => new Map<string, NeedsPerson>());
vi.mock("@/components/agents/useNeedsPerson", () => ({ useNeedsPerson: () => needs }));
afterEach(() => needs.clear());

const viewer = "prn-me";
const me: TeamPrincipal = { kind: "person", id: viewer, name: "Me", handle: "me" };
const helper: TeamAgent = { kind: "agent", id: "prn-helper", name: "Helper", handle: "helper", owner: viewer };

const listed = {
	key: "o/dm-1",
	conversation: { id: "dm-1", kind: "dm", visibility: "private", parties: [viewer, helper.id], lastSeq: 3 },
} as unknown as TeamListedConversation;

/** The conversation's messages: by whom, how many seconds ago. */
let said: [string, number][] = [];
let pageProgress: TeamConversationProgress | undefined;

function inChannels(other: TeamPrincipal, openWork?: () => void) {
	const messages = said.map(([author, agoS], index) => ({ seq: index + 1, author, createdAtMs: Date.now() - agoS * 1000 }));
	const source = {
		snapshot: {
			viewer,
			directory: new Map([me, other].map((principal) => [principal.id, principal])),
			messages: new Map([[listed.key, messages]]),
			...(pageProgress ? { progress: new Map([[listed.key, pageProgress]]) } : {}),
		},
		actions: {},
	} as unknown as Parameters<typeof TeamChannelsProvider>[0]["source"];
	return ({ children }: { children: ReactNode }) => (
		<OpenAgentWorkProvider value={openWork}>
			<TeamChannelsProvider source={source}>{children}</TeamChannelsProvider>
		</OpenAgentWorkProvider>
	);
}

const shows = (
	other: TeamPrincipal = { ...helper, agentId: "agent-helper" },
	openWork?: () => void,
	sideOpen = false,
) => render(<TeamAgentNow listed={listed} sideOpen={sideOpen} />, { wrapper: inChannels(other, openWork) });
const showWork = () => screen.queryByRole("button", { name: t("work.conversation.showWork") });
const line = () => document.querySelector("[data-slot=team-agent-now]")?.textContent ?? null;

function runtime(programStatus: HmuxAgentRuntimeState["programStatus"], quiet: boolean): HmuxAgentRuntimeState {
	return {
		...(quiet
			? { progress: { progress_unconfirmed: true } as NonNullable<HmuxAgentRuntimeState["progress"]> }
			: {}),
		terminalEpoch: "terminal-1",
		revision: "3",
		observedThroughOutputSeq: "9",
		lifecycle: "running",
		activity: "working",
		attention: "none",
		source: "provider_event",
		programStatus,
	};
}

/** The helper runs on this app, shown as `display`, its program reporting
 * `programStatus` through a live stream; `quiet` once its Host has had no
 * sign of activity for long. */
function runsHere(display: AgentDisplayState, programStatus?: HmuxAgentRuntimeState["programStatus"], quiet = false) {
	useAgentAttention.setState({ ...useAgentAttention.getInitialState(), displayStates: { "agent-helper": display } });
	useStore.setState({
		agents: [agentFixture({ id: "agent-helper", sessionId: "session-helper" })],
		agentActivity: {},
		// When the Host showed its turn start: no measure of the person's wait.
		sessionActivity: { "session-helper": { text: "Review this", at: Date.now() - 185_000 } },
		sessionAgentRuntimeState: programStatus ? { "session-helper": runtime(programStatus, quiet) } : {},
		sessionAgentRuntimeObservers: programStatus ? { "session-helper": { stream: "terminal-1" } } : {},
	});
}

/** The helper's Host reports an error, since when it says. */
const reportsError = (sinceMs?: number) =>
	useStore.setState({
		sessionAgentRuntimeState: {
			"session-helper": {
				...runtime(undefined, false),
				activity: "waiting",
				attention: "error",
				...(sinceMs === undefined ? {} : { attentionSinceUnixMs: sinceMs }),
			},
		},
	});

beforeEach(() => {
	said = [["prn-helper", 600], [viewer, 65]];
	pageProgress = undefined;
	runsHere("waiting");
});
afterEach(() => {
	cleanup();
	vi.useRealTimers();
	useAgentAttention.setState(useAgentAttention.getInitialState(), true);
});

describe("TeamAgentNow", () => {
	it("times compaction independently of the unanswered message", () => {
		runsHere("working", { state: "working" });
		useStore.setState({ sessionAgentRuntimeState: {
			"session-helper": { ...runtime(undefined, false), compactingSinceUnixMs: Date.now() - 125_000 },
		} });
		shows();
		expect(line()).toBe(`${t("common.compactingConversation")}·${compactDuration([[2, "minute"]])}`);
	});

	it("says the agent works, as its mark names it: how long the person's message waits, then its program's words", () => {
		runsHere("working", { state: "working", message: "Reading files" });
		shows();
		expect(line()).toBe(
			`${t("common.working")}·${compactDuration([[1, "minute"]])}·${t("agents.row.programQuote", { message: "Reading files" })}`,
		);
		cleanup();
		runsHere("connecting");
		shows();
		expect(line()).toBe(`${t("common.connecting")}·${compactDuration([[1, "minute"]])}`);
	});

	it("keeps counting once the agent wrote back and works on: since its Host showed the running turn start", () => {
		said = [[viewer, 600], ["prn-helper", 65]];
		runsHere("working", { state: "working" });
		shows();
		expect(line()).toBe(`${t("common.working")}·${compactDuration([[3, "minute"]])}`);
	});

	it("says no time in a turn's first minute", () => {
		said = [["prn-helper", 600], [viewer, 40]];
		runsHere("working", { state: "working" });
		shows();
		expect(line()).toBe(t("common.working"));
	});

	it("counts no time for a turn no Host dates, once the agent wrote back", () => {
		said = [[viewer, 600], ["prn-helper", 65]];
		runsHere("working");
		shows();
		expect(line()).toBe(t("common.working"));
	});

	it("keeps a long silence in place of a stale program message or progress estimate", () => {
		runsHere("working");
		useStore.setState({ sessionAgentRuntimeState: {
			"session-helper": validateAgentRuntimeState({
				...runtime({ state: "working", message: "Reading files" }, false),
				quietSinceUnixMs: Date.now() - 3 * 3_600_000 - 5_000,
			}),
		} });
		shows();
		expect(line()).toBe(`${t("agents.progress.noOutput")} · ${compactDuration([[3, "hour"]])}`);
		const warning = screen.getByTitle(t("agents.progress.noOutputDescription"));
		expect(warning.classList.contains("text-status-warn")).toBe(true);
	});

	it("says its Host has had no sign of activity for long, in the pane's own words, and stops moving", () => {
		runsHere("working", { state: "working" }, true);
		shows();
		expect(line()).toBe(`${t("agents.progress.unconfirmed")}·${compactDuration([[1, "minute"]])}`);
		expect(screen.getByText(t("agents.progress.unconfirmed")).getAttribute("title")).toBe(
			t("agents.progress.unconfirmedDescription"),
		);
	});

	it("names the wait as the agent's mark does, with the question its program asks", () => {
		runsHere("input", { state: "blocked", blocked_kind: "question", message: "Which branch?" });
		shows();
		expect(line()).toBe(
			`${t("agents.status.awaitingInput")}${t("agents.row.programQuote", { message: "Which branch?" })}`,
		);
		expect(document.querySelector("[data-slot=team-agent-now] [data-tone=attention]")).toBeTruthy();
	});

	it("opens the agent's answerable surface from approval, input, and sign-in marks with a prominent action cue", () => {
		const openWork = vi.fn();
		runsHere("blocked", { state: "blocked", blocked_kind: "permission", message: "Bash: pnpm db:migrate" });
		shows(undefined, openWork);
		expect(line()).toBe(
			`${t("agents.status.approvalRequired")}${t("agents.row.programQuote", { message: "Bash: pnpm db:migrate" })}${t("work.conversation.showWork")}`,
		);
		const approvalBtn = showWork() as HTMLElement;
		expect(approvalBtn.getAttribute("data-tone")).toBe("attention");
		expect(approvalBtn.className).toContain("border-glass-hairline");
		expect(approvalBtn.className).toContain("bg-glass-chrome");
		expect(approvalBtn.className).not.toContain("border-status-warn");
		expect(approvalBtn.className).not.toContain("bg-status-warn");
		expect(approvalBtn.querySelector("[data-slot=wait-bar-icon]")?.getAttribute("class")).toContain("text-status-warn");
		expect(approvalBtn.querySelector(".bg-status-warn\\/15")).toBeNull();
		fireEvent.click(approvalBtn);
		expect(openWork).toHaveBeenNthCalledWith(1, "blocked");
		cleanup();
		runsHere("input", { state: "blocked", blocked_kind: "question", message: "Which branch?" });
		shows(undefined, openWork);
		fireEvent.click(showWork() as HTMLElement);
		expect(openWork).toHaveBeenNthCalledWith(2, "input");
		cleanup();
		runsHere("signedOut");
		shows(undefined, openWork);
		// The sign-in is what the terminal is opened for, so the line names it (#4173).
		expect(line()).toBe(`${t("agents.status.signedOut")}${t("agents.row.signInExit")}`);
		fireEvent.click(screen.getByRole("button", { name: t("agents.row.signInExit") }));
		expect(openWork).toHaveBeenNthCalledWith(3, "signedOut");
	});

	it("stays a non-clickable bar where there is no work to open", () => {
		runsHere("input", { state: "blocked", blocked_kind: "question", message: "Which branch?" });
		shows();
		expect(showWork()).toBeNull();
		expect(document.querySelector("[data-slot=team-agent-now] [data-tone=attention]")).toBeTruthy();
	});

	it("says that the turn failed and leads to the agent's work, never the bare word Error (#4284)", () => {
		const openWork = vi.fn();
		runsHere("error");
		shows(undefined, openWork);
		expect(line()).toBe(`${t("agents.chat.lifecycle.turn_failed")}${t("work.conversation.showWork")}`);
		fireEvent.click(showWork() as HTMLElement);
		expect(openWork).toHaveBeenCalledWith("error");
		const errorBar = document.querySelector("[data-slot=team-agent-now] [data-tone=danger]");
		expect(errorBar).toBeTruthy();
		expect(errorBar?.className).toContain("border-glass-hairline");
		expect(errorBar?.className).toContain("bg-glass-chrome");
		expect(errorBar?.className).not.toContain("border-status-error");
		expect(errorBar?.className).not.toContain("bg-status-error");
		expect(errorBar?.querySelector("[data-slot=wait-bar-icon]")?.getAttribute("class")).toContain("text-status-error");
		expect(errorBar?.querySelector("[role=status]")?.className).toContain("text-foreground");
		expect(errorBar?.querySelector("[role=status]")?.className).not.toContain("text-status-error");
	});

	it("says when an agent stopped at its limit continues by itself, with nothing to press, and names the limit and the time of a turn nothing continues (#4550)", () => {
		const now = Date.now();
		const at = now + 3_600_000;
		runsHere("waiting");
		useAgentAttention.setState({ recoveryWaits: { "agent-helper": at } });
		shows();
		// A listed wait alone is no stop: it may have finished since.
		expect(line()).toBeNull();
		act(() => reportsError());
		expect(line()).toBe(t("agents.row.continuesAt", { time: clockTimeLabel(at, currentLang(), now) }));
		expect(document.querySelector("[data-slot=team-agent-now] button")).toBeNull();
		// The other provider's limit resets first (#2857).
		act(() => useAgentAttention.setState({ recoveryResumesOn: { "agent-helper": "claude" } }));
		expect(line()).toBe(goesOnElsewhereText({ from: "codex", to: "claude" }, at));
		act(() => useAgentAttention.setState({ recoveryResumesOn: {} }));
		cleanup();
		runsHere("error");
		reportsError(now);
		useAgentAttention.setState({
			recoveryWaits: {},
			recoveryLimits: {
				"agent-helper": {
					agentId: "agent-helper",
					terminalEpoch: "terminal-1",
					attentionId: "attention-1",
					resetsAtMs: at,
				},
			},
		});
		shows();
		expect(line()).toBe(t("agents.row.limitReached", { time: clockTimeLabel(at, currentLang(), now) }));
		// A limit waits for the person; red stays with real failures.
		expect(document.querySelector("[data-slot=team-agent-now] [data-tone=attention]")).toBeTruthy();
		cleanup();
		runsHere("limit");
		reportsError(now);
		useAgentAttention.setState({ recoveryLimits: {} });
		shows();
		expect(line()).toBe(`${t("agents.status.limitReached")}${momentLabel(now, now)}`);
		expect(document.querySelector("[data-slot=team-agent-now] [data-tone=attention]")).toBeTruthy();
		cleanup();
		runsHere("error");
		reportsError(now);
		shows();
		expect(line()).toBe(`${t("agents.chat.lifecycle.turn_failed")}${momentLabel(now, now)}`);
		expect(document.querySelector("[data-slot=team-agent-now] [data-tone=danger]")).toBeTruthy();
	});

	it("says when a Chat goes on by itself after a passing fault, though its backend reports no error (#4529)", () => {
		const waits = (interactionProfile?: Agent["interactionProfile"]) => {
			runsHere("waiting");
			useStore.setState({ agents: [agentFixture({ id: "agent-helper", sessionId: "session-helper", ...(interactionProfile && { interactionProfile }) })] });
			useAgentAttention.setState({
				recoveryWaits: { "agent-helper": Date.now() + 60_000 },
				recoveryFaults: { "agent-helper": { agentId: "agent-helper", attemptId: "attempt-1", cause: "overloaded" } },
			});
		};
		waits({ schemaVersion: 1, kind: "structured_protocol", backendProfileId: "local", interactionSessionId: "i-1" });
		shows();
		expect(line()).toContain(t("agents.recovery.fault.overloaded"));
		cleanup();
		// A terminal agent's list may be older than its Host's word.
		waits();
		shows();
		expect(line()).toBeNull();
	});

	it("has a short row wording for every reason that says more than that the turn failed (#4550)", () => {
		const failed = t("agents.chat.lifecycle.turn_failed");
		const rowWords = (stop: Parameters<typeof stopWords>[0]) => stopWords(stop).row ?? stopWords(stop).text;
		const cause = { error: null, status: null, words: null, requiredRuntimeVersion: null };
		const sentences = new Map<string, string>();
		for (const reason of ["usage_limit", "rate_limit", "authentication_failed", "context_window_exceeded", "runtime_replaced"] as const)
			sentences.set(stopWords({ reason }).text, rowWords({ reason }));
		for (const told of [{ status: 404 }, { status: 400 }, { status: 529 }, { error: "server_error" }, { requiredRuntimeVersion: "2.1.400" }]) {
			const stop = { reason: "provider_error" as const, cause: { ...cause, ...told } };
			sentences.set(stopWords(stop).text, rowWords(stop));
		}
		const quota = { reason: "usage_limit" as const, cause: { ...cause, error: "model_quota_exhausted" } };
		sentences.set(stopWords(quota).text, rowWords(quota));
		expect(sentences.size).toBe(11);
		expect(new Set(sentences.values()).size).toBe(11);
		expect([...sentences.values()]).not.toContain(failed);
		expect(rowWords({ reason: "provider_error" })).toBe(failed);
		// What the row said before stands where the reason has nothing to add.
		expect(rowWords({ promptWaits: true })).toBe(t("work.conversations.notRunningMessageWaits"));
		const limit = { reason: "usage_limit" as const, limitResetsAtMs: Date.now() + 3_600_000 };
		expect(rowWords(limit)).toBe(stopWords(limit).text);
		// Going on at a limit only meets it again.
		expect(stopWords({ reason: "usage_limit" })).toMatchObject({ atLimit: true, recoveries: [] });
		expect(stopWords({ reason: "provider_error" }).recoveries).toEqual(["go_on"]);
	});

	it("says that a message waits for a Chat only a person can start again, never that a turn failed (#4550)", () => {
		runsHere("error");
		const [helperAgent] = useStore.getState().agents;
		useStore.setState({
			agents: [
				{
					...helperAgent,
					interactionProfile: { schemaVersion: 1, kind: "structured_protocol", backendProfileId: "local", interactionSessionId: "i-1" },
				},
			],
			structuredAgentRuntimeTiers: {
				local: {
					"agent-helper": {
						agentId: "agent-helper",
						interactionSessionId: "i-1",
						lifecycle: "running",
						activity: "waiting",
						attention: "error",
						attentionId: "wait-1",
						timelineEpoch: "e-1",
						turnCompletedSequence: "0",
						wait: { kind: "resume" },
					},
				},
			},
		});
		shows();
		expect(line()).toBe(t("work.conversations.notRunningMessageWaits"));
		useStore.setState({ structuredAgentRuntimeTiers: {} });
	});

	it("says that it switches account, without the time its message waits (#4550)", () => {
		said = [["prn-helper", 600], [viewer, 200]];
		runsHere("connecting");
		useAgentAttention.setState({ switchingAccount: { "agent-helper": true } });
		shows();
		expect(line()).toBe(t("agents.row.switchingAccount"));
	});

	it("says the session ended, and never calls one it can't reach ended", () => {
		runsHere("exited");
		shows();
		expect(line()).toBe(`${t("work.conversations.notRunning")}${t("common.resumeContinue")}`);
		cleanup();
		runsHere("unknown");
		shows();
		expect(line()).toBe(t("agents.status.unknown"));
	});

	it("says an agent whose provider exited on its own exited unexpectedly, unless it stopped at its sign-in screen", () => {
		runsHere("exited");
		needs.set("agent-helper", { reason: "unexpected_exit" });
		shows();
		expect(line()).toBe(`${t("agents.row.unexpectedExit")}${t("common.resumeContinue")}`);
		cleanup();
		needs.set("agent-helper", { reason: "unexpected_exit", signIn: true });
		shows();
		expect(line()).toBe(`${t("work.conversations.notRunning")}${t("common.resumeContinue")}`);
	});

	it("offers Resume above the box for an agent of this app whose session ended, and runs the one Resume (#3407)", async () => {
		runsHere("exited");
		shows();
		fireEvent.click(screen.getByRole("button", { name: t("common.resumeContinue") }));
		await waitFor(() => expect(resume).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ id: "agent-helper" })));
		for (const state of ["working", "unknown", "waiting"] as const) {
			cleanup();
			runsHere(state);
			shows();
			expect(screen.queryByRole("button", { name: t("common.resumeContinue") })).toBeNull();
		}
		// One its workspace says ended has nothing here to resume.
		cleanup();
		shows({ ...helper, state: "offline" });
		expect(line()).toBe(t("work.conversations.notRunning"));
	});

	it("says that the turn failed before the rest its backend put it to, beside Resume (#4550)", () => {
		runsHere("exited");
		useAgentAttention.setState({ restingSince: { "agent-helper": Date.now() - 180_000 }, restingAfterFailure: { "agent-helper": true } });
		shows();
		expect(line()?.startsWith(t("agents.chat.lifecycle.turn_failed"))).toBe(true);
		expect(screen.getByRole("button", { name: t("common.resumeContinue") })).toBeTruthy();
	});

	it("shows nothing while the agent rests, or for a person", () => {
		shows();
		expect(line()).toBeNull();
		cleanup();
		shows({ kind: "person", id: helper.id, name: "Bo", handle: "bo" });
		expect(line()).toBeNull();
	});

	it("reads an agent this app doesn't run as its workspace says", () => {
		shows({ ...helper, state: "working" });
		expect(line()).toBe(`${t("common.working")}·${compactDuration([[1, "minute"]])}`);
		cleanup();
		shows({ ...helper, state: "needs_owner" });
		expect(line()).toBe(t("agents.status.approvalRequired"));
		cleanup();
		shows({ ...helper, state: "offline" });
		expect(line()).toBe(t("work.conversations.notRunning"));
		// A workspace that says nothing of it has not said it can't be reached.
		cleanup();
		shows(helper);
		expect(line()).toBeNull();
	});

	it("shows quiet interim finding in place after a minute when the side pane is closed, falls back to activity age, and preserves wait across follow-ups", () => {
		const nowMs = Date.now();
		// Person sent M1 3 min ago and a follow-up 15 s ago inside the same long turn.
		said = [["prn-helper", 600], [viewer, 185], [viewer, 15]];
		pageProgress = { summary: "Found the timeout in retry loop; patching now.", updatedAtMs: nowMs - 20_000, activityAtMs: nowMs - 10_000 };
		runsHere("working");
		shows();
		expect(line()).toBe(
			`${t("common.working")}·${compactDuration([[3, "minute"]])}·Found the timeout in retry loop; patching now.`,
		);
		expect(document.querySelectorAll("[data-slot=work-quiet-progress]")).toHaveLength(1);

		// When the side pane is open, the conversation keeps its compact line instead of duplicating findings.
		cleanup();
		shows(undefined, undefined, true);
		expect(line()).toBe(`${t("common.working")}·${compactDuration([[3, "minute"]])}`);

		// Without a finding, reuses the existing activity row to show the last verified activity and its age.
		cleanup();
		const activityAtMs = nowMs - 90_000;
		pageProgress = { activityAtMs };
		shows();
		expect(line()).toBe(
			`${t("common.working")}·${compactDuration([[3, "minute"]])}·${t("work.backgroundWork.activeAgo", { age: formatRelativeAge(activityAtMs, Date.now()) })}`,
		);

		// A blocker surfaces immediately even inside the first minute.
		cleanup();
		said = [["prn-helper", 600], [viewer, 10]];
		pageProgress = { summary: "Still checking" };
		runsHere("blocked", { state: "blocked", blocked_kind: "permission", message: "Bash: git push" });
		shows(undefined, vi.fn());
		expect(document.querySelector("[data-slot=team-agent-now] [data-tone=attention]")).toBeTruthy();
		expect(line()).toContain(t("agents.status.approvalRequired"));
	});

	it("offers the sign-in to an agent that ended at it, and Resume once it is signed in (#4173)", () => {
		runsHere("exited");
		signIn.needed = { signIn: true, signedOut: true };
		resume.mockClear();
		const view = shows();
		expect(line()).toBe(`${t("agents.status.signedOut")}${t("agents.row.signInExit")}`);
		fireEvent.click(screen.getByRole("button", { name: t("agents.row.signInExit") }));
		expect(signIn.open).toHaveBeenCalledOnce();
		expect(resume).not.toHaveBeenCalled();
		// Its login may work all the same: both ways on, the sign-in first.
		signIn.needed = { signIn: true, signedOut: false };
		view.rerender(<TeamAgentNow listed={listed} />);
		expect(line()).toBe(`${t("agents.row.stoppedAtSignIn")}${t("agents.row.signInExit")}${t("common.resumeContinue")}`);
		signIn.needed = { signIn: false, signedOut: false };
		view.rerender(<TeamAgentNow listed={listed} />);
		expect(screen.getByRole("button", { name: t("common.resumeContinue") })).toBeTruthy();
		expect(screen.queryByRole("button", { name: t("agents.row.signInExit") })).toBeNull();
	});

	it("opens a signed-out Chat agent's sign-in itself, and a terminal agent's own terminal (#4173)", () => {
		const openWork = vi.fn();
		runsHere("signedOut");
		const act = () => fireEvent.click(screen.getByRole("button", { name: t("agents.row.signInExit") }));
		signIn.open.mockClear();
		shows(undefined, openWork);
		act();
		expect(openWork).toHaveBeenCalledExactlyOnceWith("signedOut");
		expect(signIn.open).not.toHaveBeenCalled();
		cleanup();
		useStore.setState({
			agents: [agentFixture({
				id: "agent-helper", sessionId: "session-helper",
				interactionProfile: { schemaVersion: 1, kind: "structured_protocol", backendProfileId: "local", interactionSessionId: "i-1" },
			})],
		});
		shows(undefined, openWork);
		act();
		expect(signIn.open).toHaveBeenCalledOnce();
		expect(openWork).toHaveBeenCalledOnce();
	});

	it("shows live waiting, working, failed, and exited states for an unlisted Chat agent (#5195)", () => {
		useStore.setState({
			agents: [],
			structuredAgentRuntimeTiers: {
				local: {
					"agent-helper": {
						agentId: "agent-helper",
						interactionSessionId: "i-headless",
						lifecycle: "running",
						activity: "waiting",
						attention: "approval_required",
						attentionId: "req-1",
						timelineEpoch: "timeline-1",
						turnCompletedSequence: "0",
					},
				},
			},
		});
		const view = render(<TeamAgentNow listed={listed} profile="local" />, {
			wrapper: inChannels({ ...helper, agentId: "agent-helper" }),
		});
		expect(line()).toBe(t("agents.status.approvalRequired"));

		act(() =>
			useStore.setState({
				structuredAgentRuntimeTiers: {
					local: {
						"agent-helper": {
							agentId: "agent-helper",
							interactionSessionId: "i-headless",
							lifecycle: "running",
							activity: "working",
							attention: "none",
							timelineEpoch: "timeline-1",
							turnCompletedSequence: "0",
						},
					},
				},
			}),
		);
		expect(line()).toContain(t("common.working"));

		act(() =>
			useStore.setState({
				structuredAgentRuntimeTiers: {
					local: {
						"agent-helper": {
							agentId: "agent-helper",
							interactionSessionId: "i-headless",
							lifecycle: "running",
							activity: "waiting",
							attention: "error",
							attentionId: "fail-1",
							timelineEpoch: "timeline-1",
							turnCompletedSequence: "0",
						},
					},
				},
			}),
		);
		expect(line()).toContain(t("agents.chat.lifecycle.turn_failed"));

		act(() =>
			useStore.setState({
				structuredAgentRuntimeTiers: {
					local: {
						"agent-helper": {
							agentId: "agent-helper",
							interactionSessionId: "i-headless",
							lifecycle: "exited",
							activity: "waiting",
							attention: "none",
							timelineEpoch: "timeline-1",
							turnCompletedSequence: "0",
						},
					},
				},
			}),
		);
		expect(line()).toBe(t("work.conversations.notRunning"));
		view.unmount();

		// A departed partner (`here === false`) ignores stale backend chat activity.
		const gone = render(<TeamAgentNow listed={listed} profile="local" departed />, {
			wrapper: inChannels({ ...helper, agentId: "agent-helper" }),
		});
		expect(line()).toBeNull();
		gone.unmount();
	});

	it("isolates a same-id unlisted Chat agent on another backend from a listed local agent (#5195)", () => {
		runsHere("exited");
		useStore.setState({
			structuredAgentRuntimeTiers: {
				"ssh-box": {
					"agent-helper": {
						agentId: "agent-helper",
						interactionSessionId: "i-remote",
						lifecycle: "running",
						activity: "waiting",
						attention: "approval_required",
						attentionId: "req-remote",
						timelineEpoch: "timeline-1",
						turnCompletedSequence: "0",
					},
				},
			},
		});
		const view = render(<TeamAgentNow listed={listed} profile="ssh-box" />, {
			wrapper: inChannels({ ...helper, agentId: "agent-helper" }),
		});
		expect(line()).toBe(t("agents.status.approvalRequired"));
		expect(screen.queryByRole("button", { name: t("common.resumeContinue") })).toBeNull();
		view.unmount();
	});

	it("shows a quiet heavy-command turn wait line with elapsed minutes and program name (#4860)", () => {
		const previous = currentLang();
		setLang("en");
		try {
			runsHere("working");
			useAgentAttention.setState({
				heavyTurnWaits: {
					"agent-helper": { program: "cargo", ahead: 1, sinceMs: Date.now() - 2 * 60_000 },
				},
			});
			shows();
			expect(line()).toBe("Waits for 1 other heavy command, 2\u00A0min so far · cargo");
			expect(document.querySelector("[data-slot=work-heavy-turn-wait]")).toBeTruthy();
		} finally {
			useAgentAttention.setState({ heavyTurnWaits: {} });
			setLang(previous);
		}
	});
});
