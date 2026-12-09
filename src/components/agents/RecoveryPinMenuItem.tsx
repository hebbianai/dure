import { Check } from "lucide-react";
import {
	useAgentRecoveryBackendProfileId,
	useRecoveryPin,
} from "@/components/agents/useRecoveryPin";
import {
	DropdownMenuItem,
	DropdownMenuLabel,
	DropdownMenuSeparator,
} from "@/components/ui/dropdown-menu";
import type { RecoveryPinClient } from "@/lib/agents/agentRecoveryPin";
import { t } from "@/lib/i18n";
import { createAccountRecoveryClient } from "@/lib/ipc/dureAccountRecovery";

/** The account menu's switch that keeps one Agent on its account: at a
 * usage limit, automatic recovery then waits for the reset instead of moving
 * it. It reads on for an account not allowed for recovery too, where turning
 * it off lets recovery move the Agent. Shown only when the Agent's backend
 * keeps pins. */
export function RecoveryPinMenuItem({
	agentId,
	open,
	client = createAccountRecoveryClient,
}: {
	agentId: string;
	/** Whether the menu is open: the pin is read as it opens. */
	open: boolean;
	client?: (backendProfileId: string) => RecoveryPinClient;
}) {
	const backendProfileId = useAgentRecoveryBackendProfileId(agentId);
	const { state, set } = useRecoveryPin(
		agentId,
		backendProfileId,
		open,
		client,
	);
	if (!backendProfileId || state.kind === "unsupported") return null;
	const kept = state.kind === "ready" && state.kept;
	return (
		<>
			<DropdownMenuSeparator />
			{/* The account rows' own check column, so the menu has one check
			    convention; the check is neutral, as it marks a setting, not the
			    account in use. */}
			<DropdownMenuItem
				data-recovery-pin
				role="menuitemcheckbox"
				aria-checked={kept}
				className="items-start"
				disabled={state.kind !== "ready" || state.saving}
				onSelect={(event) => {
					// The menu stays open, so the person sees the switch flip.
					event.preventDefault();
					void set(!kept);
				}}
			>
				<span className="flex h-[1lh] w-3 shrink-0 items-center text-xs">
					{kept && <Check />}
				</span>
				<span className="flex min-w-0 flex-col">
					<span className="text-xs">{t("agents.account.keepOnAccount")}</span>
					<span className="text-[10px] text-muted-foreground">
						{t("agents.account.keepOnAccountHint")}
					</span>
				</span>
			</DropdownMenuItem>
			{state.kind === "failed" && (
				<DropdownMenuLabel className="text-[10px] text-destructive">
					{t("agents.account.keepOnAccountFailed")}
				</DropdownMenuLabel>
			)}
		</>
	);
}
