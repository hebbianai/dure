import { choose, questionAnswers } from "./agentChat";
import { hasOptionDescriptions, questionOptionButton } from "./agentChatPending";
import type { AgentChatPending } from "./agentChatPendingWire";
import { element, withMessageLang } from "./dom";
import { t } from "./i18n";
import type { AgentChatAction } from "./ipc";
import type { RequestPresses } from "./requestPress";

export type QuestionDraft = { selections: ReadonlySet<number>[]; others: string[] };

export function questionCard(
  pending: AgentChatPending & { kind: "question" },
  drafts: Map<string, QuestionDraft>,
  presses: RequestPresses,
  answering: string | undefined,
  answer: (pending: AgentChatPending, value: (AgentChatAction & { kind: "answer" })["answer"]) => void,
) {
  const draft = drafts.get(pending.request_id) ?? {
    selections: pending.questions.map(() => new Set<number>()),
    others: pending.questions.map(() => ""),
  };
  drafts.set(pending.request_id, draft);
  const card = element("div", "agent-chat__card");
  const submit = element("button", "pair-button pair-button--solid", t("agentChat.question.submit"));
  submit.type = "button";
  const ready = () => questionAnswers(pending.questions, draft.selections, draft.others);
  const refreshSubmit = presses.wire(
    submit,
    pending.request_id,
    () => answering !== undefined || ready() === undefined,
    () => {
      const answers = ready();
      if (!answers) return;
      void answer(pending, { kind: "question", answers });
    },
  );
  pending.questions.forEach((question, index) => {
    if (question.header) card.append(element("p", "agent-chat__card-hint", question.header));
    card.append(
      withMessageLang(element("p", "agent-chat__card-title", question.question), question.question),
    );
    const described = hasOptionDescriptions(question.options);
    const options = element(
      "div",
      described ? "agent-chat__options agent-chat__options--described" : "agent-chat__options",
    );
    const other = question.allow_other ? element("input", "agent-chat__other") : undefined;
    question.options.forEach((option, optionIndex) => {
      const button = questionOptionButton(option, "agent-chat");
      const selected = draft.selections[index]?.has(optionIndex) === true;
      button.setAttribute("aria-pressed", String(selected));
      presses.wire(button, pending.request_id, () => false, () => {
        if (other) {
          other.value = "";
          draft.others[index] = "";
        }
        draft.selections[index] = choose(draft.selections[index], optionIndex, question.multi_select);
        for (const [other, node] of [...options.children].entries()) {
          node.setAttribute("aria-pressed", String(draft.selections[index]?.has(other) === true));
        }
        refreshSubmit();
      });
      options.append(button);
    });
    card.append(options);
    if (other) {
      other.type = question.is_secret ? "password" : "text";
      other.placeholder = t("agentChat.question.other");
      other.value = draft.others[index] ?? "";
      other.addEventListener("input", () => {
        draft.others[index] = other.value;
        if (other.value && draft.selections[index]?.size) {
          draft.selections[index] = new Set();
          for (const node of options.children) node.setAttribute("aria-pressed", "false");
        }
        refreshSubmit();
      });
      card.append(other);
    }
  });
  const actions = element("div", "agent-chat__card-actions");
  actions.append(submit);
  card.append(actions);
  return card;
}
