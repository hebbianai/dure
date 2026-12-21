/**
 * Mockups for #3089: Work as the phone's main screen. Not product code: the
 * page arranges the phone's real pieces (the Messages row, the conversation,
 * the sheet, Settings) into the two shapes the founder picks between.
 *
 * `?variant=`
 * - `before`: today's conversation, reached from home with a Back chevron;
 * - `a`: the Work list is a drawer over the open conversation, no bar;
 * - `b`: the Work list is a tab beside Settings in a bottom bar.
 * `&scene=list|chat|sheet|settings` (settings: b only), `&lang=en|ko`, and
 * `&device=390|320`, which draws that phone's status bar and home indicator
 * and gives the page its insets (the capture server maps `env()` to them).
 */
import "../src/styles.css";
import "../src/homeTalks.css";
import "./device.css";
import "./work-first.css";
import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { renderAgentChatScreen } from "../src/agentChatView";
import iconChevronDown from "../src/assets/icon-chevron-down.svg";
import iconPlus from "../src/assets/icon-plus-lg.svg";
import iconSettings from "../src/assets/icon-settings.svg";
import { agentDot, element, fadeWhileScrollable, glyph, groupHeading, sheetShell } from "../src/dom";
import { t } from "../src/i18n";
import { providerGlyph } from "../src/providerGlyph";
import { relativeTime } from "../src/relativeTime";
import { DEFAULT_SETTINGS_PREFERENCES, loadSettingsPreferences, resolveSettingsLanguage } from "../src/settingsPreferences";
import { renderSettingsScreen } from "../src/settingsView";
import { createTalkView } from "../src/talkView";
import { watchTextSize } from "../src/textSize";
import iconBot from "./assets/icon-bot.svg";
import iconFilter from "./assets/icon-filter.svg";
import iconMenu from "./assets/icon-menu.svg";
import iconSearch from "./assets/icon-search.svg";
import { applyQaLanguage } from "./language";

const query = new URLSearchParams(location.search);
applyQaLanguage(query);
watchTextSize();
const ko = resolveSettingsLanguage(loadSettingsPreferences().language) === "ko";
const variant = query.get("variant") ?? "a";
const scene = query.get("scene") ?? "list";
const device = query.get("device") ?? "390";
const root = document.getElementById("root")!;

// ---- the device: status bar, home indicator, insets ------------------------

const INSETS: Record<string, { top: number; bottom: number }> = {
	// iPhone 16: status bar 47 (54 with the island; 47 is the older notch), home indicator 34.
	"390": { top: 47, bottom: 34 },
	// iPhone SE (1st): a 20pt status bar and a Home button, so no indicator.
	"320": { top: 20, bottom: 0 },
};
const inset = INSETS[device] ?? INSETS["390"];
document.documentElement.style.setProperty("--qa-safe-top", `${inset.top}px`);
document.documentElement.style.setProperty("--qa-safe-bottom", `${inset.bottom}px`);

function deviceChrome(): HTMLElement[] {
	const bar = element("div", inset.top > 24 ? "qa-status" : "qa-status qa-status--small");
	bar.append(element("span", "qa-status__time", "9:41"), statusIcons());
	const out: HTMLElement[] = [bar];
	if (inset.bottom > 0) out.push(element("div", "qa-home"));
	return out;
}

function statusIcons(): HTMLElement {
	const icons = element("span", "qa-status__icons");
	icons.innerHTML =
		'<svg width="18" height="12" viewBox="0 0 18 12"><rect x="0" y="8" width="3" height="4" rx="1"/><rect x="5" y="5.5" width="3" height="6.5" rx="1"/><rect x="10" y="3" width="3" height="9" rx="1"/><rect x="15" y="0" width="3" height="12" rx="1"/></svg>' +
		'<svg width="26" height="12" viewBox="0 0 26 12"><rect x="0.5" y="0.5" width="22" height="11" rx="3.5" fill="none" stroke="currentColor" opacity="0.4"/><rect x="2" y="2" width="16" height="8" rx="2"/><rect x="24" y="4" width="1.5" height="4" rx="0.75" opacity="0.4"/></svg>';
	return icons;
}

// ---- fixture: made-up agents and what they said -----------------------------

const MINUTE = 60_000;
const now = Date.now();

interface Agent {
	readonly name: string;
	readonly provider: string;
	readonly state?: AgentDisplayState;
	readonly pinned?: true;
	readonly unread?: number;
	readonly asking?: true;
	/** A command that waits for the person's approval. */
	readonly approval?: string;
	readonly said: string;
	readonly saidKo: string;
	readonly minutes: number;
}

const AGENTS: readonly Agent[] = [
	{ name: "billing lead", provider: "claude", state: "working", pinned: true, minutes: 2,
		said: "Three workers are on the invoice export. I'll write when the first one lands.",
		saidKo: "인보이스 내보내기에 워커 셋이 붙어 있어요. 첫 결과가 나오면 알려 드릴게요." },
	{ name: "atlas lead", provider: "codex", pinned: true, unread: 1, asking: true, minutes: 6,
		said: "Should the importer skip rows without a date, or stop at the first one?",
		saidKo: "날짜가 없는 행은 건너뛸까요, 아니면 첫 행에서 멈출까요?" },
	{ name: "docs lead", provider: "claude", pinned: true, minutes: 48,
		said: "The help pages are published.", saidKo: "도움말 페이지를 게시했어요." },
	{ name: "login-fix", provider: "claude", unread: 2, asking: true, minutes: 3,
		said: "Two ways to fix the login bug. A keeps the old tokens for a week, B is simpler but signs everyone out once. Which one?",
		saidKo: "로그인 버그를 고치는 방법이 두 가지예요. A는 기존 토큰을 일주일 더 유지하고, B는 더 단순하지만 모두 한 번 로그아웃돼요. 어느 쪽으로 할까요?" },
	{ name: "release-notes", provider: "codex", unread: 1, minutes: 21,
		said: "The notes for 0.4.2 are ready. Please read the part about accounts before I publish them.",
		saidKo: "0.4.2 릴리스 노트가 준비됐어요. 게시하기 전에 계정 부분을 읽어 주세요." },
	{ name: "flaky-tests", provider: "claude", state: "working", minutes: 4,
		said: "Two of the three flaky tests are fixed.", saidKo: "불안정한 테스트 셋 중 둘을 고쳤어요." },
	{ name: "image-resize", provider: "codex", state: "blocked", approval: "pnpm test -- resize", minutes: 9,
		said: "", saidKo: "" },
	{ name: "도움말 한국어판", provider: "claude", minutes: 35,
		said: "All seven languages are done.", saidKo: "일곱 개 언어 모두 끝냈어요." },
	{ name: "store-migration", provider: "claude", minutes: 62,
		said: "The migration took 41 seconds on the copy of your store.", saidKo: "복사본 저장소에서 마이그레이션이 41초 걸렸어요." },
	{ name: "search-index", provider: "codex", minutes: 95,
		said: "Search now finds headings.", saidKo: "이제 검색이 제목도 찾아요." },
	{ name: "onboarding-copy", provider: "claude", minutes: 140,
		said: "I rewrote the first screen in plain words.", saidKo: "첫 화면 문구를 쉬운 말로 다시 썼어요." },
	{ name: "weekly-report", provider: "codex", minutes: 300,
		said: "This week's report is in the shared folder.", saidKo: "이번 주 리포트를 공유 폴더에 넣었어요." },
	{ name: "design-tokens", provider: "claude", minutes: 600,
		said: "Dark tokens match the desktop now.", saidKo: "다크 토큰이 이제 데스크톱과 같아요." },
	{ name: "landing-page", provider: "codex", minutes: 1500,
		said: "The hero image is lighter by 60%.", saidKo: "히어로 이미지를 60% 가볍게 했어요." },
];
const OPEN = "login-fix";
const ENDED = 4;
/** Rows that wait for the person, each counted once: the Work badge. */
const waitsFor = (agent: Agent): boolean => Boolean(agent.unread || agent.asking || agent.approval);
const WAITING = AGENTS.filter(waitsFor).length;

const L = (en: string, kr: string): string => (ko ? kr : en);

// ---- the Work list -----------------------------------------------------------

/** One row: the Messages row of home (`homeTalks.ts`), the same classes, with a
 * 32px mark and the words shown only while it waits (the desktop Work row). */
function row(agent: Agent): HTMLElement {
	// The conversation open under the drawer has been read.
	const open = agent.name === OPEN && variant === "a";
	const waits = waitsFor(agent) && !open;
	const item = element("li", waits ? "talks__row talks__row--waits" : "talks__row");
	if (open) item.classList.add("wf-row--open");
	const button = element("button", "talks__open");
	button.type = "button";
	const lead = element("span", "session-row__lead");
	lead.append(providerGlyph(agent.provider));
	// The corner keeps the agent's own run state (working reads green); what
	// waits for the person is the one mark at the row's end.
	const state = waits ? undefined : agent.state;
	if (state && AGENT_STATUS_MARK[state].onGlyph) {
		const badge = agentDot(state);
		badge.classList.add("session-row__badge");
		lead.append(badge);
	}
	const head = element("span", "talks__head");
	head.append(element("span", "talks__agent", agent.name), element("span", "talks__when", relativeTime(now - agent.minutes * MINUTE, now)));
	const body = element("span", "talks__body");
	body.append(head);
	if (waits) {
		const line = element("span", "wf-words");
		const words = agent.approval
			? `${t("chat.approval.title", { tool: "Bash" })} ${agent.approval}`
			: ko ? agent.saidKo : agent.said;
		line.append(element("span", "talks__words", words));
		const unread = agent.unread ?? 1;
		line.append(unread > 1 ? element("span", "wf-unread wf-unread--count", String(unread)) : element("span", "wf-unread"));
		body.append(line);
	}
	button.append(lead, body);
	item.append(button);
	return item;
}

function slot(icon: string, label: string, className = ""): HTMLButtonElement {
	const button = element("button", `home__slot ${className}`.trim());
	button.type = "button";
	button.setAttribute("aria-label", label);
	button.append(glyph(icon, 22));
	return button;
}

function workList(withFoot: boolean): HTMLElement {
	const screen = element("section", "wf-work");
	const bar = element("header", "wf-work__bar");
	bar.append(
		slot(iconSearch, L("Search", "검색")),
		element("span", "wf-spacer"),
		slot(iconFilter, t("spaces.pane.filters")),
		slot(iconPlus, t("새로 만들기")),
	);
	const body = element("div", "wf-work__body");
	fadeWhileScrollable(body, { start: "scroll-fade--start", end: "scroll-fade--end" }, "y");
	const pinned = AGENTS.filter((agent) => agent.pinned);
	const rest = AGENTS.filter((agent) => !agent.pinned);
	// Waits first, then the newest, as the desktop's Work list orders them.
	rest.sort((a, b) => Number(waitsFor(b)) - Number(waitsFor(a)) || a.minutes - b.minutes);
	const heading = element("div", "wf-heading");
	heading.append(groupHeading(t("spaces.pane.pinned")));
	const top = element("ul", "talks__list");
	top.append(...pinned.map(row));
	const list = element("ul", "talks__list");
	list.append(...rest.map(row));
	const fold = element("button", "wf-fold");
	fold.type = "button";
	fold.append(glyph(iconChevronDown, 14, "wf-fold__chevron"), element("span", undefined, t("work.list.ended")), element("span", "wf-fold__count", String(ENDED)));
	body.append(heading, top, element("hr", "wf-divider"), list, fold);
	screen.append(bar, body);
	if (withFoot) {
		const foot = element("footer", "wf-work__foot");
		const settings = element("button", "wf-foot__settings");
		settings.type = "button";
		const mark = element("span", "wf-foot__mark");
		mark.append(glyph(iconSettings, 18));
		const words = element("span", "wf-foot__words");
		words.append(element("span", "wf-foot__name", t("설정")), element("span", "wf-foot__detail", L("2 computers connected", "컴퓨터 2대 연결됨")));
		settings.append(mark, words);
		foot.append(settings);
		screen.append(foot);
	}
	return screen;
}

// ---- the conversation --------------------------------------------------------

function said(author: string, minutesAgo: number, body: string, seq: number, more: object = {}) {
	return { id: `m-${seq}`, conversation: "cnv", seq, author, body, createdAtMs: now - minutesAgo * MINUTE, ...more };
}

function conversation(left: "back" | "drawer"): HTMLElement {
	const messages = [
		said("me", 52, L("The login test fails on main since this morning. Can you look?", "오늘 아침부터 main에서 로그인 테스트가 실패해요. 봐 줄래요?"), 1,
			{ deliveries: [{ agent: "agent", state: "taken" }] }),
		said("agent", 31, L("Found it. The refresh token is dropped when two windows sign in at once.", "찾았어요. 두 창에서 동시에 로그인하면 리프레시 토큰이 사라져요."), 2),
		said("agent", 3, L(
			"Two ways to fix it:\n\n- **A** keeps the old tokens valid for a week.\n- **B** is simpler, but signs everyone out once.\n\nWhich one?",
			"고치는 방법은 두 가지예요.\n\n- **A**는 기존 토큰을 일주일 더 유지해요.\n- **B**는 더 단순하지만 모두 한 번 로그아웃돼요.\n\n어느 쪽으로 할까요?",
		), 3),
	];
	const view = createTalkView({
		row: {
			conversation: "cnv",
			kind: "dm",
			with: [{ principal: "agent", kind: "agent", agentId: "agent-login", name: OPEN }],
			newest: { seq: 3, atMs: now, author: "agent", text: "", files: 0 },
			unread: 1,
			asking: 0,
			lastReadSeq: 2,
		},
		computer: "MacBook Pro",
		query: async () => ({ result: { answer: { answer: "messages", with: { messages, more: false } } } }),
		command: async () => ({ result: { reply: { reply: "done" } } }),
		keep: () => {},
		draft: { read: () => undefined, write: () => {} },
		copyText: async () => true,
	} as Parameters<typeof createTalkView>[0]);
	const screen = renderAgentChatScreen(
		{ title: OPEN, machine: "MacBook Pro" },
		{ back: () => {}, chat: (container) => view.mount(container), work: () => {} },
	);
	view.setVisible(true);
	if (left === "drawer") {
		// The Back chevron becomes the way to the list, with a dot while
		// another conversation waits.
		const back = screen.querySelector<HTMLButtonElement>(".session__header .icon-tap");
		if (back) {
			back.replaceChildren(glyph(iconMenu, 22));
			back.setAttribute("aria-label", L("Work list", "작업 목록"));
			back.classList.add("wf-menu");
			back.append(element("span", "wf-menu__dot"));
		}
	}
	return screen;
}

// ---- the filter sheet: Spaces become a filter ---------------------------------

function filterSheet(): HTMLElement {
	const { host, panel } = sheetShell(t("spaces.pane.filters"), () => {}, "sheet--tray home-menu wf-sheet");
	host.setAttribute("role", "dialog");
	const list = element("div", "home-menu__list");
	const axes: readonly [string, string, boolean][] = [
		[t("common.space"), L("All", "전체"), true],
		[t("spaces.pane.groupByRepository"), L("All", "전체"), false],
		[t("spaces.pane.location"), L("All", "전체"), false],
		[t("spaces.pane.status"), L("All", "전체"), false],
	];
	for (const [label, value, open] of axes) {
		const button = element("button", open ? "home-menu__row home-menu__row--open" : "home-menu__row");
		button.type = "button";
		if (open) button.dataset.row = "space";
		button.append(element("span", "home-menu__label", label), element("span", "home-menu__value", value), glyph(iconChevronDown, 16, "home-menu__chevron"));
		list.append(button);
	}
	const reset = element("button", "home-menu__row home-menu__reset", t("spaces.pane.resetFilters"));
	reset.type = "button";
	reset.disabled = true;
	list.append(element("div", "home-menu__hairline"), reset);
	panel.append(list);
	const card = element("div", "home-menu__card");
	card.append(element("div", "home-menu__card-label", t("common.space")));
	for (const [label, on] of [[L("All spaces", "모든 스페이스"), true], ["Billing", false], ["Atlas", false], [L("Personal", "개인"), false]] as const) {
		const item = element("button", on ? "home-menu__item home-menu__item--on" : "home-menu__item");
		item.type = "button";
		const indicator = element("span", "home-menu__indicator");
		if (on) indicator.append(element("span", "home-menu__radio-dot"));
		item.append(element("span", "home-menu__item-label", label), indicator);
		card.append(item);
	}
	panel.append(card, element("div", "home-menu__scrim"));
	queueMicrotask(() => {
		const anchor = list.querySelector<HTMLElement>('[data-row="space"]');
		if (anchor) card.style.top = `${anchor.offsetTop + anchor.offsetHeight + 4}px`;
	});
	return host;
}

// ---- the bottom bar (variant b) ------------------------------------------------

function tabBar(on: "work" | "settings"): HTMLElement {
	const bar = element("nav", "wf-tabbar");
	bar.setAttribute("aria-label", L("Places", "이동"));
	for (const [id, icon, label] of [["work", iconBot, L("Work", "작업")], ["settings", iconSettings, t("설정")]] as const) {
		const tab = element("button", id === on ? "wf-tab wf-tab--on" : "wf-tab");
		tab.type = "button";
		if (id === on) tab.setAttribute("aria-current", "page");
		const mark = element("span", "wf-tab__mark");
		mark.append(glyph(icon, 24));
		if (id === "work") mark.append(element("span", "wf-tab__badge", String(WAITING)));
		tab.append(mark, element("span", "wf-tab__label", label));
		bar.append(tab);
	}
	return bar;
}

function settings(): HTMLElement {
	const nothing = () => {};
	const screen = renderSettingsScreen(
		{
			computers: ["MacBook Pro", "Studio"],
			hosts: ["build-server"],
			preferences: DEFAULT_SETTINGS_PREFERENCES,
			keyStripCount: 9,
			commandCount: 12,
			biometry: "face",
			notificationPermission: "granted",
		},
		{
			back: nothing, openComputers: nothing, openHosts: nothing, resetDevice: nothing, openLanguage: nothing,
			openNotifications: nothing, openFontSize: nothing, openScroll: nothing, clearCommands: nothing,
			openKeyStrip: nothing, openLink: nothing, toggleHaptics: nothing, toggleApprovalBiometric: nothing,
			toggleAlertDetails: nothing,
		},
	);
	// A tab has no Back.
	screen.querySelector(".settings__bar .icon-tap")?.remove();
	screen.classList.add("wf-settings");
	return screen;
}

// ---- scenes --------------------------------------------------------------------

document.documentElement.dataset.variant = variant;
const stage = element("div", `wf-stage wf-stage--${variant}`);
if (variant === "before") {
	document.documentElement.setAttribute("data-screen", "session");
	stage.append(conversation("back"));
} else if (variant === "a") {
	if (scene === "chat") {
		document.documentElement.setAttribute("data-screen", "session");
		stage.append(conversation("drawer"));
	} else {
		const page = element("div", "wf-a__page");
		page.append(conversation("drawer"));
		const drawer = element("aside", "wf-a__drawer");
		drawer.append(workList(true));
		stage.classList.add("wf-stage--open");
		stage.append(page, element("div", "wf-a__scrim"), drawer);
		if (scene === "sheet") stage.append(filterSheet());
	}
} else {
	if (scene === "chat") {
		document.documentElement.setAttribute("data-screen", "session");
		stage.append(conversation("back"));
	} else if (scene === "settings") {
		stage.append(settings(), tabBar("settings"));
	} else {
		stage.append(workList(false), tabBar("work"));
		if (scene === "sheet") stage.append(filterSheet());
	}
}
root.append(stage, ...deviceChrome());
document.title = `${variant}/${scene}/${device}/${ko ? "ko" : "en"}`;
