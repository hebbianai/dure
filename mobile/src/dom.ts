/**
 * 화면 조각을 만드는 공용 빌더.
 *
 * `app.ts`가 990줄이라 여기로 뺐다 — AGENTS.md의 god-file 규칙("건드리는 부분을
 * 별도 모듈로 추출한다")이고, 이 빌더들은 홈·목록·터미널 세 화면이 함께 쓴다.
 * 복제해서 세 벌 두면 상태 점 색 하나 고칠 때 두 곳을 놓친다.
 */

import { messageLang, t } from "./i18n";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import {
  AGENT_STATUS_MARK,
  agentBreathStyle,
  agentStatusMarkData,
} from "@/lib/agents/agentStatusMark";
import { DURE_LOADER_DOT_COUNT, dureLoaderGeometry } from "@/lib/ui/dureLoader";
import { type AgentKind, lifecycleDisplayState } from "./sessionRows";

/** Gives a node that holds a message's own words their language where the
 * phone's would wrap them wrong (`messageLang`), and none otherwise, so a
 * node drawn again with other words loses the old one. */
export function withMessageLang<T extends HTMLElement>(node: T, text: string): T {
  const lang = messageLang(text);
  if (lang) node.lang = lang;
  else node.removeAttribute("lang");
  return node;
}

export function element<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  className?: string,
  text?: string,
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

/**
 * One SVG exported from Figma, painted in the current text colour.
 *
 * Lives here rather than beside one screen because the pairing screens and the
 * session list both draw icons, and two copies of this would mean two answers
 * to "how does an icon take its colour" the first time one of them changed.
 *
 * Not an `<img>`: the stroke colour baked into an export belongs to the frame
 * it came from, so a white glyph laid on the light primary button disappears.
 * A mask keeps the file's vector and lets the site decide the colour.
 */
export function glyph(source: string, size: number, className?: string): HTMLElement {
  const node = element("span", className ? `glyph ${className}` : "glyph");
  node.style.setProperty("--glyph", `url("${source}")`);
  node.style.setProperty("--glyph-size", `${size}px`);
  node.setAttribute("aria-hidden", "true");
  return node;
}

/**
 * An agent's status mark, from the table and stylesheet the desktop draws its
 * own with (`@/lib/agents/agentStatusMark`, `agent-status-mark.css`): working
 * green and breathing, needs-you in the accent, a finished turn quiet, exited
 * hollow — named by the state it draws. The same state is the same mark on
 * both apps.
 *
 * A breathing mark joins the breath already under way (`agentBreathStyle`):
 * lists here are rebuilt on every poll, and a mark that started its breath
 * afresh each time would blink.
 *
 * A `decorative` mark is hidden from assistive technology, for a row whose
 * own words already say where it stands.
 */
export function agentDot(
  state: AgentDisplayState,
  { decorative = false }: { decorative?: boolean } = {},
): HTMLElement {
  const dot = element("span", "agent-status-dot");
  const data = agentStatusMarkData(state);
  for (const [name, value] of Object.entries(data)) dot.setAttribute(name, value);
  if (data["data-agent-motion"] === "breathe") {
    for (const [name, value] of Object.entries(agentBreathStyle(performance.now()))) {
      dot.style.setProperty(name, value);
    }
  }
  if (decorative) {
    dot.setAttribute("aria-hidden", "true");
    return dot;
  }
  dot.setAttribute("role", "img");
  dot.setAttribute("aria-label", t(AGENT_STATUS_MARK[state].labelKey));
  return dot;
}

/** A session the phone knows only by its lifecycle, as a status mark. */
export function lifecycleDot(lifecycle: string): HTMLElement {
  return agentDot(lifecycleDisplayState(lifecycle));
}

/**
 * Desktop and mobile share the loader's geometry and animation stylesheet.
 * This DOM adapter keeps the mobile connection announcement.
 */
export function loader(size: 8 | 12 | 16 | 20 = 12): HTMLElement {
  const spinner = element("span", "dure-loader");
  const geometry = dureLoaderGeometry(size);
  spinner.style.setProperty("--dl-size", `${geometry.size}px`);
  spinner.style.setProperty("--dl-r", `${geometry.radius}px`);
  spinner.style.setProperty("--dl-d", `${geometry.dot}px`);
  spinner.setAttribute("role", "status");
  spinner.setAttribute("aria-label", t("연결 중…"));
  for (let index = 0; index < DURE_LOADER_DOT_COUNT; index += 1) {
    const orbit = element("i");
    orbit.append(element("span"));
    spinner.append(orbit);
  }
  return spinner;
}

/**
 * What stands at the head of a session row: its state, or the loader while this
 * phone is attaching to it.
 *
 * One helper rather than the same conditional in four views — the row is the
 * only place a person can see that their tap was received, and every list that
 * opens a session owes them that.
 */
export function rowLead(lifecycle: string, opening: boolean): HTMLElement {
  return opening ? loader(8) : lifecycleDot(lifecycle);
}

/**
 * The colour the host node is already painted, or `undefined` if it is not.
 *
 * A terminal surface must not paint a second background inside a node that has
 * one. Wherever the host carries padding — and the session's transcript carries
 * the mockup's 16px — the two colours meet, and the difference reads as a frame
 * drawn around the transcript.
 *
 * So the stylesheet stays the one authority for that colour and the surface
 * asks the node it was handed, rather than each surface carrying a hex of its
 * own that has to be kept in step.
 */
export function paintedBackground(host: HTMLElement): string | undefined {
  const painted = getComputedStyle(host).backgroundColor;
  if (!painted || painted === "transparent" || painted === "rgba(0, 0, 0, 0)") return undefined;
  return painted;
}

/**
 * 제공자 뱃지.
 *
 * 제공자 이름은 서버가 준 문자열을 그대로 쓴다. 색만 알려진 에이전트에 붙고,
 * 모르는 제공자는 회색으로 남는다 — 이름을 바꿔 부르거나 색으로 사칭하게
 * 만들지 않는다.
 */
export function agentBadge(agent: AgentKind, providerName: string): HTMLElement {
  const badge = element("span", `agent-badge agent-badge--${agent}`);
  badge.append(element("span", "agent-badge__dot"), element("span", undefined, providerName));
  return badge;
}

/** 필터 칩 하나. 눌린 상태는 `aria-pressed`로, CSS가 그걸 보고 칠한다. */
export function chip(label: string, pressed: boolean, onPress: () => void): HTMLElement {
  const button = element("button", "chip", label);
  button.type = "button";
  button.setAttribute("aria-pressed", String(pressed));
  button.addEventListener("click", onPress);
  return button;
}

/**
 * The scrim and panel every bottom sheet sits in.
 *
 * Lived in `scmSheets.ts` while the source-control screen was the only place
 * that opened one. The home screen's 추가 sheet (Figma 3096:86354) is the second
 * consumer, and a second copy of the frame is exactly the drift that file's own
 * header comment warns about — a sheet that sits two pixels differently from
 * its sibling reads as a bug in whichever one you see second.
 *
 * Tapping the scrim dismisses. The mockups draw no close button, and this is
 * what stands in its place; without it there is no way back on the screen. A
 * sheet that must *not* be dismissable that way builds its own host instead
 * (`renderConfirmDialog`), because that is a different promise.
 *
 * @param modifier extra class on the host, for a sheet whose surface differs.
 */
export function sheetShell(
  title: string,
  dismiss: () => void,
  modifier?: string,
): { host: HTMLElement; panel: HTMLElement } {
  const host = element("div", modifier ? `sheet ${modifier}` : "sheet");
  host.addEventListener("click", (event) => {
    if (event.target === host) dismiss();
  });
  const panel = element("div", "sheet__panel");
  panel.append(element("div", "sheet__grip"));
  panel.append(element("h2", "sheet__title", title));
  host.append(panel);
  return { host, panel };
}

/**
 * Keeps a fade class on `strip` only while there is more on that side.
 * A fade at a strip's end is a promise of more; once the strip is at its end
 * it would be a lie over the last item (2026-09-15 승연). Read on scroll and
 * whenever the strip is laid out — a render replaces the tree, so the first
 * read has to wait for the layout the observer reports. The key tray's strip
 * reads it along its row; the lists that scroll under a header read it down
 * their column and mark their start too, so a row half under the header
 * fades rather than being cut (2026-09-15 승연: "스크롤하면 끊기는거 … 모든
 * 부분에 적용"). A string names the end class alone.
 */
export function fadeWhileScrollable(
  strip: HTMLElement,
  cut: string | { readonly start?: string; readonly end?: string },
  axis: "x" | "y" = "x",
): void {
  const classes = typeof cut === "string" ? { end: cut } : cut;
  const update = (): void => {
    const [position, size, extent] =
      axis === "x"
        ? [strip.scrollLeft, strip.clientWidth, strip.scrollWidth]
        : [strip.scrollTop, strip.clientHeight, strip.scrollHeight];
    if (classes.end) strip.classList.toggle(classes.end, position + size < extent - 1);
    if (classes.start) strip.classList.toggle(classes.start, position > 1);
  };
  strip.addEventListener("scroll", update, { passive: true });
  if (typeof ResizeObserver !== "undefined") new ResizeObserver(update).observe(strip);
}

/** A group's title and how many it holds, if that is to be said. */
export function groupHeading(label: string, count?: number): HTMLElement {
  const heading = element("div", "group-heading");
  heading.append(element("span", undefined, label));
  if (count !== undefined) heading.append(element("span", "group-heading__count", String(count)));
  return heading;
}
