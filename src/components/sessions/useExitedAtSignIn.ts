import { exitedAtSignIn } from "@/lib/sessions/managed/exitedAtSignIn";
import { useStore } from "@/store";
import type { Agent } from "@/types";

export const useExitedAtSignIn = (agent: Agent): boolean => useStore((state) => exitedAtSignIn(state, agent));
