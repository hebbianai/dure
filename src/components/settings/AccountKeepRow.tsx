import { createContext, useContext, useState } from "react";
import { useHeldAnswers } from "@/components/common/useHeldAnswers";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { t } from "@/lib/i18n";
import {
	projectAccountsGoesByOtherApp,
	type ProjectAllowedAccountV1,
	type saveAccountKeep,
} from "@/lib/ipc/dureProjectAccounts";
import {
	keptProjectNames,
	keepWarnings,
	sameKeptAccount,
} from "@/lib/settings/projectAccountsModel";
import {
	refusalDetails,
	unpinnedServerLine,
} from "@/lib/settings/serverPhones";
import type { ProjectAccountsPlaceState } from "./useProjectAccountsSettings";

export const AccountKeepsContext = createContext<{
	places: readonly ProjectAccountsPlaceState[];
	canEdit: boolean;
	onKeep: typeof saveAccountKeep;
} | null>(null);

export function AccountKeepControl({
	profileId,
	providerId,
	accountId,
	showName,
}: {
	profileId: string;
	providerId: string;
	accountId: string;
	showName?: boolean;
}) {
	const context = useContext(AccountKeepsContext);
	const place = context?.places.find((p) => p.profileId === profileId);
	const account = place?.availableAccounts.find(
		(a) => a.providerId === providerId && a.accountId === accountId,
	);
	if (!context || !place?.keeps || !account) return null;
	return (
		<AccountKeepRow
			key={[profileId, providerId, accountId].join("/")}
			place={place}
			account={account}
			canEdit={context.canEdit}
			onKeep={context.onKeep}
			showName={showName}
		/>
	);
}

export function AccountKeepRow({
	place,
	account,
	canEdit,
	onKeep,
	initial,
	showName = false,
}: {
	place: ProjectAccountsPlaceState;
	account: ProjectAllowedAccountV1 & { label: string };
	canEdit: boolean;
	onKeep: typeof saveAccountKeep;
	initial?: "picker" | "warning";
	showName?: boolean;
}) {
	const keeps = place.keeps;
	const record = keeps?.records.find(
		(r) =>
			r.account.providerId === account.providerId &&
			r.account.accountId === account.accountId,
	);
	const matches =
		keeps?.records.filter((r) => sameKeptAccount(account, r.account)) ?? [];
	const damaged = keeps?.unreadable.some(
		(entry) =>
			entry.account?.providerId === account.providerId &&
			entry.account.accountId === account.accountId,
	);
	const [ids, setIds] = useState<readonly string[] | undefined>(
		initial ? (record?.projectIds ?? []) : undefined,
	);
	const [warning, setWarning] = useState(initial === "warning");
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState<string>();
	const [other, setOther] = useState(false);
	const { answers, pressHandlers } = useHeldAnswers(undefined, other);
	if (!keeps) return null;
	const warnings = ids
		? keepWarnings(account, ids, place.projects, place.availableAccounts, keeps)
		: [];
	const outside = keeps.agents.filter(
		(a) =>
			ids?.length && !ids.includes(a.projectId) && sameKeptAccount(account, a),
	);
	function reset() {
		setWarning(false);
		setOther(false);
		setError(undefined);
	}
	async function save(replace = false) {
		if (!canEdit || !ids || busy) return;
		if (!warning && warnings.length) {
			setWarning(true);
			return;
		}
		setBusy(true);
		setError(undefined);
		try {
			await onKeep(place.profileId, record?.account ?? account, ids, replace);
			setIds(undefined);
			reset();
		} catch (cause) {
			if (place.server && projectAccountsGoesByOtherApp(cause)) setOther(true);
			else
				setError(
					(place.server && unpinnedServerLine(cause, place.server.name)) ||
						t("settings.projectAccounts.saveFailed", {
							error: refusalDetails(cause),
						}),
				);
		} finally {
			setBusy(false);
		}
	}
	return (
		<div
			data-slot="account-keep"
			className="flex min-w-0 flex-col gap-1.5 pb-1 pl-5 text-xs [overflow-wrap:anywhere]"
		>
			<div className="flex flex-wrap items-center gap-x-3 gap-y-1">
				{showName && <span className="font-medium">{account.label}</span>}
				{matches.map((r) => (
					<span key={r.account.accountId} className="text-muted-foreground">
						{t("settings.accountKeep.state", {
							projects: keptProjectNames(r.projectIds, place.projects, true),
						})}
					</span>
				))}
				{canEdit && !ids && (
					<Button
						size="xs"
						variant="outline"
						type="button"
						onClick={() => {
							reset();
							setIds(record?.projectIds ?? []);
						}}
					>
						{t("settings.accountKeep.button")}
					</Button>
				)}
			</div>
			{damaged && (
				<p className="text-status-warn">
					{t("settings.accountKeep.damaged", { account: account.label })}
				</p>
			)}
			{canEdit && ids && (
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
								reset();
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
					{outside.length > 0 && (
						<p className="text-muted-foreground">
							{t("settings.accountKeep.outside", {
								agents: outside.map((a) => a.name).join(", "),
							})}
						</p>
					)}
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
							onClick={() => setIds(undefined)}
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
			)}
		</div>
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
