import { useEffect, useState } from "react";
import { useAgentRowTitles } from "@/components/agents/useAgentRowFacts";
import { useLocalRepositoryProjects } from "@/components/scm/useLocalRepositoryProjects";
import { listedDisplayStates, useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { type ProjectReader, readProjectReader } from "@/lib/ipc/dureProjects";
import { errorMessage } from "@/lib/payloadGuards";
import { readerChoices } from "@/lib/settings/readerChoices";
import { useStore } from "@/store";

export function useProjectReaders() {
	const projects = useLocalRepositoryProjects();
	const agents = useStore((state) => state.agents);
	const activity = useStore((state) => state.agentActivity);
	const states = useAgentAttention(listedDisplayStates);
	const titles = useAgentRowTitles(agents.map(({ id }) => id));
	const [rows, setRows] = useState(new Map<string, ProjectReader | string>());
	useEffect(() => {
		let current = true;
		setRows(new Map());
		for (const { path } of projects) {
			void readProjectReader(path).catch(errorMessage).then((result) => {
				if (current && result) setRows((prev) => new Map(prev).set(path, result));
			});
		}
		return () => { current = false; };
	}, [projects]);
	const ended = new Set<string>();
	for (const row of rows.values()) {
		if (typeof row !== "string" && row.ended && row.readerId) ended.add(row.readerId);
	}
	return { projects, rows, choices: readerChoices(agents, titles, states, activity, ended) };
}
