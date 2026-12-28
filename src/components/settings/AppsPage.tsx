import { ArrowUpRight, Plus, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { FormField } from "@/components/common/FormField";
import { PageTitle } from "@/components/settings/PageTitle";
import { SettingRow, SettingsSection } from "@/components/settings/SettingsSection";
import { Button } from "@/components/ui/button";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { ErrorText } from "@/components/ui/error-text";
import { IconButton } from "@/components/ui/icon-button";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import { Input } from "@/components/ui/input";
import { t } from "@/lib/i18n";
import { localMailProjects, type MailAction, type MailConnection, mailConnections, mailError, mailProjectOptions, onMailConnectionsChanged } from "@/lib/ipc/mailConnections";
import { openExternalUrl } from "@/lib/platform/externalOpen";

const DESKTOP_SETUP = "https://console.cloud.google.com/auth/overview/personal?apis=ws,wsmcp,tasksmcp&clientType=desktop&isAgent=true";

function Setup({ busy, connect, cancel }: {
	busy: boolean;
	connect: (name: string | null) => void;
	cancel?: () => void;
}) {
	const [name, setName] = useState("");
	return (
		<SettingsSection className="gap-4">
			<SettingRow title={t("settings.mail.setup")} desc={t("settings.mail.setupSteps")} />
			<Button className="self-start" size="sm" disabled={busy} onClick={() => void openExternalUrl(DESKTOP_SETUP)}>
				{t("settings.mail.openSetup")} <ArrowUpRight />
			</Button>
			<SettingRow title={t("settings.mail.choose")} desc={t("settings.mail.signInSteps")} />
			<FormField className="max-w-xs" label={t("settings.mail.name")}>
				<Input value={name} disabled={busy} autoComplete="off" maxLength={64} onChange={e => setName(e.target.value)} />
			</FormField>
			<div className="flex flex-wrap items-center gap-2">
				<Button size="sm" variant="outline" disabled={busy} onClick={() => connect(name.trim() || null)}>
					{t("settings.mail.chooseFile")}
				</Button>
				{cancel && <Button size="sm" variant="ghost" disabled={busy} onClick={cancel}>{t("common.cancel")}</Button>}
			</div>
		</SettingsSection>
	);
}

type Projects = Awaited<ReturnType<typeof localMailProjects>>;
type Confirmation = { id: string; grant?: ReturnType<typeof mailProjectOptions>[number] };

function MailRow({ connection, projects, disabled, confirm, ask, change }: {
	connection: MailConnection;
	projects?: Projects;
	disabled: boolean;
	confirm?: Confirmation;
	ask: (choice?: Confirmation) => void;
	change: (action: MailAction) => void;
}) {
	const { id, name, address, needsSignIn, temporary, removing, unsaved } = connection;
	const recovering = unsaved || removing;
	const options = mailProjectOptions(connection.projects, projects);
	const granted = options.filter(option => option.granted);
	const available = options.filter(option => !option.granted);
	const grant = confirm?.grant;
	const selected = granted.map(option => option.label).join(", ");
	const disconnect = selected ? t("settings.mail.disconnectProjects", { projects: selected }) : t("settings.mail.disconnectEmpty");
	return (
		<section aria-label={name} className="flex min-w-0 flex-col gap-3 border-t pt-5 text-xs [overflow-wrap:anywhere]">
			<SettingRow title={name} desc={name !== address && address}>
				{!recovering && !confirm && (
					<Button size="xs" variant="ghost" className="text-muted-foreground" disabled={disabled} onClick={() => ask({ id })}>
						{t("settings.mail.disconnect")}
					</Button>
				)}
			</SettingRow>
			{recovering ? (
				<div className="flex flex-wrap items-center justify-between gap-2">
					<span className="text-status-warn">{t(unsaved ? "settings.mail.unsaved" : "settings.mail.removing")}</span>
					<Button size="sm" variant="outline" disabled={disabled} onClick={() => change({ command: unsaved ? "mail_retry" : "mail_disconnect", id })}>
						{t(unsaved ? "common.retry" : "settings.mail.finish")}
					</Button>
				</div>
			) : confirm ? (
				<InlineConfirmRow wholeQuestion busy={disabled}
					question={grant ? t("settings.mail.grant", { project: grant.label, address }) : `${disconnect} ${t("settings.mail.revoke", { name })}`}
					confirmVariant={grant ? "default" : "destructive"}
					confirmLabel={t(grant ? "settings.mail.add" : "settings.mail.disconnect")}
					onCancel={() => ask()}
					onConfirm={() => change(grant ? { command: "mail_project", id, project: grant.project, allow: true } : { command: "mail_disconnect", id })} />
			) : (
				<>
					{temporary && <p className="text-muted-foreground">{t("settings.mail.temporary")}</p>}
					{needsSignIn && (
						<div className="flex flex-wrap items-center justify-between gap-2">
							<span className="text-status-warn">{t("settings.mail.ended")}</span>
							<Button size="sm" variant="outline" disabled={disabled} onClick={() => change({ command: "mail_reconnect", id })}>
								{t("agents.signIn.again")}
							</Button>
						</div>
					)}
				</>
			)}
			{!confirm && (
				<div className="flex flex-wrap items-center gap-2">
					{!selected && <span className="text-muted-foreground">{t("settings.mail.none")}</span>}
					{granted.map(({ key, label, project }) => (
						<span key={key} className="inline-flex max-w-full items-center gap-1 rounded-md bg-muted pl-2">
							<span className={recovering ? "min-w-0 py-1 pr-2" : "min-w-0"}>{label}</span>
							{!recovering && (
								<IconButton className="shrink-0" disabled={disabled} title={t("settings.mail.remove", { project: label })}
									onClick={() => change({ command: "mail_project", id, project, allow: false })}>
									<X />
								</IconButton>
							)}
						</span>
					))}
					{!recovering && available.length > 0 && (
						<DropdownMenu>
							<DropdownMenuTrigger asChild>
								<Button size="xs" variant="ghost" disabled={disabled}><Plus />{t("settings.mail.add")}</Button>
							</DropdownMenuTrigger>
							<DropdownMenuContent align="start" className="w-auto max-w-72">
								{available.map(option => (
									<DropdownMenuItem key={option.key} className="whitespace-normal [overflow-wrap:anywhere]" onSelect={() => ask({ id, grant: option })}>
										{option.label}
									</DropdownMenuItem>
								))}
							</DropdownMenuContent>
						</DropdownMenu>
					)}
				</div>
			)}
		</section>
	);
}

export function AppsPage() {
	const [connections, setConnections] = useState<readonly MailConnection[]>();
	const [projects, setProjects] = useState<Projects>();
	const [projectError, setProjectError] = useState(false);
	const [attempt, setAttempt] = useState(0);
	const [revision, setRevision] = useState(0);
	const latest = useRef(0);
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState<string>();
	const [missingAddress, setMissingAddress] = useState<string>();
	const [adding, setAdding] = useState(false);
	const [confirm, ask] = useState<Confirmation>();
	useEffect(() => {
		let current = true;
		function refresh() {
			if (!current) return;
			ask(undefined);
			setError(undefined);
			setProjectError(false);
			setConnections(undefined);
			setProjects(undefined);
			setRevision(++latest.current);
		}
		const unlisten = onMailConnectionsChanged(refresh);
		void unlisten.then(refresh, refresh);
		return () => {
			current = false;
			void unlisten.then(stop => stop(), () => {});
		};
	}, []);

	// A change can arrive from another window or during our own native
	// command. Wait for the command to finish before reading that revision.
	useEffect(() => {
		if (connections || busy || !revision) return;
		let current = true;
		mailConnections({ command: "mail_connections" }).then(
			list => {
				if (!current || revision !== latest.current || !list) return;
				setConnections(list.connections);
			},
			failure => { if (current && revision === latest.current) setError(mailError(failure)); },
		);
		return () => { current = false; };
	}, [attempt, connections, busy, revision]);
	const connected = Boolean(connections?.length);
	const showProjects = connections?.some(connection => connection.projects.length > 0 || (!connection.removing && !connection.unsaved));
	useEffect(() => {
		if (!showProjects) {
			setProjects(undefined);
			setProjectError(false);
			return;
		}
		let current = true;
		localMailProjects().then(
			list => { if (current && revision === latest.current) setProjects(list); },
			() => { if (current && revision === latest.current) setProjectError(true); },
		);
		return () => { current = false; };
	}, [showProjects, attempt, revision]);

	async function change(action: MailAction) {
		if (revision !== latest.current) return;
		const address = "id" in action ? connections?.find(connection => connection.id === action.id)?.address : undefined;
		setBusy(true);
		setMissingAddress(undefined);
		setError(undefined);
		try {
			const list = await mailConnections(action);
			if (!list) return;
			if (list.missingSignIn) setMissingAddress(address);
			if (revision === latest.current) setConnections(list.connections);
			setAdding(false);
			ask(undefined);
		} catch (failure) {
			setError(mailError(failure));
		} finally {
			setBusy(false);
		}
	}

	return (
		<div data-section="apps" className="flex flex-col gap-5">
			<div className="flex flex-wrap items-center justify-between gap-2">
				<PageTitle title={t("settings.mail.title")} />
				{connected && !adding && (
					<Button size="sm" variant="outline" disabled={busy} onClick={() => { ask(undefined); setAdding(true); }}>
						{t("settings.mail.another")}
					</Button>
				)}
			</div>
			<p className="text-sm text-muted-foreground">{t("settings.mail.description")}</p>
			{(busy || (!connections && !error)) && <p role="status" className="text-xs">{t("common.loading")}</p>}
			{missingAddress && <p role="status" className="text-xs text-status-warn [overflow-wrap:anywhere]">{t("settings.mail.missingSignIn", { address: missingAddress })}</p>}
			<ErrorText>{error && t(error)}</ErrorText>
			{projectError && <ErrorText>{t("settings.mail.projectsFailed")}</ErrorText>}
			{(!connections && error || projectError) && (
				<Button size="sm" className="self-start" variant="outline" disabled={busy}
					onClick={() => { setError(undefined); setProjectError(false); ask(undefined); setAttempt(n => n + 1); }}>
					{t("common.retry")}
				</Button>
			)}
			{connections && (!connected || adding) && (
				<Setup busy={busy} connect={name => void change({ command: "mail_connect", name })}
					cancel={connected ? () => { setAdding(false); setError(undefined); } : undefined} />
			)}
			{connections?.map(connection => (
				<MailRow key={connection.id} connection={connection} projects={projects} disabled={busy}
					confirm={confirm?.id === connection.id ? confirm : undefined} ask={ask} change={change} />
			))}
			{connected && projects && projects.length === 0 && <p className="text-xs text-muted-foreground">{t("settings.mail.noLocal", { page: t("work.title") })}</p>}
		</div>
	);
}
