import { PageTitle } from "@/components/settings/PageTitle";
import {
	SettingRow,
	SettingsSection,
} from "@/components/settings/SettingsSection";
import { currentLang, t } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import {
	type BackendStatus,
	backendsByAttention,
	MINIMUM_BACKEND_RELEASE,
} from "@/lib/platform/backendStatus";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import { publicDocsSectionUrl } from "@/lib/platform/publicDocs";
import { cn } from "@/lib/utils";

/** Settings → Backends: every configured SSH backend and how it stands
 * against this app (#1751). The title bar warns only about an outdated one;
 * this page also says which have an update or can't be reached. */
export function BackendsPage() {
	const backends = useBackendCompatibilityStore((state) => state.backends);
	const appVersion = useBackendCompatibilityStore(
		(state) => state.compatibility?.backend?.packageVersion,
	);
	return (
		<>
			<PageTitle
				title={t("settings.backends.title")}
				desc={t("settings.backends.description")}
			/>
			<SettingsSection first>
				{backends.length === 0 ? (
					<p className="font-mono text-xs text-muted-foreground">
						{t("settings.backends.empty")}
					</p>
				) : (
					backendsByAttention(backends).map((backend) => (
						<BackendRow
							key={backend.profileId}
							backend={backend}
							appVersion={appVersion}
						/>
					))
				)}
			</SettingsSection>
		</>
	);
}

/** What to do about a backend, and the label of its link to the update
 * steps, which also say how to add a backend's profile again. */
function nextStep(
	backend: BackendStatus,
	appVersion: string | undefined,
): { readonly text: string; readonly link?: string } | null {
	const update = t("settings.backends.updateSteps");
	switch (backend.kind) {
		case "outdated":
			return {
				text:
					backend.reason === "fix"
						? t("settings.backends.next.fix", {
								minimum: MINIMUM_BACKEND_RELEASE,
							})
						: t("settings.backends.next.features"),
				link: update,
			};
		case "behind":
			return {
				text: t("settings.backends.next.behind", { app: appVersion ?? "" }),
				link: update,
			};
		case "unreachable":
			return {
				text: t("settings.backends.next.unreachable"),
				link: t("settings.backends.addAgainSteps"),
			};
		default:
			return null;
	}
}

function BackendRow({
	backend,
	appVersion,
}: {
	backend: BackendStatus;
	appVersion: string | undefined;
}) {
	const version = "version" in backend ? backend.version : null;
	const { remote } = backend;
	const step = nextStep(backend, appVersion);
	return (
		<div data-backend-row={backend.profileId} data-status={backend.kind}>
			<SettingRow
				title={backend.profileId}
				desc={
					<span className="flex flex-col gap-1.5">
						{(version || remote) && (
							<span className="flex min-w-0 flex-wrap gap-x-1.5 font-mono">
								{version && (
									<span>{t("settings.backends.release", { version })}</span>
								)}
								{version && remote && <span aria-hidden>·</span>}
								{remote && (
									<span className="truncate">
										{`${remote.user}@${remote.host}:${remote.port}`}
									</span>
								)}
							</span>
						)}
						{step && (
							<span>
								{step.text}
								{step.link && (
									<>
										{" "}
										<button
											type="button"
											className="text-xs text-muted-foreground underline underline-offset-4 hover:text-foreground"
											onClick={() =>
												void openExternalUrl(
													publicDocsSectionUrl(
														currentLang(),
														"update-a-backend",
													),
												)
											}
										>
											{step.link}
										</button>
									</>
								)}
							</span>
						)}
					</span>
				}
			>
				<span
					role="status"
					className={cn(
						"text-xs",
						backend.kind === "outdated"
							? "font-medium text-status-warn"
							: "text-muted-foreground",
					)}
				>
					{t(`settings.backends.status.${backend.kind}`)}
				</span>
			</SettingRow>
		</div>
	);
}
