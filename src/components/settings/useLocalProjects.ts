import { useShallow } from "zustand/react/shallow";
import { useStore } from "@/store";

/** The app's projects on this computer. */
export const useLocalProjects = () =>
	useStore(useShallow((state) => state.projects.filter(({ kind }) => kind === "local")));
