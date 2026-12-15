import { useEffect, useState } from "react";
import { resolveProjectBackend } from "@/lib/agents/projectBackend";

/** The backend that runs the agents started on the chosen machine. */
export interface HostBackend {
	/** Whether the answer is there: always for this computer (`null`). */
	readonly known: boolean;
	/** Always on this computer (`null`), and on an SSH Host that has one. A
	 * Host whose backend can't be used counts too, since its agents never
	 * start outside it. False until the answer is there. */
	readonly runs: boolean;
	/** An SSH Host's backend profile, when the Host has one that answers:
	 * new agents there start on its own logins (#1432). */
	readonly profileId?: string;
}

export function useHostBackend(hostId: string | null): HostBackend {
	const [answer, setAnswer] = useState<
		Omit<HostBackend, "known"> & { hostId: string }
	>();
	useEffect(() => {
		if (hostId === null) return;
		let disposed = false;
		void resolveProjectBackend({ kind: "ssh", sshHostId: hostId })
			.then(
				(route) =>
					route ? { runs: true, profileId: route.profileId } : { runs: false },
				() => ({ runs: true }),
			)
			.then((backend) => {
				if (!disposed) setAnswer({ hostId, ...backend });
			});
		return () => {
			disposed = true;
		};
	}, [hostId]);
	if (hostId === null) return { known: true, runs: true };
	return answer?.hostId === hostId
		? { known: true, ...answer }
		: { known: false, runs: false };
}
