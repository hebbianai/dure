import {
	ArrowUp,
	ArrowUpToLine,
	ChevronDown,
	Paperclip,
	Play,
	X,
} from "lucide-react";
import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { useProviderCatalog } from "@/components/agents/useProviderCatalog";
import { useLocalDayTick } from "@/components/spaces/useNowTick";
import { Button } from "@/components/ui/button";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuSeparator,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { InsetPanel } from "@/components/ui/inset-panel";
import { WholeWords } from "@/components/ui/whole-words";
import {
	accountChoiceLabel,
	appAccountChoices,
	registryLoginChoices,
} from "@/lib/agents/agentAccountChoices";
import { resolveAgentRuntimeCredentialPreparation } from "@/lib/agents/agentRuntimeCredentialSwitch";
import { useBackendLogins } from "@/lib/agents/backendLoginRegistry";
import { providerCatalogSource } from "@/lib/agents/providerModelCatalogSource";
import { catalogModelMenu } from "@/lib/agents/providerModels";
import {
	launchPermissionLabel,
	providerLaunchPermissionOverrides,
	type LaunchPermissionSelection,
} from "@/lib/agents/providerPermissions";
import { currentLang, subscribeLang, t } from "@/lib/i18n";
import type { DureAgentRunPermissionOverrideV1 } from "@/lib/ipc/dureAgentRun";
import {
	getQueuedAgentStart,
	type QueuedStartDetail,
} from "@/lib/ipc/dureAgentStartQueue";
import {
	assertDureBackendRouteAuthority,
	resolveSelectedDureBackendRouteAuthority,
} from "@/lib/ipc/dureBackend";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { showErrorToast } from "@/lib/toast";
import {
	canStartQueuedItemNow,
	formatQueueAddedTime,
	formatQueueWaitReason,
	queuedEntryServerName,
	queueProviderLabel,
	queueRecoveryKind,
	type QueuedStartFieldPatch,
	type QueuedWorkEntry,
} from "@/lib/work/workStartQueue";
import {
	removeQueuedWorkItemWithUndo,
	reorderQueuedWorkItem,
	replaceQueuedWorkItemField,
	startQueuedWorkItemNow,
} from "@/lib/work/workStartQueueActions";
import { useWorkStartQueueStore } from "@/lib/work/workStartQueueStore";
import {
	useWorkStartQueueAccounts,
	useWorkStartQueueSshHosts,
} from "./useWorkStartQueueAccounts";
import { PROVIDERS, type Provider } from "@/types";

export interface WorkWaitingQueueDetailProps {
	readonly entry: QueuedWorkEntry;
	/** Optional detail override for tests and QA fixtures. */
	readonly initialDetail?: QueuedStartDetail;
	/** Optional clock override for deterministic tests and captures. */
	readonly nowMs?: number;
	/** Optional remote server display name override for tests and captures. */
	readonly serverName?: string | null;
	readonly loadDetail?: (
		profileId: string,
		queueId: string,
	) => Promise<QueuedStartDetail | undefined>;
	readonly onStartNow?: (entry: QueuedWorkEntry) => Promise<boolean>;
	readonly onReorder?: (
		entry: QueuedWorkEntry,
		direction: "up" | "first",
	) => Promise<boolean>;
	readonly onRemove?: (entry: QueuedWorkEntry) => Promise<boolean>;
	readonly onReplaceField?: (
		profileId: string,
		detail: QueuedStartDetail,
		patch: Exclude<QueuedStartFieldPatch, { kind: "undo" }>,
	) => Promise<string | null>;
}

const defaultLoadDetail = async (
	profileId: string,
	queueId: string,
): Promise<QueuedStartDetail | undefined> => {
	const routeAuthority =
		useWorkStartQueueStore.getState().byProfile[profileId]?.routeAuthority;
	const snapshot = await getQueuedAgentStart(
		profileId,
		queueId,
		routeAuthority,
	);
	return snapshot?.item;
};

function isKnownProvider(providerId: string | null): providerId is Provider {
	return providerId !== null && providerId in PROVIDERS;
}

function formatPermissionMode(mode: string | null): string | null {
	if (!mode) return null;
	if (
		mode === "require_approvals" ||
		mode === "auto_edit" ||
		mode === "bypass_approvals"
	) {
		return launchPermissionLabel(mode);
	}
	return mode;
}

function attachmentBasename(path: string): string {
	const normalized = path.replace(/\\/g, "/");
	const index = normalized.lastIndexOf("/");
	return index >= 0 ? normalized.slice(index + 1) : normalized;
}

/** Detail pane for a queued new-agent start selected from the Work sidebar (#4858).
 * Shows "#N in line · Added {time}" with NO "Waiting" chip, an untruncated
 * reason line, Start now / reorder / Take out (with Undo) actions, and inline
 * single-field recovery for removed accounts, models, or permissions. */
export function WorkWaitingQueueDetail({
	entry,
	initialDetail,
	nowMs: fixedNowMs,
	serverName: serverNameOverride,
	loadDetail = defaultLoadDetail,
	onStartNow = startQueuedWorkItemNow,
	onReorder = reorderQueuedWorkItem,
	onRemove = removeQueuedWorkItemWithUndo,
	onReplaceField = replaceQueuedWorkItemField,
}: WorkWaitingQueueDetailProps) {
	const day = useLocalDayTick();
	void day;
	const lang = useSyncExternalStore(subscribeLang, currentLang, currentLang);
	const nowMs = fixedNowMs ?? Date.now();
	const [fetchedDetail, setFetchedDetail] = useState<QueuedStartDetail | null>(
		initialDetail ?? null,
	);
	const [busy, setBusy] = useState(false);

	useEffect(() => {
		if (initialDetail) {
			setFetchedDetail(initialDetail);
			return;
		}
		let cancelled = false;
		setFetchedDetail(null);
		void loadDetail(entry.profileId, entry.item.queueId)
			.then((next) => {
				if (!cancelled && next) setFetchedDetail(next);
			})
			.catch(() => {
				// Fall back gracefully to summary fields already in store.
			});
		return () => {
			cancelled = true;
		};
	}, [
		entry.key,
		entry.profileId,
		entry.item.queueId,
		entry.item.updatedAtMs,
		initialDetail,
		loadDetail,
	]);

	// Always reflect live summary fields (position, waitReason, canStartNow) from
	// the store while preserving full note & restore payload from `get`.
	const detail: QueuedStartDetail = useMemo(
		() =>
			fetchedDetail && fetchedDetail.queueId === entry.item.queueId
				? {
						...fetchedDetail,
						position: entry.item.position,
						waitReason: entry.item.waitReason,
						canStartNow: entry.item.canStartNow,
						updatedAtMs: entry.item.updatedAtMs,
					}
				: {
						...entry.item,
						note: entry.item.notePreview,
						restore: null,
					},
		[entry.item, fetchedDetail],
	);

	const recoveryKind = queueRecoveryKind(detail.waitReason);
	const provider: Provider | undefined = isKnownProvider(detail.providerId)
		? detail.providerId
		: undefined;
	const accounts = useWorkStartQueueAccounts();
	const sshHosts = useWorkStartQueueSshHosts();
	const routeAuthority = useWorkStartQueueStore(
		(state) => state.byProfile[entry.profileId]?.routeAuthority,
	);
	const serverName =
		serverNameOverride !== undefined
			? serverNameOverride
			: queuedEntryServerName(entry.profileId, routeAuthority, sshHosts);
	const isLocal = entry.profileId === LOCAL_BACKEND_PROFILE;
	const logins = useBackendLogins(
		recoveryKind === "account" && provider ? entry.profileId : undefined,
		provider ?? "claude",
		{ open: recoveryKind === "account", observe: false },
	);
	const accountChoices = useMemo(() => {
		if (recoveryKind !== "account" || !provider) return [];
		return !isLocal
			? logins.registry
				? registryLoginChoices(provider, logins.registry).choices
				: []
			: appAccountChoices(provider, accounts, logins.registry).choices;
	}, [accounts, isLocal, logins.registry, provider, recoveryKind]);

	const catalog = useProviderCatalog(
		recoveryKind === "model" && provider
			? providerCatalogSource(provider, entry.profileId, undefined)
			: undefined,
	);
	const models = useMemo(
		() =>
			recoveryKind === "model" && provider
				? catalogModelMenu(provider, catalog.catalog?.models ?? []).options
				: [],
		[catalog.catalog?.models, provider, recoveryKind],
	);
	const permissionOverrides = useMemo(
		() =>
			recoveryKind === "permission" && provider
				? providerLaunchPermissionOverrides(provider)
				: [],
		[provider, recoveryKind],
	);

	const canStartNow = canStartQueuedItemNow(detail);
	const reasonText = formatQueueWaitReason(detail.waitReason, nowMs, lang, {
		serverName,
		providerId: detail.providerId,
	});
	const addedText = formatQueueAddedTime(detail.createdAtMs, nowMs, lang);
	const attachments = Array.isArray(detail.restore?.start.attachments)
		? detail.restore.start.attachments.filter(
				(value): value is string => typeof value === "string" && value.length > 0,
			)
		: [];

	const runAction = async (work: () => Promise<unknown>) => {
		if (busy) return;
		setBusy(true);
		try {
			await work();
		} finally {
			setBusy(false);
		}
	};

	const handlePickAccount = (accountId: string | null) => {
		if (!provider || !detail.restore) return;
		void runAction(async () => {
			try {
				const route =
					useWorkStartQueueStore.getState().byProfile[entry.profileId]
						?.routeAuthority ??
					(await resolveSelectedDureBackendRouteAuthority(entry.profileId));
				const prepare = resolveAgentRuntimeCredentialPreparation({
					provider,
					backendProfileId: entry.profileId,
					routeAuthority: route,
					action: { targetCredentialId: accountId },
					agent: undefined,
					accounts,
				});
				const executionProfile = await prepare({
					routeAuthority: route,
					checkpoint: () => {},
					assertRouteAuthority: async () => {
						await assertDureBackendRouteAuthority(route);
					},
				});
				await onReplaceField(entry.profileId, detail, {
					kind: "account",
					executionProfile,
				});
			} catch (error) {
				showErrorToast(error instanceof Error ? error.message : String(error));
			}
		});
	};

	const handlePickModel = (model: string | null) => {
		if (!detail.restore) return;
		void runAction(() =>
			onReplaceField(entry.profileId, detail, { kind: "model", model }),
		);
	};

	const handlePickPermission = (permission: LaunchPermissionSelection) => {
		if (!detail.restore) return;
		void runAction(() =>
			onReplaceField(entry.profileId, detail, {
				kind: "permission",
				permission,
			}),
		);
	};

	const providerLabel = queueProviderLabel(detail.providerId);
	const permissionLabel = formatPermissionMode(detail.permissionMode);

	return (
		<section
			data-slot="work-waiting-queue-detail"
			className="flex min-h-0 min-w-0 flex-1 flex-col"
		>
			<header className="flex h-10 shrink-0 items-center justify-between gap-3 border-b border-glass-hairline px-4">
				<h1 className="m-0 min-w-0 truncate text-xs font-medium text-foreground">
					{detail.title}
				</h1>
				<span
					data-slot="work-queue-detail-meta"
					className="shrink-0 text-meta text-muted-foreground tabular-nums"
				>
					{serverName
						? t("work.queue.detail.positionAddedOnServer", {
								position: detail.position,
								server: serverName,
								added: addedText,
							})
						: t("work.queue.detail.positionAdded", {
								position: detail.position,
								added: addedText,
							})}
				</span>
			</header>
			<div className="min-h-0 flex-1 overflow-y-auto px-6 py-6">
				<div className="mx-auto flex w-full max-w-2xl flex-col gap-5">
					<div className="flex flex-col gap-3">
						<p
							data-slot="work-queue-detail-reason"
							className="m-0 text-sm text-foreground break-words [overflow-wrap:anywhere]"
						>
							<WholeWords text={reasonText} />
						</p>
						<div className="flex flex-wrap items-center gap-2">
							<Button
								type="button"
								size="sm"
								variant={canStartNow ? "default" : "outline"}
								disabled={busy || !canStartNow}
								className="gap-1.5"
								onClick={() => void runAction(() => onStartNow(entry))}
							>
								<Play aria-hidden="true" className="size-3.5 fill-current" />
								{t("work.queue.action.startNow")}
							</Button>
							{detail.position > 1 && (
								<Button
									type="button"
									size="sm"
									variant="outline"
									disabled={busy}
									className="gap-1.5"
									onClick={() =>
										void runAction(() => onReorder(entry, "up"))
									}
								>
									<ArrowUp aria-hidden="true" className="size-3.5" />
									{t("work.queue.action.moveUp")}
								</Button>
							)}
							{detail.position > 2 && (
								<Button
									type="button"
									size="sm"
									variant="outline"
									disabled={busy}
									className="gap-1.5"
									onClick={() =>
										void runAction(() => onReorder(entry, "first"))
									}
								>
									<ArrowUpToLine aria-hidden="true" className="size-3.5" />
									{t("work.queue.action.moveToFront")}
								</Button>
							)}
							<Button
								type="button"
								size="sm"
								variant="ghost"
								disabled={busy}
								className="gap-1.5 text-muted-foreground hover:text-foreground"
								onClick={() => void runAction(() => onRemove(entry))}
							>
								<X aria-hidden="true" className="size-3.5" />
								{t("work.queue.action.takeOut")}
							</Button>
						</div>
					</div>

					{recoveryKind !== null && detail.restore !== null && provider && (
						<div
							data-slot="work-queue-detail-recovery"
							className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-glass-hairline bg-surface-sunken/40 px-4 py-3"
						>
							<p className="m-0 min-w-0 flex-1 text-xs text-muted-foreground break-words [overflow-wrap:anywhere]">
								<WholeWords
									text={
										recoveryKind === "account"
											? t("work.queue.recovery.accountHint")
											: recoveryKind === "model"
												? t("work.queue.recovery.modelHint")
												: t("work.queue.recovery.permissionHint")
									}
								/>
							</p>
							{recoveryKind === "account" && (
								<DropdownMenu>
									<DropdownMenuTrigger asChild>
										<Button
											type="button"
											size="sm"
											variant="outline"
											disabled={busy}
											className="gap-1.5"
										>
											{t("work.queue.recovery.chooseAccount")}
											<ChevronDown aria-hidden="true" className="size-3.5" />
										</Button>
									</DropdownMenuTrigger>
									<DropdownMenuContent align="end" className="w-64">
										<DropdownMenuItem onSelect={() => handlePickAccount(null)}>
											{t("agents.account.defaultCli")}
										</DropdownMenuItem>
										{accountChoices.length > 0 && <DropdownMenuSeparator />}
										{accountChoices.map((choice) => (
											<DropdownMenuItem
												key={choice.id}
												onSelect={() => handlePickAccount(choice.id)}
											>
												{accountChoiceLabel(choice)}
											</DropdownMenuItem>
										))}
									</DropdownMenuContent>
								</DropdownMenu>
							)}
							{recoveryKind === "model" && (
								<DropdownMenu>
									<DropdownMenuTrigger asChild>
										<Button
											type="button"
											size="sm"
											variant="outline"
											disabled={busy}
											className="gap-1.5"
										>
											{t("work.queue.recovery.chooseModel")}
											<ChevronDown aria-hidden="true" className="size-3.5" />
										</Button>
									</DropdownMenuTrigger>
									<DropdownMenuContent align="end" className="w-64">
										<DropdownMenuItem onSelect={() => handlePickModel(null)}>
											{t("common.systemDefault")}
										</DropdownMenuItem>
										{models.length > 0 && <DropdownMenuSeparator />}
										{models.map((option) => (
											<DropdownMenuItem
												key={option.value}
												disabled={Boolean(option.unavailableReason)}
												onSelect={() => handlePickModel(option.value)}
											>
												{option.label}
											</DropdownMenuItem>
										))}
									</DropdownMenuContent>
								</DropdownMenu>
							)}
							{recoveryKind === "permission" && (
								<DropdownMenu>
									<DropdownMenuTrigger asChild>
										<Button
											type="button"
											size="sm"
											variant="outline"
											disabled={busy}
											className="gap-1.5"
										>
											{t("work.queue.recovery.choosePermission")}
											<ChevronDown aria-hidden="true" className="size-3.5" />
										</Button>
									</DropdownMenuTrigger>
									<DropdownMenuContent align="end" className="w-64">
										<DropdownMenuItem
											onSelect={() => handlePickPermission("inherit")}
										>
											{launchPermissionLabel("inherit")}
										</DropdownMenuItem>
										{permissionOverrides.length > 0 && (
											<DropdownMenuSeparator />
										)}
										{permissionOverrides.map(
											(mode: DureAgentRunPermissionOverrideV1) => (
												<DropdownMenuItem
													key={mode}
													onSelect={() => handlePickPermission(mode)}
												>
													{launchPermissionLabel(mode)}
												</DropdownMenuItem>
											),
										)}
									</DropdownMenuContent>
								</DropdownMenu>
							)}
						</div>
					)}

					<dl className="m-0 grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5 text-xs">
						{detail.projectName && (
							<>
								<dt className="text-muted-foreground">
									{t("work.new.folder")}
								</dt>
								<dd className="m-0 min-w-0 text-foreground break-words [overflow-wrap:anywhere]">
									{detail.projectName}
								</dd>
							</>
						)}
						{providerLabel && (
							<>
								<dt className="text-muted-foreground">
									{t("common.provider")}
								</dt>
								<dd className="m-0 min-w-0 text-foreground">{providerLabel}</dd>
							</>
						)}
						{detail.accountName && (
							<>
								<dt className="text-muted-foreground">
									{t("work.new.account")}
								</dt>
								<dd className="m-0 min-w-0 text-foreground break-words [overflow-wrap:anywhere]">
									{detail.accountName}
								</dd>
							</>
						)}
						{detail.model && (
							<>
								<dt className="text-muted-foreground">
									{t("agents.chat.modelLabel")}
								</dt>
								<dd className="m-0 min-w-0 text-foreground">
									{detail.effort
										? `${detail.model} · ${detail.effort}`
										: detail.model}
								</dd>
							</>
						)}
						{permissionLabel && (
							<>
								<dt className="text-muted-foreground">
									{t("work.queue.detail.permission")}
								</dt>
								<dd className="m-0 min-w-0 text-foreground">
									{permissionLabel}
								</dd>
							</>
						)}
					</dl>

					{!detail.unreadable && (
						<div className="flex flex-col gap-2">
							<h2 className="m-0 text-meta font-medium text-muted-foreground">
								{t("work.queue.detail.task")}
							</h2>
							<InsetPanel className="px-4 py-3">
								<p className="m-0 whitespace-pre-wrap text-sm text-foreground break-words [overflow-wrap:anywhere]">
									{detail.note || detail.notePreview}
								</p>
							</InsetPanel>
							{attachments.length > 0 && (
								<ul className="m-0 flex list-none flex-wrap gap-1.5 p-0">
									{attachments.map((path) => (
										<li
											key={path}
											className="inline-flex items-center gap-1 rounded-md border border-glass-hairline px-2 py-0.5 text-meta text-muted-foreground"
										>
											<Paperclip aria-hidden="true" className="size-3" />
											<span>{attachmentBasename(path)}</span>
										</li>
									))}
								</ul>
							)}
						</div>
					)}
				</div>
			</div>
		</section>
	);
}
