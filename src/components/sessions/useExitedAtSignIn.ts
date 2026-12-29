import { exitedAtSignIn } from "@/lib/sessions/managed/exitedAtSignIn";
import { useStore } from "@/store";
import type { Agent } from "@/types";

export const useExitedAtSignIn = (agent: Agent | undefined): boolean =>
	useStore((state) => (agent ? exitedAtSignIn(state, agent) : false));
