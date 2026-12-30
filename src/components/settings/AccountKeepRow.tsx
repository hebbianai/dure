import { EllipsisVertical, FolderLock } from "lucide-react";
import { createContext, type ReactNode, useContext, useState } from "react";
import { useHeldAnswers } from "@/components/common/useHeldAnswers";
import { Button } from "@/components/ui/button";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { ErrorText } from "@/components/ui/error-text";
import { t } from "@/lib/i18n";
import {
	type AccountKeeps,
	projectAccountsGoesByOtherApp,
	type ProjectAllowedAccountV1,
	type saveAccountKeep,
} from "@/lib/ipc/dureProjectAccounts";
import {
	keepOutsideAgentsLine,
	keptProjectNames,
	keepWarnings,
	sameKeptAccount,
} from "@/lib/settings/projectAccountsModel";
import {
	refusalDetails,
	unpinnedServerLine,
} from "@/lib/settings/serverPhones";
import type { ProjectAccountsPlaceState } from "./useProjectAccountsSettings";

type KeepAccount = ProjectAllowedAccountV1 & { label: string };

interface AccountKeepsValue {
	places: readonly ProjectAccountsPlaceState[];
	canEdit: boolean;
	onKeep: typeof saveAccountKeep;
	/** The account whose picker is open, opened from its menu. */
	editing: string | undefined;
	onEditing: (key: string | undefined) => void;
}

const AccountKeepsContext = createContext<AccountKeepsValue | null>(null);

export function AccountKeepsProvider({
	children,
	...value
}: Omit<AccountKeepsValue, "editing" | "onEditing"> & { children: ReactNode }) {
	const [editing, onEditing] = useState<string>();
	return (
		<AccountKeepsContext.Provider value={{ ...value, editing, onEditing }}>
			{children}
		</AccountKeepsContext.Provider>
	);
}

function useKeepAccount() {
	const context = useContext(AccountKeepsContext);
	return (profileId: string, providerId: string, accountId: string) => {
		const place = context?.places.find((p) => p.profileId === profileId);
		const account = place?.availableAccounts.find(
			(a) => a.providerId === providerId && a.accountId === accountId,
		);
		return context && place?.keeps && account
			? {
					context,
					place,
					account,
					key: [profileId, providerId, accountId].join("/"),
				}
			: undefined;
	};
}

/** The menu entry that opens an account's picker, where it can be kept. */
export function useAccountKeepItem() {
	const find = useKeepAccount();
	return (profileId: string, providerId: string, accountId: string) => {
		const found = find(profileId, providerId, accountId);
		return found?.context.canEdit ? (
			<DropdownMenuItem onSelect={() => found.context.onEditing(found.key)}>
				<FolderLock />
				{t("settings.accountKeep.button")}
			</DropdownMenuItem>
		) : undefined;
	};
}

interface AccountKeepTarget {
	profileId: string;
	providerId: string;
	accountId: string;
}

/** The same menu for an account on a server, whose row has no other. */
export function AccountKeepMenu({
	profileId,
	providerId,
	accountId,
	showName,
}: AccountKeepTarget & { showName?: boolean }) {
	const item = useAccountKeepItem()(profileId, providerId, accountId);
	const label = useKeepAccount()(profileId, providerId, accountId)?.account
		.label;
	if (!item) return null;
	const menu = (
		<DropdownMenu>
			<DropdownMenuTrigger
				className="text-muted-foreground hover:text-foreground"
				title={t("settings.accounts.actionsMenu")}
			>
				<EllipsisVertical className="size-3.5" />
			</DropdownMenuTrigger>
			<DropdownMenuContent align="end" className="w-auto max-w-80 min-w-56">
				{item}
			</DropdownMenuContent>
		</DropdownMenu>
	);
	return showName ? (
		<div className="flex items-center justify-between gap-3 px-1 py-1 pl-6 text-sm">
			<span className="[overflow-wrap:anywhere]">{label}</span>
			{menu}
		</div>
	) : (
		menu
	);
}

/** What an account's row says of its keep, and its picker once opened. */
export function AccountKeepControl({
	profileId,
	providerId,
	accountId,
}: AccountKeepTarget) {
	const found = useKeepAccount()(profileId, providerId, accountId);
	if (!found) return null;
	const { context, place, account, key } = found;
	return (
		<AccountKeepRow
			key={key}
			place={place}
			account={account}
			canEdit={context.canEdit}
			onKeep={context.onKeep}
			menu={{
				editing: context.editing === key,
				onEditing: (open) => context.onEditing(open ? key : undefined),
			}}
		/>
	);
}

export function AccountKeepRow({
	place,
	account,
	canEdit,
	onKeep,
	initial,
	menu,
}: {
	place: ProjectAccountsPlaceState;
	account: KeepAccount;
	canEdit: boolean;
	onKeep: typeof saveAccountKeep;
	initial?: "picker" | "warning";
	/** The account's own row names it and opens the picker from its menu.
	 * Without one this row does both. */
	menu?: { editing: boolean; onEditing: (open: boolean) => void };
}) {
	const [open, setOpen] = useState(Boolean(initial));
	const editing = canEdit && (menu?.editing ?? open);
	const onEditing = menu?.onEditing ?? setOpen;
	const keeps = place.keeps;
	if (!keeps) return null;
	const matches = keeps.records.filter((r) =>
		sameKeptAccount(account, r.account),
	);
	const damaged = keeps.unreadable.some(
		(entry) =>
			entry.account?.providerId === account.providerId &&
			entry.account.accountId === account.accountId,
	);
	if (menu && !matches.length && !damaged && !editing) return null;
	return (
		<div
			data-slot="account-keep"
			className="flex min-w-0 flex-col gap-1.5 pb-1 pl-5.5 text-xs [overflow-wrap:anywhere]"
		>
			{(!menu || matches.length > 0) && (
				<div className="flex flex-wrap items-center gap-x-3 gap-y-1">
					{!menu && <span className="font-medium">{account.label}</span>}
					{matches.map((r) => (
						<span key={r.account.accountId} className="text-muted-foreground">
							{t("settings.accountKeep.state", {
								projects: keptProjectNames(r.projectIds, place.projects, true),
							})}
						</span>
					))}
					{!menu && canEdit && !editing && !damaged && (
						<Button
							size="xs"
							variant="outline"
							type="button"
							onClick={() => onEditing(true)}
						>
							{t("settings.accountKeep.button")}
						</Button>
					)}
				</div>
			)}
			{damaged && (
				<div className="flex flex-wrap items-center gap-x-3 gap-y-1">
					<p className="text-status-warn">
						{t("settings.accountKeep.damaged", { account: account.label })}
					</p>
					{canEdit && !editing && (
						<Button
							size="xs"
							variant="outline"
							type="button"
							onClick={() => onEditing(true)}
						>
							{t("settings.accountKeep.again")}
						</Button>
					)}
				</div>
			)}
			{editing && (
				<AccountKeepPicker
					place={place}
					keeps={keeps}
					account={account}
					onKeep={onKeep}
					warned={initial === "warning"}
					onClose={() => onEditing(false)}
				/>
			)}
		</div>
	);
}

function AccountKeepPicker({
	place,
	keeps,
	account,
	onKeep,
	warned,
	onClose,
}: {
	place: ProjectAccountsPlaceState;
	keeps: AccountKeeps;
	account: KeepAccount;
	onKeep: typeof saveAccountKeep;
	warned: boolean;
	onClose: () => void;
}) {
	const record = keeps.records.find(
		(r) =>
			r.account.providerId === account.providerId &&
			r.account.accountId === account.accountId,
	);
	const [ids, setIds] = useState<readonly string[]>(record?.projectIds ?? []);
	const [warning, setWarning] = useState(warned);
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState<string>();
	const [other, setOther] = useState(false);
	const { answers, pressHandlers } = useHeldAnswers(undefined, other);
	const warnings = keepWarnings(
		account,
		ids,
		place.projects,
		place.availableAccounts,
		keeps,
	);
	const outside = keepOutsideAgentsLine(account, ids, place.projects, keeps);
	async function save(replace: boolean) {
		if (busy) return;
		if (!warning && warnings.length) {
			setWarning(true);
			return;
		}
		setBusy(true);
		setError(undefined);
		try {
			await onKeep(place.profileId, record?.account ?? account, ids, replace);
			onClose();
		} catch (cause) {
			if (place.server && projectAccountsGoesByOtherApp(cause)) setOther(true);
			else
				setError(
					(place.server && unpinnedServerLine(cause, place.server.name)) ||
						t("settings.projectAccounts.saveFailed", {
							error: refusalDetails(cause),
						}),
				);
			setBusy(false);
		}
	}
	return (
		<fieldset
			className="flex min-w-0 flex-col gap-2 rounded-md border border-border/60 bg-background/40 px-3 py-2.5"
			disabled={busy}
			{...pressHandlers}
		>
			{[
				...place.projects,
				...ids
					.filter((id) => !place.projects.some((p) => p.projectId === id))
					.map((id) => ({
						projectId: id,
						projectName: t("settings.projectAccounts.removedTag", {
							name: id,
						}),
					})),
			].map((p) => (
				<ProjectAccountOption
					key={p.projectId}
					checked={ids.includes(p.projectId)}
					onChange={() => {
						setWarning(false);
						setOther(false);
						setError(undefined);
						setIds(
							ids.includes(p.projectId)
								? ids.filter((id) => id !== p.projectId)
								: [...ids, p.projectId],
						);
					}}
				>
					<span>{p.projectName}</span>
				</ProjectAccountOption>
			))}
			{outside && <p className="text-muted-foreground">{outside}</p>}
			{warning &&
				warnings.map((line) => (
					<p className="text-status-warn" key={line}>
						{line}
					</p>
				))}
			{other && (
				<p role="status" className="text-status-warn">
					{t("settings.projectAccounts.otherApp", {
						server: place.server?.name ?? place.profileId,
					})}
				</p>
			)}
			{error && <ErrorText>{error}</ErrorText>}
			<div className="flex flex-wrap gap-2">
				<Button
					type="button"
					variant="outline"
					size="xs"
					onClick={onClose}
				>
					{t("common.cancel")}
				</Button>
				<Button
					type="button"
					size="xs"
					onClick={(event) => {
						if (!other || answers(event)) void save(other);
					}}
				>
					{t(
						other
							? "settings.projectAccounts.replaceAndSave"
							: "common.save",
					)}
				</Button>
			</div>
		</fieldset>
	);
}

export function ProjectAccountOption({
	checked,
	disabled,
	onChange,
	children,
	removed,
}: {
	checked: boolean;
	disabled?: boolean;
	onChange: () => void;
	children: React.ReactNode;
	removed?: boolean;
}) {
	return (
		<label
			className={
				removed
					? "flex cursor-pointer flex-wrap items-baseline gap-2 text-xs text-status-warn"
					: "flex cursor-pointer flex-wrap items-baseline gap-2 text-xs"
			}
		>
			<input
				type="checkbox"
				checked={checked}
				disabled={disabled}
				onChange={onChange}
			/>
			{children}
		</label>
	);
}
