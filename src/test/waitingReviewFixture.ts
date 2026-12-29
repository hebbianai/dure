import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

export const waitingReview = {
	id: "12",
	authorId: "orbit",
	readerId: "reader-1",
	reader: "Finch",
	number: 42,
	url: "https://github.com/example/payments/pull/42",
	head: "7ac412e".padEnd(40, "b"),
	askedMs: new Date(2026, 6, 20, 14, 5).getTime(),
	files: ["db/new.sql", "db/with spaces.sql"],
	authority: testDureBackendRouteAuthority("dure-local", "generation-1"),
	canAnswer: true,
};
