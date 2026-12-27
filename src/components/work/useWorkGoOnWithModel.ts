import { useEffect, useRef, useState } from "react";
import type { ChatTurnFailureRecovery } from "@/components/agents/chat/ChatTurnFailureActions";
import { useProviderCatalog } from "@/components/agents/useProviderCatalog";
import { useWorkLaunchSelection } from "@/components/work/useWorkLaunchSelection";
import type { WorkGoOn } from "@/components/work/WorkStoppedAgent";
import { agentRuntimeSettingActions } from "@/lib/agents/agentRuntimeSettingActions";
import type { FailureLimit } from "@/lib/agents/chat/turnFailureReason";
import { t } from "@/lib/i18n";
import { showErrorToast } from "@/lib/toast";
import { modelWithRoom } from "@/lib/usage/quotaGroup";
import type { Agent } from "@/types";

/** Goes on, in one press, with a model of a group that has room on the same
 * login, for an agent whose model's group reached its `limit` (#4621): the
 * model change About makes, which keeps the conversation, then `goOn`. None
 * while no group is known to have room, or once the agent was told. */
export function useWorkGoOnWithModel(
	agent: Agent,
	limit: FailureLimit | undefined,
	goOn: WorkGoOn | undefined,
): ChatTurnFailureRecovery["goOnWithModel"] {
	const usedUp = limit?.model;
	const groups = limit?.groups?.withRoom.some((group) => group !== usedUp) ? limit.groups : undefined;
	const { launch, catalogSource, busy } = useWorkLaunchSelection(agent, groups !== undefined);
	const { catalog, refresh } = useProviderCatalog(catalogSource);
	// What came of the last press here: the model stayed, or it changed and the
	// agent wasn't told.
	const [failed, setFailed] = useState<"model" | { untold: string }>();
	const shown = useRef(true);
	useEffect(() => {
		shown.current = true;
		return () => {
			shown.current = false;
		};
	}, []);
	const load = useRef(refresh);
	load.current = refresh;
	// The button names a model, so the login's models are read for it here and
	// not when a menu opens.
	const source = groups && catalogSource?.key;
	useEffect(() => {
		if (source !== undefined) void load.current();
	}, [source]);
	if (!groups || !launch?.loaded || launch.pending || !catalog || !goOn || goOn.told) return undefined;
	const { actions, modelOptions } = agentRuntimeSettingActions({
		provider: agent.provider,
		launch,
		models: catalog.models,
		observedModel: null,
		busy,
	});
	const model = modelWithRoom(
		groups,
		usedUp,
		modelOptions.filter(({ unavailableReason }) => unavailableReason === undefined),
	);
	if (!model) return undefined;
	const note = failed === "model" ? launch.errorMessage : failed?.untold;
	const run = async () => {
		setFailed(undefined);
		const { outcome } = await actions["settings.model"]({ value: model.value });
		if (outcome === "refused" || outcome === "failed") return setFailed("model");
		// One that waits for the agent's rest hasn't changed the model yet.
		if (outcome === "pending") return;
		const reason = await goOn.run();
		if (reason === undefined) return;
		const untold = t("agents.chat.recovery.goOnWithModelUntold", { model: model.label, reason });
		// A terminal agent starts again with the model, and its card is gone.
		if (shown.current) setFailed({ untold });
		else showErrorToast(untold);
	};
	return {
		name: model.label,
		moving: busy,
		...(note !== undefined && { failed: note }),
		run: () => void run(),
	};
}
