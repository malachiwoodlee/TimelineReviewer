import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import { App } from "../../src/shell/App";

it("renders the empty state", () => {
  render(<App />);
  expect(screen.getByTestId("empty-state").textContent).toContain("Open a file");
});
