import { useEffect, useState } from "react";
import {
	isSshRefusal,
	type SshRefusalView,
	sshRefusalOf,
} from "@/lib/ssh/sshHostRefusal";

/** The refused host key that `error` reports. `pending` while the backend is
 *  asked for its parts, so a screen does not show the raw text first. */
export function useSshRefusal(error: string | null | undefined): {
	refusal: SshRefusalView | null;
	pending: boolean;
} {
	const [found, setFound] = useState<{
		error: string;
		refusal: SshRefusalView | null;
	} | null>(null);
	const refused = !!error && isSshRefusal(error);
	useEffect(() => {
		if (!refused) return;
		let disposed = false;
		void sshRefusalOf(error).then((refusal) => {
			if (!disposed) setFound({ error, refusal });
		});
		return () => {
			disposed = true;
		};
	}, [error, refused]);
	if (!refused) return { refusal: null, pending: false };
	return found?.error === error
		? { refusal: found.refusal, pending: false }
		: { refusal: null, pending: true };
}
