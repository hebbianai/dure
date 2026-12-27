import { useContext } from "react";
import { WorkSignInPlace } from "@/components/work/useWorkSignIn";
import { confirmStartLogin, type FailedStart } from "@/lib/work/failedStart";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { startSignIn } from "@/lib/work/startSignIn";
import { useStore } from "@/store";

/** The sign-in of a failed start's own login; undefined where Work has no
 * place for it or can't tell which login that is. */
export function useWorkStartSignIn(start: FailedStart, profile: string) {
	const place = useContext(WorkSignInPlace);
	const accounts = useStore((s) => s.accounts);
	const hosts = useStore((s) => s.sshHosts);
	const target = startSignIn(start, profile, accounts, hosts);
	if (!place || !target) return undefined;
	const onSignedIn = () => useFailedStarts.getState().signedIn(start);
	return {
		label: target.label,
		codexHome: target.codexHome,
		open: () => place({ ...target, onSignedIn }, async () => {
			await confirmStartLogin(start);
			const { accounts, sshHosts } = useStore.getState();
			return startSignIn(start, profile, accounts, sshHosts);
		}),
	};
}
