import { Laptop, Smartphone } from "lucide-react";
import { type KeyboardEvent, type ReactNode, useState } from "react";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import { DialogNotice } from "@/components/common/DialogNotice";
import { FormField } from "@/components/common/FormField";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { useFlowRequest, useTeamFlows } from "@/components/team/flows/TeamFlowsContext";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogFooter,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { ConfirmationButton } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { t } from "@/lib/i18n";
import type { TeamPairedPhone } from "@/lib/team/flows/flowsModel";
import { useTeamFlowsView } from "@/lib/team/flows/flowsViewStore";
import type { OrganizationId } from "@/lib/team/teamModel";

/** A fact about what creating means, beside its glyph: quiet, because it
 * informs the choice rather than asking for one. */
function Fact({ icon, children }: { icon: ReactNode; children: ReactNode }) {
	return (
		<div className="flex gap-2.5 text-xs leading-[18px] text-muted-foreground">
			<span className="flex h-[18px] shrink-0 items-center [&_svg]:size-3.5">{icon}</span>
			<div className="min-w-0 flex-1">{children}</div>
		</div>
	);
}

/** A phone paired with this computer, with the hub's own removal. */
function PairedPhoneRow({ phone }: { phone: TeamPairedPhone }) {
	const { actions } = useTeamFlows();
	const { busy, notice, run } = useFlowRequest();
	return (
		<li className="flex flex-col gap-1 py-1.5">
			<div className="flex items-center gap-2">
				<span className="min-w-0 flex-1 truncate text-xs text-sidebar-foreground">{phone.label}</span>
				<button
					type="button"
					disabled={busy}
					className="shrink-0 text-xs text-muted-foreground underline-offset-4 hover:text-foreground hover:underline disabled:opacity-50"
					onClick={() => void run(() => actions.removePhone(phone.id))}
				>
					{busy ? t("team.flows.create.removingPhone") : t("team.flows.create.removePhone")}
				</button>
			</div>
			{notice && <TeamInlineNotice notice={notice} />}
		</li>
	);
}

function CreateForm({ onCreated }: { onCreated(organization: OrganizationId, name: string): void }) {
	const { snapshot, actions } = useTeamFlows();
	const close = useTeamFlowsView((view) => view.close);
	const [name, setName] = useState("");
	const [displayName, setDisplayName] = useState("");
	// Kept while the form is open: sending again names the same workspace.
	const [clientId] = useState(() => crypto.randomUUID());
	const { busy, notice, run } = useFlowRequest();
	const { hosting } = snapshot;
	if (!hosting.available) {
		return (
			<>
				<DialogHeader>
					<DialogTitle>{t("team.flows.create.title")}</DialogTitle>
				</DialogHeader>
				<TeamInlineNotice notice={{ reason: hosting.reason }} />
				<DialogFooter>
					<ConfirmationButton variant="glass" onClick={close}>
						{t("common.close")}
					</ConfirmationButton>
				</DialogFooter>
			</>
		);
	}
	const ready = name.trim() !== "" && displayName.trim() !== "";
	const create = () => {
		if (!ready) return;
		const draft = { name: name.trim(), displayName: displayName.trim(), clientId };
		void run(
			() => actions.create(draft),
			({ organization }) => onCreated(organization, draft.name),
		);
	};
	const submitOnEnter = (event: KeyboardEvent<HTMLInputElement>) => {
		if (event.key === "Enter" && !event.nativeEvent.isComposing) create();
	};
	return (
		<>
			<DialogHeader>
				<DialogTitle>{t("team.flows.create.title")}</DialogTitle>
				<DialogDescription>{t("team.flows.create.description")}</DialogDescription>
			</DialogHeader>
			<div className="grid gap-4 py-1">
				<FormField label={t("team.flows.create.name")}>
					<Input
						autoFocus
						value={name}
						maxLength={80}
						readOnly={busy}
						placeholder={t("team.flows.create.namePlaceholder")}
						onChange={(event) => setName(event.target.value)}
						onKeyDown={submitOnEnter}
					/>
				</FormField>
				<FormField
					label={t("team.flows.yourName")}
					description={t("team.flows.create.yourNameHint")}
				>
					<Input
						value={displayName}
						maxLength={80}
						readOnly={busy}
						onChange={(event) => setDisplayName(event.target.value)}
						onKeyDown={submitOnEnter}
					/>
				</FormField>
			</div>
			<div className="grid gap-3">
				<Fact icon={<Laptop aria-hidden="true" />}>{t("team.flows.create.hostsHere")}</Fact>
				{hosting.phones.length > 0 && (
					<Fact icon={<Smartphone aria-hidden="true" />}>
						{t("team.flows.create.phones")}
						<ul aria-label={t("team.flows.create.phonesList")} className="m-0 mt-1 list-none p-0">
							{hosting.phones.map((phone) => (
								<PairedPhoneRow key={phone.id} phone={phone} />
							))}
						</ul>
					</Fact>
				)}
			</div>
			{notice && <TeamInlineNotice notice={notice} />}
			<DialogActionFooter
				onCancel={close}
				confirmLabel={t("team.flows.create.confirm")}
				busyLabel={t("team.flows.confirming")}
				busy={busy}
				disabled={!ready}
				onConfirm={create}
			/>
		</>
	);
}

/** After create: the workspace is there, and the one thing to do before
 * anything else is name a second owner, since a lost owner key cannot be
 * recovered yet (section 6, step 3). */
function Created({ organization, name }: { organization: OrganizationId; name: string }) {
	const { open, close } = useTeamFlowsView();
	return (
		<>
			<DialogHeader>
				<DialogTitle>{t("team.flows.created.title", { name })}</DialogTitle>
				<DialogDescription>{t("team.flows.created.description")}</DialogDescription>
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
export function TeamCreateDialog() {
	const close = useTeamFlowsView((view) => view.close);
	const [created, setCreated] = useState<{ organization: OrganizationId; name: string }>();
	return (
		<Dialog open onOpenChange={(next) => !next && close()}>
			<DialogContent className="sm:max-w-md">
				{created ? (
					<Created organization={created.organization} name={created.name} />
				) : (
					<CreateForm onCreated={(organization, name) => setCreated({ organization, name })} />
				)}
			</DialogContent>
		</Dialog>
	);
}
