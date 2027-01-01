import { Blocks, CircleDot, Mail } from "lucide-react";
import { useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { managedBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { t } from "@/lib/i18n";
import {
	type AppConnection, mailConnections, mailError, parseCustomAppAddress, terminalApps, watchMailConnections,
} from "@/lib/ipc/mailConnections";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import type { Agent } from "@/types";

export function WorkSideApps({ agent }: { agent: Agent }) {
	const binding = agent.runtimeBinding;
	const profile = managedBackendProfileId(agent);
	if (agent.interactionProfile || binding?.runtime !== "hmux_managed_v1" || !profile ||
		(binding.source === "local") !== (profile === "local")) return null;
	return <TerminalApps key={agentRuntimePresentationOwnerKey(agent)} agentId={agent.id}
		sessionId={binding.sessionId} workspaceId={binding.workspaceId} profile={profile} />;
}

function TerminalApps({ agentId, sessionId, workspaceId, profile }: {
	agentId: string;
	sessionId: string;
	workspaceId: string;
	profile: string;
}) {
	const [revision, setRevision] = useState(0);
	const [rows, setRows] = useState<AppConnection[]>([]);
	useEffect(() => watchMailConnections(() => {
		setRows([]);
		setRevision(n => n + 1);
	}), []);
	useEffect(() => {
		if (!revision) return;
		let current = true;
		void terminalApps(agentId, profile, { sessionId, workspaceId }).then(
			apps => { if (current) setRows(apps); },
			() => { if (current) setRows([]); },
		);
		return () => { current = false; };
	}, [agentId, sessionId, workspaceId, profile, revision]);
	if (!rows.length) return null;
	return (
		<section aria-label={t("settings.nav.apps")} className="text-xs">
			<h3 className="mb-1 font-medium text-muted-foreground">{t("settings.nav.apps")}</h3>
			<ul>
				{rows.map(row => (
					<AppRow key={row.id} row={row} rows={rows} refresh={() => setRevision(n => n + 1)} />
				))}
			</ul>
		</section>
	);
}

function AppRow({ row, rows, refresh }: {
	row: AppConnection;
	rows: AppConnection[];
	refresh: () => void;
}) {
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState<string>();
	const mail = row.service === "mail";
	const custom = row.service === "custom";
	const others = rows.filter(other => other.service === row.service && other.id !== row.id);
	const sameName = others.some(other => other.name === row.name);
	const detail = sameName ? (custom ? parseCustomAppAddress(row.address)?.host : row.address) : undefined;
	const Icon = mail ? Mail : custom ? Blocks : CircleDot;

	async function reconnect() {
		setBusy(true);
		setError(undefined);
		try {
			if (await mailConnections({ command: "mail_reconnect", id: row.id })) refresh();
		} catch (failure) {
			setError(mailError(failure));
		} finally {
			setBusy(false);
		}
	}

	return (
		<li className="flex flex-col gap-1 [overflow-wrap:anywhere]">
			<div className="flex min-h-8 items-center gap-2">
				<Icon aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
				<span className="min-w-0">
					{custom ? <bdi>{row.name}</bdi> : t(mail ? "settings.mail.title" : "settings.issues.title")}
					{mail && others.length > 0 && <span className="text-muted-foreground"> · <bdi>{row.name}</bdi></span>}
					{detail && detail !== row.name && <span className="text-muted-foreground"> (<bdi>{detail}</bdi>)</span>}
				</span>
				{row.needsSignIn && (
					<Button type="button" size="xs" variant="outline" className="ml-auto shrink-0"
						disabled={busy} aria-busy={busy} onClick={() => mail ? void reconnect() : openSettingsPage("apps", { appConnectionId: row.id })}>
						{t("work.new.reconnect")}
					</Button>
				)}
			</div>
			<ErrorText>{error && t(error)}</ErrorText>
		</li>
	);
}
