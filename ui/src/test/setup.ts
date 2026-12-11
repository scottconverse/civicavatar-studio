import "@testing-library/jest-dom/vitest";
import { afterEach } from "vitest";
import { cleanup } from "@testing-library/react";

// With vitest globals off, Testing Library cannot find afterEach itself.
afterEach(() => {
  cleanup();
});
