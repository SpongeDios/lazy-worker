import type { MeetingEngine, MeetingRole, MeetingsState } from "../bridge/desktop";

/** Which model a job uses while it follows the suggestions of the app. */

/** A model id apart from its version, as `family` of `engine/effort.rs`: `gpt-6.2-sol` is `gpt-#-sol` at 6.2. */
function familyOf(id: string): { name: string; version: number[] } | undefined {
  const parts = id.split("-");
  const at = parts.findIndex(part => /^\d+(\.\d+)*$/.test(part));
  return at < 0 ? undefined : { name: parts.map((part, index) => (index === at ? "#" : part)).join("-"), version: parts[at].split(".").map(Number) };
}

/** The model that a job on `model` uses while it follows the suggestions: the one of its family when it is newer. */
export function newestSuggested(model: string, suggestions: readonly string[]): string {
  const now = familyOf(model);
  if (!now) return model;
  return suggestions.find(id => {
    const other = familyOf(id);
    if (other?.name !== now.name) return false;
    const length = Math.max(other.version.length, now.version.length);
    const step = Array.from({ length }, (_, index) => (other.version[index] ?? 0) - (now.version[index] ?? 0)).find(Boolean);
    return step !== undefined && step > 0;
  }) ?? model;
}

/** The id of the model that a job uses now: the one the person chose, or what the app suggests when they left it to the app. */
export function modelInUse(role: MeetingRole, engine: MeetingEngine, suggested: MeetingsState["suggested"] | undefined): string {
  if (engine.kind === "unset") return "";
  if (engine.kind === "plan") return engine.model ?? suggested?.[role][engine.plan] ?? "";
  return engine.suggested ? newestSuggested(engine.model, suggested?.openrouter[role] ?? []) : engine.model;
}
