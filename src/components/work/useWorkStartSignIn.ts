import { useWorkSignIn } from "@/components/work/useWorkSignIn";
import { confirmStartLogin, type FailedStart } from "@/lib/work/failedStart";
import { startSignIn } from "@/lib/work/startSignIn";
import { useStore } from "@/store";

/** The sign-in of a failed start's own login. */
export function useWorkStartSignIn(start: FailedStart, profile: string) {
	const accounts = useStore((s) => s.accounts);
	const hosts = useStore((s) => s.sshHosts);
	const signIn = useWorkSignIn();
	const target = startSignIn(start, profile, accounts, hosts);
	const open = target && (() => signIn.open(target, async () => {
		await confirmStartLogin(start);
		const { accounts, sshHosts } = useStore.getState();
		return startSignIn(start, profile, accounts, sshHosts);
	}));
	return { label: target?.label, open, signIn };
}
