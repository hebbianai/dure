import { ProviderGlyph } from "@/components/agents/ProviderLogo";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { t } from "@/lib/i18n";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import {
	type BackendLaunchFeatureState,
	useBackendLaunchFeature,
} from "@/lib/settings/backendLaunchFeatures";
import { useOfferedLaunchFeatures } from "@/lib/settings/useOfferedLaunchFeatures";
import type { Provider } from "@/types";

/** A backend's own launch features (#2263), such as Claude Code's Code Mode.
 * The backend applies them to the agents it starts, from this app or on its
 * host, whatever this computer's setting; they are read and changed in that
 * backend's launch defaults, as `dure provider-defaults --backend` does.
 * Only the features this app offers show, as in Settings → General. A
 * backend that can't be reached, must be pinned again or pins no host key
 * has nothing to read here: its row says so. */
export function BackendLaunchFeatures({
	backend,
	name,
}: {
	backend: BackendStatus;
	/** What the backend's row is titled: its Host's name, or its profile. */
	name: string;
}) {
	const offered = useOfferedLaunchFeatures();
	if (
		backend.kind === "unreachable" ||
		backend.kind === "waiting" ||
		backend.kind === "gone" ||
		backend.kind === "replaced" ||
		backend.kind === "notPinned"
	)
		return null;
	return offered.map(({ provider, feature }) => (
		<BackendLaunchFeatureLine
			key={`${provider}:${feature}`}
			profileId={backend.profileId}
			name={name}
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
	name,
	provider,
	feature,
}: {
	profileId: string;
	name: string;
	provider: Provider;
	feature: string;
}) {
	const { state, writing, writeFailure, set, retry } = useBackendLaunchFeature(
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
			{/* The switch shows what the backend holds; a change it didn't take
			    says why, and asks for the same change again. */}
			{writeFailure && (
				<div
					role="status"
					className="flex flex-wrap items-center gap-x-1.5 gap-y-1 text-xs text-muted-foreground"
				>
					<span className="break-words">
						{t("settings.backends.launchFeature.failed", {
							backend: name,
						})}{" "}
						<span className="text-destructive">
							{t(`settings.backends.launchFeature.refusal.${writeFailure}`)}
						</span>
					</span>
					<Button
						size="xs"
						variant="ghost"
						disabled={writing}
						onClick={() => void set(state === "off")}
					>
						{t("common.retry")}
					</Button>
				</div>
			)}
		</div>
	);
}
