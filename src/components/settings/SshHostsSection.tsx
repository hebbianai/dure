import {
	Folder,
	Network,
	Pencil,
	Plus,
	TerminalSquare,
	Trash2,
} from "lucide-react";
import { useMemo, useState } from "react";
import {
	SectionTitle,
	SettingRow,
	SettingsSection,
} from "@/components/settings/SettingsSection";
import { useSshHostsSectionState } from "@/components/settings/useSshHostsSectionState";
import { HostNameText } from "@/components/ssh/HostNameText";
import { RemotePortsDialog } from "@/components/ssh/RemotePortsDialog";
import {
	AddRemoteProjectDialog,
	AddSshHostDialog,
} from "@/components/ssh/SshHostDialogs";
import { SshHostKeyMark } from "@/components/ssh/SshHostKeyMark";
import { SshHostToolsNote } from "@/components/ssh/SshHostToolsNote";
import { SshHostUnreachedDialog } from "@/components/ssh/SshHostUnreachedDialog";
import { useRemotePortsSupported } from "@/components/ssh/useRemotePorts";
import {
	sshHostRemovalQuestion,
	useSshHostRemoval,
} from "@/components/ssh/useSshHostRemoval";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/icon-button";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import { t } from "@/lib/i18n";
import { askBackendRemoval } from "@/lib/platform/backendActions";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import { useDureAcceptedKeys } from "@/lib/ssh/dureAcceptedKeys";
import { sshHostAddressText } from "@/lib/ssh/sshConfigRegistration";
import {
	hostKeyMarkState,
	keyAsksByHost,
	useSshKeyAsks,
} from "@/lib/ssh/sshKeyAsks";
import { openTerminalPanel } from "@/lib/workspace/dock/terminalOpen";
import type { SshHostConfig } from "@/types";

/** Registered SSH hosts management inside Settings → Servers (#4620). */
export function SshHostsSection({
	first = false,
	onClose,
}: {
	first?: boolean;
	onClose: () => void;
}) {
	const { sshHosts, activeDesktopId } = useSshHostsSectionState();
	const acceptedKeys = useDureAcceptedKeys();
	const listedAsks = useSshKeyAsks();
	const keyAsks = useMemo(() => keyAsksByHost(listedAsks), [listedAsks]);
	const portsSupported = useRemotePortsSupported();
	const removal = useSshHostRemoval();

	const [adding, setAdding] = useState(false);
	const [editing, setEditing] = useState<SshHostConfig | null>(null);
	const [portsHost, setPortsHost] = useState<SshHostConfig | null>(null);
	const [projectHostId, setProjectHostId] = useState<string | null>(null);

	const openTerminal = (host: SshHostConfig) => {
		void openTerminalPanel(activeDesktopId, {
			kind: "ssh",
			hostId: host.id,
			hostName: host.name,
		});
		onClose();
	};

	return (
		<div data-section="servers">
			<SettingsSection first={first} className="gap-4">
				<div className="flex items-center justify-between gap-3">
					<SectionTitle
						title={t("ssh.hosts.title")}
						desc={
							sshHosts.length === 0 ? t("ssh.hosts.emptyDescription") : undefined
						}
					/>
					<Button
						type="button"
						variant="glass"
						size="sm"
						data-setting={t("common.addSshHost")}
						onClick={() => setAdding(true)}
					>
						<Plus aria-hidden />
						{t("common.addSshHost")}
					</Button>
				</div>

				{sshHosts.length === 0 ? (
					<p role="status" className="text-xs text-muted-foreground">
						{t("ssh.hosts.empty")}
					</p>
				) : (
					<div className="flex flex-col gap-4">
						{sshHosts.map((host) => {
							if (removal.confirming?.hostId === host.id) {
								const plan = removal.confirming;
								const keepsBackend = removal.backend?.hostId === plan.hostId;
								const question = sshHostRemovalQuestion({
									hostName: host.name,
									plan,
									hasAcceptedKey: acceptedKeys.has(host.id),
									keepsBackend,
									messagesStopFor: removal.backend?.messagesStopFor,
								});
								return (
									<InlineConfirmRow
										key={host.id}
										wholeQuestion
										instead={
											keepsBackend
												? {
														label: t("ssh.removeHost.backendFirst"),
														onClick: () => {
															removal.cancel();
															askBackendRemoval(host.id);
															openSettingsPage("backends");
														},
													}
												: undefined
										}
										question={question}
										confirmLabel={t("ssh.removeHost.confirmLabel")}
										busy={removal.removing}
										onConfirm={() => void removal.remove(plan)}
										onCancel={removal.cancel}
									>
										<HostNameText text={question} />
									</InlineConfirmRow>
								);
							}

							const keyState = hostKeyMarkState(
								acceptedKeys.get(host.id),
								keyAsks.get(host.id),
							);
							const address = sshHostAddressText(host);
							return (
								<div key={host.id} data-ssh-host={address}>
									<SettingRow
										title={host.name}
										shownTitle={
											<span className="inline-flex items-center gap-1.5">
												<HostNameText text={host.name} />
												{keyState && <SshHostKeyMark state={keyState} />}
											</span>
										}
										desc={<span className="font-mono">{address}</span>}
										align="center"
										wrapsNarrow
									>
										<div className="flex items-center gap-1">
											<Button
												type="button"
												variant="glass"
												size="sm"
												aria-label={`${t("ssh.hosts.openTerminal")}: ${host.name}`}
												onClick={() => openTerminal(host)}
											>
												<TerminalSquare aria-hidden className="size-3.5" />
												{t("ssh.hosts.connect")}
											</Button>
											{portsSupported && (
												<IconButton
													title={`${t("ssh.ports.menu")}: ${host.name}`}
													onClick={() => setPortsHost(host)}
												>
													<Network />
												</IconButton>
											)}
											<IconButton
												title={`${t("ssh.remoteExplorer.addProject")}: ${host.name}`}
												onClick={() => setProjectHostId(host.id)}
											>
												<Folder />
											</IconButton>
											<IconButton
												title={`${t("ssh.hosts.edit")}: ${host.name}`}
												onClick={() => setEditing(host)}
											>
												<Pencil />
											</IconButton>
											<IconButton
												title={`${t("ssh.removeHost.action")}: ${host.name}`}
												onClick={() => void removal.arm(host.id)}
											>
												<Trash2 />
											</IconButton>
										</div>
									</SettingRow>
									<SshHostToolsNote host={host} hosts={sshHosts} />
								</div>
							);
						})}
					</div>
				)}

				{adding && <AddSshHostDialog onClose={() => setAdding(false)} />}
				{editing && (
					<AddSshHostDialog
						existing={editing}
						onClose={() => setEditing(null)}
					/>
				)}
				{portsHost && (
					<RemotePortsDialog
						host={portsHost}
						onClose={() => setPortsHost(null)}
					/>
				)}
				{projectHostId && (
					<AddRemoteProjectDialog
						hostId={projectHostId}
						onClose={() => setProjectHostId(null)}
						onLeave={() => {
							setProjectHostId(null);
							onClose();
						}}
					/>
				)}
				{removal.unreached && (
					<SshHostUnreachedDialog
						plan={removal.unreached}
						busy={removal.removing}
						onKeep={removal.keepUnreached}
						onRemoveFromAppOnly={() => {
							if (removal.unreached) void removal.remove(removal.unreached, true);
						}}
					/>
				)}
			</SettingsSection>
		</div>
	);
}
