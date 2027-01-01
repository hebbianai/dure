import { Blocks, CircleDot, Mail } from "lucide-react";
import { useEffect, useState } from "react";
import { AppSignInHost } from "@/components/common/AppSignInHost";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import { managedBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { t } from "@/lib/i18n";
import {
	type AppConnection, mailConnections, mailError, parseCustomAppAddress, watchMailConnections,
} from "@/lib/ipc/mailConnections";
import { type AppTerminal, terminalApps } from "@/lib/work/workSideApps";
import type { Agent } from "@/types";

export function WorkSideApps({ agent }: { agent: Agent }) {
	const binding = agent.runtimeBinding;
	const profile = managedBackendProfileId(agent);
	if (agent.interactionProfile || binding?.runtime !== "hmux_managed_v1" || !profile) return null;
	return <TerminalApps key={agentRuntimePresentationOwnerKey(agent)} agentId={agent.id} binding={binding} profile={profile} />;
}

function TerminalApps({ agentId, binding, profile }: {
	agentId: string;
	binding: AppTerminal;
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
		async function load() {
			const list = await mailConnections({ command: "mail_connections" });
			if (!current || !list) return;
			const apps = await terminalApps(agentId, binding, profile, list.connections);
			if (current) setRows(apps);
		}
		// Older or unavailable desktops and backends have no grants to show.
		void load().catch(() => { if (current) setRows([]); });
		return () => { current = false; };
	}, [agentId, binding, profile, revision]);
	if (!rows.length) return null;
	const multiple = rows.filter(row => row.service === "mail").length > 1;
	return (
		<section aria-label={t("settings.nav.apps")} className="text-xs">
			<h3 className="mb-1 font-medium text-muted-foreground">{t("settings.nav.apps")}</h3>
			<ul>
				{rows.map(row => (
					<AppRow key={row.id} row={row} multiple={multiple} refresh={() => setRevision(n => n + 1)} />
				))}
			</ul>
		</section>
	);
}

function AppRow({ row, multiple, refresh }: { row: AppConnection; multiple: boolean; refresh: () => void }) {
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState<string>();
	const [confirm, setConfirm] = useState(false);
	const [signInHost, setSignInHost] = useState<string>();
	const mail = row.service === "mail";
	const custom = row.service === "custom";
	const Icon = mail ? Mail : custom ? Blocks : CircleDot;
	const host = custom ? parseCustomAppAddress(row.address)?.host : undefined;

	async function reconnect() {
		setBusy(true);
		setError(undefined);
		try {
			const result = await mailConnections({ command: "mail_reconnect", id: row.id, signInHost });
			setConfirm(false);
			setSignInHost(result?.confirmSignInHost);
			if (result && !result.confirmSignInHost) refresh();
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
					{mail && multiple && <span className="text-muted-foreground"> · <bdi>{row.name}</bdi></span>}
				</span>
				{row.needsSignIn && !confirm && !signInHost && (
					<Button type="button" size="xs" variant="outline" className="ml-auto shrink-0"
						disabled={busy} aria-busy={busy} onClick={() => mail ? void reconnect() : setConfirm(true)}>
						{t("work.new.reconnect")}
					</Button>
				)}
			</div>
			{signInHost && host ? (
				<AppSignInHost host={host} signInHost={signInHost} busy={busy}
					onCancel={() => setSignInHost(undefined)} onConfirm={() => void reconnect()} />
			) : confirm && (
				<InlineConfirmRow wholeQuestion busy={busy} confirmVariant="default"
					question={t(custom ? "settings.custom.ended" : "settings.issues.ended")}
					confirmLabel={t("agents.signIn.again")} onCancel={() => setConfirm(false)} onConfirm={() => void reconnect()}>
					{host && <bdi>{host} · </bdi>}{t(custom ? "settings.custom.ended" : "settings.issues.ended")}
				</InlineConfirmRow>
			)}
			<ErrorText>{error && t(error)}</ErrorText>
		</li>
	);
}
