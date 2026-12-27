import { useEffect, useRef, useState } from "react";
import { create } from "zustand";
import type { ChatTurnFailureRecovery } from "@/components/agents/chat/ChatTurnFailureActions";
import type { GoOn } from "@/components/agents/chat/useGoOn";
import { useProviderCatalog } from "@/components/agents/useProviderCatalog";
import type { AgentRuntimeLaunchSelectionView } from "@/lib/agents/agentRuntimeLaunchSelection";
import { agentRuntimeSettingActions } from "@/lib/agents/agentRuntimeSettingActions";
import type { FailureLimit } from "@/lib/agents/chat/turnFailureReason";
import type { ProviderCatalogSource } from "@/lib/agents/providerModelCatalogSource";
import { t } from "@/lib/i18n";
import type { TeamNotice } from "@/lib/team/teamModel";
import { noticeKey, noticeText } from "@/lib/team/teamNotices";
import { showErrorToast } from "@/lib/toast";
import { modelWithRoom } from "@/lib/usage/quotaGroup";
import type { ModelGroups } from "@/lib/usage/registeredLoginUsage";
import type { Provider } from "@/types";

/** The groups of the login that `limit` stopped, where one beside the used-up
 * one has room. */
export function groupsWithRoom(limit: FailureLimit | undefined): ModelGroups | undefined {
	return limit?.groups?.withRoom.some((group) => group !== limit.model) ? limit.groups : undefined;
}

/** What each waiting change waits after, by its ID, as the answer to the press
 * said it. Kept outside the card, which comes and goes meanwhile. */
const useWaitReasons = create<Readonly<Record<string, string | undefined>>>(() => ({}));

/** That `model` waits, for what, and who tells the agent to go on then. */
function waitsText(model: string, reason: string | undefined, tells: boolean): string {
	const until =
		reason === "agent_background_work"
			? t("agents.chat.recovery.goOnWithModelAfterWork", { model })
			: reason === "agent_input_pending"
				? t("agents.chat.recovery.goOnWithModelAfterInput", { model })
				: t("agents.chat.recovery.goOnWithModelAfterRest", { model });
	const then = tells ? t("agents.chat.recovery.goOnWithModelThenTold") : t("agents.chat.recovery.goOnWithModelThenTell");
	return `${until} ${then}`;
}

/** What came of a press: the model stayed, Dure doesn't know whether it
 * changed, or it changed and the agent wasn't told, with why. */
type Failed = "unchanged" | "unconfirmed" | TeamNotice;

/** The press, with the facts a surface in another app words itself. */
export interface GoOnWithModel extends NonNullable<ChatTurnFailureRecovery["goOnWithModel"]> {
	/** The stop it goes on from. */
	readonly stop: string;
	/** The group of models whose limit is used up. */
	readonly group: string;
	readonly model: string;
	/** What `failed` says, as a word. */
	readonly outcome?: "unchanged" | "unconfirmed" | "untold";
}

/** That the model changed and the agent wasn't told, with the reason where one
 * is known and, while the button is there, what to press. */
function untoldText(model: string, notice: TeamNotice, again: boolean): string {
	return [
		t("agents.chat.recovery.goOnWithModelUntold", { model }),
		...(again ? [t("agents.chat.recovery.goOnAgain")] : []),
		...(noticeKey(notice.reason, notice.profile) === "team.notice.notDone" ? [] : [noticeText(notice, undefined)]),
	].join(" ");
}

/** Goes on, in one press, with a model of a group that has room on the same
 * login, for an agent whose model's group reached its `limit` (#4621): the
 * model change its `launch` settings make, which keeps the conversation, then
 * `goOn`. Work's card and the agent's own Chat both offer it from here. None
 * while no group is known to have room, or once the agent was told. */
export function useGoOnWithModel({
	provider,
	limit,
	launch,
	catalogSource,
	busy,
	goOn,
}: {
	readonly provider: Provider;
	readonly limit: FailureLimit | undefined;
	readonly launch: AgentRuntimeLaunchSelectionView | undefined;
	readonly catalogSource: ProviderCatalogSource | undefined;
	/** Its runtime changes now. */
	readonly busy: boolean;
	readonly goOn: GoOn | undefined;
}): GoOnWithModel | undefined {
	const groups = groupsWithRoom(limit);
	const { catalog, refresh } = useProviderCatalog(groups && catalogSource);
	const [failed, setFailed] = useState<{ stop: string; model: string; why: Failed }>();
	const waitsAfter = useWaitReasons((reasons) => reasons[launch?.pending?.requestId ?? ""]);
	const shown = useRef(true);
	useEffect(() => {
		shown.current = true;
		return () => {
			shown.current = false;
		};
	}, []);
	// The stop the agent stands at now: a change of model may have ended it.
	const standing = useRef(goOn?.stop);
	standing.current = goOn?.stop;
	const load = useRef(refresh);
	load.current = refresh;
	// The button names a model, so the login's models are read for it here and
	// not when a menu opens.
	const source = groups && catalogSource?.key;
	useEffect(() => {
		if (source !== undefined) void load.current();
	}, [source]);
	if (!groups || !launch?.loaded || !catalog || !goOn || goOn.told) return undefined;
	const { actions, modelOptions } = agentRuntimeSettingActions({
		provider,
		launch: {
			...launch,
			switchSelection: (update, expected, options) =>
				launch.switchSelection(update, expected, { ...options, goesOn: true }),
		},
		models: catalog.models,
		observedModel: null,
		busy,
	});
	const group = limit?.model;
	const pending = launch.pending;
	// One that ended without applying waits for nothing: the press asks again.
	if (pending && pending.error === undefined) {
		const next = pending.selection.model;
		if (group === undefined || next === null || next === launch.model) return undefined;
		const name = modelOptions.find(({ value }) => value === next)?.label ?? next;
		return {
			stop: goOn.stop,
			group,
			model: next,
			name,
			moving: false,
			waits: waitsText(name, waitsAfter, pending.goesOn === true),
			run: () => {},
		};
	}
	const model = modelWithRoom(
		groups,
		limit?.model,
		modelOptions.filter(({ unavailableReason }) => unavailableReason === undefined),
	);
	if (!model || group === undefined) return undefined;
	const why = failed?.stop === goOn.stop ? failed.why : undefined;
	const note =
		failed === undefined || why === undefined
			? undefined
			: why === "unchanged"
				? t("agents.chat.recovery.goOnWithModelFailed")
				: why === "unconfirmed"
					? t("agents.chat.recovery.goOnWithModelUnconfirmed")
					: untoldText(failed.model, why, true);
	const run = async () => {
		const pressed = { stop: goOn.stop, model: model.label };
		setFailed(undefined);
		const done = await actions["settings.model"]({ value: model.value });
		const { outcome } = done;
		if (outcome === "refused") return setFailed({ ...pressed, why: "unchanged" });
		if (outcome === "failed") return setFailed({ ...pressed, why: "unconfirmed" });
		// One that waits for the agent's rest hasn't changed the model yet: its
		// backend tells the agent once it has.
		if (done.outcome === "pending") {
			const { requestId, reasonCode } = (done.value ?? {}) as { requestId?: string; reasonCode?: string };
			if (requestId !== undefined) useWaitReasons.setState({ [requestId]: reasonCode });
			return;
		}
		const notice = await goOn.run();
		if (notice === undefined) return;
		// A terminal agent starts again with the model, and its card is gone.
		if (shown.current && standing.current === pressed.stop) setFailed({ ...pressed, why: notice });
		else showErrorToast(untoldText(model.label, notice, false));
	};
	return {
		stop: goOn.stop,
		group,
		model: model.value,
		name: model.label,
		moving: launch.switching,
		...(busy && !launch.switching && { blocked: true }),
		...(note !== undefined && { failed: note }),
		...(why !== undefined && { outcome: typeof why === "string" ? why : "untold" }),
		run: () => void run(),
	};
}
