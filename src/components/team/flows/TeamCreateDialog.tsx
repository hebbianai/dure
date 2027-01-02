import { Laptop, Smartphone } from "lucide-react";
import { type KeyboardEvent, type ReactNode, useRef, useState } from "react";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import { DialogNotice } from "@/components/common/DialogNotice";
import { FormField } from "@/components/common/FormField";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { TeamInviteDialog } from "@/components/team/flows/TeamInviteDialog";
import { TeamFlowDialog } from "@/components/team/flows/TeamFlowDialog";
import {
	useFlowRequest,
	useTeamFlows,
} from "@/components/team/flows/TeamFlowsContext";
import {
	DialogDescription,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { t } from "@/lib/i18n";
import type {
	TeamCreateDraft,
	TeamPairedPhone,
} from "@/lib/team/flows/flowsModel";
import { useTeamFlowsView } from "@/lib/team/flows/flowsViewStore";
import { createClientId } from "@/lib/team/flows/workspaceFlows";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import type { OrganizationId } from "@/lib/team/teamModel";

/** A fact about what creating means, beside its glyph: quiet, because it
 * informs the choice rather than asking for one. */
function Fact({ icon, children }: { icon: ReactNode; children: ReactNode }) {
	return (
		<div className="flex gap-2.5 text-xs leading-[18px] text-muted-foreground">
			<span className="flex h-[18px] shrink-0 items-center [&_svg]:size-3.5">
				{icon}
			</span>
			<div className="min-w-0 flex-1">{children}</div>
		</div>
	);
}

/** The phones paired with this computer, by name. Removing one is
 * Settings → Mobile's, which knows what to do when a phone cannot be
 * reached; this only sends the person there. */
function PairedPhones({
	phones,
	disabled,
	onManage,
}: {
	phones: readonly TeamPairedPhone[];
	/** While a create runs the dialog stays, so it cannot send anyone away. */
	disabled: boolean;
	onManage(): void;
}) {
	return (
		<>
			<ul
				aria-label={t("team.flows.create.phonesList")}
				className="m-0 mt-1.5 list-none p-0"
			>
				{phones.map((phone) => (
					<li
						key={phone.id}
						className="truncate py-0.5 text-xs text-sidebar-foreground"
					>
						{phone.label}
					</li>
				))}
			</ul>
			<button
				type="button"
				disabled={disabled}
				className="mt-1.5 text-xs text-muted-foreground underline underline-offset-4 hover:text-foreground disabled:opacity-50 disabled:hover:text-muted-foreground"
				onClick={onManage}
			>
				{t("team.flows.create.managePhones")}
			</button>
		</>
	);
}

function CreateForm({
	agentName,
	onCreated,
}: {
	agentName?: string;
	onCreated(organization: OrganizationId, name: string, clientId: string): void;
}) {
	const { snapshot, actions } = useTeamFlows();
	const close = useTeamFlowsView((view) => view.close);
	const [name, setName] = useState(agentName ?? "");
	const [displayName, setDisplayName] = useState("");
	// The last draft sent: sending it again names the same workspace.
	const sent = useRef<TeamCreateDraft>(undefined);
	// The client id and the next step live only here: the dialog holds.
	const { busy, notice, run } = useFlowRequest({ holds: true });
	const { hosting } = snapshot;
	// Why this computer can't host, when that is known before Create: the
	// form stays, says so, and Create waits until it can.
	const blocked = hosting.available ? undefined : hosting.reason;
	// What the last request answered, and what the hub says now, once each.
	const shown = [
		...(notice ? [notice] : []),
		...(blocked && blocked !== notice?.reason ? [{ reason: blocked }] : []),
	];
	const openPage = (page: "mobile") => {
		close();
		openSettingsPage(page);
	};
	const phones = hosting.available ? hosting.phones : [];
	const forAgent = agentName !== undefined;
	const workspace = forAgent
		? t("team.flows.inviteAgent.workspace", { agent: name.trim(), owner: displayName.trim() })
		: name.trim();
	// The host bounds the whole workspace name, including the two names in it.
	const long = forAgent && new TextEncoder().encode(workspace).length > 80;
	const ready = name.trim() !== "" && displayName.trim() !== "" && !long;
	const create = () => {
		if (!ready || blocked !== undefined) return;
		const named = {
			name: workspace,
			displayName: displayName.trim(),
			...(forAgent && { agentQuestions: true as const }),
		};
		const draft = {
			...named,
			clientId: createClientId(sent.current, named, () => crypto.randomUUID()),
		};
		sent.current = draft;
		void run(
			() => actions.create(draft),
			({ organization }) => onCreated(organization, name.trim(), draft.clientId),
		);
	};
	const submitOnEnter = (event: KeyboardEvent<HTMLInputElement>) => {
		if (event.key === "Enter" && !event.nativeEvent.isComposing) create();
	};
	return (
		<>
			<DialogHeader>
				<DialogTitle>{forAgent ? t("team.flows.inviteAgent.title") : t("team.flows.create.title")}</DialogTitle>
				<DialogDescription>
					{forAgent ? t("team.flows.inviteAgent.description") : t("team.flows.create.description")}
				</DialogDescription>
			</DialogHeader>
			<div className="grid gap-4 py-1">
				<FormField label={forAgent ? t("team.flows.inviteAgent.name") : t("team.flows.create.name")}>
					<Input
						autoFocus={!forAgent}
						value={name}
						maxLength={80}
						readOnly={busy}
						placeholder={forAgent ? undefined : t("team.flows.create.namePlaceholder")}
						onChange={(event) => setName(event.target.value)}
						onKeyDown={submitOnEnter}
					/>
				</FormField>
				<FormField
					label={t("team.flows.yourName")}
					description={t("team.flows.create.yourNameHint")}
				>
					<Input
						autoFocus={forAgent}
						value={displayName}
						maxLength={80}
						readOnly={busy}
						onChange={(event) => setDisplayName(event.target.value)}
						onKeyDown={submitOnEnter}
					/>
				</FormField>
			</div>
			{long && <TeamInlineNotice notice={{ reason: "invalid_name.too_long" }} />}
			<div className="grid gap-3">
				<Fact icon={<Laptop aria-hidden="true" />}>
					{t("team.flows.create.hostsHere")}
				</Fact>
				{phones.length > 0 && (
					<Fact icon={<Smartphone aria-hidden="true" />}>
						{t("team.flows.create.phones")}
						<PairedPhones
							phones={phones}
							disabled={busy}
							onManage={() => {
								close();
								openSettingsPage("mobile");
							}}
						/>
					</Fact>
				)}
			</div>
			{shown.map((each) => (
				<TeamInlineNotice key={each.reason} notice={each} onOpenPage={openPage} />
			))}
			<DialogActionFooter
				onCancel={close}
				confirmLabel={forAgent ? t("team.flows.invite.make") : t("team.flows.create.confirm")}
				busyLabel={t("team.flows.confirming")}
				busy={busy}
				disabled={!ready || blocked !== undefined}
				onConfirm={create}
			/>
		</>
	);
}

/** After create: the workspace is there, and the one thing to do before
 * anything else is name a second owner, since a lost owner key cannot be
 * recovered yet (section 6, step 3). */
function Created({
	organization,
	name,
}: {
	organization: OrganizationId;
	name: string;
}) {
	const { open, close } = useTeamFlowsView();
	return (
		<>
			<DialogHeader>
				<DialogTitle>{t("team.flows.created.title", { name })}</DialogTitle>
				<DialogDescription>
					{t("team.flows.created.description")}
				</DialogDescription>
			</DialogHeader>
			<DialogNotice>{t("team.flows.created.secondOwner")}</DialogNotice>
			<DialogActionFooter
				cancelLabel={t("team.flows.created.later")}
				onCancel={close}
				confirmLabel={t("team.flows.created.inviteOwner")}
				onConfirm={() => open({ kind: "invite", organization, role: "owner" })}
			/>
		</>
	);
}

/** Create a team workspace that this computer's backend hosts. */
export function TeamCreateDialog({ agent }: { agent?: { agentId: string; agentName: string } }) {
	const [created, setCreated] = useState<{ organization: OrganizationId; name: string; clientId: string }>();
	if (created && agent) return (
		<TeamInviteDialog organization={created.organization} agent={{
			agentId: agent.agentId, agentName: created.name, organization: created.organization, clientId: created.clientId,
		}} />
	);
	return (
		<TeamFlowDialog>
			{created ? (
				<Created organization={created.organization} name={created.name} />
			) : (
				<CreateForm
					agentName={agent?.agentName}
					onCreated={(organization, name, clientId) => setCreated({ organization, name, clientId })}
				/>
			)}
		</TeamFlowDialog>
	);
}
