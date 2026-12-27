import { type ReactNode, useContext, useState } from "react";
import { useSignInDialog } from "@/components/agents/useSignInDialog";
import {
	SessionMessage,
	type SessionMessagePlacement,
} from "@/components/terminal/structured/SessionRecoveryMessage";
import { KeepWhole } from "@/components/common/KeepWhole";
import { Button } from "@/components/ui/button";
import { WorkSignInPlace } from "@/components/work/useWorkSignIn";
import { signInTitle } from "@/lib/agents/chat/chatSignIn";
import {
	prepareRemoteAccountLogin,
	shareSignInWithServer,
} from "@/lib/agents/remoteAccountOverlay";
import {
	type ServerSignInTarget,
	serverSignInCanCopy,
} from "@/lib/agents/serverSignIn";
import { t } from "@/lib/i18n";
import { errorMessage } from "@/lib/payloadGuards";
import { showErrorToast } from "@/lib/toast";

/** Asked where an agent was to start on a server that has no sign-in for its
 * account (#4651): sign in there, or share this computer's sign-in. Either way
 * the start goes on by itself. The server then has a sign-in, so nobody is
 * asked again for that account there. */
function ServerSignInQuestion({
	target,
	placement,
	refusal,
	start,
}: {
	target: ServerSignInTarget;
	placement: SessionMessagePlacement;
	refusal: string;
	start(): void;
}) {
	const place = useContext(WorkSignInPlace);
	const over = useSignInDialog();
	const [busy, setBusy] = useState(false);
	const { account, host } = target;
	const run = async (act: () => Promise<unknown>) => {
		setBusy(true);
		try {
			await act();
		} catch (cause) {
			showErrorToast(errorMessage(cause));
		} finally {
			setBusy(false);
		}
	};
	const signIn = async () => {
		const { commandLine, signedIn } = await prepareRemoteAccountLogin(target);
		// Somebody signed in there meanwhile.
		if (signedIn) return start();
		await (place ?? over.open)({
			label: signInTitle(account.provider, account.name, host.name),
			action: { kind: "host_terminal", host, commandLine },
			onSignedIn: start,
		});
	};
	const copy = async () => {
		await shareSignInWithServer(target);
		start();
	};
	return (
		<>
			<SessionMessage
				placement={placement}
				text={
					// The account goes with the quotes its language puts around it.
					<KeepWhole
						text={t("agents.serverSignIn.question", {
							account: account.name,
							host: host.name,
						})}
						name={[
							host.name,
							`“${account.name}”`,
							`「${account.name}」`,
							`«${account.name}»`,
							`« ${account.name} »`,
						]}
					/>
				}
				actions={
					<Button size="xs" wrap disabled={busy} onClick={() => void run(signIn)}>
						{/* One flex item, so its words wrap around the name. */}
						<span>
							<KeepWhole
								text={t("agents.serverSignIn.signIn", { host: host.name })}
								name={host.name}
							/>
						</span>
					</Button>
				}
			>
				{serverSignInCanCopy(refusal) && (
					<div className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
						<Button
							size="xs"
							variant="outline"
							wrap
							disabled={busy}
							onClick={() => void run(copy)}
						>
							{t("agents.serverSignIn.copy")}
						</Button>
						<p className="min-w-0 flex-1 basis-56 text-meta text-muted-foreground">
							{t("agents.serverSignIn.shared")}
						</p>
					</div>
				)}
			</SessionMessage>
			{over.dialog}
		</>
	);
}

/** The question as an ended session's recovery carries it. */
export const askServerSignIn =
	(target: ServerSignInTarget) =>
	(question: {
		readonly placement: SessionMessagePlacement;
		readonly refusal: string;
		readonly start: () => void;
	}): ReactNode => <ServerSignInQuestion target={target} {...question} />;
