/**
 * The Work list's design captures (#3089): made-up agents on two made-up
 * computers, with what they said to the person. Only the fields every home
 * since #2824 reads, so the same scene draws on the home before the Work list
 * and after it.
 */
import type { TeamRecentConversation } from "@/lib/team/teamModel";
import type { RecentSource } from "@/lib/team/recentConversations";
import { turnClock } from "../src/computerClock";
import type { CensusModel } from "../src/censusView";
import type { HubProbeSession } from "../src/ipc";

const MINUTE = 60_000;

interface Agent {
	readonly id: string;
	readonly name: string;
	readonly provider: "claude" | "codex";
	readonly hub: "laptop" | "studio";
	readonly minutes: number;
	readonly state: string;
	readonly workingMinutes?: number;
	readonly quietMinutes?: number;
	readonly heavyTurnWait?: { readonly program?: string; readonly ahead: number; readonly minutes: number };
	readonly unconfirmed?: boolean;
	readonly settled?: "terminal" | "chat" | "cloud";
	readonly project: string;
	readonly pinned?: boolean;
	readonly manager?: string;
	readonly turnFailure?: NonNullable<HubProbeSession["presentation"]>["turnFailure"];
	/** Its usage limit stopped it, with or without a reset time (#4724). */
	readonly atLimit?: true;
	/** Its usage limit stopped it, and resets in this many minutes. */
	readonly resetsIn?: number;
	/** Its computer continues it by itself in this many minutes. */
	readonly continuesIn?: number;
	/** Why recovery keeps it on its account beside `continuesIn`. */
	readonly heldReason?: string;
	readonly heldAccount?: string;
	/** That is after a fault that passes, for this cause; without a time it
	 * waits for its provider. */
	readonly fault?: string;
	/** Its computer moves it to another account. */
	readonly switching?: boolean;
	readonly ended?: boolean;
	/** Its computer stopped it while it was idle, this many minutes ago. */
	readonly restedFor?: number;
	/** Its provider exited on its own, as its Host recorded. */
	readonly crashed?: boolean;
	/** The agent ended, stopped or rested without a result (#4859). */
	readonly unfinished?: NonNullable<HubProbeSession["presentation"]>["unfinished"];
	readonly resumeSession?: boolean;
	readonly resumeChoice?: boolean;
	readonly detail?: string;
	/** An approval the computer carried, answered from the phone or not. */
	readonly approval?: { readonly tool: string; readonly summary: string; readonly answer: boolean };
	/** A one-choice question the phone answers, in English and Korean. */
	readonly question?: Readonly<Record<"en" | "ko", { readonly header: string; readonly ask: string; readonly options: readonly (readonly [string, string])[] }>>;
	readonly said?: {
		readonly en: string;
		readonly ko: string;
		readonly unread?: number;
		readonly asking?: number;
		/** The person wrote it, and the agent has not read it yet. */
		readonly mine?: true;
		/** Nobody knows whether the agent has it (#4301). */
		readonly unconfirmed?: true;
	};
}

const AGENTS: readonly Agent[] = [
	{
		id: "billing-lead",
		name: "billing lead",
		provider: "claude",
		hub: "laptop",
		minutes: 2,
		state: "working",
		project: "billing",
		pinned: true,
		said: {
			en: "Three workers are on the invoice export. I'll write when they're done.",
			ko: "작업자 세 명이 청구서 내보내기를 하고 있어요. 끝나면 알려 드릴게요.",
		},
	},
	{
		id: "atlas-lead",
		name: "atlas lead",
		provider: "codex",
		hub: "studio",
		minutes: 6,
		state: "waiting",
		project: "atlas",
		pinned: true,
		said: {
			en: "Should the importer skip rows without a date, or stop at the first one?",
			ko: "날짜가 없는 행은 건너뛸까요, 아니면 첫 행에서 멈출까요?",
			unread: 1,
			asking: 1,
		},
	},
	{
		id: "docs-lead",
		name: "docs lead",
		provider: "claude",
		hub: "laptop",
		minutes: 48,
		state: "waiting",
		project: "docs",
		pinned: true,
		said: { en: "The help pages are published.", ko: "도움말 페이지를 게시했어요." },
	},
	{
		id: "login-fix",
		name: "login-fix",
		provider: "claude",
		hub: "laptop",
		minutes: 3,
		state: "waiting",
		project: "web",
		said: {
			en: "Two ways to fix the login bug. A keeps the old tokens for a week, B signs everyone out once. Which one?",
			ko: "로그인 버그를 고치는 방법은 두 가지예요. A는 옛 토큰을 일주일 유지하고, B는 모두를 한 번 로그아웃시켜요. 어느 쪽으로 할까요?",
		},
	},
	{
		id: "image-resize",
		name: "image-resize",
		provider: "codex",
		hub: "laptop",
		minutes: 9,
		state: "blocked",
		project: "web",
		approval: { tool: "Bash", summary: "pnpm test -- resize", answer: true },
	},
	{
		id: "store-migration",
		name: "store-migration",
		provider: "claude",
		hub: "studio",
		minutes: 5,
		state: "blocked",
		project: "atlas",
		approval: { tool: "Edit", summary: "src/store/migrate.ts", answer: false },
	},
	{
		id: "release-notes",
		name: "release-notes",
		provider: "codex",
		hub: "laptop",
		minutes: 21,
		state: "waiting",
		project: "docs",
		said: {
			en: "The notes for 0.4.2 are ready. Please read the part about accounts before I publish them.",
			ko: "0.4.2 릴리스 노트가 준비됐어요. 게시하기 전에 계정 부분을 읽어 주세요.",
			unread: 2,
		},
	},
	{
		id: "flaky-tests",
		name: "flaky-tests",
		provider: "claude",
		hub: "laptop",
		minutes: 4,
		state: "working",
		project: "web",
		manager: "login-fix",
		said: { en: "Two of the three flaky tests are fixed.", ko: "불안정한 테스트 세 개 중 두 개를 고쳤어요." },
	},
	{
		id: "help-ko",
		name: "도움말 한국어판",
		provider: "claude",
		hub: "studio",
		minutes: 35,
		state: "waiting",
		project: "docs",
		said: { en: "All seven languages are done.", ko: "일곱 개 언어를 모두 마쳤어요." },
	},
	{
		id: "search-index",
		name: "search-index",
		provider: "codex",
		hub: "studio",
		minutes: 62,
		state: "waiting",
		project: "docs",
		detail: "worktree/search-index",
	},
	{
		id: "invoice-export",
		name: "invoice-export",
		provider: "claude",
		hub: "laptop",
		minutes: 1,
		state: "working",
		project: "billing",
		manager: "billing-lead",
	},
	{
		id: "token-tests",
		name: "token-tests",
		provider: "codex",
		hub: "laptop",
		minutes: 12,
		state: "working",
		project: "web",
		manager: "login-fix",
	},
	// In a folder that is no project of its computer's.
	{
		id: "certificate-check",
		name: "certificate-check",
		provider: "claude",
		hub: "studio",
		minutes: 44,
		state: "waiting",
		project: "",
		said: { en: "The certificate expires on March 3.", ko: "인증서는 3월 3일에 만료돼요." },
	},
	{
		id: "onboarding-copy",
		name: "onboarding-copy",
		provider: "claude",
		hub: "laptop",
		minutes: 130,
		state: "exited",
		project: "web",
		ended: true,
	},
	// Long ago, as an old computer still lists them: one exited on its own,
	// and one whose Host died after its last word, an error, which the
	// computer sends as ended once it proves that Host gone. Neither waits
	// for the person.
	{
		id: "managed-b07e",
		name: "managed_b07e3d6a41",
		provider: "claude",
		hub: "studio",
		minutes: 2 * 24 * 60,
		state: "exited",
		project: "atlas",
		ended: true,
		crashed: true,
	},
	{
		id: "managed-5f2a",
		name: "managed_5f2a9c81d3",
		provider: "codex",
		hub: "laptop",
		minutes: 3 * 24 * 60,
		state: "error",
		project: "web",
		ended: true,
	},
];

const COMPUTERS = { laptop: "MacBook Pro", studio: "Studio" } as const;

function session(agent: Agent, now: number, ko: boolean): HubProbeSession {
	const question = agent.question?.[ko ? "ko" : "en"];
	return {
		session_id: `s-${agent.id}`,
		session_name: agent.name,
		workspace_id: "w",
		session_class: "standalone",
		lifecycle: agent.ended ? "exited" : "ready",
		provider_id: agent.provider,
		runner_principal: "qa",
		runner_instance: "i",
		channel_epoch: "e",
		host_instance_id: "h",
		terminal_epoch: "t",
		capabilities: [],
		ready: !agent.ended,
		...(agent.resumeSession ? { last_conversation: true, resume_session: true } : {}),
		...(agent.settled && agent.settled !== "terminal" ? { agent_chat: true } : {}),
		box_id: "this-laptop",
		box_label: COMPUTERS[agent.hub],
		...(agent.approval?.answer ? { approval_answer: true } : {}),
		...(question || agent.resumeChoice ? { question_answer: true } : {}),
		...(agent.crashed
			? {
					failure: {
						code: "provider_exited",
						terminal_epoch: "t",
						occurred_unix_ms: String(now - agent.minutes * MINUTE),
					},
				}
			: {}),
		presentation: {
			agentId: agent.id,
			kind: "agent",
			provider: agent.provider,
			pinned: agent.pinned === true,
			projectId: agent.project,
			projectName: agent.project,
			activityAt: now - agent.minutes * MINUTE,
			...(agent.settled ? { settledAtMs: now - agent.minutes * MINUTE } : {}),
			displayState: agent.state,
			...(agent.resumeChoice ? { terminalDialog: true, resumeChoice: "attention-9", rememberResume: true } : {}),
			...(agent.turnFailure && { turnFailure: agent.turnFailure }),
			...(agent.atLimit ? { atLimit: true } : {}),
			...(agent.workingMinutes ? { workingSinceMs: now - agent.workingMinutes * MINUTE } : {}),
			...(agent.quietMinutes ? { quietSinceMs: now - agent.quietMinutes * MINUTE } : {}),
			...(agent.heavyTurnWait
				? {
						heavyTurnWait: {
							...(agent.heavyTurnWait.program ? { program: agent.heavyTurnWait.program } : {}),
							ahead: agent.heavyTurnWait.ahead,
							sinceMs: now - agent.heavyTurnWait.minutes * MINUTE,
						},
					}
				: {}),
			...(agent.unconfirmed ? { progressUnconfirmed: true } : {}),
			...(agent.manager ? { managerAgentId: agent.manager } : {}),
			...(agent.resetsIn ? { limitResetsAtMs: now + agent.resetsIn * MINUTE } : {}),
			...(agent.continuesIn ? { continuesAtMs: now + agent.continuesIn * MINUTE } : {}),
			...(agent.heldReason ? { heldReason: agent.heldReason } : {}),
			...(agent.heldAccount ? { heldAccount: agent.heldAccount } : {}),
			...(agent.fault ? { recoveryFault: { cause: agent.fault } } : {}),
			...(agent.switching ? { switchingAccount: true } : {}),
			...(agent.restedFor ? { restingSinceMs: now - agent.restedFor * MINUTE } : {}),
			...(agent.unfinished ? { unfinished: agent.unfinished } : {}),
			...(agent.detail ? { detail: agent.detail, detailSource: "location" } : {}),
			...(question
				? {
						question: {
							attentionId: `ask-${agent.id}`,
							request: {
								questions: [
									{
										header: question.header,
										question: question.ask,
										options: question.options.map(([label, description]) => ({ label, description })),
										otherAnswer: true,
									},
								],
								dialogName: question.ask,
							},
						},
					}
				: {}),
			...(agent.approval
				? {
						approval: {
							attentionId: `ask-${agent.id}`,
							request: {
								toolName: agent.approval.tool,
								summary: agent.approval.summary,
								choices: ["approve", "deny"],
								dialogName: `approve ${agent.approval.tool}: ${agent.approval.summary}`,
							},
						},
					}
				: {}),
		},
	} as HubProbeSession;
}

function conversation(agent: Agent, ko: boolean, now: number): TeamRecentConversation | undefined {
	const said = agent.said;
	if (!said) return undefined;
	return {
		conversation: `cnv-${agent.id}`,
		kind: "dm",
		with: [{ principal: `prn-${agent.id}`, kind: "agent", agentId: agent.id, name: agent.name }],
		newest: { seq: 9, atMs: now - agent.minutes * MINUTE, author: said.mine ? "prn-me" : `prn-${agent.id}`, text: ko ? said.ko : said.en, files: 0 },
		unread: said.unread ?? 0,
		asking: said.asking ?? 0,
		lastReadSeq: 9 - (said.unread ?? 0),
		...(said.unconfirmed ? { messagesUnconfirmed: true as const } : {}),
	};
}

/** The pinned rows show ordinary work, no output and unconfirmed progress. */
export const WORKING: Readonly<Record<string, Partial<Agent>>> = {
	"billing-lead": { workingMinutes: 12 },
	"atlas-lead": { state: "working", minutes: 83, quietMinutes: 83, said: { en: "Checking dates.", ko: "날짜를 확인하고 있어요." } },
	"docs-lead": { state: "working", workingMinutes: 65, unconfirmed: true },
};

/** Agents a usage limit stopped (#2170): one that said something and whose
 * limit resets on another day, one that said nothing, and one whose limit has
 * reset since. */
export const LIMITED: Readonly<Record<string, Partial<Agent>>> = {
	"login-fix": { state: "error", atLimit: true, resetsIn: 5000 },
	"token-tests": { state: "error", atLimit: true, resetsIn: 95 },
	"search-index": { state: "error", atLimit: true, resetsIn: -5 },
};

/** Agents held on their account by recovery groups (#4643), including a long
 * account name on a row with a conversation so the full sentence wraps cleanly. */
export const RECOVERY_GROUP: Readonly<Record<string, Partial<Agent>>> = {
	"billing-lead": {
		state: "error",
		continuesIn: 115,
		heldReason: "outside_group",
		heldAccount: "Personal Max (client-portal@example.com)",
	},
	"docs-lead": {
		state: "error",
		continuesIn: 180,
		heldReason: "outside_group",
		heldAccount: "Client A",
	},
};

/** Agents held on their account by per-project allowed accounts (#4643). */
export const PROJECT_ACCOUNTS_HELD: Readonly<Record<string, Partial<Agent>>> = {
	"billing-lead": {
		state: "error",
		continuesIn: 115,
		heldReason: "project_accounts",
		heldAccount: "Work Max (enterprise-billing@example.com)",
	},
	"docs-lead": {
		state: "error",
		continuesIn: 180,
		heldReason: "project_accounts",
		heldAccount: "Client A",
	},
};

/** Agents that stopped (#4550, #4724): on a fault, at a limit without a reset
 * time, at a limit with a reset time under a long name, one its computer
 * continues, and one it moves. */
export const STOPPED: Readonly<Record<string, Partial<Agent>>> = {
	"login-fix": { state: "error", turnFailure: { reason: "authentication_failed" } },
	"search-index": { state: "error", turnFailure: { reason: "provider_error", status: 503 } },
	"token-tests": { state: "error", turnFailure: { reason: "context_window_exceeded" } },
	"release-notes": { state: "error", atLimit: true, turnFailure: { reason: "rate_limit" } },
	"docs-lead": { state: "error", atLimit: true, resetsIn: 95, name: "release-review-and-publishing-assistant" },
	"help-ko": { state: "waiting", continuesIn: 70 },
	"certificate-check": { state: "connecting", switching: true },
};

/** Agents a passing fault cut off (#4529): one that goes on at a time, two
 * that wait for their provider, one of them under a long name, and one Dure
 * gave up on. */
export const CUT_OFF: Readonly<Record<string, Partial<Agent>>> = {
	"billing-lead": { state: "waiting", continuesIn: 1, fault: "connection_lost" },
	"docs-lead": { state: "waiting", fault: "connection_lost", name: "release-review-and-publishing-assistant" },
	"help-ko": { state: "waiting", fault: "overloaded" },
	"release-notes": { state: "error" },
	"image-resize": { state: "working", approval: undefined },
	"store-migration": { state: "working", approval: undefined },
};

/** Agents that rest (#3928): one that said something, one that said nothing
 * and has nothing to open, one that has just begun to, and one that the
 * person's message waits for. */
export const RESTING: Readonly<Record<string, Partial<Agent>>> = {
	"docs-lead": { state: "exited", ended: true, minutes: 3 * 24 * 60, restedFor: 2 * 24 * 60 },
	"login-fix": {
		state: "exited",
		ended: true,
		minutes: 1,
		restedFor: 2 * 24 * 60,
		said: { en: "Please add a test for the expired token too.", ko: "만료된 토큰 테스트도 추가해 주세요.", mine: true },
	},
	"search-index": { state: "exited", ended: true, minutes: 27 * 60, restedFor: 3 * 60 },
	"certificate-check": { state: "exited", ended: true, minutes: 24 * 60, restedFor: 0.5 },
};

/** Agents waiting in line for heavy commands (`dure turn`, #4860). */
export const HEAVY_TURN: Readonly<Record<string, Partial<Agent>>> = {
	"billing-lead": {
		state: "working",
		workingMinutes: 4,
		heavyTurnWait: { program: "cargo", ahead: 1, minutes: 2 },
	},
	"atlas-lead": {
		state: "working",
		workingMinutes: 8,
		heavyTurnWait: { program: "pnpm", ahead: 2, minutes: 5 },
		said: {
			en: "Running the full build next.",
			ko: "전체 빌드를 이어서 실행할게요.",
		},
	},
	"docs-lead": {
		state: "waiting",
		heavyTurnWait: { ahead: 3, minutes: 1 },
	},
	"image-resize": { state: "working", approval: undefined },
	"store-migration": { state: "working", approval: undefined },
};

/** Agents of which nobody knows whether they have the person's message
 * (#4301): one that runs and one that isn't running. */
export const UNCONFIRMED: Readonly<Record<string, Partial<Agent>>> = {
	"login-fix": {
		minutes: 1,
		said: { en: "Please add a test for the expired token too.", ko: "만료된 토큰 테스트도 추가해 주세요.", mine: true, unconfirmed: true },
	},
	"release-notes": {
		state: "exited",
		ended: true,
		minutes: 4,
		said: { en: "Publish them after the part about accounts.", ko: "계정 부분 다음에 게시해 주세요.", mine: true, unconfirmed: true },
	},
};

/** An agent that asks a question its phone answers (#2011). */
export const ASKING: Readonly<Record<string, Partial<Agent>>> = {
	"invoice-export": {
		state: "input",
		question: {
			en: {
				header: "Date format",
				ask: "Which date format should the exported invoices use?",
				options: [
					["ISO 8601", "2026-03-31, the same in every country"],
					["The customer's own", "31/03/2026 or 03/31/2026, by the country on the invoice"],
					["Both", "The customer's own, with ISO 8601 in the file name"],
				],
			},
			ko: {
				header: "날짜 형식",
				ask: "내보낸 청구서의 날짜는 어떤 형식으로 쓸까요?",
				options: [
					["ISO 8601", "2026-03-31, 어느 나라에서나 같아요"],
					["고객의 형식", "청구서의 나라에 따라 31/03/2026 또는 03/31/2026"],
					["둘 다", "고객의 형식으로 쓰고, 파일 이름에는 ISO 8601"],
				],
			},
		},
	},
};

/** Agents that ended, stopped or rested without a result (#4859): one pinned
 * stopped agent with changed files and an unpushed commit on a slash branch
 * (visible above the fold), one rested cut-off agent, one DM-less ended agent
 * without a completed turn (kept out of Finished), plus one clean finished
 * agent below in Finished. */
export function unfinishedPatch(now: number, few = false): Readonly<Record<string, Partial<Agent>>> {
	const base: Record<string, Partial<Agent>> = {
		"image-resize": { state: "working", approval: undefined },
		"store-migration": { state: "working", approval: undefined },
		"docs-lead": {
			state: "exited",
			ended: true,
			minutes: 6,
			unfinished: {
				episode: "rest:term:docs-lead:1",
				trigger: "stopped",
				worktree: {
					uncommittedFiles: 4,
					unpushedCommits: 1,
					branch: "agent/token-refresh-migration",
				},
				lastSentence: "Ran out of turns before committing the token refresh fix.",
				observedAtMs: now - 6 * MINUTE,
				dismissable: true,
			},
		},
		"certificate-check": { minutes: 1440, settled: "terminal" },
	};
	if (few) return base;
	return {
		...base,
		"billing-lead": {
			state: "exited",
			ended: true,
			minutes: 75,
			restedFor: 60,
			unfinished: {
				episode: "rest:term:billing-lead:2",
				trigger: "rested",
				cause: "cut_off",
				lastSentence: "Waiting on the release checklist before publishing.",
				observedAtMs: now - 60 * MINUTE,
				dismissable: true,
			},
		},
		"onboarding-copy": {
			state: "exited",
			ended: true,
			minutes: 18,
			unfinished: {
				episode: "rest:term:onboarding-copy:0",
				trigger: "ended",
				cause: "no_completed_turn",
				observedAtMs: now - 18 * MINUTE,
				dismissable: true,
			},
		},
	};
}

/** The scene, in Korean words where the agents would write them; `patch`
 * changes agents by id, such as `LIMITED`. */
export function workFixture(ko: boolean, now = Date.now(), patch: Readonly<Record<string, Partial<Agent>>> = {}): CensusModel {
	const agents = AGENTS.map((agent) => ({ ...agent, ...patch[agent.id] }));
	const hubs = (["laptop", "studio"] as const).map((hub) => ({
		hubId: hub,
		hubLabel: COMPUTERS[hub],
		turnClock: turnClock(now),
		reachable: true,
		personal: true as const,
		sessions: agents.filter((agent) => agent.hub === hub).map((agent) => session(agent, now, ko)),
	}));
	const said: RecentSource[] = (["laptop", "studio"] as const).map((hub) => ({
		id: hub,
		label: COMPUTERS[hub],
		reachable: true,
		readAtMs: now,
		rows: agents.filter((agent) => agent.hub === hub).flatMap((agent) => conversation(agent, ko, now) ?? []),
	}));
	return {
		census: [],
		hubs,
		failures: [],
		busy: false,
		emptyMessage: "",
		// The computers' sidebars seat every agent in a Space, as before.
		layout: {
			desktop_order: ["Billing", "Docs"],
			placements: Object.fromEntries(
				agents.map((agent, index) => [
					`s-${agent.id}`,
					{
						desktop: ["billing", "web"].includes(agent.project) ? "Billing" : "Docs",
						project: agent.project,
						order: index,
						branch: `agent/${agent.id}`,
					},
				]),
			),
		},
		said,
	};
}

/** The conversation open under the list: login-fix's. */
export const OPEN_TALK = { hub: "laptop", conversation: "cnv-login-fix", agent: "login-fix" } as const;
