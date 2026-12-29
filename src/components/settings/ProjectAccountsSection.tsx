// "Accounts for each project" section in Settings › Agents (#4643, #3734).
// One row per project: this computer first, then each remote server.
// Only Dure's main window may edit or clear a project's accounts.
import { Fragment, useEffect, useMemo, useRef, useState } from "react";
import { useHeldAnswers } from "@/components/common/useHeldAnswers";
import { SettingsSection } from "@/components/settings/SettingsSection";
import {
	type ProjectAccountsPlaceState,
	type ProjectAccountsRowState,
	useProjectAccountsSettings,
} from "@/components/settings/useProjectAccountsSettings";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { t } from "@/lib/i18n";
import {
	type ProjectAllowedAccountV1,
	projectAccountsGoesByOtherApp,
} from "@/lib/ipc/dureProjectAccounts";
import {
	accountEntryKey,
	buildSavedProjectAccounts,
	DEFAULT_ACCOUNT_ID,
	formatOutsideAgentsList,
	savedEntryMatchesAccount,
	type SelectableProjectAccount,
	summarizeProjectAccounts,
} from "@/lib/settings/projectAccountsModel";
import { refusalDetails, unpinnedServerLine } from "@/lib/settings/serverPhones";
import { isMainWindow } from "@/lib/workspace/window/windows";
import { PROVIDERS, type Provider } from "@/types";

export interface ProjectAccountsSectionProps {
	readonly targetProject?: string;
	readonly targetServer?: string;
	/** Optional overrides for tests and visual fixtures. */
	readonly places?: readonly ProjectAccountsPlaceState[];
	readonly mainWindow?: boolean;
	readonly initialEditingProjectId?: string;
	readonly initialOtherAppProjectId?: string;
	readonly initialEmptyConfirmProjectId?: string;
	readonly onSave?: (
		profileId: string,
		projectId: string,
		accounts: readonly ProjectAllowedAccountV1[],
		replace?: boolean,
	) => Promise<void>;
	readonly onClear?: (
		profileId: string,
		projectId: string,
		replace?: boolean,
	) => Promise<void>;
}

export function ProjectAccountsSection({
	targetProject,
	targetServer,
	places: providedPlaces,
	mainWindow,
	initialEditingProjectId,
	initialOtherAppProjectId,
	initialEmptyConfirmProjectId,
	onSave: providedSave,
	onClear: providedClear,
}: ProjectAccountsSectionProps) {
	const live = useProjectAccountsSettings(providedPlaces === undefined);
	const places = providedPlaces ?? live.places;
	const save = providedSave ?? live.save;
	const clear = providedClear ?? live.clear;
	const canEdit = mainWindow ?? isMainWindow();
	const shownPlaces = places.filter((place) => place.projects.length > 0);
	if (shownPlaces.length === 0) return null;

	return (
		<SettingsSection
			label={t("settings.projectAccounts.title")}
			className="@container gap-4"
			data-part="projectAccounts"
		>
			<p className="text-xs text-muted-foreground">
				{t("settings.projectAccounts.description")}
			</p>
			{!canEdit && (
				<p className="text-xs text-muted-foreground">
					{t("settings.projectAccounts.mainWindowOnly")}
				</p>
			)}
			{shownPlaces.map((place) => (
				<section
					key={place.profileId}
					className="flex flex-col gap-3"
					data-slot="project-accounts-place"
				>
					{shownPlaces.length > 1 && (
						<h4 className="text-xs font-medium break-words text-muted-foreground">
							{place.server?.name ?? t("common.backend.thisComputer")}
						</h4>
					)}
					{place.projects.map((project) => (
						<ProjectAccountsRow
							key={`${place.profileId}:${project.projectId}`}
							place={place}
							project={project}
							canEdit={canEdit}
							targeted={
								Boolean(targetProject) &&
								(project.projectId === targetProject ||
									project.projectName === targetProject) &&
								(!targetServer || targetServer === place.profileId)
							}
							initialEditing={project.projectId === initialEditingProjectId}
							initialOtherApp={project.projectId === initialOtherAppProjectId}
							initialEmptyConfirm={
								project.projectId === initialEmptyConfirmProjectId
							}
							onSave={(accounts, replace) =>
								save(place.profileId, project.projectId, accounts, replace)
							}
							onClear={(replace) =>
								clear(place.profileId, project.projectId, replace)
							}
						/>
					))}
				</section>
			))}
		</SettingsSection>
	);
}

function ProjectAccountsRow({
	place,
	project,
	canEdit,
	targeted,
	initialEditing,
	initialOtherApp,
	initialEmptyConfirm,
	onSave,
	onClear,
}: {
	place: ProjectAccountsPlaceState;
	project: ProjectAccountsRowState;
	canEdit: boolean;
	targeted: boolean;
	initialEditing?: boolean;
	initialOtherApp?: boolean;
	initialEmptyConfirm?: boolean;
	onSave: (
		accounts: readonly ProjectAllowedAccountV1[],
		replace?: boolean,
	) => Promise<void>;
	onClear: (replace?: boolean) => Promise<void>;
}) {
	const rowRef = useRef<HTMLDivElement>(null);
	const changeButtonRef = useRef<HTMLButtonElement>(null);
	const [editing, setEditing] = useState(Boolean(initialEditing));
	const [mode, setMode] = useState<"any" | "only">(
		project.restricted ? "only" : "any",
	);
	const [selected, setSelected] = useState<ReadonlySet<string>>(() =>
		initialSelectedKeys(project, place.availableAccounts),
	);
	const [confirmingEmpty, setConfirmingEmpty] = useState(
		Boolean(initialEmptyConfirm),
	);
	const [otherAppAction, setOtherAppAction] = useState<
		"save" | "clear" | null
	>(initialOtherApp ? "save" : null);
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState<string>();
	const { answers, pressHandlers } = useHeldAnswers(
		undefined,
		otherAppAction !== null,
	);

	useEffect(() => {
		if (!targeted) return;
		rowRef.current?.scrollIntoView?.({ block: "center" });
		changeButtonRef.current?.focus({ preventScroll: true });
	}, [targeted]);

	const openEditor = (startOnly = project.restricted) => {
		setMode(startOnly ? "only" : "any");
		setSelected(initialSelectedKeys(project, place.availableAccounts));
		setConfirmingEmpty(false);
		setOtherAppAction(null);
		setError(undefined);
		setEditing(true);
	};

	const summaryGroups = useMemo(
		() => summarizeProjectAccounts(project.accounts, place.availableAccounts),
		[project.accounts, place.availableAccounts],
	);

	const removedSaved = useMemo(
		() =>
			project.accounts.filter(
				(saved) =>
					!place.availableAccounts.some((candidate) =>
						savedEntryMatchesAccount(saved, candidate),
					),
			),
		[project.accounts, place.availableAccounts],
	);

	const groupedAvailable = useMemo(() => {
		const map = new Map<Provider, SelectableProjectAccount[]>();
		for (const account of place.availableAccounts) {
			const list = map.get(account.providerId) ?? [];
			list.push(account);
			map.set(account.providerId, list);
		}
		return [...map.entries()];
	}, [place.availableAccounts]);

	const resolveAccountLabel = (providerId: string, accountId: string) => {
		const match = place.availableAccounts.find(
			(a) => a.providerId === providerId && a.accountId === accountId,
		);
		if (match) return match.label;
		return accountId === DEFAULT_ACCOUNT_ID
			? t("common.systemDefault")
			: accountId;
	};

	const toggleAccount = (key: string) => {
		setConfirmingEmpty(false);
		setSelected((prev) => {
			const next = new Set(prev);
			if (next.has(key)) next.delete(key);
			else next.add(key);
			return next;
		});
	};

	const submitSave = async (replace = false) => {
		if (mode === "any") {
			await submitClear(replace);
			return;
		}
		const entries = buildSavedProjectAccounts(
			selected,
			place.availableAccounts,
			removedSaved,
		);
		if (entries.length === 0 && !confirmingEmpty && !replace) {
			setConfirmingEmpty(true);
			return;
		}
		setBusy(true);
		setError(undefined);
		try {
			await onSave(entries, replace);
			setConfirmingEmpty(false);
			setOtherAppAction(null);
			setEditing(false);
		} catch (cause) {
			if (place.server && projectAccountsGoesByOtherApp(cause)) {
				setOtherAppAction("save");
				return;
			}
			setError(
				(place.server && unpinnedServerLine(cause, place.server.name)) ||
					t("settings.projectAccounts.saveFailed", {
						error: refusalDetails(cause),
					}),
			);
		} finally {
			setBusy(false);
		}
	};

	const submitClear = async (replace = false) => {
		setBusy(true);
		setError(undefined);
		try {
			await onClear(replace);
			setConfirmingEmpty(false);
			setOtherAppAction(null);
			setEditing(false);
		} catch (cause) {
			if (place.server && projectAccountsGoesByOtherApp(cause)) {
				setOtherAppAction("clear");
				return;
			}
			setError(
				(place.server && unpinnedServerLine(cause, place.server.name)) ||
					t("settings.projectAccounts.saveFailed", {
						error: refusalDetails(cause),
					}),
			);
		} finally {
			setBusy(false);
		}
	};

	const outsideAgentsLine =
		project.outsideAgents.length > 0
			? t(
					project.outsideAgents.length === 1
						? "settings.projectAccounts.outsideAgentsOne"
						: "settings.projectAccounts.outsideAgentsMany",
					{
						count: project.outsideAgents.length,
						agents: formatOutsideAgentsList(
							project.outsideAgents,
							resolveAccountLabel,
						),
					},
				)
			: null;

	return (
		<div
			ref={rowRef}
			data-slot="project-accounts-row"
			data-project-id={project.projectId}
			className="flex min-w-0 flex-col gap-1.5 rounded-md border border-border/60 bg-background/40 px-3 py-2.5 text-sm [overflow-wrap:anywhere]"
		>
			<div className="flex min-w-0 flex-wrap items-center justify-between gap-x-3 gap-y-1.5">
				<div className="min-w-0 font-medium text-foreground">
					{project.projectName}
				</div>
				{canEdit && !editing && (
					<div className="flex shrink-0 flex-wrap items-center gap-1.5">
						{project.unreadable ? (
							<>
								<Button
									ref={changeButtonRef}
									type="button"
									size="xs"
									variant="outline"
									disabled={busy}
									onClick={() => openEditor(true)}
								>
									{t("settings.projectAccounts.chooseAccounts")}
								</Button>
								<Button
									type="button"
									size="xs"
									variant="ghost"
									disabled={busy}
									onClick={() => void submitClear()}
								>
									{t("settings.projectAccounts.allowAny")}
								</Button>
							</>
						) : (
							<Button
								ref={changeButtonRef}
								type="button"
								size="xs"
								variant="outline"
								disabled={busy}
								onClick={() => openEditor(project.restricted)}
							>
								{t("settings.projectAccounts.change")}
							</Button>
						)}
					</div>
				)}
			</div>
			{project.unreadable ? (
				<p className="text-xs text-status-warn">
					{t("settings.projectAccounts.unreadable")}
				</p>
			) : !project.restricted ? (
				<p className="text-xs text-muted-foreground">
					{t("settings.projectAccounts.anyAccount")}
				</p>
			) : project.accounts.length === 0 ? (
				<p className="text-xs text-status-warn">
					{t("settings.projectAccounts.empty")}
				</p>
			) : (
				<p className="text-xs text-muted-foreground">
					{summaryGroups.map((group, groupIdx) => (
						<Fragment key={group.providerId}>
							{groupIdx > 0 && " · "}
							<span>{group.providerLabel}: </span>
							{group.items.map((item, itemIdx) => (
								<Fragment key={item.key}>
									{itemIdx > 0 && ", "}
									{item.warn ? (
										<span className="text-status-warn">
											{t(
												item.warn === "removed"
													? "settings.projectAccounts.removedTag"
													: "settings.projectAccounts.signedOutTag",
												{ name: item.label },
											)}
										</span>
									) : (
										<span>{item.label}</span>
									)}
								</Fragment>
							))}
						</Fragment>
					))}
				</p>
			)}

			{outsideAgentsLine && (
				<p
					data-slot="project-accounts-outside-agents"
					className="text-xs text-muted-foreground"
				>
					{outsideAgentsLine}
				</p>
			)}

			{editing && canEdit && (
				<div
					data-slot="project-accounts-editor"
					className="mt-1 flex flex-col gap-3 border-t border-border/60 pt-2.5"
				>
					<div className="flex flex-col gap-1.5">
						<label className="flex cursor-pointer items-center gap-2 text-xs">
							<input
								type="radio"
								name={`project-accounts-mode-${place.profileId}-${project.projectId}`}
								checked={mode === "any"}
								disabled={busy}
								onChange={() => {
									setMode("any");
									setConfirmingEmpty(false);
								}}
							/>
							<span>{t("settings.projectAccounts.anyAccount")}</span>
						</label>
						<label className="flex cursor-pointer items-center gap-2 text-xs">
							<input
								type="radio"
								name={`project-accounts-mode-${place.profileId}-${project.projectId}`}
								checked={mode === "only"}
								disabled={busy}
								onChange={() => setMode("only")}
							/>
							<span>{t("settings.projectAccounts.onlyThese")}</span>
						</label>
					</div>

					{mode === "only" && (
						<div className="flex flex-col gap-2.5 pl-4">
							{groupedAvailable.map(([providerId, accounts]) => (
								<div key={providerId} className="flex flex-col gap-1">
									<div className="text-xs font-medium text-foreground">
										{PROVIDERS[providerId]?.label ?? providerId}
									</div>
									{accounts.map((account) => {
										const key = accountEntryKey(
											account.providerId,
											account.accountId,
										);
										return (
											<label
												key={key}
												className="flex cursor-pointer flex-wrap items-baseline gap-2 text-xs"
											>
												<input
													type="checkbox"
													checked={selected.has(key)}
													disabled={busy}
													onChange={() => toggleAccount(key)}
												/>
												<span>{account.label}</span>
												{account.status && (
													<span className="text-status-warn">
														{account.status.text}
													</span>
												)}
											</label>
										);
									})}
								</div>
							))}
							{removedSaved.length > 0 && (
								<div className="flex flex-col gap-1">
									{removedSaved.map((saved) => {
										const key = accountEntryKey(
											saved.providerId,
											saved.accountId,
										);
										const providerLabel =
											PROVIDERS[saved.providerId as Provider]?.label ??
											saved.providerId;
										return (
											<label
												key={key}
												className="flex cursor-pointer flex-wrap items-baseline gap-2 text-xs text-status-warn"
											>
												<input
													type="checkbox"
													checked={selected.has(key)}
													disabled={busy}
													onChange={() => toggleAccount(key)}
												/>
												<span>
													{providerLabel}:{" "}
													{t("settings.projectAccounts.removedTag", {
														name: saved.accountId,
													})}
												</span>
											</label>
										);
									})}
								</div>
							)}
						</div>
					)}

					{confirmingEmpty && mode === "only" && (
						<p role="status" className="text-xs font-medium text-status-warn">
							{t("settings.projectAccounts.emptyConfirm")}
						</p>
					)}

					{!otherAppAction && (
						<div className="flex flex-wrap items-center gap-2">
							<Button
								type="button"
								size="xs"
								disabled={busy}
								onClick={() => void submitSave(false)}
							>
								{confirmingEmpty && mode === "only"
									? t("settings.projectAccounts.emptySaveConfirm")
									: t("common.save")}
							</Button>
							<Button
								type="button"
								size="xs"
								variant="ghost"
								disabled={busy}
								onClick={() => {
									setEditing(false);
									setConfirmingEmpty(false);
									setOtherAppAction(null);
									setError(undefined);
								}}
							>
								{t("common.cancel")}
							</Button>
						</div>
					)}
				</div>
			)}

			{otherAppAction && (
				<div
					data-slot="project-accounts-other-app"
					className="mt-1 flex flex-col items-start gap-2 border-t border-border/60 pt-2"
					{...pressHandlers}
				>
					<p role="status" className="text-xs text-status-warn">
						{t("settings.projectAccounts.otherApp")}
					</p>
					<div className="flex flex-wrap gap-2">
						<Button
							type="button"
							size="xs"
							variant="outline"
							disabled={busy}
							onClick={() => setOtherAppAction(null)}
						>
							{t("common.cancel")}
						</Button>
						<Button
							type="button"
							size="xs"
							variant="outline"
							disabled={busy}
							onClick={(click) => {
								if (!answers(click)) return;
								if (otherAppAction === "clear") void submitClear(true);
								else void submitSave(true);
							}}
						>
							{t("settings.projectAccounts.replaceAndSave")}
						</Button>
					</div>
				</div>
			)}

			{error && <ErrorText>{error}</ErrorText>}
		</div>
	);
}

function initialSelectedKeys(
	project: ProjectAccountsRowState,
	available: readonly SelectableProjectAccount[],
): ReadonlySet<string> {
	const keys = new Set<string>();
	for (const saved of project.accounts) {
		const match = available.find((candidate) =>
			savedEntryMatchesAccount(saved, candidate),
		);
		if (match) {
			keys.add(accountEntryKey(match.providerId, match.accountId));
		} else {
			keys.add(accountEntryKey(saved.providerId, saved.accountId));
		}
	}
	return keys;
}
