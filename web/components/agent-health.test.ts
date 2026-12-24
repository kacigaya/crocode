import { expect, test } from "bun:test";
import { agentSummary } from "./agent-health";
import type { Agents } from "@/lib/types";

const checked_at = "2026-11-01T10:00:00Z";
const agents: Agents = {
  agents: ["claude", "codex", "opencode"],
  default: "claude",
  models: {},
  health: {
    claude: { available: true, checked_at },
    codex: { available: false, checked_at },
    opencode: { available: true, checked_at },
  },
};

test("names available and unavailable agents and leaves out unchecked ones", () => {
  expect(agentSummary(agents)).toEqual({
    available: "claude and opencode are available.",
    unavailable: "codex is unavailable.",
  });
  expect(
    agentSummary({ ...agents, health: { ...agents.health, opencode: null } }),
  ).toEqual({
    available: "claude is available.",
    unavailable: "codex is unavailable.",
  });
  expect(agentSummary(null)).toEqual({ available: null, unavailable: null });
});
