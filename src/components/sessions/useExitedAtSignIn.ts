import { exitedAtSignIn } from "@/lib/sessions/managed/resumeEndedAgent";
import { useStore } from "@/store";
import type { Agent } from "@/types";

export const useExitedAtSignIn = (agent: Agent): boolean => useStore((state) => exitedAtSignIn(state, agent));
