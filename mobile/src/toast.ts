/**
 * The floating notice: the desktop's `Alert surface="toast"` on the phone.
 *
 * One form for every notice that floats over content it is unrelated to,
 * as on the desktop (owner call 2026-09-12 there; 2026-09-15 승연 here: "웹
 * 토스트 디자인이랑 통일"). It wears the row menu card's opaque surface with
 * the menu hairline, shadow-menu and the 8px radius, and the tone
 * lives in the copy and the glyph, as shadcn draws it: a failure is
 * destructive with a 12px alert glyph and a close control, and stays until
 * it is closed; a plain report is foreground copy with no glyph, and the
 * caller takes it down after the desktop's 2.5 seconds.
 *
 * It stands at the bottom, where what it answers usually is — the row that
 * was pressed, the tray, the thing just done — and where it covers no bar.
 * The stylesheet places it above the session's tray and left of Home's FAB.
 * Fixed, so nothing in the column moves when it appears: the row somebody
 * pressed stays under the finger still on it.
 *
 * A failure can be dismissed by its close control or by pressing the card
 * anywhere: a thumb finds 328px more easily than 24.
 */
import iconCircleAlert from "./assets/icon-circle-alert.svg";
import iconX from "./assets/icon-x.svg";
import { element, glyph } from "./dom";
import { t } from "./i18n";
import "./toast.css";

/** How long a plain report stays up: the desktop toast's own clock. */
export const REPORT_MS = 2500;

type ToastTone = "neutral" | "destructive";

interface ToastAction {
  readonly label: string;
  readonly run: () => void;
}

export interface Notice {
  /** What happened, or what did not. */
  readonly title: string;
  /** A title-only failure whose text can change while the same card stays up. */
  readonly updateKey?: string;
  /** A second, muted line — which machine, what to look at, the code support
   * asks for. Optional. */
  readonly detail?: string;
  /** An optional action offered inside the toast (such as Undo or Try again). */
  readonly action?: ToastAction;
}

export interface ToastModel extends Notice {
  readonly tone: ToastTone;
}

/** A plain sentence is a notice with one line. */
export function asNotice(notice: string | Notice): Notice {
  return typeof notice === "string" ? { title: notice } : notice;
}

/** Keep the close target and the entrance ledger intact as the count changes. */
export function updateBanner(view: HTMLElement, notice?: string | Notice): HTMLElement | undefined {
  if (typeof notice !== "object" || !notice.updateKey) return;
  const card = view.querySelector<HTMLElement>(":scope > .toast--destructive");
  if (card?.dataset.updateKey !== notice.updateKey) return;
  const title = card.querySelector(".toast__title");
  if (title && title.textContent !== notice.title) title.textContent = notice.title;
  return card;
}

/** The failure and the report over the column, drawn before `before`. A card that `updateBanner` kept stays. */
export function drawNotices(
  view: HTMLElement,
  notices: { readonly banner?: string | Notice; readonly report?: string | Notice },
  kept: HTMLElement | undefined,
  before: Node | null,
  dismiss: (key: "banner" | "report") => void,
): void {
  for (const [key, tone] of [["banner", "destructive"], ["report", "neutral"]] as const) {
    const notice = notices[key];
    if (!notice || (key === "banner" && kept)) continue;
    view.insertBefore(renderToast({ tone, ...asNotice(notice) }, { dismiss: () => dismiss(key) }), before);
  }
}

export function renderToast(
  model: ToastModel,
  actions: { readonly dismiss: () => void },
): HTMLElement {
  const failure = model.tone === "destructive";
  const card = element("div", `toast toast--${model.tone}`);
  // The entrance ledger keys the toast by its text: a new message rises
  // again, a render that rebuilds the same one stands still.
  card.dataset.text = model.title;
  if (model.updateKey) card.dataset.updateKey = model.updateKey;
  // A failure asserts, a report is polite — the desktop's own live regions.
  card.setAttribute("role", failure ? "alert" : "status");
  card.setAttribute("aria-atomic", "true");
  if (failure) card.append(glyph(iconCircleAlert, 12, "toast__glyph"));
  const lines = element("span", "toast__lines");
  lines.append(element("span", "toast__title", model.title));
  if (model.detail) lines.append(element("span", "toast__detail", model.detail));
  card.append(lines);
  if (model.action) {
    const action = element("button", "toast__action");
    action.type = "button";
    action.append(element("span", "toast__action-pill", model.action.label));
    const run = model.action.run;
    action.addEventListener("click", (event) => {
      event.stopPropagation();
      actions.dismiss();
      run();
    });
    card.append(action);
  }
  if (failure) {
    const close = element("button", "toast__close");
    close.type = "button";
    close.setAttribute("aria-label", t("common.close"));
    close.append(glyph(iconX, 14));
    close.addEventListener("click", (event) => {
      event.stopPropagation();
      actions.dismiss();
    });
    card.append(close);
  }
  card.addEventListener("click", actions.dismiss);
  return card;
}
