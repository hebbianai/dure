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

/** Whether the Host needs another key for the server to take one. */
const asksForAnotherKey = ({ login }: Refusal) =>
	login !== undefined && login.reason !== "keyFileOpen" && login.reason !== "other";

/** Whether only pinning a saved backend again from its Host gets past what
 * the run met: its profile keeps the keys it was pinned with, so changing the
 * Host's key, or the one trusted for its server, doesn't reach Update. */
export const needsHostKeys = (run: BackendActionRun | undefined) =>
	run?.phase === "failed" &&
	run.action !== "setup" &&
	(run.failure === "serverKey" || asksForAnotherKey(run));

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
			? t("settings.backends.refused.serverKey")
			: login && asksForAnotherKey(refusal)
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
	if (!step) return <RunDetails detail={detail} />;
	return (
		<>
			<StepLine step={step} />
			{onEdit && asksForAnotherKey(refusal) && (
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
