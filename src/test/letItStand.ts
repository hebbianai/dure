import { act } from "@testing-library/react";

/** Until answers that are new take a press (`useHeldAnswers`). */
export const letItStand = () => act(() => new Promise<void>((stood) => setTimeout(stood, 510)));
