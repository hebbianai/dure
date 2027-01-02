import { startStepSentence } from "@/lib/agents/startStepWords";
import { type AgentRemover, type RemovableAgent, type RemoveConfirmState, renderRemoveAgentConfirm } from "./agentRemove";
import { element, sheetShell } from "./dom";
import { currentLanguage, t } from "./i18n";
import type { FailedStart } from "./workList";

export function startWords(start: FailedStart): string {
	if (start.stage === "folder_not_trusted") return t("agents.startFailure.folderNotTrusted");
	const state = t("agents.startFailure.general");
	if (start.stage === "other") return state;
	if (start.stage === "interrupted") return `${state} ${t("work.failedStart.cutOff")}`;
	const reason = startStepSentence({
		stage: start.stage,
		providerId: start.providerId,
		errorCode: start.reason ?? "",
		sameAccount: true,
		branch: null,
	}, start.computer, t, currentLanguage());
	return reason === state ? state : `${state} ${reason}`;
}

export const startPlace = (start: FailedStart) => [start.projectName, start.computer].filter(Boolean).join(" · ");

interface Removal {
	failedStartKey?: string;
	removeConfirm?: RemoveConfirmState;
}

/** Re-read the open row on each list. Confirmation freezes the exact target. */
export function showRemoval(
	view: HTMLElement,
	state: Removal,
	setState: (next: Removal) => void,
	back: (dismiss: () => void) => () => void,
	remover: AgentRemover,
	current: () => FailedStart | undefined,
): void {
	const target = state.removeConfirm;
	if (target) {
		const close = back(() => {
			if (!target.busy) setState({ removeConfirm: undefined });
		});
		const cancel = () => {
			if (target.busy) return;
			close();
			if (target.unsent) target.openChat?.();
		};
		const confirm = async () => {
			if (target.busy) return;
			if (target.recheck && !(await target.recheck())) return;
			setState({ removeConfirm: { ...target, busy: true } });
			void remover.remove(target);
		};
		view.append(renderRemoveAgentConfirm(target, { cancel, confirm }));
		return;
	}
	const start = current();
	const dismiss = () => setState({ failedStartKey: undefined });
	if (start) view.append(renderFailedStart(start, back(dismiss), (removeConfirm) => setState({ failedStartKey: undefined, removeConfirm })));
	else queueMicrotask(dismiss);
}

export function renderFailedStart(
	start: FailedStart,
	dismiss: () => void,
	ask: (target: RemovableAgent) => void,
): HTMLElement {
	const { name, agentId, hubId, startFailedAtMs, hideOnRemove } = start;
	const { host, panel } = sheetShell(name, dismiss, "sheet--tray failed-start");
	host.setAttribute("role", "dialog");
	host.setAttribute("aria-modal", "true");
	host.setAttribute("aria-label", name);
	const said = element("div", "failed-start__said");
	const reason = element("p", "failed-start__reason", startWords(start));
	if (start.stage === "folder_not_trusted") reason.classList.add("failed-start__reason--muted");
	said.append(element("div", "work-row__facts", startPlace(start)), reason);
	panel.append(said);
	const remove = element("button", "pair-button pair-button--outline pair-button--block", t("agentRemove.action"));
	remove.type = "button";
	remove.dataset.remove = "";
	remove.disabled = !start.reachable;
	remove.addEventListener("click", () => ask({
		title: name, agentId, hubId, startFailedAtMs, ...(hideOnRemove ? { hideOnRemove } : {}),
	}));
	const close = element("button", "pair-button pair-button--ghost pair-button--block", t("common.close"));
	close.type = "button";
	close.addEventListener("click", dismiss);
	if (!start.removable) panel.append(element("p", "failed-start__away", t("work.failedStart.removeOnComputer")));
	else {
		panel.append(remove);
		if (!start.reachable) {
			const why = element("p", "failed-start__away", t("talk.unreachable", { computer: start.computer }));
			why.id = "failed-start-away";
			remove.setAttribute("aria-describedby", why.id);
			panel.append(why);
		}
	}
	panel.append(close);
	return host;
}
