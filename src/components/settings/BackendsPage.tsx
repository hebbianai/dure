import { RefreshCw } from "lucide-react";
import { PageTitle } from "@/components/settings/PageTitle";
import {
	SettingRow,
	SettingsSection,
} from "@/components/settings/SettingsSection";
import { Button } from "@/components/ui/button";
import { DureLoader } from "@/components/ui/dure-loader";
import { currentLang, t } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import {
	type BackendStatus,
	backendsByAttention,
	MINIMUM_BACKEND_RELEASE,
} from "@/lib/platform/backendStatus";
import {
	type BackendUpdateRun,
	backendUpdateWaits,
	offersBackendUpdate,
	shownBackendUpdate,
	startBackendUpdate,
	useBackendUpdateStore,
} from "@/lib/platform/backendUpdate";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import { publicDocsSectionUrl } from "@/lib/platform/publicDocs";
import { cn } from "@/lib/utils";

/** Settings → Backends: every configured SSH backend and how it stands
 * against this app (#1751). The title bar warns only about an outdated one;
 * this page also says which have an update or can't be reached, and updates
 * one on an older release to this app's. */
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

interface RowLine {
	readonly text: string;
	/** The label of the link to the update steps, which also say how to add a
	 * backend's profile again. */
	readonly link?: string;
	readonly tone?: "progress" | "done" | "waiting" | "failed";
}

/** Where this window's update of the backend stands, once one started. */
function updateLine(run: BackendUpdateRun | undefined): RowLine | null {
	switch (run?.phase) {
		case "running":
			return {
				text: run.progress
					? t(`settings.backends.update.stage.${run.progress.stage}`, {
							name: run.progress.name ?? "",
						})
					: t("settings.backends.update.starting"),
				tone: "progress",
			};
		case "updated":
			return {
				text: t("settings.backends.update.updated", { version: run.version }),
				tone: "done",
			};
		case "failed":
			return {
				text: t(`settings.backends.update.failed.${run.failure}`),
				link: t("settings.backends.updateSteps"),
				tone: backendUpdateWaits(run.failure) ? "waiting" : "failed",
			};
		default:
			return null;
	}
}

/** What to do about a backend. */
function nextStep(
	backend: BackendStatus,
	appVersion: string | undefined,
): RowLine | null {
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
	const run = shownBackendUpdate(
		backend,
		useBackendUpdateStore((state) => state.runs[backend.profileId]),
	);
	const running = run?.phase === "running";
	const step = updateLine(run) ?? nextStep(backend, appVersion);
	const updatable =
		running || (offersBackendUpdate(backend) && run?.phase !== "updated");
	return (
		<div
			data-backend-row={backend.profileId}
			data-status={backend.kind}
			data-update={run?.phase}
			className="flex flex-col gap-2"
		>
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
							<span
								aria-live={step.tone ? "polite" : undefined}
								className={cn(
									step.tone === "done" && "text-foreground",
									step.tone === "failed" && "text-destructive",
								)}
							>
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
				<span className="flex items-center gap-2.5">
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
					{updatable && (
						// Legible while it runs, as a dimmed control reads as gone;
						// the store ignores a second press.
						<Button
							size="sm"
							variant={backend.kind === "outdated" ? "default" : "outline"}
							className="aria-busy:pointer-events-none"
							aria-busy={running}
							aria-disabled={running}
							onClick={() => void startBackendUpdate(backend)}
						>
							{running ? (
								<DureLoader decorative />
							) : (
								<RefreshCw className="size-3" />
							)}
							{running ? t("common.updating") : t("common.update")}
						</Button>
					)}
				</span>
			</SettingRow>
			{run?.phase === "failed" && run.detail && (
				<details className="text-xs text-muted-foreground">
					<summary className="cursor-pointer">{t("common.details")}</summary>
					<pre className="mt-2 max-h-48 overflow-auto whitespace-pre-wrap break-words font-mono text-meta">
						{run.detail}
					</pre>
				</details>
			)}
		</div>
	);
}
