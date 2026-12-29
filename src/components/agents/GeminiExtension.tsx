import { useContext } from "react";
import { useSignInDialog } from "@/components/agents/useSignInDialog";
import { Button } from "@/components/ui/button";
import { WorkSignInPlace, type WorkSignIn } from "@/components/work/useWorkSignIn";
import { managedBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import {
	dismissGeminiExtension, GEMINI_PROVIDER, geminiInstall, useGeminiAgentHome, useGeminiInstallation, useGeminiServer, useGeminiExtensions,
} from "@/lib/agents/geminiExtension";
import { t } from "@/lib/i18n";
import type { GeminiExtensions, GeminiHome } from "@/lib/ipc/geminiExtension";
import type { Agent, SshHostConfig } from "@/types";

function ExtensionLine({ snapshot, row, host, open, installed, settings }: {
	snapshot: GeminiExtensions;
	row: GeminiHome;
	host?: SshHostConfig;
	open: WorkSignIn["open"];
	installed: (key: string) => void;
	settings?: boolean;
}) {
	const install = () => {
		const setup = geminiInstall(snapshot, row, host);
		void open({
			...setup.target,
			onSignedIn: () => installed(row.key),
		}, setup.confirm);
	};
	return (
		<div className="flex flex-wrap items-center gap-x-3 gap-y-1.5 text-xs text-muted-foreground">
			<div className="min-w-0 flex-[1_1_19rem] leading-relaxed wrap-anywhere">
				{settings ? (
					<>
						{row.directory && <span className="font-medium text-foreground">{row.directory} · </span>}
						{t("agents.geminiExtension.settings")}
					</>
				) : host ? t("agents.geminiExtension.server", { server: host.name }) : t("agents.geminiExtension.local")}
			</div>
			<div className="flex flex-wrap items-center gap-1">
				<Button type="button" size="sm" variant="default" onClick={install}>
					{t("agents.geminiExtension.install")}
				</Button>
				{!settings && (
					<Button type="button" size="sm" variant="ghost" onClick={() => dismissGeminiExtension(snapshot, row.key)}>
						{t("agents.geminiExtension.later")}
					</Button>
				)}
			</div>
		</div>
	);
}

function Installed() {
	return <p role="status" className="text-xs text-muted-foreground">{t("agents.geminiExtension.installed")}</p>;
}

function AgentOffer({ agent }: { agent: Agent }) {
	const snapshot = useGeminiExtensions(managedBackendProfileId(agent));
	const beside = useContext(WorkSignInPlace);
	const terminal = useSignInDialog();
	const { installed: done, onInstalled } = useGeminiInstallation(snapshot);
	const row = useGeminiAgentHome(snapshot, agent);
	const host = useGeminiServer(snapshot);
	const reachable = host !== null && (!host || host.id === agent.runtimeBinding?.hostId);
	return (
		<>
			{(done || (snapshot && row && reachable)) && (
				<div data-slot="gemini-extension" className="shrink-0 border-b border-border bg-background px-3 py-2">
					{done ? <Installed /> : snapshot && row && host !== null && (
						<ExtensionLine snapshot={snapshot} row={row} host={host} open={beside ?? terminal.open} installed={onInstalled} />
					)}
				</div>
			)}
			{terminal.dialog}
		</>
	);
}

export function GeminiExtensionNotice({ agent }: { agent: Agent }) {
	if (agent.provider !== GEMINI_PROVIDER || agent.runtimeBinding?.runtime !== "hmux_managed_v1") return null;
	return <AgentOffer key={agentRuntimePresentationOwnerKey(agent)} agent={agent} />;
}

export function GeminiExtensionSettings({ snapshot, open, installed, onInstalled }: {
	snapshot: GeminiExtensions;
	open: WorkSignIn["open"];
} & ReturnType<typeof useGeminiInstallation>) {
	const host = useGeminiServer(snapshot);
	if (host === null) return null;
	return (
		<>
			{installed && <Installed />}
			{snapshot.homes.map((row) => (
				<ExtensionLine key={row.key} settings snapshot={snapshot} row={row} host={host} open={open} installed={onInstalled} />
			))}
		</>
	);
}
