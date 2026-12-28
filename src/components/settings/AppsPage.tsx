import { ArrowUpRight, Plus, X } from "lucide-react";
import { useEffect, useState } from "react";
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
import { localMailProjects, type MailAction, type MailConnection, mailConnections, mailError } from "@/lib/ipc/mailConnections";
import { openExternalUrl } from "@/lib/platform/externalOpen";

const DESKTOP_SETUP = "https://console.cloud.google.com/auth/overview/personal?apis=ws,wsmcp,tasksmcp&clientType=desktop&isAgent=true";

function Setup({ busy, connect, cancel }: {
	busy: boolean;
	connect: (name: string | null) => void;
	cancel?: () => void;
}) {
	const [name, setName] = useState("");
	return (
		<div className="@container">
			<SettingsSection className="gap-4">
				<SettingRow wrapsNarrow title={t("settings.mail.setup")} desc={t("settings.mail.setupSteps")}>
					<Button size="sm" disabled={busy} onClick={() => void openExternalUrl(DESKTOP_SETUP)}>
						{t("settings.mail.openSetup")} <ArrowUpRight />
					</Button>
				</SettingRow>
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
		</div>
	);
}

type Projects = Awaited<ReturnType<typeof localMailProjects>>;
type Confirmation = { id: string; grant?: string };

function MailRow({ connection, projects, disabled, confirm, ask, change }: {
	connection: MailConnection;
	projects?: Projects;
	disabled: boolean;
	confirm?: Confirmation;
	ask: (choice?: Confirmation) => void;
	change: (action: MailAction) => void;
}) {
	const { id, name, address, projectIds, needsSignIn, temporary } = connection;
	const label = (key: string) => projects?.names.get(key) ?? key;
	const available = [...(projects?.names ?? [])].filter(([key]) => !projectIds.includes(key));
	const grant = confirm?.grant;
	const selected = projectIds.map(label).join(", ");
	if (connection.removing) return (
		<SettingRow wrapsNarrow title={name} desc={t("settings.mail.removing")}>
			<Button size="sm" variant="outline" disabled={disabled} onClick={() => change({ command: "mail_disconnect", id })}>
				{t("common.retry")}
			</Button>
		</SettingRow>
	);
	if (confirm) {
		const disconnect = selected ? t("settings.mail.disconnectProjects", { name, projects: selected }) : t("settings.mail.disconnectEmpty", { name });
		return (
			<InlineConfirmRow wholeQuestion busy={disabled}
				question={grant ? t("settings.mail.grant", { project: label(grant), address }) : `${disconnect} ${t("settings.mail.revoke")}`}
				confirmVariant={grant ? "default" : "destructive"}
				confirmLabel={t(grant ? "settings.mail.add" : "settings.mail.disconnect")}
				onCancel={() => ask()}
				onConfirm={() => change(grant ? { command: "mail_project", id, projectId: grant, allow: true } : { command: "mail_disconnect", id })} />
		);
	}
	return (
		<section aria-label={name} className="flex min-w-0 flex-col gap-3 border-t pt-5 text-xs [overflow-wrap:anywhere]">
			<SettingRow title={name} desc={name !== address && address}>
				<Button size="xs" variant="ghost" className="text-muted-foreground" disabled={disabled} onClick={() => ask({ id })}>
					{t("settings.mail.disconnect")}
				</Button>
			</SettingRow>
			{temporary && <p className="text-muted-foreground">{t("settings.mail.temporary")}</p>}
			{needsSignIn && (
				<div className="flex flex-wrap items-center justify-between gap-2">
					<span className="text-status-warn">{t("settings.mail.ended")}</span>
					<Button size="sm" variant="outline" disabled={disabled} onClick={() => change({ command: "mail_reconnect", id })}>
						{t("agents.signIn.again")}
					</Button>
				</div>
			)}
			<div className="flex flex-wrap items-center gap-2">
				{!selected && <span className="text-muted-foreground">{t("settings.mail.none")}</span>}
				{projectIds.map(projectId => (
					<span key={projectId} className="inline-flex max-w-full items-center gap-1 rounded-md bg-muted pl-2">
						<span className="min-w-0">{label(projectId)}</span>
						<IconButton className="shrink-0" disabled={disabled} title={t("settings.mail.remove", { project: label(projectId) })}
							onClick={() => change({ command: "mail_project", id, projectId, allow: false })}>
							<X />
						</IconButton>
					</span>
				))}
				{available.length > 0 && (
					<DropdownMenu>
						<DropdownMenuTrigger asChild>
							<Button size="xs" variant="ghost" disabled={disabled}><Plus />{t("settings.mail.add")}</Button>
						</DropdownMenuTrigger>
						<DropdownMenuContent align="start" className="w-auto max-w-72">
							{available.map(([key, title]) => (
								<DropdownMenuItem key={key} className="whitespace-normal [overflow-wrap:anywhere]" onSelect={() => ask({ id, grant: key })}>
									{title}
								</DropdownMenuItem>
							))}
						</DropdownMenuContent>
					</DropdownMenu>
				)}
			</div>
		</section>
	);
}

export function AppsPage() {
	const [connections, setConnections] = useState<readonly MailConnection[]>();
	const [projects, setProjects] = useState<Projects>();
	const [projectError, setProjectError] = useState(false);
	const [attempt, setAttempt] = useState(0);
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState<string>();
	const [adding, setAdding] = useState(false);
	const [confirm, ask] = useState<Confirmation>();
	useEffect(() => {
		if (connections) return;
		let current = true;
		mailConnections({ command: "mail_connections" }).then(
			list => { if (current && list) setConnections(list); },
			() => { if (current) setError("settings.mail.unavailable"); },
		);
		return () => { current = false; };
	}, [attempt, connections]);
	const connected = Boolean(connections?.length);
	const showProjects = connections?.some(connection => !connection.removing);
	useEffect(() => {
		if (!showProjects) {
			setProjects(undefined);
			setProjectError(false);
			return;
		}
		let current = true;
		localMailProjects().then(
			list => { if (current) setProjects(list); },
			() => { if (current) setProjectError(true); },
		);
		return () => { current = false; };
	}, [showProjects, attempt]);

	async function change(action: MailAction) {
		setBusy(true);
		setError(undefined);
		try {
			const list = await mailConnections(action);
			if (!list) return;
			setConnections(list);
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
			{connected && projects && projects.names.size === 0 && <p className="text-xs text-muted-foreground">{t("settings.mail.noLocal")}</p>}
			{connected && projects && !projects.complete && <p className="text-xs text-muted-foreground">{t("settings.mail.partial")}</p>}
		</div>
	);
}
