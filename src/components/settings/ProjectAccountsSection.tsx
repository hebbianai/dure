// "Accounts for each project" section in Settings › Agents (#4643, #3734).
// One row per project: this computer first, then each remote server.
// Only Dure's main window may edit or clear a project's accounts.
import {
	AccountKeepRow,
	AccountKeepsContext,
	ProjectAccountOption,
} from "./AccountKeepRow";
import { Fragment, useEffect, useMemo, useRef, useState } from "react";
import { KeepWhole } from "@/components/common/KeepWhole";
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
	initialSelectedProjectAccountKeys,
	keptProjectNames,
	sameKeptAccount,
	removedEntryKey,
	savedEntryMatchesAccount,
	type SelectableProjectAccount,
	summarizeProjectAccounts,
} from "@/lib/settings/projectAccountsModel";
import {
	refusalDetails,
	unpinnedServerLine,
} from "@/lib/settings/serverPhones";
import { isMainWindow } from "@/lib/workspace/window/windows";
import { PROVIDERS, type Provider } from "@/types";

export interface ProjectAccountsSectionProps {
	readonly children?: React.ReactNode;
	readonly onKeep?: ReturnType<typeof useProjectAccountsSettings>["keep"];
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
	children,
	onKeep,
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
	const keep = onKeep ?? live.keep;
	const shownPlaces = places.filter(
		(place) => place.projects.length > 0 || place.keeps?.unreadable.length,
	);

	return (
		<>
			<AccountKeepsContext.Provider value={{ places, canEdit, onKeep: keep }}>
				{children}
			</AccountKeepsContext.Provider>
			{shownPlaces.length > 0 && (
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
							{place.keeps?.unreadable.map((file) => (
								<p
									key={file.fileName}
									className="text-xs text-status-warn break-all"
								>
									{t("settings.accountKeep.damaged", {
										account: file.fileName,
									})}
								</p>
							))}
							{!children &&
								place.keeps &&
								place.availableAccounts.map((account) => (
									<AccountKeepRow
										key={accountEntryKey(account.providerId, account.accountId)}
										account={account}
										place={place}
										canEdit={canEdit}
										onKeep={keep}
										showName
									/>
								))}
							{place.keeps?.records
								.filter(
									(r) =>
										!place.availableAccounts.some(
											(a) =>
												a.providerId === r.account.providerId &&
												a.accountId === r.account.accountId,
										),
								)
								.map(({ account }) => (
									<AccountKeepRow
										key={accountEntryKey(account.providerId, account.accountId)}
										account={{
											...account,
											label: t("settings.projectAccounts.removedTag", {
												name: account.accountId,
											}),
										}}
										place={place}
										canEdit={canEdit}
										onKeep={keep}
										showName
									/>
								))}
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
									initialOtherApp={
										project.projectId === initialOtherAppProjectId
									}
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
			)}
		</>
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
	const rowCanEdit = canEdit && !project.loadFailed;
	const [editing, setEditing] = useState(
		Boolean(initialEditing) && !project.loadFailed,
	);
	const [mode, setMode] = useState<"any" | "only">(
		project.restricted ? "only" : "any",
	);
	const [selected, setSelected] = useState<ReadonlySet<string>>(() =>
		initialSelectedProjectAccountKeys(
			project.accounts,
			place.availableAccounts,
		),
	);
	const [confirmingEmpty, setConfirmingEmpty] = useState(
		Boolean(initialEmptyConfirm),
	);
	const [otherAppAction, setOtherAppAction] = useState<"save" | "clear" | null>(
		initialOtherApp ? "save" : null,
	);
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
		if (!rowCanEdit) return;
		setMode(startOnly ? "only" : "any");
		setSelected(
			initialSelectedProjectAccountKeys(
				project.accounts,
				place.availableAccounts,
			),
		);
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
		if (!rowCanEdit) return;
		if (mode === "any") {
			await submitClear(replace);
			return;
		}
		const entries = buildSavedProjectAccounts(
			selected,
			place.availableAccounts,
			removedSaved,
			project.accounts,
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
		if (!rowCanEdit) return;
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
				{rowCanEdit && !editing && (
					<div className="flex shrink-0 flex-wrap items-center gap-1.5">
						<Button
							ref={changeButtonRef}
							type="button"
							size="xs"
							variant="outline"
							disabled={busy}
							onClick={() =>
								openEditor(project.unreadable || project.restricted)
							}
						>
							{t("settings.projectAccounts.change")}
						</Button>
					</div>
				)}
			</div>
			{project.loadFailed ? (
				<p className="text-xs text-status-warn">
					{t("settings.projectAccounts.loadFailed")}
				</p>
			) : project.unreadable ? (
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
										<span className="whitespace-nowrap text-status-warn">
											{t(
												item.warn === "removed"
													? "settings.projectAccounts.removedTag"
													: "settings.projectAccounts.signedOutTag",
												{ name: item.label },
											)}
										</span>
									) : (
										<span className="whitespace-nowrap">{item.label}</span>
									)}
								</Fragment>
							))}
						</Fragment>
					))}
				</p>
			)}

			{place.keeps?.records
				.filter(
					(record) =>
						!record.projectIds.includes(project.projectId) &&
						project.accounts.some((a) => sameKeptAccount(a, record.account)),
				)
				.map((record) => (
					<p
						key={accountEntryKey(
							record.account.providerId,
							record.account.accountId,
						)}
						className="text-xs text-status-warn"
					>
						{t("settings.accountKeep.refusal", {
							account: resolveAccountLabel(
								record.account.providerId,
								record.account.accountId,
							),
							projects: keptProjectNames(record.projectIds, place.projects),
						})}
					</p>
				))}
			{outsideAgentsLine && (
				<p
					data-slot="project-accounts-outside-agents"
					className="text-xs text-muted-foreground"
				>
					{outsideAgentsLine}
				</p>
			)}

			{editing && rowCanEdit && (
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
											<ProjectAccountOption
												key={key}
												checked={selected.has(key)}
												disabled={busy}
												onChange={() => toggleAccount(key)}
											>
												<span>{account.label}</span>
												{account.status && (
													<span className="text-status-warn">
														{account.status.text}
													</span>
												)}
											</ProjectAccountOption>
										);
									})}
								</div>
							))}
							{removedSaved.length > 0 && (
								<div className="flex flex-col gap-1">
									{removedSaved.map((saved) => {
										const key = removedEntryKey(saved);
										const providerLabel =
											PROVIDERS[saved.providerId as Provider]?.label ??
											saved.providerId;
										return (
											<ProjectAccountOption
												removed
												key={key}
												checked={selected.has(key)}
												disabled={busy}
												onChange={() => toggleAccount(key)}
											>
												<span>
													{providerLabel}:{" "}
													{t("settings.projectAccounts.removedTag", {
														name: saved.accountId,
													})}
												</span>
											</ProjectAccountOption>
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
					<p role="status" className="text-xs break-words text-status-warn">
						<KeepWhole
							text={t("settings.projectAccounts.otherApp", {
								server: place.server?.name ?? place.profileId,
							})}
							name={place.server?.name ?? place.profileId}
						/>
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
