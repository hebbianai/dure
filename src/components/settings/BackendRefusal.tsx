import { Pencil } from "lucide-react";
import { type RowLine, RunDetails, StepLine } from "@/components/settings/BackendRowLine";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import type { RefusedLogin } from "@/lib/ipc/dureBackendActions";
import type {
	BackendAction,
	BackendActionFailure,
	BackendActionRun,
} from "@/lib/platform/backendActions";

/** A refused action, as a run keeps it and as a check answers it. */
interface Refusal {
	readonly action: BackendAction;
	readonly failure: BackendActionFailure | null;
	readonly login?: RefusedLogin;
}

/** Whether another key on the Host may be what the server takes. */
const mayNeedAnotherKey = ({ login }: Refusal) =>
	login !== undefined && login.reason !== "keyFileOpen";

/** What to do after a server that is on refused, or undefined when only the
 * CLI's own sentence says it. */
function refusalStep(refusal: Refusal, hasHost: boolean): RowLine | undefined {
	const { action, failure, login } = refusal;
	if (login?.reason === "keyFileOpen")
		return {
			text: t("settings.backends.refused.login.keyFileOpen", { keyFile: login.keyFile }),
			folder: login.keyFile,
			command: login.command,
		};
	if (!hasHost) return;
	const what =
		failure === "serverKey"
			? t("settings.backends.refused.serverKey", { page: t("settings.nav.servers") })
			: login && login.reason !== "other"
				? t(`settings.backends.refused.login.${login.reason}`)
				: undefined;
	if (!what) return;
	const pins = action === "update" || action === "repin";
	return {
		text: `${what} ${t(`settings.backends.refused.${pins ? "thenPinAgain" : "thenTryAgain"}`)}`,
	};
}

/** Under a refusal's own sentence: what to do about it, or what the CLI said,
 * under Details. `onEdit` edits the Host; without it there is none. */
export function RefusalDetails({
	refusal,
	detail,
	onEdit,
}: {
	refusal: Refusal;
	detail: string;
	onEdit?: () => void;
}) {
	const step = refusalStep(refusal, onEdit !== undefined);
	return (
		<>
			{step ? <StepLine step={step} /> : <RunDetails detail={detail} />}
			{onEdit && mayNeedAnotherKey(refusal) && (
				<Button size="sm" variant="outline" className="self-start" onClick={onEdit}>
					<Pencil className="size-3" />
					{t("ssh.hosts.edit")}
				</Button>
			)}
		</>
	);
}

/** The same for a failed run. */
export const FailedRunDetails = ({
	run,
	onEdit,
}: {
	run: BackendActionRun | undefined;
	onEdit?: () => void;
}) => run?.phase === "failed" && <RefusalDetails refusal={run} detail={run.detail} onEdit={onEdit} />;
