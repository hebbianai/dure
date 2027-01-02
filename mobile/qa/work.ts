/**
 * The phone's Work list for design captures (#3089), with the made-up agents
 * of `workFixture.ts`. `&lang=en|ko` as the other pages, and `?scene=`
 * - `list` (default): the list as a drawer over login-fix's conversation,
 *   as the app opens on the last conversation;
 * - `working`: the three pinned agents at work, the last with unconfirmed progress;
 * - `turn-failed`: agents that stopped (#4550), with why in their rows;
 * - `cut-off`: agents that go on by themselves after a passing fault (#4529);
 * - `first`: the list alone, as on a phone with no conversation yet;
 * - `resume`: a terminal agent asks how to resume a long conversation;
 * - `declined`, `declined-open`, `declined-remove`, `declined-restart`: a
 *   declined folder, its sheet, confirmation and the list after removal;
 * - `finished`: a quiet agent, with `&open` and `&light` for captures;
 * - `search`: Search open, with `&search=<words>` typed and
 *   `&scope=waiting|working|pinned` taken;
 * - `messages`: same-named agents and a computer that could not be searched;
 * - `match`: a conversation opened at a message from Search;
 * - `mixed`: a matching agent and messages by both the person and an agent;
 * - `missed`: no matches and two computers that could not be searched;
 * - `long`: a message with long agent, project and computer names;
 * - `servers`: the list at what agents on two servers the laptop reaches
 *   said (#2824), one of them with a long name;
 * - `computers`: the computers sheet over the list, a server the laptop
 *   brings not answering since an hour ago (#2824), `&away=<name>` its name,
 *   or with `&down=laptop` the laptop itself not answering, and so its servers;
 *   `&servers=one` shows direct SSH with the laptop offline, a shared server
 *   with no listed agents on Studio, and a typed-in host (#5650);
 * - `some`: the list with that server not answering, as the foot says it;
 * - `asks`: the list alone with a terminal agent's question (#2011), or with
 *   `&answer=sending|failed` its answer on the way or not sent, or with
 *   `&lines=1` a question of several lines;
 * - `unconfirmed`: the list alone with two rows of which nobody knows whether
 *   their agent has the person's message (#4301), one running and one not;
 * - `open`: login-fix's conversation itself, its back counting what waits on the list.
 * - `incoming`, `incoming-plain`: a waiting or plain message over that conversation.
 * - `incoming-approval`, `incoming-terminal`, `incoming-question`, `incoming-resume`, `incoming-long`:
 *   another agent's request over Chat or a terminal.
 * The page lays the list out as `app.ts` does, in the same workspace.
 */
import "../src/styles.css";
import "./device.css";
import { type RecentSource, recentKey, recentList } from "@/lib/team/recentConversations";
import { noChoices } from "@/lib/work/workSections";
import { keepWorkChoices, keptWorkChoices } from "../src/personalKept";
import { renderRemoveAgentConfirm } from "../src/agentRemove";
import { renderFailedStart } from "../src/workFailedStart";
import { phoneQueueKey, type PhoneQueuedEntry } from "../src/workQueue";
import { renderWorkQueueDetailSheet } from "../src/workQueueView";
import { renderAgentChatScreen } from "../src/agentChatView";
import { endLine } from "../src/secretEnds";
import { type CensusActions, type CensusModel, renderHomeScreen } from "../src/censusView";
import { footComputers, renderComputersSheet, sheetComputers } from "../src/computersSheetView";
import { element } from "../src/dom";
import { incomingWaits, renderIncoming } from "../src/incomingBanner";
import type { AttachedSession, ServerRow } from "../src/ipc";
import { renderSessionScreen } from "../src/sessionScreen";
import { TERMINAL_KEYS } from "../src/terminalKeys";
import { createTalkView } from "../src/talkView";
import { watchTextSize } from "../src/textSize";
import { placeId } from "../src/personalPlaces";
import { createWorkspace, waitingElsewhere } from "../src/workDrawer";
import { projectWork, workItemName, workItems } from "../src/workList";
import { needsYouKey } from "../src/workWaits";
import { withChatDiff } from "./chatDiff";
import { applyQaLanguage } from "./language";
import { ASKING, CUT_OFF, HEAVY_TURN, LIMITED, OPEN_TALK, PROJECT_ACCOUNTS_HELD, RECOVERY_GROUP, RESTING, STOPPED, UNCONFIRMED, unfinishedPatch, WORKING, workFixture } from "./workFixture";

const query = new URLSearchParams(location.search);
applyQaLanguage(query);
watchTextSize();
const ko = document.documentElement.lang === "ko";
const scene = query.get("scene") ?? "list";
const queueScene =
	scene === "queue" ||
	scene === "queue-attention" ||
	scene === "queue-multi" ||
	scene === "queue-detail" ||
	scene === "queue-detail-limit" ||
	scene === "queue-detail-away";
const declined = ["declined", "declined-open", "declined-remove", "declined-restart"].includes(scene);
const failed = declined || scene === "failed" || scene === "failed-open" || scene === "failed-remove" || scene === "failed-away" || scene === "failed-server";
const alone = scene === "open" || scene === "match" || scene.startsWith("incoming");
const now = Date.now();
const MINUTE = 60_000;
const scope = query.get("scope");
/** What an agent on a server said, as the laptop reaches it. */
function onServer(box: string, label: string, agent: string, minutes: number, words: string): RecentSource {
	const row = {
		conversation: `cnv-${agent}`,
		kind: "dm" as const,
		with: [{ principal: `prn-${agent}`, kind: "agent" as const, agentId: agent, name: agent }],
		newest: { seq: 4, atMs: now - minutes * MINUTE, author: `prn-${agent}`, text: words, files: 0 },
		unread: 0,
		asking: 0,
		lastReadSeq: 4,
	};
	return { id: placeId("laptop", box), label, reachable: true, readAtMs: now, rows: [row] };
}
const fixture = workFixture(ko, now,
	scene === "resume" || scene === "incoming-resume" ? { "billing-lead": { state: "input", resumeChoice: true } } :
	scene === "incoming-long" ? { "image-resize": { name: "release-review-and-publishing-assistant-for-mobile-and-desktop" } } :
	scene === "incoming-question" ? {
		"invoice-export": { ...ASKING["invoice-export"], said: {
			en: ASKING["invoice-export"].question!.en.ask, ko: ASKING["invoice-export"].question!.ko.ask,
		} },
	} :
	scene === "finished" ? {
		"certificate-check": { minutes: 1440, settled: "terminal" },
		"help-ko": { minutes: 1500, settled: "chat" },
		"search-index": { minutes: 1620, settled: "cloud", name: "cloud-index",
			said: { en: "The search index is up to date.", ko: "검색 색인을 업데이트했어요." } },
	} :
	scene === "working" ? WORKING : scene === "heavy-turn" ? HEAVY_TURN : scene === "limited" ? LIMITED : scene === "asks" ? ASKING : scene === "resting" ? RESTING : scene === "turn-failed" ? STOPPED : scene === "recovery-group" ? RECOVERY_GROUP : scene === "project-accounts" ? PROJECT_ACCOUNTS_HELD : scene === "cut-off" ? CUT_OFF
	: scene === "unconfirmed" ? UNCONFIRMED
	: scene === "unfinished" ? unfinishedPatch(now, false)
	: scene === "unfinished-few" ? unfinishedPatch(now, true) : {});
if (query.has("light")) document.documentElement.classList.add("qa-light");
const servers = [
	onServer("build", "build-01", "eval-run", 2, ko ? "평가가 끝났어요. 보류 세트에서 92.4%예요." : "The eval finished: 92.4% on the held-out set."),
	onServer("gpu", "gpu-runner-eu-west-1.corp.example", "index-rebuild", 5, ko ? "검색 인덱스를 다시 만들었어요." : "Rebuilt the search index."),
];
function sheetServer(id: string, label: string, ...granted_by: string[]): ServerRow {
	return {
		id, label, granted_by, paired: granted_by.length > 0,
		host: `${id}.example`, port: 22, username: "dev", host_key_fingerprint: "",
		attach_key_confinement: "", has_attach_key: true, has_list_key: true,
	};
}
/** The computers sheet's rows: the laptop with its two servers, one of which
 * stopped answering an hour ago, and the studio. */
const onePerServer = query.get("servers") === "one";
const sheet = sheetComputers({
	hubs: [
		{ id: "laptop", box_label: "MacBook Pro", endpoint: "", relay_offered: false },
		{ id: "studio", box_label: "Studio", endpoint: "", relay_offered: false },
	],
	hubSessions: { laptop: { reachable: !onePerServer && query.get("down") !== "laptop" }, studio: { reachable: true } },
	servers: onePerServer ? [
		sheetServer("build", "build-01", "laptop"),
		sheetServer("gpu", "gpu-01", "laptop"),
		sheetServer("eval", "eval-01", "laptop", "studio"),
		sheetServer("lab", "lab"),
	] : [],
	hostChecks: onePerServer ? { build: { reachable: true }, gpu: { reachable: false }, lab: { reachable: true } } : {},
	places: [
		{ id: servers[0].id, label: servers[0].label, reachable: true, readAtMs: now },
		{ id: placeId("laptop", "gpu"), label: query.get("away") ?? "gpu-01", reachable: false, readAtMs: now - 64 * MINUTE },
	],
});
/** The conversation the list stands over. */
const open = { talk: recentKey(OPEN_TALK.hub, OPEN_TALK.conversation) };
const queueComputer = query.get("computer")?.trim() || "MacBook Pro";
const queueServer = query.has("server");
const queueEntries: PhoneQueuedEntry[] = queueScene
	? [
			{
				key: phoneQueueKey("laptop", "queue-1"),
				hubId: "laptop",
				computer: queueComputer,
				...(queueServer ? { isServer: true } : {}),
				reachable: scene !== "queue-detail-away",
				item: {
					queueId: "queue-1",
					idempotencyKey: "qa-q1",
					position: 1,
					title: ko ? "결제 내보내기 테스트 점검" : "Audit invoice export tests",
					projectName: "billing",
					providerId: "claude",
					accountName: "Work",
					model: "claude-sonnet-4-5",
					effort: "medium",
					permissionMode: "require_approvals",
					notePreview: ko
						? "1,000건 넘는 청구서 내보내기에서 시간 초과가 나는 원인을 찾아 수정해 주세요."
						: "Find why invoice exports over 1,000 rows time out and add a regression test.",
					createdAtMs: now - 14 * MINUTE,
					updatedAtMs: now - 2 * MINUTE,
					waitReason: {
						kind: "computer_busy",
						workingAgents: 4,
						maxWorking: 4,
						loadCritical: false,
						memoryCritical: false,
					},
					canStartNow: true,
					unreadable: false,
				},
			},
			{
				key: phoneQueueKey("laptop", "queue-2"),
				hubId: "laptop",
				computer: "MacBook Pro",
				reachable: scene !== "queue-detail-away",
				item: {
					queueId: "queue-2",
					idempotencyKey: "qa-q2",
					position: 2,
					title: ko ? "릴리스 노트 초안 작성" : "Draft release notes",
					projectName: "atlas",
					providerId: "claude",
					accountName: "Work",
					model: "claude-opus-4-1",
					effort: null,
					permissionMode: "auto_edit",
					notePreview: ko
						? "이번 주에 병합된 주요 변경 사항을 요약해 초안을 작성해 주세요."
						: "Summarize this week's merged changes for the release draft.",
					createdAtMs: now - 8 * MINUTE,
					updatedAtMs: now - MINUTE,
					waitReason: {
						kind: "usage_limit",
						providerId: "claude",
						accountName: "Work",
						resetsAtMs: now + 95 * MINUTE,
						fromLaunch: false,
					},
					canStartNow: false,
					unreadable: false,
				},
			},
			...(scene === "queue-multi"
				? [
						{
							key: phoneQueueKey("studio", "queue-3"),
							hubId: "studio",
							computer: "Studio",
							reachable: true,
							item: {
								queueId: "queue-3",
								idempotencyKey: "qa-q3",
								position: 1,
								title: ko ? "문서 검색 색인 다시 만들기" : "Rebuild docs search index",
								projectName: "docs",
								providerId: "codex",
								accountName: "Personal",
								model: "gpt-5-codex",
								effort: "high",
								permissionMode: "require_approvals",
								notePreview: ko
									? "새 API 문서를 포함하도록 검색 색인을 갱신해 주세요."
									: "Refresh the search index to include the new API docs.",
								createdAtMs: now - 5 * MINUTE,
								updatedAtMs: now - MINUTE,
								waitReason: {
									kind: "account_removed" as const,
									providerId: "codex",
									accountName: "Personal",
									fromLaunch: false,
								},
								canStartNow: false,
								unreadable: false,
							},
						},
					]
				: [
						{
							key: phoneQueueKey("laptop", "queue-3"),
							hubId: "laptop",
							computer: "MacBook Pro",
							reachable: true,
							item: {
								queueId: "queue-3",
								idempotencyKey: "qa-q3",
								position: 3,
								title: ko ? "API 인증 키 정리" : "Rotate staging API keys",
								projectName: "atlas",
								providerId: "codex",
								accountName: "Personal",
								model: "gpt-5-codex",
								effort: null,
								permissionMode: "require_approvals",
								notePreview: ko
									? "스테이징 환경의 만료된 키를 교체하고 체크리스트를 업데이트해 주세요."
									: "Replace expired staging keys and update the rollout checklist.",
								createdAtMs: now - 4 * MINUTE,
								updatedAtMs: now - MINUTE,
								waitReason:
									scene === "queue"
										? {
												kind: "computer_busy" as const,
												workingAgents: 4,
												maxWorking: 4,
												loadCritical: false,
												memoryCritical: false,
											}
										: {
												kind: "folder_unavailable" as const,
												trustRequired: true,
												fromLaunch: true,
											},
								canStartNow: true,
								unreadable: false,
							},
						},
					]),
		]
	: [];
let model: CensusModel = {
	...fixture,
	...(queueScene ? { queued: queueEntries } : {}),
	...(failed ? { said: fixture.said?.map((source) => source.id !== "laptop" ? source : {
		...source,
		...(scene === "failed-away" ? { reachable: false } : {}),
		rows: [...source.rows, {
			conversation: "cnv-failed", kind: "dm" as const,
			with: [{ principal: "prn-notes", kind: "agent" as const, agentId: "notes", name: "release-draft", provider: "codex" as const, project: "Atlas" }],
			newest: { seq: 1, atMs: now - MINUTE, author: "me", text: "Release notes", files: 0 },
			unread: 0, lastReadSeq: 1,
			failedStart: declined
				? { stage: "folder_not_trusted" as const, startFailedAtMs: now - MINUTE }
				: { stage: "runtime_launch" as const, startFailedAtMs: now - MINUTE, reason: "agent_runtime_workspace_unavailable" },
		}],
	}) } : {}),
	...(scene === "servers" ? { said: [...(fixture.said ?? []), ...servers] } : {}),
	...(scene === "first" || scene === "resume" || scene === "asks" || scene === "unconfirmed" || scene === "unfinished" || scene === "unfinished-few" ? {} : { current: { talk: recentKey(OPEN_TALK.hub, OPEN_TALK.conversation) } }),
	...(scene === "search"
		? {
				search: {
					query: query.get("search") ?? "",
					...(scope === "waiting" || scope === "working" || scope === "pinned" ? { scope: { kind: scope } } : {}),
				},
			}
		: {}),
	...(scene === "computers" || scene === "some" ? { computers: footComputers(sheet) } : {}),
};

if (["messages", "mixed", "missed", "long"].includes(scene)) {
	const mixed = scene === "mixed";
	const long = scene === "long";
	const words = mixed ? "login" : scene === "missed" ? "rollback" : "timeout";
	const replies = mixed ? [
		"Can you check the login test on main?",
		"The login test passes with the new token.",
	] : [
		"The timeout only affects invoices with more than a thousand rows.",
		"The import timeout is now 30 seconds. I added a test for large files.",
	];
	const hits = recentList(fixture.said ?? []).filter(({ row }) =>
		["cnv-billing-lead", "cnv-atlas-lead"].includes(row.conversation),
	).slice(0, long ? 1 : 2).map((talk, index) => ({
		talk: {
			...talk,
			source: long ? { ...talk.source, label: "release-build-runner-eu-west.example" } : talk.source,
			row: { ...talk.row, with: talk.row.with.map((party) => ({
				...party,
				name: long ? "release-review-and-publishing-assistant" : "review",
				project: long ? "international-invoice-export-and-reconciliation" : talk.row.conversation === "cnv-atlas-lead" ? "atlas" : "billing",
			})) },
		},
		message: {
			id: `reply-${index}`, conversation: talk.row.conversation, seq: 1,
			author: mixed && !index ? "prn-me" : talk.row.newest.author,
			shownAs: mixed && !index ? "local" as const : "agent" as const,
			body: replies[index], createdAtMs: now - (index + 1) * 32 * MINUTE, replies: 0, mentions: [], clientId: `post-${index}`,
		},
	}));
	const missed = [
		{ computer: "Workshop", why: "unreachable" as const },
		{ computer: "Studio", why: "old" as const },
	];
	model = { ...model, search: { query: words }, messages: {
		look: ({ query }, show) => show({
			hits: hits.filter(({ message }) => query && message.body.includes(query)),
			missed: !query ? [] : scene === "missed" ? missed : scene === "messages" ? missed.slice(0, 1) : [],
			more: false, pending: false,
		}),
		stop: () => {},
	} };
}

if (scene === "declined-restart") {
	// The same ended Run comes back from the computer. Read the phone's saved choice afresh.
	const hidden = workItems(projectWork(model).list).find((row) => row.failedStart)?.failedStart?.hideOnRemove;
	if (!hidden) throw new Error("Missing declined folder");
	keepWorkChoices(sessionStorage, { ...noChoices, hidden });
	model = { ...model, choices: keptWorkChoices(sessionStorage) };
}

if (scene === "asks" && query.has("lines")) {
	const asked = fixture.hubs?.flatMap((hub) => hub.sessions).find((session) => session.presentation?.question);
	const [question] = asked?.presentation?.question?.request.questions ?? [];
	if (question)
		Object.assign(question, {
			question: ko ? "날짜를 어떻게 쓸까요?\n- 화면과 PDF에 모두 적용돼요\n- 지난 청구서는 그대로예요" : "How should dates be written?\n- It applies to the screen and the PDF\n- Past invoices stay as they are",
		});
}
const answered = query.get("answer");
if (scene === "asks" && (answered === "sending" || answered === "failed")) {
	const card = workItems(projectWork(model).list).find((item) => item.card?.question)?.card;
	if (!card?.question) throw new Error("no question to answer");
	const { attentionId } = card.question;
	model = {
		...model,
		approvalAnswers: {
			[needsYouKey(card)]:
				answered === "sending" ? { attentionId, state: answered } : { attentionId, state: answered, problem: "chat.approval.failed" },
		},
	};
}

/** login-fix's conversation, which the list stands over. */
function conversation(): HTMLElement {
	const said = (seq: number, author: string, minutes: number, body: string) => ({
		id: `m-${seq}`,
		conversation: OPEN_TALK.conversation,
		seq,
		author,
		body,
		createdAtMs: now - minutes * MINUTE,
	});
	const messages = ko
		? [
				said(1, "me", 52, "오늘 아침부터 main에서 로그인 테스트가 실패해요. 봐 줄래요?"),
				said(2, "agent", 31, "찾았어요. 두 창에서 동시에 로그인하면 갱신 토큰이 사라져요."),
				said(3, "agent", 3, "고치는 방법은 두 가지예요.\n\n- **A**는 옛 토큰을 일주일 유지해요.\n- **B**는 더 단순하지만 모두를 한 번 로그아웃시켜요.\n\n어느 쪽으로 할까요?"),
			]
		: [
				said(1, "me", 52, "The login test fails on main since this morning. Can you look?"),
				said(2, "agent", 31, "Found it. The refresh token is dropped when two windows sign in at once."),
				said(3, "agent", 3, "Two ways to fix it:\n\n- **A** keeps the old tokens valid for a week.\n- **B** is simpler, but signs everyone out once.\n\nWhich one?"),
			];
	const answer = { answer: "messages", with: { messages, more: false } };
	const view = createTalkView({
		match: scene === "match" ? 2 : undefined,
		row: {
			conversation: OPEN_TALK.conversation,
			kind: "dm",
			with: [{ principal: "agent", kind: "agent", agentId: OPEN_TALK.agent, name: OPEN_TALK.agent }],
			newest: { seq: 3, atMs: now - 3 * MINUTE, author: "agent", text: "", files: 0 },
			unread: 0,
			asking: 0,
			lastReadSeq: 3,
		},
		computer: "MacBook Pro",
		query: async () => ({ result: { answer } }),
		command: async () => ({ result: { reply: { reply: "done" } } }),
		keep: () => {},
		draft: { read: () => undefined, write: () => {} },
		copyText: async () => true,
		showFile: async () => {},
	});
	const page = renderAgentChatScreen(
		{ title: OPEN_TALK.agent, machine: "web · MacBook Pro", waiting: waitingElsewhere(projectWork(model).list, open) },
		{ back: () => {}, chat: (container) => view.mount(container), work: () => {} },
	);
	// Open, it reads its messages; under the list it stays as it was drawn.
	if (alone) view.setVisible(true);
	return page;
}

/** The same agent's terminal, with a fixed transcript under the card. */
function terminal(): HTMLElement {
	const list = projectWork(model).list;
	const session = workItems(list).find((item) => item.talk?.key === open.talk)!.view!.row.source.session;
	const transcript = element("pre", "terminal session__terminal", [
		"$ pnpm test login", "", "Running login.test.ts", "", "  ✓ sign in", "  ✓ refresh token", "  × concurrent sign in",
		"", "Expected a refresh token", "Received undefined", "", "  at login.test.ts:82", "", "$ ",
	].join("\n"));
	return renderSessionScreen({
		session, attached: { role: "controller" } as AttachedSession, machineLabel: "MacBook Pro",
		waiting: waitingElsewhere(list, open), panel: "none", history: [], haptics: false,
		tray: TERMINAL_KEYS.filter((key) => ["shift-tab", "?", "/", "esc", "tab", "ctrl"].includes(key.id)),
	}, {
		transcript: () => transcript, draft: () => "", back: () => {}, enableInput: () => {}, press: () => {},
		type: () => {}, paste: () => {}, nativeKey: () => {}, submit: () => {}, togglePanel: () => {},
		runCommand: () => {}, openSourceControl: () => {},
	});
}

function incoming(page: HTMLElement): void {
	const items = workItems(projectWork(model).list);
	const came = items.find((item) => {
		if (scene === "incoming-plain") return item.talk && workItemName(item) === "docs lead" && !incomingWaits(item);
		if (scene === "incoming") return item.talk && item.waits && workItemName(item) === "atlas lead";
		if (scene === "incoming-resume") return item.card?.resumeChoice;
		return scene === "incoming-question" ? item.card?.question : item.card?.approval;
	});
	if (!came) throw new Error(`No Work row for ${scene}`);
	const at = came.card ? now : came.talk?.row.newest.atMs ?? now;
	page.querySelector(".session__header")?.after(renderIncoming(came, at, { open: () => {}, dismiss: () => {} }));
}

model = withChatDiff(model, query);
const root = document.getElementById("root")!;
const actions: CensusActions = {
	...(query.has("diff") ? { answerChat: () => {} } : {}),
	open: () => {},
	openTalk: () => {},
	answerApproval: () => {},
	answerQuestion: () => {},
	answerKey: () => {},
	pair: () => {},
	settings: () => {},
	computers: () => {},
	startNew: () => {},
	refresh: () => {},
	hold: () => {},
	openLink: () => {},
	dismissPhoneUpdate: () => {},
	search: (search) => {
		model = { ...model, search };
		if (queueScene) localStorage.removeItem("dure.work.foldedGroups");
draw();
if (queueScene && query.has("open")) {
	const group = root.querySelector<HTMLButtonElement>('[data-group="waiting-in-line"]');
	if (group?.getAttribute("aria-expanded") !== "true") group?.click();
	localStorage.removeItem("dure.work.foldedGroups");
}
		if (search) root.querySelector<HTMLInputElement>(".work-search__input")?.focus();
	},
	typed: (search) => {
		model = { ...model, search };
	},
};

function draw(): void {
	const view = element("div", "view");
	if (alone) {
		const workspace = createWorkspace();
		const page = scene === "incoming-terminal" ? terminal() : conversation();
		if (scene.startsWith("incoming")) incoming(page);
		workspace.showScreen([page]);
		view.append(workspace.node);
		root.replaceChildren(view);
		return;
	}
	const under = !failed && !queueScene && scene !== "first" && scene !== "resume" && scene !== "asks" && scene !== "working" && scene !== "heavy-turn" && scene !== "turn-failed" && scene !== "unconfirmed" && scene !== "unfinished" && scene !== "unfinished-few";
	const workspace = createWorkspace();
	const { sidebar } = workspace;
	sidebar.append(renderHomeScreen(model, actions));
	if (scene === "stopped" || scene === "unnamed") {
		const name = scene === "stopped" ? "release-review-and-publishing-assistant" : undefined;
		const notice = endLine(model.hubs[0].hubLabel, name, () => notice.remove());
		sidebar.querySelector(".home__pull")?.after(notice);
	}
	if (under) workspace.showList({ title: OPEN_TALK.agent, machine: "MacBook Pro", open: () => {} }, conversation());
	else workspace.showList();
	view.append(workspace.node);
	if (failed && scene !== "failed" && scene !== "declined" && scene !== "declined-restart") {
		const start = workItems(projectWork(model).list).find((row) => row.failedStart)?.failedStart;
		if (!start) throw new Error("Missing failed start");
		const shown = scene === "failed-server" ? { ...start, computer: "build box", removable: false } : start;
		const sheet = renderFailedStart(shown, () => {}, (target) => {
			sheet.replaceWith(renderRemoveAgentConfirm(target, { cancel: () => {}, confirm: () => {} }));
		});
		view.append(sheet);
		if (scene === "failed-remove" || scene === "declined-remove") sheet.querySelector<HTMLButtonElement>("[data-remove]")!.click();
	}
	if (scene === "computers") view.append(renderComputersSheet(sheet, { dismiss: () => {}, pair: () => {}, addHost: () => {} }, now));
	if (scene === "queue-detail" || scene === "queue-detail-limit" || scene === "queue-detail-away") {
		const target =
			scene === "queue-detail-limit"
				? queueEntries[1]
				: scene === "queue-detail-away"
					? { ...queueEntries[2], reachable: false }
					: queueEntries[0];
		view.append(
			renderWorkQueueDetailSheet(
				{
					entry: target,
					detail: {
						...target.item,
						note: target.item.notePreview,
					},
					now,
				},
				{
					dismiss: () => {},
					startNow: () => {},
					moveUp: () => {},
					moveToFront: () => {},
					takeOut: () => {},
				},
			),
		);
	}
	root.replaceChildren(view);
}
if (queueScene) localStorage.removeItem("dure.work.foldedGroups");
draw();
if (queueScene && query.has("open")) {
	const group = root.querySelector<HTMLButtonElement>('[data-group="waiting-in-line"]');
	if (group?.getAttribute("aria-expanded") !== "true") group?.click();
	localStorage.removeItem("dure.work.foldedGroups");
}
if (scene === "finished" || (scene === "unfinished" && query.has("open"))) {
	const group = root.querySelector<HTMLButtonElement>('[data-group="finished"]');
	if (group?.getAttribute("aria-expanded") !== String(query.has("open"))) group?.click();
	group?.parentElement?.scrollTo(0, group.parentElement.scrollHeight);
}
// `row=<agent>` stands that agent's row in the middle.
const row = query.get("row");
if (row) root.querySelector(`[data-session-id="${CSS.escape(`s-${row}`)}"]`)?.scrollIntoView({ block: "center" });
// The servers' rows sort below the pinned and the waiting: the shot starts at them.
if (scene === "servers") root.querySelector(".work-row__where")?.closest(".work-row")?.scrollIntoView({ block: "center" });
