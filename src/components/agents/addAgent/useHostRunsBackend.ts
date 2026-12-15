import { useEffect, useState } from "react";
import { resolveProjectBackend } from "@/lib/agents/projectBackend";

/** Whether a backend runs the agents started on the chosen machine: always on
 * this computer (`null`), and on an SSH Host that has one. A Host whose backend
 * can't be used counts too, since its agents never start outside it. False
 * until the answer is there. */
export function useHostRunsBackend(hostId: string | null): boolean {
	const [answer, setAnswer] = useState<{ hostId: string; backend: boolean }>();
	useEffect(() => {
		if (hostId === null) return;
		let disposed = false;
		void resolveProjectBackend({ kind: "ssh", sshHostId: hostId })
			.then(Boolean, () => true)
			.then((backend) => {
				if (!disposed) setAnswer({ hostId, backend });
			});
		return () => {
			disposed = true;
		};
	}, [hostId]);
	return hostId === null || (answer?.hostId === hostId && answer.backend);
}
