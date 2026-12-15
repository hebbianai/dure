import { Pin, RefreshCw } from "lucide-react";
import type { ReactNode } from "react";
import { BackendLaunchFeatures } from "@/components/settings/BackendLaunchFeatures";
import {
	BackendMessages,
	useClientLinkConsents,
} from "@/components/settings/BackendMessages";
import { BackendRelays } from "@/components/settings/BackendRelays";
import { PageTitle } from "@/components/settings/PageTitle";
import {
	SettingRow,
	SettingsSection,
} from "@/components/settings/SettingsSection";
import { Button } from "@/components/ui/button";
import { DureLoader } from "@/components/ui/dure-loader";
import { currentLang, t } from "@/lib/i18n";
import {
	type BackendAction,
	type BackendActionFailure,
	type BackendActionRun,
	backendActionWaits,
	offeredBackendAction,
	shownBackendAction,
	shownBackendStatusKind,
	startBackendAction,
	useBackendActionStore,
} from "@/lib/platform/backendActions";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import {
	type BackendStatus,
	backendsByAttention,
	MINIMUM_BACKEND_RELEASE,
} from "@/lib/platform/backendStatus";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import {
	type PublicDocsSection,
	publicDocsSectionUrl,
} from "@/lib/platform/publicDocs";
import { cn } from "@/lib/utils";

/** Settings → Backends: every configured SSH backend and how it stands
 * against this app (#1751). The title bar warns about a replaced or an
 * outdated one; this page also says which have an update or can't be
 * reached. It updates one on an older release to this app's, and pins one
 * another generation replaced again (#1932). Each says whether its agents may
 * message this computer's agents, and turns that on or off, and which other
 * backend's agents they may message through this computer (#1799). Each
 * also has its own launch features, such as Code Mode (#2263). */
export function BackendsPage() {
	const backends = useBackendCompatibilityStore((state) => state.backends);
	const { read, reload } = useClientLinkConsents();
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
						>
							<BackendMessages
								backend={backend}
								read={read}
								onChanged={reload}
							/>
							<BackendRelays
								backend={backend}
								backends={backends}
								read={read}
								onChanged={reload}
							/>
							<BackendLaunchFeatures backend={backend} />
						</BackendRow>
					))
				)}
			</SettingsSection>
		</>
	);
}

/** A link to the docs section that says what to do. */
interface StepsLink {
	readonly label: string;
	readonly section: PublicDocsSection;
}

interface RowLine {
	readonly text: string;
	readonly link?: StepsLink;
	readonly tone?: "progress" | "done" | "waiting" | "failed";
}

/** The update steps, which also say how to pin a backend's profile again. */
const updateSteps = (label: string): StepsLink => ({
	label: t(label),
	section: "update-a-backend",
});

/** Refusals whose next step is another section than the action's own. */
const FAILURE_STEPS: Partial<Record<BackendActionFailure, () => StepsLink>> = {
	otherBackend: () => ({
		label: t("settings.backends.addAgainSteps"),
		section: "add-a-remote-backend",
	}),
};

/** Each action's control and the keys of what its run says. */
const ACTION_UI = {
	update: {
		icon: RefreshCw,
		label: "common.update",
		busy: "common.updating",
		starting: "settings.backends.update.starting",
		done: "settings.backends.update.updated",
		steps: "settings.backends.updateSteps",
	},
	repin: {
		icon: Pin,
		label: "settings.backends.repin.label",
		busy: "settings.backends.repin.busy",
		starting: "settings.backends.repin.starting",
		done: "settings.backends.repin.done",
		steps: "settings.backends.repinSteps",
	},
} as const satisfies Record<BackendAction, unknown>;

/** Where this window's action for the backend stands, once one started. */
function actionLine(run: BackendActionRun | undefined): RowLine | null {
	if (!run) return null;
	const ui = ACTION_UI[run.action];
	switch (run.phase) {
		case "running":
			return {
				text: run.progress
					? t(`settings.backends.update.stage.${run.progress.stage}`, {
							name: run.progress.name ?? "",
						})
					: t(ui.starting),
				tone: "progress",
			};
		case "done":
			return {
				text: t(ui.done, { version: run.version ?? "" }),
				tone: "done",
			};
		case "failed":
			return {
				text: t(`settings.backends.${run.action}.failed.${run.failure}`),
				link: FAILURE_STEPS[run.failure]?.() ?? updateSteps(ui.steps),
				tone: backendActionWaits(run.failure) ? "waiting" : "failed",
			};
	}
}

/** What to do about a backend. */
function nextStep(
	backend: BackendStatus,
	appVersion: string | undefined,
): RowLine | null {
	const update = updateSteps("settings.backends.updateSteps");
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
		case "replaced":
			return { text: t("settings.backends.next.replaced") };
		case "unreachable":
			return {
				text: t("settings.backends.next.unreachable"),
				link: updateSteps("settings.backends.repinSteps"),
			};
		default:
			return null;
	}
}

function BackendRow({
	backend,
	appVersion,
	children,
}: {
	backend: BackendStatus;
	appVersion: string | undefined;
	/** What the row says below its status, such as its messages line. */
	children?: ReactNode;
}) {
	const { remote } = backend;
	const run = shownBackendAction(
		backend,
		useBackendActionStore((state) => state.runs[backend.profileId]),
	);
	const running = run?.phase === "running";
	const kind = shownBackendStatusKind(backend, run);
	// A backend being checked anew has no release to show yet.
	const version =
		kind !== "checking" && "version" in backend ? backend.version : null;
	const step = actionLine(run) ?? nextStep(backend, appVersion);
	const link = step?.link;
	const action = offeredBackendAction(backend, run);
	const ui = action ? ACTION_UI[action] : null;
	// The row that warns is the call to action: the backend lacks what this
	// app needs, or can't be used here until it is pinned again.
	const warns = kind === "outdated" || kind === "replaced";
	return (
		<div
			data-backend-row={backend.profileId}
			data-status={kind}
			data-action={run?.action}
			data-action-phase={run?.phase}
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
								{link && (
									<>
										{" "}
										<button
											type="button"
											className="text-xs text-muted-foreground underline underline-offset-4 hover:text-foreground"
											onClick={() =>
												void openExternalUrl(
													publicDocsSectionUrl(currentLang(), link.section),
												)
											}
										>
											{link.label}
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
							warns ? "font-medium text-status-warn" : "text-muted-foreground",
						)}
					>
						{t(`settings.backends.status.${kind}`)}
					</span>
					{action && ui && (
						// Legible while it runs, as a dimmed control reads as gone;
						// the store ignores a second press.
						<Button
							size="sm"
							variant={warns ? "default" : "outline"}
							className="aria-busy:pointer-events-none"
							aria-busy={running}
							aria-disabled={running}
							onClick={() => void startBackendAction(backend, action)}
						>
							{running ? (
								<DureLoader decorative />
							) : (
								<ui.icon className="size-3" />
							)}
							{t(running ? ui.busy : ui.label)}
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
			{children}
		</div>
	);
}
