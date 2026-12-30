/** One view for both of the agent's own chats. */
import "./agentLoadRow.css";
import { workedDurationIn } from "@/lib/ui/compactDuration";
import { type AgentLoadNotice, newContextPress, sendContextRequest } from "./agentLoadWire";
import { type LoadChoice, type LoadState, chooseLoad, finishLoad, handingOver, loadDisplay, receiveLoad } from "./agentLoadState";
import iconX from "./assets/icon-x.svg";
import { element, glyph, sheetShell } from "./dom";
import { enter } from "./enterMotion";
import { type AgentLoadPort, createHandoverFollow } from "./handoverFollow";
import { currentLanguage, t } from "./i18n";

export interface LoadOptions {
  readonly load?: AgentLoadPort;
  readonly holdBack?: (close: () => void) => () => void;
}

const reasons = new Map([
  ["too_long", "agents.handover.tooLong"],
  ["empty", "agents.handover.empty"],
  ["question", "agents.handover.question"],
  ["interrupted", "agents.handover.interrupted"],
  ["interleaved", "agents.handover.interleaved"],
  ["changed", "agents.handover.changed"],
]);

function sentence(row: NonNullable<ReturnType<typeof loadDisplay>>, terminal: boolean) {
  switch (row.kind) {
    case "offer": {
      const lang = currentLanguage();
      const time = workedDurationIn(lang, row.held_up_seconds * 1000);
      const duration = (lang === "en" ? time.replace(/ hrs?\b/, " h") : time).replaceAll(" ", "\u00a0");
      return t("agents.compaction.line", { duration });
    }
    case "starting": return t(terminal ? "agents.handover.starting" : "agents.handover.startingChat");
    case "compacting": return t("common.compactingConversation");
    case "waiting": return t(row.compact ? "agents.compaction.waiting" : "agents.handover.waiting");
    case "writing": return t("agents.handover.writing");
    case "uncertain": return t("agents.handover.uncertain");
    case "failed": {
      if (row.reason === "busy") return t("agents.handover.busy");
      const reason = t(reasons.get(row.reason ?? "") ?? "agents.handover.unconfirmed");
      return t(row.compact ? "agents.compaction.failed" : "agents.handover.failed", { reason });
    }
  }
}

export function createAgentLoadRow(
  { load: port, holdBack }: LoadOptions, terminal: boolean, changed: () => void, refresh?: (replace: boolean) => void,
) {
  const node = element("section", "agent-load");
  node.hidden = true;
  const line = element("p");
  line.setAttribute("role", "status");
  // Its own paragraph: a change in the other sentence must not have it read again.
  const handedLine = element("p", "agent-load-handed");
  handedLine.setAttribute("role", "status");
  let controlsDrawn: string | undefined;
  let questionDrawn: string | undefined;
  let compacting = false;
  let state: LoadState = {};
  let pending = false;
  let sheet: HTMLElement | undefined;
  let release: (() => void) | undefined;
  let waiting = 0;
  const active = () => handingOver(state.load);
  const follow = createHandoverFollow(port, () => {
    // A Chat keeps its agent ID throughout. Its listing alone cannot tell
    // the new page from the old one while the handover is still running.
    if (!active()) refresh?.(true);
  }, () => {
    if (active()) state = { ...state, load: undefined };
    draw();
    changed();
    refresh?.(false);
  });
  const keyboard = new MutationObserver(() => draw());

  async function choose(choice: LoadChoice) {
    if (!port || state.sending) return;
    state = chooseLoad(state, choice, newContextPress);
    draw();
    const press = state.sending;
    if (!press) return;
    const answer = await sendContextRequest(!!state.offered, port.hubId, port.target, press.request)
      ?.catch(() => undefined);
    if (state.sending !== press) return;
    state = finishLoad(state, press, answer?.outcome ?? "lost");
    draw();
  }

  const button = (choice: LoadChoice, label: string) => {
    const close = choice === "dismiss";
    const control = element("button", close ? "icon-tap" : "pair-button pair-button--outline");
    control.type = "button";
    control.disabled = !!state.sending;
    if (close) {
      control.setAttribute("aria-label", label);
      control.append(glyph(iconX, 18));
    } else control.textContent = label;
    control.addEventListener("click", () => {
      // A detached control belonged to a different question or episode.
      if (node.contains(control) || sheet?.contains(control)) void choose(choice);
    });
    return control;
  };

  function draw() {
    keyboard.disconnect();
    if (state.load?.hand_off || (state.load?.line && !state.load.handover)) {
      keyboard.observe(document.documentElement, { attributes: true, attributeFilter: ["data-keyboard"] });
    }
    const typing = document.documentElement.dataset.keyboard === "on";
    const hand = pending || typing ? undefined : state.load?.hand_off;
    const handed = hand && t(!hand.workers ? "agents.compaction.handed" :
      hand.workers === 1 ? "agents.compaction.handedOne" : "agents.compaction.handedMany",
    { name: hand.name, work: hand.work, count: hand.workers ?? 0 });
    if (!handed) handedLine.remove();
    else if (handedLine.textContent !== handed) handedLine.textContent = handed;
    const row = loadDisplay(state, pending, typing);
    if (!row || (row.kind === "compacting" && compacting)) {
      if (state.question) state = { ...state, question: undefined };
      drawQuestion();
      if (handed) {
        node.hidden = false;
        if (node.childElementCount !== 1 || node.firstElementChild !== handedLine) node.replaceChildren(handedLine);
        controlsDrawn = undefined;
      } else if (!node.hidden) {
        node.hidden = true;
        node.replaceChildren();
        controlsDrawn = undefined;
      }
      return;
    }

    // A notice can arrive between touch down and release. Keep the controls
    // in place while their actions and the episode they act on are the same.
    const words = [sentence(row, terminal)];
    if (active() && waiting) {
      words.push(waiting === 1 ? t("agents.kept.waitingOne") : t("agents.kept.waiting", { count: waiting }));
    }
    if (state.problem) words.push(t(`agents.context.${state.problem}`));
    const text = words.join(" ");
    if (line.textContent !== text) line.textContent = text;
    const controls = JSON.stringify([
      row.episode, row.kind, row.kind === "offer" ? row.fresh : row.compact, !!state.sending, currentLanguage(),
    ]);
    if (controls !== controlsDrawn) {
      controlsDrawn = controls;
      node.hidden = false;
      node.replaceChildren(...(handed ? [handedLine] : []), line);
      if (row.kind === "offer") node.append(button("ask", t(row.fresh ? "agents.handover.action" : "agents.compaction.action")));
      if (row.kind === "waiting") {
        node.append(button("cancel", t(row.compact ? "agents.compaction.withdraw" : "agents.handover.withdraw")));
      }
      if (row.kind === "failed") node.append(button(row.compact ? "summary" : "retry", t("chat.retry")));
      if (row.kind === "uncertain") node.append(button("resend", t("agents.handover.resend")));
      if (row.kind === "offer" || row.kind === "failed" || row.kind === "uncertain") {
        node.append(button("dismiss", t("agents.compaction.hide")));
      }
    } else if (handed && !node.contains(handedLine)) node.prepend(handedLine);
    drawQuestion();
  }

  function drawQuestion() {
    const fresh = state.question === "handover";
    const question = state.question && JSON.stringify([state.question, fresh && state.load?.can_compact, currentLanguage()]);
    if (question === questionDrawn) return;
    questionDrawn = question;
    const opening = !sheet;
    sheet?.remove();
    sheet = undefined;
    release?.();
    release = undefined;
    node.inert = !!state.question;
    if (!state.question) return;
    const title = t(fresh ? "agents.handover.title" : "agents.compaction.title");
    const close = () => void choose("close");
    const { host, panel } = sheetShell(title, close, "sheet--tray agent-load-sheet");
    host.setAttribute("role", "dialog");
    host.setAttribute("aria-modal", "true");
    host.setAttribute("aria-label", title);
    host.addEventListener("keydown", (event) => {
      if (event.key === "Escape") close();
    });
    panel.append(element("p", "sheet__note", t(fresh ? "agents.handover.body" : "agents.compaction.body")));
    panel.append(button("confirm", t(fresh ? "agents.handover.confirm" : "agents.compaction.confirm")));
    if (fresh && state.load?.can_compact) panel.append(button("summary", t("agents.compaction.action")));
    panel.append(button("close", t(fresh ? "agents.handover.cancel" : "agents.compaction.cancel")));
    sheet = host;
    if (opening) enter(host);
    document.body.append(host);
    panel.tabIndex = -1;
    panel.focus({ preventScroll: true });
    release = holdBack?.(close);
  }

  return {
    node, active,
    offered: () => !!state.offered,
    moving: () => active() || !!follow.episode(),
    starting: () => state.load?.handover?.state === "starting",
    waiting(count: number) {
      if (waiting !== count) {
        waiting = count;
        if (active()) draw();
      }
      return active() && count ? t("agents.kept.handover") : undefined;
    },
    following: follow.episode,
    blocksReconnect: follow.blocksReconnect,
    pause() {
      follow.pause();
      state = active() ? { offered: state.offered, load: state.load } : {};
      draw();
    },
    resume: follow.resume,
    arrive: follow.arrive,
    ended() {
      const job = state.load?.handover;
      if (job && active() && (terminal || job.state !== "starting")) follow.start(job.episode);
    },
    read(notice: AgentLoadNotice) {
      if (!port) return;
      const before = state.load?.handover;
      state = receiveLoad(state, notice);
      const job = state.load?.handover;
      if (!state.offered || job?.compact || job?.state === "failed") {
        follow.stop();
      } else if (job?.state === "waiting" || job?.state === "writing") {
        // The watch is back on the original conversation.
        follow.stop();
      } else if (job?.state === "starting") {
        if (terminal) follow.start(job.episode);
        else follow.stop();
      } else if (job?.state === "uncertain" && before && before.state !== "uncertain") {
        follow.start(job.episode);
      } else if (!job && before?.state === "waiting") {
        follow.stop();
      } else if (!job && before && !before.compact && (before.state === "writing" || before.state === "starting")) {
        follow.start(before.episode);
      }
      draw();
      changed();
    },
    blocked(next: boolean) {
      if (pending === next) return;
      pending = next;
      draw();
    },
    compactingShown(shown: boolean) {
      if (compacting === shown) return;
      compacting = shown;
      draw();
    },
    hide() {
      follow.stop();
      state = {};
      draw();
    },
  };
}
