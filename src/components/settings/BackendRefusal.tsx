import { type RowLine, RunDetails, StepLine } from "@/components/settings/BackendRowLine";
import { t } from "@/lib/i18n";
import type { RefusedLogin } from "@/lib/ipc/dureBackendActions";
import type {
	BackendAction,
	BackendActionFailure,
	BackendActionRun,
} from "@/lib/platform/backendActions";

/** What to do when a server that is on refused, or undefined when only the
 * CLI's own sentence says it. Update and Pin again dial with the keys their
 * profile keeps, which editing its Host doesn't change. */
export function refusalStep(
	action: BackendAction,
	failure: BackendActionFailure | null,
	login: RefusedLogin | undefined,
): RowLine | undefined {
	const saved = action === "update" || action === "repin";
	if (failure === "serverKey")
		return { text: t(`settings.backends.refused.serverKey.${saved ? "saved" : "host"}`) };
	if (failure !== "login" || !login || login.reason === "other") return;
	if (login.reason === "keyFileOpen")
		return {
			text: t("settings.backends.refused.login.keyFileOpen", { keyFile: login.keyFile }),
			folder: login.keyFile,
			command: login.command,
		};
	return { text: t(`settings.backends.refused.login.${saved ? "saved" : login.reason}`) };
}

/** Whether the way on may be another key for the Host, which Edit host sets. */
export const asksForAnotherKey = (login: RefusedLogin | undefined) =>
	login !== undefined && login.reason !== "keyFileOpen";

/** Under a failed action's own sentence: what to do about it, or what the CLI
 * said, under Details. */
export function FailedRunDetails({ run }: { run: BackendActionRun | undefined }) {
	if (run?.phase !== "failed") return null;
	const step = refusalStep(run.action, run.failure, run.login);
	return step ? <StepLine step={step} /> : <RunDetails detail={run.detail} />;
}
