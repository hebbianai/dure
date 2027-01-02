/**
 * The two-button "are you sure?" dialog. Figma `dure-UI` 3202:81879.
 *
 * One component, because there are now two of them: 기기 초기화 in 설정, and
 * 기본값으로 재설정 on the key-strip screen. Both frames draw the same thing —
 * a scrim, a `glass/bubble` card, a title, a line of consequence, and 취소
 * beside a light button whose label is destructive-coloured — and a second copy
 * would be two answers to "what does a confirmation look like here".
 *
 * # What the caller decides, and what it does not
 *
 * Copy and the confirming verb are the caller's. The shape, the focus trap and
 * the fact that Escape cancels are not: a dialog that traps a phone's focus
 * differently on two screens is a dialog somebody can get stuck in on one of
 * them.
 */

import "./confirmDialog.css";

import { element } from "./dom";
import { t } from "./i18n";
import type { RequestPresses } from "./requestPress";

export interface ConfirmDialogModel {
  readonly title: string;
  /** Optional leading paragraph in the normal text colour above `description`. */
  readonly lead?: string;
  /** One line: what happens if they go ahead. */
  readonly description: string;
  /** The verb on the confirming button — 초기화, 재설정. */
  readonly confirmLabel: string;
  /** What is asked for loses nothing: the button isn't coloured as a danger. */
  readonly plain?: boolean;
  /** Wait for the consequences before allowing confirmation. Cancel stays available. */
  readonly checking?: boolean;
  /** A warning just appeared and moved the button under the person's finger. */
  readonly presses?: RequestPresses;
  /** The work is already running; both buttons refuse further presses. */
  readonly busy?: boolean;
}

export interface ConfirmDialogActions {
  readonly cancel: () => void;
  readonly confirm: () => void;
}

const TITLE_ID = "confirm-dialog-title";
const LEAD_ID = "confirm-dialog-lead";
const DESCRIPTION_ID = "confirm-dialog-description";

export function renderConfirmDialog(
  model: ConfirmDialogModel,
  actions: ConfirmDialogActions,
): HTMLElement {
  const busy = model.busy === true;
  const overlay = element("div", "confirm-dialog");
  overlay.setAttribute("role", "alertdialog");
  overlay.setAttribute("aria-modal", "true");
  overlay.setAttribute("aria-labelledby", TITLE_ID);
  overlay.setAttribute(
    "aria-describedby",
    model.lead ? `${LEAD_ID} ${DESCRIPTION_ID}` : DESCRIPTION_ID,
  );
  overlay.setAttribute("aria-busy", String(busy || model.checking === true));

  const panel = element("div", "confirm-dialog__panel");
  const title = element("h2", "confirm-dialog__title", model.title);
  title.id = TITLE_ID;
  const lead = model.lead
    ? element("p", "confirm-dialog__lead", model.lead)
    : undefined;
  if (lead) lead.id = LEAD_ID;
  const description = element("p", "confirm-dialog__description", model.description);
  description.id = DESCRIPTION_ID;

  const actionsRow = element("div", "confirm-dialog__actions");
  const cancel = element("button", "confirm-dialog__button", t("취소"));
  cancel.type = "button";
  cancel.disabled = busy;
  cancel.addEventListener("click", actions.cancel);

  const confirm = element(
    "button",
    model.plain ? "confirm-dialog__button" : "confirm-dialog__button confirm-dialog__button--confirm",
    model.confirmLabel,
  );
  confirm.type = "button";
  const disabled = busy || model.checking === true;
  if (model.presses) model.presses.wire(confirm, "confirm", () => disabled, actions.confirm);
  else {
    confirm.disabled = disabled;
    confirm.addEventListener("click", actions.confirm);
  }

  overlay.addEventListener("keydown", (event) => {
    if (busy) return;
    if (event.key === "Escape") {
      event.preventDefault();
      actions.cancel();
      return;
    }
    if (event.key !== "Tab") return;
    if (confirm.disabled) {
      event.preventDefault();
      cancel.focus();
    } else if (event.shiftKey && document.activeElement === cancel) {
      event.preventDefault();
      confirm.focus();
    } else if (!event.shiftKey && document.activeElement === confirm) {
      event.preventDefault();
      cancel.focus();
    }
  });

  actionsRow.append(cancel, confirm);
  if (lead) panel.append(title, lead, description, actionsRow);
  else panel.append(title, description, actionsRow);
  overlay.append(panel);
  // Cancel takes the focus, never the destructive button: a stray Return must
  // not be the thing that resets somebody's strip.
  queueMicrotask(() => cancel.focus());
  return overlay;
}
