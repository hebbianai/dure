import { useCallback, useEffect, useState } from "react";
import { type CloudChoice, cloudProvider, readCloudChoice } from "@/lib/work/cloudPlace";
import type { NewAgentChoices } from "@/lib/work/workNewStore";

/** The person's lasting choice for the repository in `path`, read each time New
 * opens on it. */
export function useCloudChoice(enabled: boolean, choices: NewAgentChoices, path?: string) {
	const at = enabled && !choices.hostId && cloudProvider(choices.provider)?.decidable ? path : undefined;
	const [read, setRead] = useState<{ path: string; choice?: CloudChoice }>();
	const [request, setRequest] = useState(0);
	useEffect(() => {
		if (!at) return;
		void request;
		let current = true;
		void readCloudChoice({ kind: "folder", path: at }).then(
			(choice) => current && setRead({ path: at, choice }),
		);
		return () => {
			current = false;
		};
	}, [at, request]);
	const refresh = useCallback(() => setRequest((value) => value + 1), []);
	return { choice: at && read?.path === at ? read.choice : undefined, refresh };
}

/** The choices with that lasting choice in them, unless the person picked a
 * place for this start. */
export function withCloudChoice(choices: NewAgentChoices, choice: CloudChoice | undefined): NewAgentChoices {
	return !choice?.clouds.includes(choices.provider) ||
		choices.placeChosen ||
		choices.hostId ||
		choices.cloud ||
		choices.cloudIfPossible
		? choices
		: { ...choices, cloudIfPossible: true, cloudSetFor: choice.repository };
}
