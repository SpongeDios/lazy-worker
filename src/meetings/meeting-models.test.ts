import assert from "node:assert/strict";
import { test } from "node:test";
import type { MeetingsState } from "../bridge/desktop";
import { modelInUse, newestSuggested } from "./meeting-models.ts";

test("a job that follows the suggestions shows the newest of its family, never another family or an older one", () => {
  const now = ["openai/gpt-6.10-sol", "anthropic/claude-sonnet-5.6", "anthropic/claude-haiku-5.5"];
  assert.equal(newestSuggested("anthropic/claude-sonnet-5.5", now), "anthropic/claude-sonnet-5.6");
  assert.equal(newestSuggested("openai/gpt-6.9-sol", now), "openai/gpt-6.10-sol", "numbers and not words order the versions");
  assert.equal(newestSuggested("anthropic/claude-sonnet-6", now), "anthropic/claude-sonnet-6");
  assert.equal(newestSuggested("anthropic/claude-haiku-5.5", now), "anthropic/claude-haiku-5.5");
  assert.equal(newestSuggested("openai/gpt-6-luna", now), "openai/gpt-6-luna");
  assert.equal(newestSuggested("own-model", now), "own-model");
});

test("only a job left to the app follows: a plan with no model, or a suggested one of a provider", () => {
  const plans = { chatgpt: "gpt-6.3-sol", copilot: "claude-sonnet-5.6" };
  const jobs = ["anthropic/claude-sonnet-5.6"];
  const suggested = { format: plans, summary: plans, slides: plans, openrouter: { format: jobs, summary: jobs, slides: jobs } } as unknown as MeetingsState["suggested"];
  const routed = { kind: "provider", server: "p-router", model: "anthropic/claude-sonnet-5.5" } as const;
  assert.equal(modelInUse("summary", { kind: "plan", plan: "copilot" }, suggested), "claude-sonnet-5.6");
  assert.equal(modelInUse("summary", { kind: "plan", plan: "copilot", model: "claude-sonnet-5.5" }, suggested), "claude-sonnet-5.5");
  assert.equal(modelInUse("summary", { ...routed, suggested: true }, suggested), "anthropic/claude-sonnet-5.6");
  assert.equal(modelInUse("summary", routed, suggested), "anthropic/claude-sonnet-5.5");
  assert.equal(modelInUse("summary", { kind: "unset" }, suggested), "");
});
