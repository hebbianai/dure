// The corner key card's store-wiring point (cluster wiring hook): the SSH
// Hosts the app lists, which a card stands for.
import { useStore } from "@/store";

export function useSshKeyAskHosts() {
	return useStore((state) => state.sshHosts);
}
