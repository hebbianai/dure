// dockview grid 직렬화 노드(부분). leaf = 한 그룹, views = 그 그룹에 쌓인 패널들.
interface GridLeaf {
	type: "leaf";
	data: { views: string[]; activeView?: string; id: string };
	size?: number;
}
interface GridBranch {
	type: "branch";
	data: GridNode[];
	size?: number;
}
type GridNode = GridLeaf | GridBranch;

/** 저장된 레이아웃에서 한 그룹에 여러 패널이 쌓인 것을 각각 별도 그룹으로 분리한다
 *  (그리드식 "한 패널당 한 pane"). 순수 JSON 변환이라 라이브 세션을 건드리지 않고,
 *  스택이 없거나 오류면 원본을 그대로 반환한다. multi-view leaf를 single-view leaf
 *  들의 branch로 치환하고 그룹 id를 새로 매긴다(참조 깨지는 activeGroup은 제거). */
export function ungroupStackedLayout(layout: unknown): unknown {
	try {
		const root = (layout as { grid?: { root?: GridNode } })?.grid?.root;
		if (!root) return layout;
		let hasStack = false;
		const scan = (n: GridNode) => {
			if (n.type === "leaf") {
				if ((n.data?.views?.length ?? 0) > 1) hasStack = true;
			} else n.data?.forEach(scan);
		};
		scan(root);
		if (!hasStack) return layout; // 분리할 게 없으면 그대로 (id 재매김 churn 방지)

		const l = JSON.parse(JSON.stringify(layout)) as {
			grid: { root: GridNode };
			activeGroup?: string;
		};
		let counter = 1;
		const nextId = () => String(counter++);
		const walk = (node: GridNode): GridNode => {
			if (node.type === "leaf") {
				const views = node.data?.views ?? [];
				if (views.length <= 1) {
					if (node.data) node.data.id = nextId();
					return node;
				}
				const size = node.size;
				const each = size
					? Math.max(1, Math.floor(size / views.length))
					: undefined;
				return {
					type: "branch",
					data: views.map((v) => ({
						type: "leaf" as const,
						data: { views: [v], activeView: v, id: nextId() },
						...(each ? { size: each } : {}),
					})),
					...(size ? { size } : {}),
				};
			}
			node.data = node.data.map(walk);
			return node;
		};
		l.grid.root = walk(l.grid.root);
		delete l.activeGroup; // 그룹 id를 새로 매겨 참조가 깨지므로 제거
		return l;
	} catch {
		return layout;
	}
}
