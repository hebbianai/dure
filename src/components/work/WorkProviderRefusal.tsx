import { useEffect, useRef } from "react";
import { useSignInDialog } from "@/components/agents/useSignInDialog";
import { useNowTick } from "@/components/spaces/useNowTick";
import { useBackendLoginNames } from "@/lib/agents/backendLoginRegistry";
import { loginAccount } from "@/lib/agents/agentLaunchCredential";
import { antigravitySetup } from "@/lib/agents/providerSignIn";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import { loginReason, providerReason, refusalRows, refusalSummary, type manualLogin, type ProviderRefusalView } from "@/lib/work/providerRefusal";
import { type AccountProfile, PROVIDERS } from "@/types";

function providerLabel(id: string) {
	return PROVIDERS[id as keyof typeof PROVIDERS]?.label ?? id;
}

export function WorkProviderRefusal({ refusal, byKind = false, disabled, start, localSetup }: {
	refusal: ProviderRefusalView;
	byKind?: boolean;
	disabled: boolean;
	localSetup?: { accounts: readonly AccountProfile[]; onClosed(): void };
	start(pick: NonNullable<ReturnType<typeof manualLogin>>): void;
}) {
	const tick = useNowTick(byKind);
	const now = byKind ? tick : Date.now();
	const rows = refusalRows(refusal.logins ?? [], now);
	return (
		<div role="status" className="mb-2 flex min-w-0 flex-col gap-1 px-1 text-meta text-muted-foreground">
			<p className="text-status-warn">{refusalSummary(refusal, now, byKind)}</p>
			{rows.map(({ login, pick }, index) => {
				const account = login.accountName || (login.executionProfile.kind === "credential_reference"
					? login.executionProfile.reference_id : t("work.new.defaultAccount"));
				const label = providerLabel(login.providerId);
				return (
					<div key={index} className="flex min-w-0 flex-wrap items-center justify-between gap-1">
						<span className="min-w-0 [overflow-wrap:anywhere]">{label} · {account} · {loginReason(login, now)}</span>
						{localSetup && login.reason === "first_setup_open" && login.providerId === "antigravity" &&
							login.executionProfile.kind === "credential_reference" && login.executionProfile.credential_generation && (
								<FinishSetup key={login.executionProfile.credential_generation}
									reference={login.executionProfile.reference_id}
									generation={login.executionProfile.credential_generation}
									{...localSetup} />
							)}
						{pick && (
							<Button type="button" size="sm" variant="outline" className="h-auto max-w-full whitespace-normal text-foreground [overflow-wrap:anywhere]"
								disabled={disabled} onClick={() => start(pick)}>
								{t("work.new.providerStart", { account })}
							</Button>
						)}
					</div>
				);
			})}
			{byKind && refusal.services?.map(({ providerId, reason }) => (
				<p key={providerId} className="min-w-0 [overflow-wrap:anywhere]">
					{providerLabel(providerId)} · {providerReason(reason)}
				</p>
			))}
		</div>
	);
}

/** Setup opens only the named local login. Closing it can ask for a new
 * suggestion, never send the waiting draft. */
function FinishSetup({ reference, generation, accounts, onClosed }: {
	reference: string;
	generation: string;
	accounts: readonly AccountProfile[];
	onClosed(): void;
}) {
	const registry = useBackendLoginNames(LOCAL_BACKEND_PROFILE, "antigravity");
	const terminal = useSignInDialog();
	const live = useRef(false);
	useEffect(() => {
		live.current = true;
		return () => { live.current = false; };
	}, []);
	const account = loginAccount("antigravity", reference, accounts, false);
	if (!account || !registry?.profiles.some((profile) =>
		profile.providerId === "antigravity" && profile.referenceId === reference &&
		profile.credentialGeneration === generation)) return null;
	const label = t("settings.accounts.finishSetup");
	const open = () => {
		const setup = antigravitySetup(`${label} · ${account.name}`, account);
		void terminal.open({
			...setup,
			onTerminalClose: () => {
				setup.onTerminalClose();
				if (live.current) onClosed();
			},
		});
	};
	return <>
		<Button type="button" size="sm" variant="outline" className="h-auto max-w-full whitespace-normal text-foreground"
			onClick={open}>{label}</Button>
		{terminal.dialog}
	</>;
}
