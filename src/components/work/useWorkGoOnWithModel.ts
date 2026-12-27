import { useEffect, useRef } from "react";
import type { ChatGoOn, ChatTurnFailureRecovery } from "@/components/agents/chat/ChatTurnFailureActions";
import { useProviderCatalog } from "@/components/agents/useProviderCatalog";
import { useWorkLaunchSelection } from "@/components/work/useWorkLaunchSelection";
import { agentRuntimeSettingActions } from "@/lib/agents/agentRuntimeSettingActions";
import type { FailureLimit } from "@/lib/agents/chat/turnFailureReason";
import { modelWithRoom } from "@/lib/usage/quotaGroup";
import type { Agent } from "@/types";

/** Goes on, in one press, with a model of a group that has room on the same
 * login, for an agent whose model's group reached its `limit` (#4621): the
 * model change About makes, which keeps the conversation, then `goOn`. None
 * while no group is known to have room, or once the agent was told. */
export function useWorkGoOnWithModel(
	agent: Agent,
	limit: FailureLimit | undefined,
	goOn: ChatGoOn | undefined,
): ChatTurnFailureRecovery["goOnWithModel"] {
	const groups = limit?.groups?.withRoom.length ? limit.groups : undefined;
	const { launch, catalogSource, busy } = useWorkLaunchSelection(agent, groups !== undefined);
	const { catalog, refresh } = useProviderCatalog(catalogSource);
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
		modelOptions.filter(({ unavailableReason }) => unavailableReason === undefined),
	);
	if (!model) return undefined;
	return {
		name: model.label,
		moving: busy,
		...(launch.errorMessage !== undefined && { failed: launch.errorMessage }),
		run: () =>
			void actions["settings.model"]({ value: model.value }).then(({ outcome }) => {
				// One that waits for the agent's rest hasn't changed the model yet.
				if (outcome === "applied" || outcome === "unchanged") goOn.run();
			}),
	};
}
