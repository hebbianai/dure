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
import { useLocalDayTick } from "@/components/spaces/useNowTick";
import { dayAndClockIn } from "@/lib/ui/clockMoment";
import { currentLang, listOf, t } from "@/lib/i18n";
import { customConnect, parseCustomAppAddress, localMailProjects, type AppAction, type AppConnection, mailConnections, mailError, mailProjectOptions, watchMailConnections } from "@/lib/ipc/mailConnections";
import { appName, appServerLabel } from "@/lib/agents/appServerLabel";
import { useSshHostsSectionState } from "@/components/settings/useSshHostsSectionState";
import { openExternalUrl } from "@/lib/platform/externalOpen";

const DESKTOP_SETUP = "https://console.cloud.google.com/auth/overview/personal?apis=ws,wsmcp,tasksmcp&clientType=desktop&isAgent=true";
const CUSTOM_REFUSAL_KEYS = new Set(["settings.custom.registration", "settings.custom.noTools"]);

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
type Confirmation = { id: string; grant?: ReturnType<typeof mailProjectOptions>[number]; signInHost?: string };

function ConnectionRow({ connection, saved, issuesHost, projects, disabled, confirm, ask, change }: {
	connection: AppConnection;
	saved: boolean;
	issuesHost?: string;
	projects?: Projects;
	disabled: boolean;
	confirm?: Confirmation;
	ask: (choice?: Confirmation) => void;
	change: (action: AppAction) => void;
}) {
	const { id, name, address, needsSignIn, temporary, removing, unsaved } = connection;
	const issues = connection.service === "issues";
	const custom = connection.service === "custom";
	const host = custom ? parseCustomAppAddress(address)?.host : undefined;
	const recovering = unsaved || removing;
	const today = useLocalDayTick();
	const { sshHosts: hosts } = useSshHostsSectionState();
	const options = mailProjectOptions(connection.projects, projects, connection.rules).map(option => {
		const remote = option.project.remote;
		return remote ? { ...option, label: t("settings.apps.onServer", { name: appName(option.label), server: appServerLabel(remote.target, hosts) }) } : option;
	});
	const granted = options.filter(option => option.granted);
	const available = options.filter(option => !option.granted);
	const grant = confirm?.grant;
	const signInHost = confirm?.signInHost;
	const origin = grant?.project.remote;
	const paragraphs = grant && origin && [
		t("settings.apps.serverWarning"),
		t("settings.apps.serverGrant", { project: appName(grant.projectLabel), server: appServerLabel(origin.target, hosts), user: appName(origin.user) }),
		t(custom ? "settings.custom.serverQuestion" : issues ? "settings.issues.serverQuestion" : "settings.mail.serverQuestion",
			{ project: appName(grant.projectLabel), server: appServerLabel(origin.target, hosts), address: host ?? address }),
	];
	const selected = granted.map(option => option.label);
	const expired = (issues || custom) && needsSignIn;
	const shown = selected.length > 2
		? [...selected.slice(0, 2), t("settings.issues.more", { count: selected.length - 2 })]
		: selected;
	const disconnect = custom ? t("settings.custom.disconnect", { host: host ?? address }) : issues
		? t("settings.issues.disconnect", { name })
		: `${selected.length ? t("settings.mail.disconnectProjects", { projects: listOf(selected) }) : t("settings.mail.disconnectEmpty")} ${t("settings.mail.revoke", { name })}`;
	return (
		<section aria-label={name} className="flex min-w-0 flex-col gap-3 border-t pt-5 text-xs [overflow-wrap:anywhere]">
			<SettingRow title={name} desc={connection.rules.length ? <bdi dir="ltr">{address}</bdi> : custom
				? name !== host && host
					? <><bdi>{host}</bdi> · <span>{t("settings.custom.ask")}</span></>
					: <span>{t("settings.custom.ask")}</span>
				: issues ? issuesHost : name !== address && address}>
				{!recovering && !confirm && (
					<Button size="xs" variant="ghost" className="text-muted-foreground" disabled={disabled} onClick={() => ask({ id })}>
						{t("settings.mail.disconnect")}
					</Button>
				)}
			</SettingRow>
			{saved && !recovering && (
				<span role="status" className="text-muted-foreground">{t(connection.renewalPending ? "settings.apps.accessSaved" : "common.saved")}</span>
			)}
			{recovering ? (
				<div className="flex flex-wrap items-center justify-between gap-2">
					<span className="text-status-warn">{t(unsaved ? "settings.apps.unsaved" : "settings.mail.removing")}</span>
					<Button size="sm" variant="outline" disabled={disabled} onClick={() => change({ command: unsaved ? "mail_retry" : "mail_disconnect", id })}>
						{t(unsaved ? "settings.apps.saveNow" : "settings.mail.finish")}
					</Button>
				</div>
			) : confirm ? (
				<InlineConfirmRow wholeQuestion busy={disabled}
					question={signInHost ? t("settings.custom.signInHost", { host: host ?? address, signInHost })
						: grant ? paragraphs?.join(" ") ?? t(custom ? "settings.custom.grant" : issues ? "settings.issues.grant" : "settings.mail.grant",
							{ project: grant.label, address: host ?? address }) : disconnect}
					confirmVariant={signInHost || grant ? "default" : "destructive"}
					confirmLabel={t(signInHost ? "settings.custom.continue" : grant ? "settings.mail.add" : "settings.mail.disconnect")}
					onCancel={() => ask()}
					onConfirm={() => change(signInHost ? { command: "mail_reconnect", id, signInHost } : grant ? { command: "mail_project", id, project: grant.project, allow: true } : { command: "mail_disconnect", id })}>
					{paragraphs?.map(text => <span className="mb-2 block last:mb-0" key={text}>{text}</span>)}
				</InlineConfirmRow>
			) : (
				<>
					{temporary && <p className="text-muted-foreground">{t("settings.mail.temporary")}</p>}
					{!needsSignIn && connection.renewalPending && (
						<div className="flex flex-wrap items-center justify-between gap-2">
							<span className="text-status-warn">{t("settings.issues.renewal")}</span>
							<Button size="sm" variant="outline" disabled={disabled} onClick={() => change({ command: "mail_retry", id })}>
								{t("common.retry")}
							</Button>
						</div>
					)}
					{needsSignIn && (
						<div className="flex flex-wrap items-center justify-between gap-2">
							<span className="text-status-warn">{custom ? t("settings.custom.ended") : issues && shown.length
								? t("settings.issues.endedProjects", { projects: listOf(shown) })
								: t(issues ? "settings.issues.ended" : "settings.mail.ended")}</span>
							<Button data-app-connection={id} size="sm" variant="outline" disabled={disabled} onClick={() => change({ command: "mail_reconnect", id })}>
								{t("agents.signIn.again")}
							</Button>
						</div>
					)}
				</>
			)}
			{!confirm && !expired && (
				<div className={connection.rules.length ? "flex flex-col items-start gap-3" : "flex flex-wrap items-center gap-2"}>
					{!selected.length && <span className="text-muted-foreground">{t("settings.apps.none")}</span>}
					{granted.map(({ key, label, project, rules }) => (
						<div key={key} className={rules.length || project.remote?.used || project.remote?.keyChanged ? "flex w-full flex-col items-start gap-1" : "contents"}>
							<span className="inline-flex max-w-full items-center gap-1 rounded-md bg-muted pl-2">
								<span className={removing ? "min-w-0 py-1 pr-2" : "min-w-0"}>{label}</span>
								{!removing && (
									<IconButton className="shrink-0" disabled={disabled} title={t("settings.mail.remove", { project: label })}
										onClick={() => change({ command: "mail_project", id, project, allow: false })}>
										<X />
									</IconButton>
								)}
							</span>
							{project.remote?.keyChanged && (
								<span className="text-status-warn">{t("settings.apps.serverKeyChanged")}</span>
							)}
							{project.remote?.used && (
								<span className="text-muted-foreground">
									{t("settings.apps.serverLastUsed", {
										agent: appName(project.remote.used.agent), server: appServerLabel(project.remote.target, hosts),
										time: dayAndClockIn(currentLang(), project.remote.used.at, today),
									})}
								</span>
							)}
							{rules.map(rule => (
								<div key={rule.id} role="group" aria-label={`${label} · ${rule.tool}`} data-app-rule={rule.id} tabIndex={-1}
									className="flex w-full items-center justify-between gap-2 rounded-md pl-2 focus:bg-muted">
									<span className="min-w-0"><span className="text-muted-foreground">{t("settings.custom.allowed")} · </span><code>{rule.tool}</code></span>
									{!removing && (
										<Button size="xs" variant="ghost" disabled={disabled}
											onClick={() => change({ command: "mail_remove_rule", id, ruleId: rule.id })}>
											{t("common.remove")}
										</Button>
									)}
								</div>
							))}
						</div>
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

export function AppsPage({ targetRule, targetConnection }: { targetRule?: string; targetConnection?: string }) {
	const [apps, setApps] = useState<NonNullable<Awaited<ReturnType<typeof mailConnections>>>>();
	const connections = apps?.connections;
	// Keep the confirmation through passive refreshes, until the next
	// action on that connection. The native row decides when it is saved.
	const [previouslyUnsaved, setPreviouslyUnsaved] = useState<string[]>([]);
	useEffect(() => {
		const pending = connections?.filter(row => row.unsaved).map(row => row.id);
		if (pending?.length) setPreviouslyUnsaved(ids => [...new Set([...ids, ...pending])]);
	}, [connections]);
	const [local, setProjects] = useState<Projects>();
	const [servers, setServers] = useState<Projects>([]);
	const [serverRevision, setServerRevision] = useState(0);
	const quietRead = useRef(0);
	const projects = local || servers.length ? [...(local ?? []), ...servers] : undefined;
	const [projectError, setProjectError] = useState(false);
	const [attempt, setAttempt] = useState(0);
	const [revision, setRevision] = useState(0);
	const latest = useRef(0);
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState<string>();
	const [missing, setMissing] = useState<AppConnection>();
	const [unconfirmed, setUnconfirmed] = useState<AppConnection>();
	const [address, setAddress] = useState("");
	const [addressBlurred, setAddressBlurred] = useState(false);
	const [connectSignInHost, setConnectSignInHost] = useState<{ address: string; host: string; signInHost: string }>();
	const parsed = parseCustomAppAddress(address);
	const [customError, setCustomError] = useState<string>();
	const [adding, setAdding] = useState(false);
	const [confirm, ask] = useState<Confirmation>();
	const root = useRef<HTMLDivElement>(null);
	const followed = useRef<string | undefined>(undefined);
	const ruleGone = targetRule && connections && !connections.some(row => row.rules.some(rule => rule.id === targetRule));
	useEffect(() => {
		// Follow the exact link once. A refresh must not steal focus or
		// target a replacement with the same name.
		const id = targetConnection ?? targetRule;
		if (!id || followed.current === id || !connections) return;
		const attribute = targetConnection ? "data-app-connection" : "data-app-rule";
		const target = Array.from(root.current?.querySelectorAll<HTMLElement>(`[${attribute}]`) ?? [])
			.find(row => row.getAttribute(attribute) === id);
		if (!target) return;
		followed.current = id;
		target.scrollIntoView?.({ block: "center" });
		target.focus({ preventScroll: true });
	}, [targetRule, targetConnection, connections]);
	useEffect(() => {
		let current = true;
		// Neither last use nor a new proof invalidates an open question.
		function readQuietly() {
			const seen = latest.current;
			const read = ++quietRead.current;
			void mailConnections({ command: "mail_connections" }).then(list => {
				if (current && read === quietRead.current && list && seen === latest.current) setApps(list);
			}, () => {});
		}
		function refresh(reason?: "server") {
			if (!current) return;
			if (reason === "server") {
				readQuietly();
				setServerRevision(n => n + 1);
				return;
			}
			ask(undefined);
			setError(undefined);
			setCustomError(undefined);
			setConnectSignInHost(undefined);
			setProjectError(false);
			setApps(undefined);
			setProjects(undefined);
			setServers([]);
			setRevision(++latest.current);
		}
		const stop = watchMailConnections(refresh, { remote: true, used: readQuietly });
		return () => {
			current = false;
			stop();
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
				setApps(list);
			},
			failure => { if (current && revision === latest.current) setError(mailError(failure)); },
		);
		return () => { current = false; };
	}, [attempt, connections, busy, revision]);
	const mail = connections?.filter(connection => connection.service === "mail");
	const hasMail = Boolean(mail?.length);
	const tracker = connections?.find(connection => connection.service === "issues");
	const showProjects = connections?.some(connection => connection.projects.length > 0 || (!connection.removing && !connection.unsaved));
	useEffect(() => {
		if (!showProjects) {
			setServers([]);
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

	// New proofs change only the choices on servers. Keep local projects in place.
	useEffect(() => {
		if (!showProjects) return;
		let current = true;
		void localMailProjects(true).then(list => {
			if (current && revision === latest.current) setServers(list);
		}, () => {});
		return () => { current = false; };
	}, [showProjects, attempt, revision, serverRevision]);

	async function change(action: AppAction) {
		if (revision !== latest.current) return;
		const current = "id" in action ? connections?.find(connection => connection.id === action.id) : undefined;
		if (current && !current.unsaved) setPreviouslyUnsaved(ids => ids.filter(id => id !== current.id));
		setBusy(true);
		setCustomError(undefined);
		setMissing(undefined);
		setUnconfirmed(undefined);
		setError(undefined);
		try {
			const list = await (action.command === "custom_connect" ? customConnect(action.address, action.signInHost) : mailConnections(action));
			if (!list) return;
			quietRead.current++;
			if (list.confirmSignInHost) {
				if (action.command === "custom_connect") {
					setConnectSignInHost({
						address: action.address,
						host: parseCustomAppAddress(action.address)?.host ?? action.address,
						signInHost: list.confirmSignInHost,
					});
					ask(undefined);
				} else if (action.command === "mail_reconnect" && current) {
					setConnectSignInHost(undefined);
					ask({ id: current.id, signInHost: list.confirmSignInHost });
				}
				if (revision === latest.current) setApps(list);
				return;
			}
			setConnectSignInHost(undefined);
			if (action.command === "custom_connect") {
				setAddress("");
				setAddressBlurred(false);
			}
			if (list.missingSignIn) setMissing(current);
			if (list.unconfirmedRevocation) setUnconfirmed(current);
			if (revision === latest.current) setApps(list);
			setAdding(false);
			ask(undefined);
		} catch (failure) {
			if (action.command === "custom_connect" || current?.service === "custom") setCustomError(mailError(failure));
			else setError(mailError(failure));
		} finally {
			setBusy(false);
		}
	}

	function row(connection: AppConnection) {
		return <ConnectionRow key={connection.id} connection={connection} saved={previouslyUnsaved.includes(connection.id)} issuesHost={apps?.issuesHost} projects={projects} disabled={busy}
			confirm={confirm?.id === connection.id ? confirm : undefined} ask={ask} change={change} />;
	}

	const issues = apps?.issuesHost && (
		<section className="flex flex-col gap-3" aria-label={t("settings.issues.title")}>
			<div className="flex flex-wrap items-center justify-between gap-2">
				<PageTitle title={t("settings.issues.title")} />
				{!tracker && (
					<Button size="sm" variant="outline" disabled={busy} onClick={() => { ask(undefined); void change({ command: "issues_connect" }); }}>
						{t("settings.issues.connect")}
					</Button>
				)}
			</div>
			{!tracker && <span className="text-xs text-muted-foreground [overflow-wrap:anywhere]">{t("settings.issues.browser", { host: apps.issuesHost })}</span>}
			<p className="text-sm text-muted-foreground">{t("settings.issues.description", { aiData: t("settings.apps.aiData") })}</p>
			{tracker && row(tracker)}
		</section>
	);

	return (
		<div ref={root} data-section="apps" className="flex flex-col gap-5">
			{ruleGone && <p role="status" tabIndex={-1} data-app-rule={targetRule} className="text-xs">{t("settings.custom.ruleGone")}</p>}
			{(busy || (!connections && !error)) && <p role="status" className="text-xs">{t("common.loading")}</p>}
			{missing && <p role="status" className="text-xs text-status-warn [overflow-wrap:anywhere]">{missing.service === "custom"
				? t("settings.custom.missingSignIn", { host: parseCustomAppAddress(missing.address)?.host ?? missing.address })
				: t(missing.service === "issues" ? "settings.issues.missingSignIn" : "settings.mail.missingSignIn", { address: missing.address })}</p>}
			{unconfirmed && <p role="status" className="text-xs text-status-warn [overflow-wrap:anywhere]">{t("settings.custom.unconfirmedDisconnect", { host: parseCustomAppAddress(unconfirmed.address)?.host ?? unconfirmed.address })}</p>}
			<ErrorText>{error && t(error)}</ErrorText>
			{projectError && <ErrorText>{t("settings.mail.projectsFailed")}</ErrorText>}
			{(!connections && error || projectError) && (
				<Button size="sm" className="self-start" variant="outline" disabled={busy}
					onClick={() => { setError(undefined); setProjectError(false); ask(undefined); setAttempt(n => n + 1); }}>
					{t("common.retry")}
				</Button>
			)}
			{!hasMail && issues && <>{issues}<hr /></>}
			<div className="flex flex-wrap items-center justify-between gap-2">
				<PageTitle title={t("settings.mail.title")} />
				{hasMail && !adding && (
					<Button size="sm" variant="outline" disabled={busy} onClick={() => { ask(undefined); setAdding(true); }}>
						{t("settings.mail.another")}
					</Button>
				)}
			</div>
			<p className="text-sm text-muted-foreground">{t("settings.mail.description")}</p>
			{connections && (!hasMail || adding) && (
				<Setup busy={busy} connect={name => void change({ command: "mail_connect", name })}
					cancel={hasMail ? () => { setAdding(false); setError(undefined); } : undefined} />
			)}
			{mail?.map(row)}
			{hasMail && issues && <><hr />{issues}</>}
			{connections && (
				<section className="flex min-w-0 flex-col gap-3 border-t pt-5 [overflow-wrap:anywhere]" aria-label={t("settings.custom.title")}>
					<PageTitle title={t("settings.custom.title")} />
					<p className="text-sm text-muted-foreground">{t("settings.custom.description", { aiData: t("settings.apps.aiData") })}</p>
					<FormField label={t("settings.custom.address")} className="min-w-0">
						<Input type="url" autoComplete="off" spellCheck={false} placeholder="https://example.com/mcp"
							value={address} disabled={busy}
							onBlur={() => setAddressBlurred(true)}
							onChange={e => {
								setAddress(e.target.value);
								if (!e.target.value.trim()) setAddressBlurred(false);
								setConnectSignInHost(undefined);
								setCustomError(undefined);
							}} />
					</FormField>
					{connectSignInHost ? (
						<InlineConfirmRow wholeQuestion busy={busy}
							question={t("settings.custom.signInHost", { host: connectSignInHost.host, signInHost: connectSignInHost.signInHost })}
							confirmVariant="default"
							confirmLabel={t("settings.custom.continue")}
							onCancel={() => setConnectSignInHost(undefined)}
							onConfirm={() => void change({ command: "custom_connect", address: connectSignInHost.address, signInHost: connectSignInHost.signInHost })} />
					) : (
						<div className="flex flex-wrap items-center justify-between gap-2">
							<span className="min-w-0 text-xs text-muted-foreground [overflow-wrap:anywhere]" aria-live="polite">
								{parsed ? t("settings.issues.browser", { host: parsed.host }) : null}
							</span>
							<Button size="sm" variant="outline" disabled={busy || !parsed} onClick={() => {
								ask(undefined);
								if (parsed) void change({ command: "custom_connect", address: parsed.address });
							}}>{t("settings.issues.connect")}</Button>
						</div>
					)}
					{customError && CUSTOM_REFUSAL_KEYS.has(customError)
						? <p role="status" className="text-xs text-status-warn [overflow-wrap:anywhere]">{t(customError)}</p>
						: <ErrorText>{customError ? t(customError) : (addressBlurred || address.includes("://")) && address.trim() && !parsed ? t("settings.custom.invalid") : undefined}</ErrorText>}
					{connections.filter(connection => connection.service === "custom").map(row)}
				</section>
			)}
			{Boolean(connections?.length) && projects && projects.length === 0 && <p className="text-xs text-muted-foreground">{t("settings.mail.noLocal", { page: t("work.title") })}</p>}
		</div>
	);
}
