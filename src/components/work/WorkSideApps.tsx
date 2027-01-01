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
	type AppConnection, mailConnections, mailError, parseCustomAppAddress, terminalApps, watchMailConnections,
} from "@/lib/ipc/mailConnections";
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
	const [missing, setMissing] = useState<string>();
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
	function refresh(address?: string) {
		if (address) setMissing(address);
		setRevision(n => n + 1);
	}
	if (!rows.length && !missing) return null;
	const multiple = rows.filter(row => row.service === "mail").length > 1;
	return (
		<section aria-label={t("settings.nav.apps")} className="text-xs">
			<h3 className="mb-1 font-medium text-muted-foreground">{t("settings.nav.apps")}</h3>
			{missing && <p role="status" className="text-status-warn [overflow-wrap:anywhere]">
				{t("settings.issues.missingSignIn", { address: missing })}
			</p>}
			<ul>
				{rows.map(row => (
					<AppRow key={row.id} row={row} multiple={multiple} refresh={refresh} />
				))}
			</ul>
		</section>
	);
}

function AppRow({ row, multiple, refresh }: { row: AppConnection; multiple: boolean; refresh: (missing?: string) => void }) {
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
			if (result && !result.confirmSignInHost) refresh(result.missingSignIn ? row.address : undefined);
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
