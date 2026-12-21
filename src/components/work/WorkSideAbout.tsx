import { type ReactNode, useMemo, useState } from "react";
import { AgentCredentialSwitcher } from "@/components/agents/AgentCredentialSwitcher";
import { AgentRenameDialog } from "@/components/agents/AgentRenameDialog";
import {
	CHECK_FOR_UPDATES_VALUE,
	ModelRuntimeFooter,
} from "@/components/agents/ModelRuntimeFooter";
import { useAgentAccountSwitch } from "@/components/agents/useAgentAccountSwitch";
import { useAgentRelations } from "@/components/agents/useAgentRelations";
import {
	useAgentAccountName,
	useAgentRowTitles,
} from "@/components/agents/useAgentRowFacts";
import { useOlderAgents } from "@/components/agents/useAgentUpdate";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { ScrollArea } from "@/components/ui/scroll-area";
import { SelectField, SelectOption } from "@/components/ui/select-field";
import {
	useWorkSideAboutLaunch,
	useWorkSideAboutSummary,
	useWorkSideCanStop,
	useWorkSideRunsOn,
} from "@/components/work/useWorkSideAbout";
import { agentCredentialPort } from "@/lib/agents/agentCredentialPort";
import { openAgentUpdate } from "@/lib/agents/agentUpdateRun";
import { revealAgent } from "@/lib/agents/nextUpNavigation";
import { t } from "@/lib/i18n";
import { isHmuxPaneBinding } from "@/lib/terminal/terminalBinding";
import {
	type AboutLaunchField,
	stopAndKeepAgent,
} from "@/lib/work/workSideAbout";
import { isMainWindow } from "@/lib/workspace/window/windows";
import { type Agent, PROVIDERS } from "@/types";

/** The About tab of a conversation's right side (#2651): one-line task summary
 * when known, what Dure knows of the agent (Model, Effort, Account editable
 * where available), and what the person can do with it (Rename, Show in Space,
 * Stop-and-keep). A fact Dure doesn't know has no row. */
export function WorkSideAbout({ agent }: { agent: Agent }) {
	const [renaming, setRenaming] = useState(false);
	const [stopping, setStopping] = useState(false);
	const [stopError, setStopError] = useState<string | null>(null);
	const summary = useWorkSideAboutSummary(agent);
	const { facts: launch, run: runLaunch, catalogOffered } =
		useWorkSideAboutLaunch(agent);
	const runsOn = useWorkSideRunsOn(agent);
	const worksFor = useWorksFor(agent.id);
	const canStop = useWorkSideCanStop(agent);
	// "Update agents" runs in the main window, and opens its list there.
	const older = useOlderAgents();
	const updatable =
		isMainWindow() && older.some((entry) => entry.agentId === agent.id);

	const onStop = async () => {
		if (stopping) return;
		setStopping(true);
		setStopError(null);
		try {
			await stopAndKeepAgent(agent);
		} catch (error) {
			setStopError(
				error instanceof Error && error.message.trim()
					? error.message
					: t("work.side.about.stopFailed"),
			);
		} finally {
			setStopping(false);
		}
	};

	const errorMessage = stopError ?? launch.error;

	return (
		<ScrollArea className="min-h-0 flex-1">
			<div data-slot="work-side-about" className="flex flex-col gap-5 px-5 py-4">
				{summary && (
					<p className="m-0 text-xs leading-5 text-foreground [overflow-wrap:anywhere]">
						{summary}
					</p>
				)}
				<dl className="m-0 flex flex-col text-xs">
					<Fact label={t("work.side.about.agent")}>
						{PROVIDERS[agent.provider].label}
					</Fact>
					{launch.model && (
						<Fact label={t("agents.quickDispatch.modelLabel")}>
							<LaunchFactValue
								label={t("agents.quickDispatch.modelLabel")}
								field={launch.model}
								catalogOffered={catalogOffered}
								onLoadCatalog={() => void runLaunch?.({ kind: "load_catalog" })}
								onSelect={(value) => {
									if (!runLaunch) return;
									void runLaunch(
										value === CHECK_FOR_UPDATES_VALUE
											? { kind: "check_for_updates" }
											: { kind: "select", field: "model", value },
									);
								}}
							/>
						</Fact>
					)}
					{launch.effort && (
						<Fact label={t("agents.quickDispatch.effortLabel")}>
							<LaunchFactValue
								label={t("agents.quickDispatch.effortLabel")}
								field={launch.effort}
								catalogOffered={catalogOffered}
								onLoadCatalog={() => void runLaunch?.({ kind: "load_catalog" })}
								onSelect={(value) => {
									if (!runLaunch) return;
									void runLaunch({ kind: "select", field: "effort", value });
								}}
							/>
						</Fact>
					)}
					<Fact label={t("work.side.about.account")}>
						<Account agent={agent} />
					</Fact>
					<div aria-hidden="true" className="my-2.5 h-px bg-glass-hairline" />
					<Fact label={t("work.side.about.runsOn")}>{runsOn}</Fact>
					{agent.branch && (
						<Fact label={t("spaces.pane.branch")}>{agent.branch}</Fact>
					)}
					{worksFor && (
						<Fact label={t("work.side.about.worksFor")}>{worksFor}</Fact>
					)}
				</dl>
				<div className="flex flex-col gap-2">
					<div className="flex flex-wrap gap-2">
						<Button
							type="button"
							variant="outline"
							size="sm"
							onClick={() => setRenaming(true)}
						>
							{t("common.agentRename.tooltip")}
						</Button>
						<Button
							type="button"
							variant="outline"
							size="sm"
							onClick={() => revealAgent(agent.id)}
						>
							{t("work.detail.showInSpace")}
						</Button>
						{canStop && (
							<Button
								type="button"
								variant="outline"
								size="sm"
								disabled={stopping}
								aria-busy={stopping}
								onClick={() => void onStop()}
							>
								{t("work.side.about.stop")}
							</Button>
						)}
						{updatable && (
							<Button
								type="button"
								variant="outline"
								size="sm"
								onClick={openAgentUpdate}
							>
								{t("agents.update.open")}
							</Button>
						)}
					</div>
					{errorMessage && (
						<ErrorText title={stopError ? undefined : launch.errorTitle}>
							{errorMessage}
						</ErrorText>
					)}
				</div>
			</div>
			<AgentRenameDialog
				agent={agent}
				open={renaming}
				onOpenChange={setRenaming}
			/>
		</ScrollArea>
	);
}

function LaunchFactValue({
	label,
	field,
	catalogOffered,
	onLoadCatalog,
	onSelect,
}: {
	label: string;
	field: AboutLaunchField;
	catalogOffered: boolean;
	onLoadCatalog: () => void;
	onSelect: (value: string | null) => void;
}) {
	if (!field.editable) {
		return <span>{field.display}</span>;
	}
	const note = field.warning ?? field.waiting;
	return (
		<SelectField
			variant="value"
			aria-label={note ? `${label}: ${note}` : label}
			title={note ? `${label}: ${field.display} · ${note}` : `${label}: ${field.display}`}
			value={field.checkedValue ?? ""}
			display={field.display}
			disabled={field.busy}
			onOpenChange={(open) => {
				if (open && catalogOffered) onLoadCatalog();
			}}
			onValueChange={(next) => onSelect(next || null)}
		>
			{field.warning && (
				<p role="note" className="px-2 py-1 text-xs text-status-warn">
					{field.warning}
				</p>
			)}
			{field.waiting && (
				<p role="status" className="px-2 py-1 text-xs text-muted-foreground">
					{field.waiting}
				</p>
			)}
			{field.status && (
				<p role="status" className="px-2 py-1 text-xs text-muted-foreground">
					{field.status}
				</p>
			)}
			{field.effect && (
				<p className="min-w-64 px-2 py-1 text-xs text-muted-foreground [contain:inline-size]">
					{field.effect}
				</p>
			)}
			{field.options.map((option) => (
				<SelectOption
					key={
						option.value === null
							? "selection:null"
							: `selection:${option.value}`
					}
					value={option.value ?? ""}
					disabled={option.unavailableReason !== undefined}
					description={option.unavailableReason}
					title={
						option.restarts && option.unavailableReason === undefined
							? option.restartsBecause
							: undefined
					}
					trailing={
						option.restarts && option.unavailableReason === undefined
							? t("agents.runtime.optionRestarts")
							: undefined
					}
				>
					{option.label}
				</SelectOption>
			))}
			{field.footerNote !== undefined && (
				<ModelRuntimeFooter note={field.footerNote} />
			)}
		</SelectField>
	);
}

/** One fact: its name, and what it is at the row's end. A long one, such as
 * a branch, wraps whole and is never cut. */
function Fact({ label, children }: { label: string; children: ReactNode }) {
	return (
		<div className="flex min-h-8 items-center justify-between gap-6 py-1">
			<dt className="shrink-0 text-muted-foreground">{label}</dt>
			<dd className="m-0 flex min-w-0 justify-end text-right text-foreground [overflow-wrap:anywhere]">
				{children}
			</dd>
		</div>
	);
}

/** The agent that manages this one, by the title its rows show. */
function useWorksFor(agentId: string): string | undefined {
	const manager = useAgentRelations().managerOf(agentId);
	const keys = useMemo(
		() => (manager === undefined ? [] : [manager]),
		[manager],
	);
	return useAgentRowTitles(keys)[0];
}

/** The account the agent runs on, with the control that moves it to another
 * where the provider has accounts. An SSH agent signs in on its host from a
 * terminal in its pane's dock, which this side has none of: its account is
 * plain words here, and its pane's toolbar offers the switch. */
function Account({ agent }: { agent: Agent }) {
	const signsInOnItsHost =
		isHmuxPaneBinding(agent.runtimeBinding) &&
		agent.runtimeBinding.source === "ssh";
	return signsInOnItsHost ? (
		<AccountName agent={agent} />
	) : (
		<AccountSwitch agent={agent} />
	);
}

function AccountName({ agent }: { agent: Agent }) {
	return useAgentAccountName(agent) ?? t("common.default");
}

function AccountSwitch({ agent }: { agent: Agent }) {
	const [transitioning, setTransitioning] = useState(false);
	const [menuOpen, setMenuOpen] = useState(false);
	const port = useMemo(
		() => ({
			...agentCredentialPort(agent.id),
			menu: { open: menuOpen, onOpenChange: setMenuOpen },
		}),
		[agent.id, menuOpen],
	);
	const account = useAgentAccountSwitch({
		agent,
		binding: isHmuxPaneBinding(agent.runtimeBinding)
			? agent.runtimeBinding
			: undefined,
		port,
		transitioning,
		setTransitioning,
	});
	if (!account.switcher) return <AccountName agent={agent} />;
	return (
		<>
			<AgentCredentialSwitcher {...account.switcher} variant="value" />
			{account.dialog}
		</>
	);
}
