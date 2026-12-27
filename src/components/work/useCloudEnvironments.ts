import { useEffect, useRef, useState } from "react";
import type { BackendLogins } from "@/lib/agents/backendLoginRegistry";
import {
	cloudProvider,
	readCloudEnvironments,
	type CloudChoices,
} from "@/lib/work/cloudPlace";
import { useWorkNewStore, type NewAgentChoices } from "@/lib/work/workNewStore";

/** Load when Cloud is selected, even if the person never opens its submenu. */
export function useCloudEnvironments(
	enabled: boolean,
	choices: NewAgentChoices,
	logins: BackendLogins,
	path?: string,
) {
	const { provider, accountId } = choices;
	const active =
		enabled && !!choices.cloud && !!cloudProvider(provider)?.environments;
	const generation = logins.registry?.profiles.find(
		(profile) => profile.referenceId === accountId,
	)?.credentialGeneration;
	const previousLogin = useRef(generation);
	const scope =
		active && accountId && generation
			? JSON.stringify([provider, accountId, generation, path])
			: undefined;
	const [loaded, setLoaded] = useState<{
		scope: string;
		choices: CloudChoices;
	}>();

	useEffect(() => {
		if (!enabled || !logins.registry) return;
		const state = useWorkNewStore.getState();
		if (
			previousLogin.current &&
			previousLogin.current !== generation &&
			state.choices?.cloud?.environmentId
		) {
			state.change({ cloud: { kind: "cloud" } });
		}
		previousLogin.current = generation;
	}, [enabled, generation, logins.registry]);

	useEffect(() => {
		setLoaded(undefined);
		if (!scope || !generation || !accountId) return;
		let current = true;
		const initial = useWorkNewStore.getState().choices?.cloud;
		void readCloudEnvironments(provider, accountId, generation, path).then(
			(items) => {
				if (!current) return;
				const state = useWorkNewStore.getState();
				// Explicit picks (including Default), restored drafts and in-flight
				// requests take precedence over a late catalog response.
				if (
					items.lastUsed &&
					initial &&
					!initial.environmentId &&
					state.choices?.cloud === initial &&
					!state.attempt
				) {
					state.change({
						cloud: { kind: "cloud", environmentId: items.lastUsed },
					});
				}
				setLoaded({ scope, choices: items });
			},
		);
		return () => {
			current = false;
		};
	}, [scope, generation, accountId, provider, path]);

	return {
		scope,
		loading:
			active &&
			!!accountId &&
			(logins.loading || (!!scope && loaded?.scope !== scope)),
		choices: scope && loaded?.scope === scope ? loaded.choices : { recent: [] },
	};
}
