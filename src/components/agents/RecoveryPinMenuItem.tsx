import {
	type RecoveryClient,
	useAgentRecoveryBackendProfileId,
	useRecoveryPin,
} from "@/components/agents/useRecoveryPin";
import {
	DropdownMenuCheckboxItem,
	DropdownMenuLabel,
	DropdownMenuSeparator,
} from "@/components/ui/dropdown-menu";
import { t } from "@/lib/i18n";
import { createAccountRecoveryClient } from "@/lib/ipc/dureAccountRecovery";

/** The account menu's switch that keeps one Agent on its account: at a
 * usage limit, automatic recovery then waits for the reset instead of moving
 * it. Shown only when the Agent's backend keeps pins. */
export function RecoveryPinMenuItem({
	agentId,
	open,
	client = createAccountRecoveryClient,
}: {
	agentId: string;
	/** Whether the menu is open: the pin is read as it opens. */
	open: boolean;
	client?: (backendProfileId: string) => RecoveryClient;
}) {
	const backendProfileId = useAgentRecoveryBackendProfileId(agentId);
	const { state, set } = useRecoveryPin(
		agentId,
		backendProfileId,
		open,
		client,
	);
	if (!backendProfileId || state.kind === "unsupported") return null;
	return (
		<>
			<DropdownMenuSeparator />
			<DropdownMenuCheckboxItem
				data-recovery-pin
				checked={state.kind === "ready" && state.pinned}
				disabled={state.kind !== "ready" || state.saving}
				// The menu stays open, so the person sees the switch flip.
				onSelect={(event) => event.preventDefault()}
				onCheckedChange={(checked) => void set(checked === true)}
			>
				<span className="flex min-w-0 flex-col">
					<span className="text-xs">{t("agents.account.keepOnAccount")}</span>
					<span className="text-[10px] text-muted-foreground">
						{t("agents.account.keepOnAccountHint")}
					</span>
				</span>
			</DropdownMenuCheckboxItem>
			{state.kind === "failed" && (
				<DropdownMenuLabel className="text-[10px] text-destructive">
					{t("agents.account.keepOnAccountFailed")}
				</DropdownMenuLabel>
			)}
		</>
	);
}
