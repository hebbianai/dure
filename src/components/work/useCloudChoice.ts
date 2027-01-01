import { useCallback, useEffect, useRef, useState } from "react";
import { type CloudChoice, cloudProvider, readCloudChoice } from "@/lib/work/cloudPlace";
import type { NewAgentChoices } from "@/lib/work/workNewStore";

/** The person's lasting choice for the repository in `path`, read each time New
 * opens on it. The start asks once more. */
export function useCloudChoice(enabled: boolean, choices: NewAgentChoices, path?: string) {
	const at = enabled && !choices.hostId && cloudProvider(choices.provider)?.decidable ? path : undefined;
	const [read, setRead] = useState<{ path: string; choice?: CloudChoice }>();
	const latest = useRef(0);
	const shown = useRef(at);
	shown.current = at;
	const refresh = useCallback(async () => {
		// Kept by a save that ends after New moved to another project.
		if (!at || shown.current !== at) return undefined;
		const request = ++latest.current;
		const choice = await readCloudChoice({ kind: "folder", path: at });
		if (request !== latest.current) return undefined;
		setRead({ path: at, choice });
		return choice;
	}, [at]);
	useEffect(() => {
		void refresh();
		return () => {
			latest.current += 1;
		};
	}, [refresh]);
	return { choice: at && read?.path === at ? read.choice : undefined, pending: !!at && read?.path !== at, refresh };
}

/** The choices with that lasting choice in them, unless the person picked a
 * place for this start. */
export function withCloudChoice(choices: NewAgentChoices, choice: CloudChoice | undefined): NewAgentChoices {
	// A restored start holds the choice as it was then.
	const { cloudSetFor, ...picked } = choices;
	const now: NewAgentChoices = cloudSetFor === undefined ? choices : { ...picked, cloudIfPossible: undefined };
	return now.autoProvider || !choice?.clouds.includes(now.provider) ||
		now.placeChosen ||
		now.hostId ||
		now.cloud ||
		now.cloudIfPossible
		? now
		: { ...now, cloudIfPossible: true, cloudSetFor: choice.repository };
}
