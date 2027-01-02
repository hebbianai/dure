// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { noChoices, organizeWorkRows } from "@/lib/work/workSections";
import { agentRecoveryText } from "@/components/agents/AgentRow";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { NeedsPerson } from "@/lib/agents/needsPerson";
import { currentLang, ensureLangLoaded, setLang, t } from "@/lib/i18n";
import { restingText } from "@/lib/agents/restingWords";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import { unbrokenMomentIn } from "@/lib/ui/clockMoment";
import { clockTimeLabel } from "@/lib/ui/clockTime";
import { compactDuration } from "@/lib/ui/moment";
import type { FailedStart } from "@/lib/work/failedStart";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { useWorkListViewStore } from "@/lib/work/workListViewStore";
import { useStore } from "@/store";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

const listed = vi.hoisted(() => ({
	rows: [] as WorkRow[],
	resume: vi.fn(() => Promise.resolve()),
	needs: new Map<string, NeedsPerson>(),
	stopped: new Set<string>(),
}));
vi.mock("@/lib/work/workTurnReads", async (original) => ({
	...(await original<typeof import("@/lib/work/workTurnReads")>()),
	turnWasStopped: (key: string) => listed.stopped.has(key),
}));
vi.mock("@/components/agents/useNeedsPerson", () => ({ useNeedsPerson: () => listed.needs }));
vi.mock("@/components/sessions/useEndedSessionRecovery", () => ({ resumeEndedAgent: listed.resume }));
vi.mock("@/components/work/useWorkConversations", () => ({
	useWorkConversations: () => ({
		choices: noChoices,
		...organizeWorkRows({ rows: listed.rows, every: listed.rows }, noChoices),
		every: listed.rows,
		selected: undefined,
	}),
	useRowName: (row: WorkRow | undefined) => row?.key ?? "",
}));

import { WorkConversationList } from "@/components/work/WorkConversationList";
import { WORK_ROW_HOVER_DELAY_MS } from "@/components/work/WorkRowHoverCard";

afterEach(() => {
	cleanup();
	useAgentAttention.setState({ displayStates: {}, recoveryLimits: {}, recoveryWaits: {}, recoveryResumesOn: {}, switchingAccount: {} });
	useStore.setState({ accounts: [] });
	listed.needs.clear();
	listed.stopped.clear();
});

/** A row's button, by the words it shows. */
const named = (key: string) => screen.getByText(key).closest("button") as HTMLButtonElement;

/** The same row for one of the app's agents, whose session is in `state`. */
function agentRow(key: string, unread: number, state: AgentDisplayState): WorkRow {
	useAgentAttention.setState((current) => ({ displayStates: { ...current.displayStates, [key]: state } }));
	return {
		...row(key, unread),
		agent: {
			id: key,
			profile: "local",
			managed: false,
			leads: false,
			needsPerson: false,
			session: "live",
			app: agentFixture({ id: key, provider: "claude" }),
		},
	};
}

/** The tone of the dot on a row's mark; undefined when it has none. */
const dotTone = (key: string) => named(key).querySelector<HTMLElement>("[data-agent-tone]")?.dataset.agentTone;

function row(key: string, unread: number, extra: Partial<DirectConversation> = {}, waits = unread > 0): WorkRow {
	return {
		key,
		waits,
		atMs: 1_000,
		direct: {
			key,
			conversation: key,
			kind: "dm",
			with: [{ principal: "agent", kind: "agent", agentId: key, name: key }],
			newest: { seq: 4, atMs: 1_000, author: "agent", text: `${key} says`, files: 0 },
			unread,
			lastReadSeq: 4 - unread,
			source: { profile: "local" },
			notSent: false,
			...extra,
		},
	};
}

it("shows the logo of an agent this app doesn't list once its backend names its provider (#3622)", () => {
	const party = { principal: "agent", kind: "agent", agentId: "told", name: "told" } as const;
	listed.rows = [row("told", 0, { with: [{ ...party, provider: "claude" }] }), row("untold", 0), agentRow("own", 0, "waiting")];
	render(<WorkConversationList />);
	const logo = (key: string) => named(key).querySelector<HTMLElement>("[data-provider]")?.dataset.provider;
	expect([logo("told"), logo("own"), logo("untold")]).toEqual(["claude", "claude", undefined]);
});

describe("the account on a Work row (#3901)", () => {
	/** The agent's row on the login registered under its folder's name, which
	 * this computer's account "Work" uses. */
	function onWork(key: string, state: AgentDisplayState, patch: Partial<Agent> = {}): WorkRow {
		useStore.setState({
			accounts: [
				{ id: "acc-work", provider: "claude", name: "Work", dir: "/home/me/.dure/accounts/claude-work" },
				{ id: "acc-spare", provider: "claude", name: "Spare", dir: "/home/me/.dure/accounts/claude-spare" },
			],
		});
		const current = agentRow(key, 0, state);
		return {
			...current,
			agent: { ...current.agent!, app: agentFixture({ id: key, provider: "claude", credentialId: "claude-work", ...patch }) },
		};
	}
	const account = (key: string) => named(key).querySelector<HTMLElement>("[data-slot='work-row-account']");
	/** Whether the row draws its account in the accent of what waits for the person. */
	const accented = (key: string) => {
		const label = account(key)?.firstElementChild;
		const classes = label?.className.split(/\s+/) ?? [];
		expect(classes.includes("text-status-warn")).toBe(!classes.includes("text-muted-foreground"));
		return classes.includes("text-status-warn");
	};
	const queued = (patch: object = {}) => ({
		runtimeBinding: managedBindingFixture(),
		pendingCredentialSwitch: {
			targetCredentialId: "acc-spare",
			sourceCredentialId: "claude-work",
			...patch,
		} as Agent["pendingCredentialSwitch"],
	});
	const RESET = Date.now() + 3_600_000;

	it("names no account by default", () => {
		listed.rows = [onWork("review", "working"), onWork("rests", "waiting"), onWork("failed", "error")];
		render(<WorkConversationList />);
		for (const key of ["review", "rests", "failed"]) {
			expect(account(key)).toBeNull();
			expect(named(key).textContent).not.toContain("Work");
			expect(named(key).textContent).not.toContain("claude-work");
		}
	});

	it("names it by its label at its usage limit: in the accent when the limit stopped it, quietly while it waits for the reset", () => {
		listed.rows = [onWork("stopped", "error"), onWork("waits", "error")];
		useAgentAttention.setState({
			recoveryLimits: {
				stopped: {
					agentId: "stopped",
					terminalEpoch: "terminal-1",
					attentionId: "attention-1",
					resetsAtMs: RESET,
				},
			},
			recoveryWaits: { waits: RESET },
		});
		render(<WorkConversationList />);
		expect(account("stopped")?.textContent).toBe("Work");
		expect(named("stopped").textContent).toContain(`Work · ${agentRecoveryText({ limitResetsAtMs: RESET })}`);
		expect(accented("stopped")).toBe(true);
		expect(account("waits")?.textContent).toBe("Work");
		expect(named("waits").textContent).toContain(`Work · ${agentRecoveryText({ continuesAtMs: RESET })}`);
		expect(accented("waits")).toBe(false);
	});

	it("names it by its label when it is signed out", () => {
		listed.rows = [onWork("out", "signedOut"), onWork("left", "exited")];
		listed.needs.set("left", { reason: "unexpected_exit", signIn: true });
		render(<WorkConversationList />);
		for (const key of ["out", "left"]) {
			expect(account(key)?.textContent).toBe("Work");
			expect(named(key).textContent).toContain(`Work · ${t("agents.status.signedOut")}`);
			expect(accented(key)).toBe(true);
		}
	});

	it("names the account a pending switch moves it to, and its own while recovery moves it", () => {
		listed.rows = [onWork("queued", "working", queued()), onWork("moving", "connecting")];
		useAgentAttention.setState({ switchingAccount: { moving: true } });
		render(<WorkConversationList />);
		expect(account("queued")?.textContent).toBe(t("agents.account.switchTarget", { name: "Spare" }));
		expect(named("queued").textContent).toContain(t("agents.account.switchAfterTurn", { name: "Spare" }));
		expect(account("moving")?.textContent).toBe("Work");
		expect(named("moving").textContent).toContain(`Work · ${t("agents.row.switchingAccount")}`);
		// Both go on by themselves.
		expect(accented("queued")).toBe(false);
		expect(accented("moving")).toBe(false);
	});

	it("names the account a failed switch left it on, in the accent, never that the switch still waits", () => {
		listed.rows = [onWork("stuck", "working", queued({ lastError: "no such login" }))];
		render(<WorkConversationList />);
		expect(account("stuck")?.textContent).toBe("Work");
		expect(named("stuck").textContent).toContain(t("agents.account.scheduleSwitchFailed", { error: "no such login" }));
		expect(named("stuck").textContent).not.toContain(t("agents.account.switchAfterTurn", { name: "Spare" }));
		expect(accented("stuck")).toBe(true);
	});

	it("names a login no account lists by what its registration says, its provider's own as Default, and none it can't name", () => {
		listed.rows = [
			onWork("unlisted", "signedOut", { credentialId: "claude-team" }),
			onWork("opaque", "signedOut", { credentialId: "0f3a9c" }),
			onWork("own", "signedOut", { credentialId: undefined, executionProfile: { kind: "provider_default" } }),
			onWork("unknown", "signedOut", { credentialId: undefined }),
		];
		render(<WorkConversationList />);
		// Never the bare ID.
		expect(account("unlisted")?.textContent).toBe("team");
		expect(account("opaque")?.textContent).toBe(t("agents.account.unnamedLogin"));
		expect(account("own")?.textContent).toBe(t("common.default"));
		// Unknown is not the default: its hover card names none either.
		expect(account("unknown")).toBeNull();
	});

	// jsdom lays nothing out, so this pins the rule the layout follows; the
	// widths themselves are measured in a browser (see the pull request).
	it("never cuts the name short to make room for the account: the account takes only the room the name leaves", () => {
		listed.rows = [onWork("a-long-name-that-fills-its-row", "signedOut"), onWork("plain", "working")];
		render(<WorkConversationList />);
		const name = (key: string) => named(key).querySelector<HTMLElement>("[data-slot='work-row-name']")!;
		const classes = (element: Element) => element.className.split(/\s+/);
		// Beside an account the name has its own width and gives none of it up.
		expect(name("a-long-name-that-fills-its-row").textContent).toBe("a-long-name-that-fills-its-row");
		expect(classes(name("a-long-name-that-fills-its-row"))).not.toContain("flex-1");
		// The account's box has no width of its own (a size container that
		// starts from nothing), cancels the gap before it, and grows into what
		// is left; its label is the part that is cut, and shows only once the
		// box has room for a few letters.
		const box = account("a-long-name-that-fills-its-row")!;
		expect(name("a-long-name-that-fills-its-row").nextElementSibling).toBe(box);
		expect(classes(box)).toEqual(expect.arrayContaining(["@container", "flex-1", "min-w-0", "-ml-1.5"]));
		expect(classes(box.firstElementChild!)).toEqual(
			expect.arrayContaining(["hidden", "truncate", "@min-[3rem]:block"]),
		);
		// Without an account the name has the whole row, as before.
		expect(classes(name("plain"))).toContain("flex-1");
	});
});

describe("the Work list's rows (#2970)", () => {
	it("gives a question priority in a compact row without counting it as unread", () => {
		listed.rows = [row("asks", 2, { asking: 3 }, true), row("read", 2)];
		useWorkListViewStore.setState({ showPreviews: false });
		try {
			render(<WorkConversationList />);
			expect(named("asks").textContent).toContain(t("work.questions.many", { count: 3 }));
			expect(named("asks").textContent).not.toContain(t("work.conversations.unread", { count: 2 }));
			expect(named("read").textContent).toContain(t("work.conversations.unread", { count: 2 }));
		} finally {
			act(() => useWorkListViewStore.setState({ showPreviews: true }));
		}
	});

	it("shows how many words are unread under the time from two up, and says it in words", () => {
		listed.rows = [row("one", 1), row("three", 3), row("asks", 0, { asking: 1 }, true), row("read", 0)];
		render(<WorkConversationList />);
		expect(named("one").textContent).toContain(t("work.conversations.unread", { count: 1 }));
		expect(named("three").textContent).toContain(t("work.conversations.unread", { count: 3 }));
		expect(named("three").querySelector("[aria-hidden='true'].bg-status-warn")?.textContent).toBe("3");
		// One unread has one orange sign, the dot on the row's mark.
		expect(named("one").querySelector(".bg-status-warn")).toBeNull();
		expect(dotTone("one")).toBe("attention");
		expect(named("asks").textContent).toContain(t("work.questions.one"));
		expect(named("one").textContent).not.toContain(t("work.questions.one"));
		// A row that waits for an answer has its own mark, and no unread one.
		for (const key of ["asks", "read"]) {
			expect(named(key).querySelector(".bg-status-warn")).toBeNull();
			expect(named(key).textContent).not.toContain(t("work.conversations.unread", { count: 0 }));
		}
	});
});

describe("a Work row whose agent never started (#3532)", () => {
	afterEach(() => useFailedStarts.setState(useFailedStarts.getInitialState(), true));

	it("says so in place of the newest words, never as running, and tries again from the row", () => {
		const retry = vi.fn(async () => {});
		listed.rows = [{ ...row("lost", 0), waits: true, startWaits: true }, row("fine", 0)];
		useFailedStarts.setState({ starts: new Map([["lost", {} as FailedStart]]), retry });
		render(<WorkConversationList />);
		const button = screen.getByText(t("work.conversations.notStartedMessageWaits")).closest("button") as HTMLButtonElement;
		expect(button.textContent).toContain("lost");
		expect(button.querySelector<HTMLElement>("[data-agent-tone]")?.dataset.agentTone).toBe("attention");
		expect(screen.queryByText("lost says")).toBeNull();
		expect(dotTone("fine")).toBeUndefined();
		fireEvent.click(screen.getByRole("button", { name: t("common.retry") }));
		expect(retry).toHaveBeenCalledExactlyOnceWith("lost", "local");
	});

	it("names the sign-in a child waits for, not a message or a bare failure", () => {
		listed.rows = [{ key: "login", child: { agentId: "login", name: "review", profile: "local" }, waits: true, startWaits: true }];
		useFailedStarts.setState({ starts: new Map([["login", { onlyRemove: true } as FailedStart]]) });
		render(<WorkConversationList />);
		expect(screen.getByText(t("agents.row.signInExit"))).toBeTruthy();
		expect(screen.queryByText(t("work.conversations.notStarted"))).toBeNull();
		expect(screen.queryByText(t("work.conversations.notStartedMessageWaits"))).toBeNull();
	});

	it("says it waits for the person's answer about its folder (#3460)", () => {
		listed.rows = [{ ...row("held", 0), waits: true, startWaits: true }, row("fine", 0)];
		useFailedStarts.setState({ waits: new Map([["held", { agentId: "held", name: "held" }]]) });
		render(<WorkConversationList />);
		const button = screen.getByText(t("work.conversations.folderWaits")).closest("button") as HTMLButtonElement;
		expect(button.textContent).toContain("held");
		expect(button.querySelector<HTMLElement>("[data-agent-tone]")?.dataset.agentTone).toBe("attention");
		expect(screen.queryByText("held says")).toBeNull();
		expect(screen.queryByRole("button", { name: t("common.retry") })).toBeNull();
	});

	it("says that its folder wasn't trusted, without a sign that it waits (#4391)", () => {
		listed.rows = [row("declined", 0), row("lost", 0)];
		const ended = { onlyRemove: true } as FailedStart;
		useFailedStarts.setState({ starts: new Map([["declined", { ...ended, folderDeclined: true }], ["lost", ended]]) });
		render(<WorkConversationList />);
		const words = screen.getByText(t("agents.startFailure.folderNotTrusted"));
		expect(words.classList.contains("truncate")).toBe(false);
		expect(words.classList.contains("text-muted-foreground")).toBe(true);
		const button = words.closest("button") as HTMLButtonElement;
		expect(button.textContent).toContain("declined");
		expect(button.querySelector<HTMLElement>("[data-agent-tone]")?.dataset.agentTone).toBe("neutral");
		expect(screen.getByText(t("work.conversations.notStarted")).closest("button")?.textContent).toContain("lost");
	});

	it("says no message waits once nothing can go on with it", () => {
		listed.rows = [row("lost", 0)];
		useFailedStarts.setState({ starts: new Map([["lost", { onlyRemove: true } as FailedStart]]) });
		render(<WorkConversationList />);
		const button = screen.getByText(t("work.conversations.notStarted")).closest("button") as HTMLButtonElement;
		expect(button.querySelector<HTMLElement>("[data-agent-tone]")?.dataset.agentTone).toBe("neutral");
		expect(screen.queryByRole("button", { name: t("common.retry") })).toBeNull();
	});
});

describe("a Work row whose agent works (#2651)", () => {
	const MINUTE = 60_000;
	/** The row's words, under its name. */
	const words = (key: string) => screen.getByText(key).closest("button")?.querySelector(".text-meta.flex-1")?.textContent;
	/** The person wrote last, `agoMs` ago. */
	const asked = (agoMs: number): Partial<DirectConversation> => ({
		newest: { seq: 4, atMs: Date.now() - agoMs, author: "me", text: "do it", files: 0 },
	});
	/** The app runs the agents of these rows; the Host showed the turn of
	 * each `turnAgoMs` ago, through a live stream. */
	function runsHere(keys: readonly string[], turnAgoMs: number, quiet = false) {
		const session = (key: string) => `session-${key}`;
		const runtime = {
			terminalEpoch: "terminal-1",
			lifecycle: "running",
			activity: "working",
			attention: "none",
			...(quiet ? { progress: { progress_unconfirmed: true } } : {}),
		} as HmuxAgentRuntimeState;
		useStore.setState({
			agents: keys.map((key) => agentFixture({ id: key, sessionId: session(key) })),
			agentActivity: {},
			sessionActivity: Object.fromEntries(keys.map((key) => [session(key), { text: "", at: Date.now() - turnAgoMs }])),
			sessionAgentRuntimeState: Object.fromEntries(keys.map((key) => [session(key), runtime])),
			sessionAgentRuntimeObservers: Object.fromEntries(keys.map((key) => [session(key), { stream: "terminal-1" }])),
		});
	}

	it("shows a working dot during manual compaction without starting a turn", () => {
		runsHere(["manual"], 12 * MINUTE);
		const runtime = useStore.getState().sessionAgentRuntimeState["session-manual"]!;
		useStore.setState({ sessionAgentRuntimeState: {
			"session-manual": { ...runtime, activity: "waiting", compactingSinceUnixMs: Date.now() },
		} });
		listed.rows = [agentRow("manual", 0, "waiting")];
		render(<WorkConversationList />);
		expect(words("manual")).toBe(t("common.compacting"));
		expect(screen.getByText("manual").closest("button")?.querySelector("[data-agent-tone]")?.getAttribute("data-agent-tone")).toBe("live");
		expect(useAgentAttention.getState().displayStates.manual).toBe("waiting");
	});

	it("dates the working row from this compaction", () => {
		runsHere(["busy"], 12 * MINUTE);
		const runtime = useStore.getState().sessionAgentRuntimeState["session-busy"]!;
		useStore.setState({ sessionAgentRuntimeState: {
			"session-busy": { ...runtime, compactingSinceUnixMs: Date.now() - 2 * MINUTE },
		} });
		listed.rows = [agentRow("busy", 0, "working")];
		render(<WorkConversationList />);
		expect(words("busy")).toBe(`${t("common.compacting")} · ${compactDuration([[2, "minute"]])}`);
	});

	it("says so in place of its newest words, with how long the person's message waits", () => {
		runsHere(["busy"], 3 * MINUTE);
		listed.rows = [{ ...agentRow("busy", 0, "working"), direct: { ...row("busy", 0).direct, ...asked(12 * MINUTE + 5_000) } as DirectConversation }];
		render(<WorkConversationList />);
		expect(words("busy")).toBe(`${t("common.working")} · ${compactDuration([[12, "minute"]])}`);
	});

	it("says only that it works in the first minute, and counts from its running turn once it wrote back", () => {
		runsHere(["busy", "wrote"], 34 * MINUTE);
		listed.rows = [
			{ ...agentRow("busy", 0, "working"), direct: { ...row("busy", 0).direct, ...asked(20_000) } as DirectConversation },
			agentRow("wrote", 0, "working"),
		];
		render(<WorkConversationList />);
		expect(words("busy")).toBe(t("common.working"));
		expect(words("wrote")).toBe(`${t("common.working")} · ${compactDuration([[34, "minute"]])}`);
	});

	it("dates a Chat shell from its own conversation even when its old terminal is compacting", () => {
		runsHere(["chat"], 90 * MINUTE);
		const reading = {
			agentId: "chat", interactionSessionId: "i", lifecycle: "running", activity: "working",
			attention: "none", timelineEpoch: "t", turnCompletedSequence: "0",
			quietSinceUnixMs: Date.now() - 65 * MINUTE - 5_000,
		} as const;
		const old = useStore.getState().sessionAgentRuntimeState["session-chat"]!;
		useStore.setState(({ agents }) => ({
			agents: agents.map((agent) => ({
				...agent,
				interactionProfile: { schemaVersion: 1, kind: "structured_protocol", backendProfileId: "here", interactionSessionId: "i" },
			})),
			sessionAgentRuntimeState: { "session-chat": { ...old, compactingSinceUnixMs: Date.now() } },
			structuredAgentRuntimeTiers: { here: { chat: reading } },
		}));
		listed.rows = [agentRow("chat", 0, "working")];
		render(<WorkConversationList />);
		expect(words("chat")).toBe(`${t("agents.progress.noOutput")} · ${compactDuration([[1, "hour"], [5, "minute"]])}`);
		act(() => useStore.setState({
			structuredAgentRuntimeTiers: { here: { chat: { ...reading, interactionSessionId: "other" } } },
			sessionAgentRuntimeState: { "session-chat": { ...old, quietSinceUnixMs: Date.now() - 90 * MINUTE } },
		}));
		expect(words("chat")).not.toContain(t("agents.progress.noOutput"));
	});

	it("dates a silent foreground turn from the Host's quiet interval without provider progress", () => {
		runsHere(["busy"], 90 * MINUTE);
		const runtime = useStore.getState().sessionAgentRuntimeState["session-busy"]!;
		useStore.setState({ sessionAgentRuntimeState: {
			"session-busy": { ...runtime, quietSinceUnixMs: Date.now() - 65 * MINUTE - 5_000 },
		} });
		listed.rows = [agentRow("busy", 0, "working")];
		render(<WorkConversationList />);
		expect(words("busy")).toBe(`${t("agents.progress.noOutput")} · ${compactDuration([[1, "hour"], [5, "minute"]])}`);
		const warning = screen.getByTitle(t("agents.progress.noOutputDescription"));
		expect(warning.classList.contains("text-status-warn")).toBe(true);
	});

	it("says its Host has had no sign of activity for long, in the pane's own words", () => {
		runsHere(["wrote"], 34 * MINUTE, true);
		listed.rows = [agentRow("wrote", 0, "working")];
		render(<WorkConversationList />);
		expect(words("wrote")).toBe(`${t("agents.progress.unconfirmed")} · ${compactDuration([[34, "minute"]])}`);
	});

	it("keeps the newest words while they wait for the person, at rest, and for a wait its mark names", () => {
		runsHere(["unread", "rests", "approval"], 3 * MINUTE);
		listed.rows = [
			agentRow("unread", 1, "working"),
			agentRow("rests", 0, "waiting"),
			agentRow("approval", 0, "blocked"),
		];
		render(<WorkConversationList />);
		for (const key of ["unread", "rests", "approval"]) expect(words(key)).toBe(`${key} says`);
	});

	it("says why its agent stopped, or when it continues, until it works again (#4550)", () => {
		const now = Date.now();
		runsHere(["failed", "limited", "continues", "moves", "asks", "lost"], 3 * MINUTE);
		useStore.setState(({ sessionAgentRuntimeState: sessions }) => ({
			sessionAgentRuntimeState: Object.fromEntries(
				Object.entries(sessions).map(([id, runtime]) => [id, { ...runtime, attention: "error", attentionSinceUnixMs: now }]),
			) as typeof sessions,
		}));
		listed.rows = [
			agentRow("failed", 1, "error"),
			agentRow("limited", 0, "error"),
			agentRow("continues", 0, "waiting"),
			agentRow("moves", 0, "connecting"),
			agentRow("asks", 0, "error"),
			agentRow("lost", 0, "error"),
		];
		listed.rows = listed.rows.map((each) =>
			each.key === "asks"
				? { ...each, direct: { ...each.direct, asking: 1 } as DirectConversation }
				: each.key === "lost"
					? { ...each, waits: true, direct: { ...each.direct, messagesUnconfirmed: true } as DirectConversation }
					: each,
		);
		useAgentAttention.setState({
			recoveryLimits: {
				limited: {
					agentId: "limited",
					terminalEpoch: "terminal-1",
					attentionId: "attention-1",
					resetsAtMs: now + 60 * MINUTE,
				},
			},
			recoveryWaits: { continues: now + 60 * MINUTE },
			switchingAccount: { moves: true },
		});
		// Whatever was read of its last turn, what its agent does now comes first.
		listed.stopped.add("limited").add("continues").add("moves");
		render(<WorkConversationList />);
		const resets = clockTimeLabel(now + 60 * MINUTE, currentLang(), now);
		expect(words("failed")).toBe(t("agents.chat.lifecycle.turn_failed"));
		expect(words("limited")).toBe(t("agents.row.limitReached", { time: resets }));
		expect(words("continues")).toBe(t("agents.row.continuesAt", { time: resets }));
		// At another provider's earlier reset it goes on there (#2857), and no
		// line end splits the time.
		act(() => useAgentAttention.setState({ recoveryResumesOn: { continues: "codex" } }));
		expect(words("continues")).toBe(
			t("agents.row.continuesOn", { to: "Codex", time: unbrokenMomentIn(currentLang(), now + 60 * MINUTE, now) }),
		);
		expect(words("moves")).toBe(t("agents.row.switchingAccount"));
		expect(words("asks")).toBe(t("work.questions.one"));
		// Nobody knows whether it has the person's message (#4301): the row
		// says that, and a screen reader still hears why it stopped.
		expect(words("lost")).toBe(t("work.conversations.deliveryUnconfirmed"));
		expect(screen.getByText("lost").closest("button")?.textContent).toContain(`, ${t("agents.chat.lifecycle.turn_failed")}`);
		act(() => useAgentAttention.setState((state) => ({ displayStates: { ...state.displayStates, failed: "waiting" } })));
		expect(words("failed")).toBe("failed says");
	});

	it("gives the reason its agent stopped for in a few words, where that says more than that it failed (#4550)", () => {
		runsHere(["unknown", "limit", "chat"], 3 * MINUTE);
		const why = { unknown: "provider_error", limit: "usage_limit" } as const;
		useStore.setState(({ sessionAgentRuntimeState: sessions }) => ({
			sessionAgentRuntimeState: Object.fromEntries(
				Object.entries(why).map(([key, turnFailure]) => [`session-${key}`, { ...sessions[`session-${key}`], attention: "error", turnFailure }]),
			) as typeof sessions,
			agents: useStore.getState().agents.map((agent) =>
				agent.id === "chat"
					? { ...agent, interactionProfile: { schemaVersion: 1, kind: "structured_protocol", backendProfileId: "here", interactionSessionId: "i" } }
					: agent,
			),
			structuredAgentRuntimeTiers: {
				here: {
					chat: {
						agentId: "chat",
						interactionSessionId: "i",
						lifecycle: "running",
						activity: "waiting",
						attention: "error",
						timelineEpoch: "t",
						turnCompletedSequence: "1",
						turnFailure: {
							reason: "provider_error",
							cause: { error: "overloaded", status: 529, words: null, requiredRuntimeVersion: null },
						},
					},
				},
			},
		}));
		listed.rows = [agentRow("unknown", 0, "error"), agentRow("limit", 0, "error"), agentRow("chat", 0, "error")];
		render(<WorkConversationList />);
		expect(words("unknown")).toBe(t("agents.chat.lifecycle.turn_failed"));
		expect(words("limit")).toBe(t("work.conversations.failed.usageLimit"));
		expect(words("chat")).toBe(t("work.conversations.failed.unavailable"));
		// A limit waits for the person; red stays with real failures.
		const tone = (key: string) =>
			screen.getByText(key).closest("button")?.querySelector<HTMLElement>("[data-agent-tone]")?.dataset.agentTone;
		expect([tone("unknown"), tone("limit"), tone("chat")]).toEqual(["danger", "attention", "danger"]);
	});

	it("marks no failure where nobody knows whether the agent has the message of the turn that ended (#4817)", () => {
		const errors = { lost: "agent_conversation_turn_unconfirmed", refused: null, failed: null, unavailable: "overloaded" };
		const keys = Object.keys(errors) as (keyof typeof errors)[];
		runsHere(keys, 3 * MINUTE);
		useStore.setState({
			agents: useStore.getState().agents.map((agent) => ({
				...agent,
				interactionProfile: { schemaVersion: 1, kind: "structured_protocol", backendProfileId: "here", interactionSessionId: agent.id },
			})),
			structuredAgentRuntimeTiers: {
				here: Object.fromEntries(
					keys.map((key) => [
						key,
						{
							agentId: key,
							interactionSessionId: key,
							lifecycle: "running" as const,
							activity: "waiting" as const,
							attention: "error" as const,
							timelineEpoch: "t",
							turnCompletedSequence: "1",
							turnFailure: {
								reason: "provider_error" as const,
								...(errors[key] && { cause: { error: errors[key], status: null, words: null, requiredRuntimeVersion: null } }),
							},
						},
					]),
				),
			},
		});
		// An earlier message of the last two is the one nobody confirmed: the
		// turn that ended is another one, and it failed.
		listed.rows = keys.map((key) => {
			const made = agentRow(key, 0, "error");
			return key === "refused"
				? made
				: { ...made, waits: true, direct: { ...made.direct, messagesUnconfirmed: true } as DirectConversation };
		});
		render(<WorkConversationList />);
		const button = (key: string) => screen.getByText(key).closest("button");
		const failed = t("agents.chat.lifecycle.turn_failed");
		const tone = (key: string) => button(key)?.querySelector("[data-agent-tone]")?.getAttribute("data-agent-tone");
		expect(words("lost")).toBe(t("work.conversations.deliveryUnconfirmed"));
		expect(button("lost")?.textContent).not.toContain(failed);
		expect(tone("lost")).not.toBe("danger");
		expect(words("refused")).toBe(failed);
		expect(tone("refused")).toBe("danger");
		for (const key of ["failed", "unavailable"]) {
			expect(words(key)).toBe(t("work.conversations.deliveryUnconfirmed"));
			expect(tone(key), key).toBe("danger");
		}
		expect(button("failed")?.textContent).toContain(`, ${failed}`);
	});

	it("keeps them for an agent this app doesn't run", () => {
		useStore.setState({ agents: [] });
		listed.rows = [agentRow("elsewhere", 0, "working")];
		render(<WorkConversationList />);
		expect(words("elsewhere")).toBe("elsewhere says");
	});
});

describe("a Work row whose agent isn't running (#3407)", () => {
	afterEach(() => {
		useBackendCompatibilityStore.setState({ backends: [] });
		useAgentAttention.setState({ restingSince: {} });
	});
	/** The row's words, under its name. */
	const words = (key: string) => screen.getByText(key).closest("button")?.querySelector(".text-meta.flex-1")?.textContent;
	/** The person wrote last. */
	const mine: Partial<DirectConversation> = {
		newest: { seq: 4, atMs: 1_000, author: "me", text: "do it", files: 0 },
	};
	/** The app runs these rows' agents, each in `state`, on this computer
	 * unless a `profile` names a server. */
	function rows(
		entries: readonly [key: string, state: AgentDisplayState, unread: number, extra?: Partial<DirectConversation>, profile?: string][],
	) {
		useStore.setState({
			agents: entries.map(([key]) => agentFixture({ id: key, sessionId: `session-${key}` })),
			agentActivity: {},
			sessionActivity: {},
			sessionAgentRuntimeState: {},
			sessionAgentRuntimeObservers: {},
		});
		listed.rows = entries.map(([key, state, unread, extra, profile]) => {
			const made = agentRow(key, unread, state);
			return {
				...made,
				// Such a row waits for the person, as the list makes it, unless its agent is stopped.
				waits: made.waits || (extra?.messagesUnconfirmed === true && state !== "exited"),
				agent: { ...(made.agent as NonNullable<WorkRow["agent"]>), profile: profile ?? "local" },
				direct: { ...made.direct, ...extra } as DirectConversation,
			};
		});
	}
	/** Settings → Backends says the server of profile `profileId` is `kind`. */
	const server = (profileId: string, kind: "unreachable" | "gone" | "notPinned" | "current") =>
		({ profileId, remote: true, kind }) as unknown as BackendStatus;

	/** The row's accessible name. */
	const said = (key: string) => screen.getByText(key).closest("button")?.textContent ?? "";

	it("says it isn't running in place of the person's newest words, or of none, and that their message waits", () => {
		rows([
			["asked", "exited", 0, mine],
			["quiet", "exited", 0],
		]);
		listed.rows = listed.rows.map((each) => (each.key === "quiet" ? { ...each, direct: undefined } : each));
		render(<WorkConversationList />);
		expect(words("asked")).toBe(t("work.conversations.notRunningMessageWaits"));
		expect(words("quiet")).toBe(t("work.conversations.notRunning"));
	});

	it("says that one its backend put to rest rests and that the person's message waits, unless its provider exited on its own (#3928)", () => {
		rows([
			["rests", "exited", 0, mine],
			["crashed", "exited", 0, mine],
		]);
		useAgentAttention.setState({ restingSince: { rests: 5, crashed: 5 } });
		listed.needs.set("crashed", { reason: "unexpected_exit" });
		render(<WorkConversationList />);
		expect(words("rests")).toBe(t("work.conversations.restingMessageWaits"));
		expect(words("crashed")).toBe(t("work.conversations.unexpectedExitMessageWaits"));
	});

	it("says why an agent whose last turn was stopped stays, awake or at rest (#4436)", () => {
		const received = { ...mine, messagesReceived: true as const };
		rows([
			["idle", "waiting", 0, received],
			["rests", "exited", 0, received],
		]);
		useAgentAttention.setState({ restingSince: { rests: 5 } });
		listed.stopped.add("idle").add("rests");
		render(<WorkConversationList />);
		expect(words("idle")).toBe(t("work.conversations.stopped"));
		expect(words("rests")).toBe(t("work.conversations.stopped"));
		expect(said("rests")).toContain(restingText(5, Date.now()));
		// Nothing failed: its mark is a resting one's.
		expect(screen.getByText("rests").closest("li")?.querySelector("[data-agent-tone]")).toBeNull();
	});

	it("says that the turn failed for one put to rest after it, and still offers Resume (#4550)", () => {
		rows([["failed", "exited", 0, {}], ["limited", "exited", 0, {}], ["rests", "exited", 0, {}]]);
		useAgentAttention.setState({
			restingSince: { failed: 5, limited: 5, rests: 5 },
			restingAfterFailure: { failed: true, limited: "limit" },
		});
		render(<WorkConversationList />);
		expect(words("failed")).toBe(t("agents.chat.lifecycle.turn_failed"));
		expect(words("limited")).toBe(t("agents.status.limitReached"));
		expect(words("rests")).toBe("rests says");
		const failedRow = screen.getByText("failed").closest("li");
		expect(failedRow?.querySelector<HTMLElement>("[data-agent-tone]")?.dataset.agentTone).toBe("danger");
		const limitedRow = screen.getByText("limited").closest("li");
		expect(limitedRow?.querySelector<HTMLElement>("[data-agent-tone]")?.dataset.agentTone).toBe("attention");
		expect(dotTone("rests")).toBeUndefined();
		expect(screen.getAllByRole("button", { name: t("common.resumeContinue") })).toHaveLength(3);
	});

	it("says only that it isn't running once its agent received the message (#4436)", () => {
		const received = { ...mine, messagesReceived: true as const };
		rows([
			["ended", "exited", 0, received],
			["crashed", "exited", 0, received],
		]);
		listed.needs.set("crashed", { reason: "unexpected_exit" });
		render(<WorkConversationList />);
		expect(words("ended")).toBe(t("work.conversations.notRunning"));
		expect(words("crashed")).toBe(t("agents.row.unexpectedExit"));
	});

	it("says that delivery was not confirmed where nobody knows whether its agent has the message, running or not (#4301)", () => {
		const lost = { ...mine, messagesUnconfirmed: true as const };
		rows([
			["ended", "exited", 0, lost],
			["idle", "waiting", 0, lost],
			["busy", "working", 0, lost],
			["waiting", "exited", 0, mine],
		]);
		render(<WorkConversationList />);
		expect(words("ended")).toBe(t("work.conversations.deliveryUnconfirmed"));
		expect(words("idle")).toBe(t("work.conversations.deliveryUnconfirmed"));
		// A message that only waits says so as before.
		expect(words("waiting")).toBe(t("work.conversations.notRunningMessageWaits"));
		// No row says both, and a screen reader still hears that its agent isn't running.
		expect(said("ended")).not.toContain(t("work.conversations.notRunningMessageWaits"));
		expect(said("ended")).toContain(`, ${t("work.conversations.notRunning")}`);
		expect(said("idle")).not.toContain(t("work.conversations.notRunning"));
		// Nor does one whose agent works say both, and a screen reader still hears that it works.
		expect(words("busy")).toBe(t("work.conversations.deliveryUnconfirmed"));
		expect(said("busy")).toContain(`, ${t("common.working")}`);
	});

	it("says it for a screen reader on a row without its words", () => {
		rows([["ended", "exited", 0, { ...mine, messagesUnconfirmed: true as const }]]);
		act(() => useWorkListViewStore.setState({ showPreviews: false }));
		try {
			render(<WorkConversationList />);
			expect(words("ended")).toBeUndefined();
			expect(said("ended")).toContain(t("work.conversations.deliveryUnconfirmed"));
		} finally {
			act(() => useWorkListViewStore.setState({ showPreviews: true }));
		}
	});

	it("keeps authorship but drops the wait after a queue withdrawal", () => {
		const withdrawn = { ...mine, messagesWithdrawn: true as const };
		useBackendCompatibilityStore.setState({ backends: [server("studio", "unreachable")] });
		rows([
			["stopped", "exited", 0, withdrawn],
			["away", "unknown", 0, withdrawn, "studio"],
			["waiting", "exited", 0, mine],
		]);
		render(<WorkConversationList />);
		expect(words("stopped")).toBe(t("work.conversations.yours", { text: "do it" }));
		expect(said("stopped")).toContain(t("work.conversations.notRunning"));
		expect(words("away")).toBe(t("work.conversations.unreachable"));
		expect(words("waiting")).toBe(t("work.conversations.notRunningMessageWaits"));
	});

	it("says an agent whose provider exited on its own exited unexpectedly, and still offers Resume", () => {
		rows([
			["asked", "exited", 0, mine],
			["done", "exited", 0],
			["login", "exited", 0, mine],
		]);
		for (const key of ["asked", "done"]) listed.needs.set(key, { reason: "unexpected_exit" });
		// One that stopped at its sign-in screen is signed in again from the rail.
		listed.needs.set("login", { reason: "unexpected_exit", signIn: true });
		render(<WorkConversationList />);
		expect(words("asked")).toBe(t("work.conversations.unexpectedExitMessageWaits"));
		expect(words("done")).toBe("done says");
		expect(said("done")).toContain(t("agents.row.unexpectedExit"));
		expect(said("done")).not.toContain(t("work.conversations.notRunning"));
		expect(words("login")).toBe(t("work.conversations.notRunningMessageWaits"));
		expect(screen.getAllByRole("button", { name: t("common.resumeContinue") })).toHaveLength(3);
	});

	it("keeps an ended agent's own last words, and its row's name says it isn't running", () => {
		rows([["done", "exited", 0]]);
		render(<WorkConversationList />);
		expect(words("done")).toBe("done says");
		expect(said("done")).toContain(t("work.conversations.notRunning"));
	});

	it("names each unreachable server in the row, its accessible name and the full hover text", async () => {
		const long = `studio-${"west".repeat(18)}`;
		const list = directConversations();
		const read = vi.spyOn(list, "getState").mockReturnValue({
			...list.getState(),
			sources: [
				{ profile: "p2", server: long, state: "ready", notSent: [] },
				{ profile: "p1", server: "studio", state: "unreachable", notSent: [] },
			],
		});
		const language = currentLang();
		try {
			setLang("en");
			useBackendCompatibilityStore.setState({ backends: [server("p2", "unreachable")] });
			rows([
				["quiet", "unknown", 0, undefined, "p1"],
				["queued", "unknown", 0, mine, "p2"],
				["unread", "unknown", 1, undefined, "p1"],
			]);
			listed.rows = listed.rows.map((each) => each.key === "quiet" ? { ...each, direct: undefined } : each);
			render(<WorkConversationList />);
			expect(words("quiet")).toBe("Can't reach studio");
			const waits = `Can't reach ${long} · your message waits`;
			expect(words("queued")).toBe(waits);
			expect(words("unread")).toBe("unread says");
			expect(screen.getByRole("button", { name: /unread.*Can't reach studio/ })).toBeTruthy();
			const queued = screen.getByText("queued");
			fireEvent.pointerMove(queued, { pointerType: "mouse" });
			const card = await screen.findByText(waits, { selector: '[data-slot="work-row-hover-card"] *' });
			expect(card.classList.contains("truncate")).toBe(false);
			fireEvent.pointerLeave(queued);
			act(() => useWorkListViewStore.setState({ showPreviews: false }));
			expect(said("queued")).toContain(waits);
			await ensureLangLoaded("ko");
			act(() => setLang("ko"));
			expect(said("quiet")).toContain("studio에 연결할 수 없음");
			expect(said("queued")).toContain(`${long}에 연결할 수 없음 · 메시지가 기다리는 중`);
		} finally {
			read.mockRestore();
			act(() => {
				setLang(language);
				useWorkListViewStore.setState({ showPreviews: true });
			});
		}
	});

	it("says a server can't be reached where Settings says so, and never calls its agent ended", () => {
		useBackendCompatibilityStore.setState({
			backends: [server("studio", "unreachable"), server("gone", "gone"), server("unpinned", "notPinned"), server("up", "current")],
		});
		rows([
			["away", "unknown", 0, mine, "studio"],
			["away-gone", "unknown", 0, undefined, "gone"],
			["away-unpinned", "unknown", 0, undefined, "unpinned"],
			// Not seen yet: its server answers, or it runs on this computer.
			["unseen", "unknown", 0, mine, "up"],
			["unseen-here", "unknown", 0],
		]);
		render(<WorkConversationList />);
		expect(words("away")).toBe(t("work.conversations.unreachableMessageWaits"));
		for (const key of ["away-gone", "away-unpinned"]) expect(words(key)).toBe(t("work.conversations.unreachable"));
		for (const key of ["away", "away-gone", "away-unpinned"]) expect(said(key)).not.toContain(t("work.conversations.notRunning"));
		expect(words("unseen")).toBe(t("work.conversations.yours", { text: "do it" }));
		expect(words("unseen-here")).toBe("unseen-here says");
		for (const key of ["unseen", "unseen-here"]) expect(said(key)).not.toContain(t("work.conversations.unreachable"));
	});

	it("keeps the agent's own words while they wait for the person, and its row's name says the rest", () => {
		useBackendCompatibilityStore.setState({ backends: [server("studio", "unreachable")] });
		rows([
			["unread", "exited", 1],
			["asks", "exited", 0, { asking: 1 }],
			["unread-away", "unknown", 2, undefined, "studio"],
		]);
		render(<WorkConversationList />);
		for (const key of ["unread", "unread-away"]) expect(words(key)).toBe(`${key} says`);
		expect(words("asks")).toBe(t("work.questions.one"));
		for (const key of ["unread", "asks"]) expect(said(key)).toContain(t("work.conversations.notRunning"));
		expect(said("unread-away")).toContain(t("work.conversations.unreachable"));
	});

	it("offers Resume on the row and first in its menu, only while its agent isn't running, and runs the one Resume", async () => {
		useBackendCompatibilityStore.setState({ backends: [server("studio", "unreachable")] });
		rows([
			["asked", "exited", 0, mine],
			["done", "exited", 0],
			["busy", "working", 0],
			["away", "unknown", 0, mine, "studio"],
			["unseen", "unknown", 0],
		]);
		render(<WorkConversationList />);
		const resumeOf = (key: string) =>
			screen.getByText(key).closest("li")?.querySelector<HTMLButtonElement>(`button[aria-label="${t("common.resumeContinue")}"]`) ?? null;
		for (const key of ["busy", "away", "unseen"]) expect(resumeOf(key)).toBeNull();
		fireEvent.click(resumeOf("asked") as HTMLButtonElement);
		await waitFor(() => expect(listed.resume).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ id: "asked" })));
		fireEvent.contextMenu(screen.getByText("done"));
		const items = screen.getAllByRole("menuitem").map((item) => item.textContent?.trim());
		// It leads the whole menu, the agent's own entries included.
		expect(items.slice(0, 2)).toEqual([t("common.resumeContinue"), t("common.agentRename.menu")]);
		expect(items.filter((item) => item === t("common.resumeContinue"))).toHaveLength(1);
		fireEvent.click(screen.getAllByRole("menuitem")[0] as HTMLElement);
		await waitFor(() => expect(listed.resume).toHaveBeenLastCalledWith(expect.objectContaining({ id: "done" })));
		expect(listed.resume).toHaveBeenCalledTimes(2);
	});

	it("says nothing of an agent this app doesn't run", () => {
		useStore.setState({ agents: [] });
		listed.rows = [{ ...agentRow("elsewhere", 0, "exited"), direct: { ...row("elsewhere", 0).direct, ...mine } as DirectConversation }];
		render(<WorkConversationList />);
		expect(words("elsewhere")).toBe(t("work.conversations.yours", { text: "do it" }));
		expect(screen.queryByRole("button", { name: t("common.resumeContinue") })).toBeNull();
	});
});

describe("the mark on a Work row (#2651)", () => {
	it("is orange while the row waits for the person, also for words no session state knows", () => {
		listed.rows = [
			agentRow("unread", 2, "waiting"),
			agentRow("busy-unread", 1, "working"),
			agentRow("approval", 0, "blocked"),
			agentRow("busy", 0, "working"),
			agentRow("rests", 0, "waiting"),
			// An agent this app doesn't list has no session to read.
			row("elsewhere", 1),
			row("elsewhere-read", 0),
		];
		render(<WorkConversationList />);
		expect(dotTone("unread")).toBe("attention");
		expect(dotTone("busy-unread")).toBe("attention");
		expect(dotTone("approval")).toBe("attention");
		expect(dotTone("busy")).toBe("live");
		expect(dotTone("rests")).toBeUndefined();
		expect(dotTone("elsewhere")).toBe("attention");
		expect(dotTone("elsewhere-read")).toBeUndefined();
		// It is an agent's row all the same, never a terminal's.
		expect(named("elsewhere").querySelector(".terminal-glyph")).toBeNull();
	});

	it("marks an unlisted headless Chat row as needing attention from backend chat activity (#5195)", () => {
		useStore.setState({
			agents: [],
			structuredAgentRuntimeTiers: {
				local: {
					headless: {
						agentId: "headless",
						interactionSessionId: "interaction-headless",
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
		listed.rows = [row("headless", 0)];
		render(<WorkConversationList />);
		expect(dotTone("headless")).toBe("attention");

		// A departed unlisted agent (`here === false`) moves to Finished and shows no stale attention dot.
		cleanup();
		listed.rows = [
			row("headless", 0, {
				with: [{ principal: "agent", kind: "agent", agentId: "headless", name: "headless", here: false }],
			}),
		];
		render(<WorkConversationList />);
		const finishedToggle = document.querySelector<HTMLButtonElement>(
			"[data-slot='work-finished-band'] button[aria-expanded]",
		);
		expect(finishedToggle).toBeTruthy();
		fireEvent.click(finishedToggle as HTMLButtonElement);
		expect(dotTone("headless")).toBeUndefined();
	});

	it("keeps a failed session's red over the orange", () => {
		listed.rows = [agentRow("failed", 1, "error")];
		render(<WorkConversationList />);
		expect(dotTone("failed")).toBe("danger");
	});

	it("puts a red sign before the time on an answer that wasn't sent", () => {
		listed.rows = [row("kept", 0, { notSent: true }), row("sent", 0)];
		render(<WorkConversationList />);
		const sign = screen.getByLabelText(t("work.conversations.notSent"));
		expect(named("kept").contains(sign)).toBe(true);
		expect(sign.classList.contains("text-status-error")).toBe(true);
		expect(sign.compareDocumentPosition(named("kept").querySelector("time") as Element)).toBe(
			Node.DOCUMENT_POSITION_FOLLOWING,
		);
	});
});

describe("hovering a Work row", () => {
	it("shows the row's full title, repository, branch, and environment after the hover delay and dismisses on leave", async () => {
		vi.useFakeTimers();
		try {
			useStore.setState({
				projects: [
					{
						id: "proj-dure",
						name: "dure",
						path: "/work/dure",
						kind: "local",
						isRepo: true,
						repositoryKey: "github.com/hebbianai/dure",
					},
				],
				sshHosts: [],
				agentRuntimeLaunchPresentation: {},
			});
			const agent = agentFixture({
				id: "hover-row",
				provider: "claude",
				projectId: "proj-dure",
				branch: "feat/hover-summary",
			});
			listed.rows = [
				{
					...row("hover-row", 0),
					agent: {
						id: "hover-row",
						profile: "local",
						managed: false,
						leads: false,
						needsPerson: false,
						session: "live",
						app: agent,
					},
				},
			];
			render(<WorkConversationList />);
			const button = named("hover-row");
			const wrapper = button.parentElement as HTMLElement;
			const move = new Event("pointermove", { bubbles: true, cancelable: true });
			Object.assign(move, { pointerType: "mouse", buttons: 0 });
			fireEvent(wrapper, move);
			await act(() => vi.advanceTimersByTimeAsync(WORK_ROW_HOVER_DELAY_MS));
			const card = document.querySelector("[data-slot='work-row-hover-card']");
			expect(card?.textContent).toContain("hebbianai/dure");
			expect(card?.textContent).toContain("feat/hover-summary");
			expect(card?.textContent).toContain(t("common.backend.thisComputer"));
			fireEvent.pointerLeave(wrapper);
			expect(document.querySelector("[data-slot='work-row-hover-card']")).toBeNull();
		} finally {
			vi.useRealTimers();
			useStore.setState({ projects: [], sshHosts: [], agentRuntimeLaunchPresentation: {} });
		}
	});
});

describe("a row whose agent asks its lead first (#4149)", () => {
	afterEach(() => useAgentAttention.setState({ waitsForLead: {} }));

	it("says it waits for its lead, with no mark of work or attention, until the person is needed", () => {
		listed.rows = [agentRow("asks", 0, "blocked"), agentRow("works", 0, "working")];
		useAgentAttention.setState({ waitsForLead: { asks: true } });
		render(<WorkConversationList />);
		const button = screen.getByText(t("work.conversations.waitsForLead")).closest("button") as HTMLButtonElement;
		const tone = (of: HTMLElement) => of.querySelector<HTMLElement>("[data-agent-tone]")?.dataset.agentTone;
		expect(tone(button)).toBeUndefined();
		expect(dotTone("works")).toBe("live");
		// It stays listed among those at work.
		act(() => useWorkListViewStore.setState({ filterBy: "working" }));
		expect(screen.queryByText(t("work.conversations.waitsForLead"))).not.toBeNull();
		act(() => useWorkListViewStore.setState({ filterBy: "all" }));

		act(() => useAgentAttention.setState({ waitsForLead: {} }));
		expect(screen.queryByText(t("work.conversations.waitsForLead"))).toBeNull();
		expect(dotTone("asks")).toBe("attention");
	});
});

describe("memoized Work row day rollover and language changes", () => {
	it("updates a row's timestamp to Yesterday after midnight and re-renders localized copy on language switch", async () => {
		const previousLang = currentLang();
		const previousStoreLang = useStore.getState().language;
		await ensureLangLoaded("ko");
		setLang("en");
		useStore.setState({ language: "en" });
		vi.useFakeTimers();
		try {
			// 23:59:45 local time: message sent earlier today shows clock time.
			const beforeMidnight = new Date(2026, 5, 15, 23, 59, 45).getTime();
			const sentEarlierToday = new Date(2026, 5, 15, 14, 30, 0).getTime();
			vi.setSystemTime(beforeMidnight);

			listed.rows = [
				{
					...row("midnight-row", 0, {
						newest: { seq: 1, author: "prn-self", text: "done", atMs: sentEarlierToday, files: 0 },
					}),
					atMs: sentEarlierToday,
				},
			];
			render(<WorkConversationList />);
			const button = screen.getByRole("button", { name: /midnight-row/ });
			const timeEl = () => button.querySelector("time")?.textContent;
			const initialTime = timeEl();
			expect(initialTime).toBeTruthy();
			expect(initialTime).not.toBe(t("team.day.yesterday"));

			// Advance past midnight so useLocalDayTick fires (30s interval).
			await act(async () => {
				await vi.advanceTimersByTimeAsync(35_000);
			});
			expect(timeEl()).toBe(t("team.day.yesterday"));

			// Switch UI language to Korean; memoized row must update its copy.
			const englishYesterday = t("team.day.yesterday");
			await act(async () => {
				setLang("ko");
				useStore.getState().setLanguage("ko");
			});
			const koreanYesterday = t("team.day.yesterday");
			expect(koreanYesterday).not.toBe(englishYesterday);
			expect(timeEl()).toBe(koreanYesterday);
		} finally {
			vi.useRealTimers();
			setLang(previousLang);
			useStore.setState({ language: previousStoreLang });
		}
	});
});

describe("WorkConversationList empty state", () => {
	it("shows clear empty-list copy that does not assume the user already has a project", () => {
		const previousLang = currentLang();
		setLang("en");
		listed.rows = [];
		try {
			render(<WorkConversationList />);
			const empty = screen.getByText("No agents yet. Agents you start appear here.");
			expect(empty).toBeTruthy();
			expect(empty.textContent).not.toContain("in any project");
		} finally {
			setLang(previousLang);
		}
	});
});

describe("WorkConversationList heavy turn wait (#4860)", () => {
	it("shows the waiting line with program name and keeps the working dot on a queued heavy command", () => {
		const previousLang = currentLang();
		const previousAgents = useStore.getState().agents;
		setLang("en");
		try {
			const builder = agentRow("builder", 0, "working");
			useStore.setState({ agents: [builder.agent!.app] });
			listed.rows = [builder];
			useAgentAttention.setState({
				heavyTurnWaits: {
					builder: { program: "cargo", ahead: 2, sinceMs: Date.now() - 3 * 60_000 },
				},
			});
			render(<WorkConversationList />);
			const button = screen.getByRole("button", { name: /builder/ });
			expect(button.textContent).toContain(
				"Waits for 2 other heavy commands, 3\u00A0min so far · cargo",
			);
			expect(button.querySelector<HTMLElement>("[data-agent-tone]")?.dataset.agentTone).toBe(
				"live",
			);
		} finally {
			useAgentAttention.setState({ heavyTurnWaits: {} });
			useStore.setState({ agents: previousAgents });
			setLang(previousLang);
		}
	});
});
