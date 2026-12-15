import { ProviderGlyph } from "@/components/agents/ProviderLogo";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { Switch } from "@/components/ui/switch";
import { t } from "@/lib/i18n";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import {
	type BackendLaunchFeatureState,
	useBackendLaunchFeature,
} from "@/lib/settings/backendLaunchFeatures";
import { offeredLaunchFeatures } from "@/lib/settings/providerLaunchFeatures";
import type { Provider } from "@/types";

/** A backend's own launch features (#2263), such as Claude Code's Code Mode.
 * The backend applies them to the agents it starts, from this app or on its
 * host, whatever this computer's setting; they are read and changed in that
 * backend's launch defaults, as `dure provider-defaults --backend` does. A
 * backend that can't be reached or must be pinned again has nothing to read
 * here: its row says so. */
export function BackendLaunchFeatures({ backend }: { backend: BackendStatus }) {
	if (backend.kind === "unreachable" || backend.kind === "replaced")
		return null;
	return offeredLaunchFeatures().map(({ provider, feature }) => (
		<BackendLaunchFeatureLine
			key={`${provider}:${feature}`}
			profileId={backend.profileId}
			provider={provider}
			feature={feature}
		/>
	));
}

/** The line under a feature's title, by where it stands on the backend. */
function descKey(feature: string, state: BackendLaunchFeatureState): string {
	return state === "on" || state === "off"
		? `settings.backends.launchFeature.${feature}.desc`
		: `settings.backends.launchFeature.${state}`;
}

function BackendLaunchFeatureLine({
	profileId,
	provider,
	feature,
}: {
	profileId: string;
	provider: Provider;
	feature: string;
}) {
	const { state, writing, writeFailed, set, retry } = useBackendLaunchFeature(
		profileId,
		provider,
		feature,
	);
	if (state === "reading") return null;
	const title = t(`settings.general.launchFeature.${feature}.title`);
	return (
		<div
			className="flex flex-col gap-1.5"
			data-backend-launch-feature={`${provider}:${feature}`}
			data-state={state}
		>
			<div className="flex items-start justify-between gap-3">
				<p className="flex min-w-0 flex-col gap-0.5 text-xs text-muted-foreground">
					<span className="flex items-center gap-1.5 text-foreground">
						<ProviderGlyph provider={provider} className="size-3.5" />
						{title}
					</span>
					<span className="break-words">{t(descKey(feature, state))}</span>
				</p>
				{(state === "on" || state === "off") && (
					<Switch
						checked={state === "on"}
						disabled={writing}
						aria-label={title}
						onCheckedChange={(enabled) => void set(enabled)}
					/>
				)}
				{state === "unreadable" && (
					<Button size="sm" variant="ghost" onClick={retry}>
						{t("common.retry")}
					</Button>
				)}
			</div>
			{writeFailed && (
				<ErrorText>
					{t("settings.backends.launchFeature.writeFailed")}
				</ErrorText>
			)}
		</div>
	);
}
