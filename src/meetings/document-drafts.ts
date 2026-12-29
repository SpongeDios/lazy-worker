import type { MeetingChange, MeetingDocument, MeetingTask } from "../bridge/desktop-types";

/**
 * What the person wrote in the document of a meeting and the vault did not take before it locked. It waits here, in memory
 * only and shown nowhere while the vault is locked, and the unlock saves it. A field that the vault changed meanwhile is
 * never written over: its words are offered to copy, on the page that recovers notes (`meetings-pages.ts`).
 */
const FIELDS = ["title", "folder", "kind", "people", "tags", "tasks", "notes", "summaryDoc"] as const;
type Field = (typeof FIELDS)[number];
type Edits = Pick<MeetingChange, Field>;
/** Each field as the vault had it when the person began to edit (as JSON), and which summary of the model was on screen. */
export type Stored = Record<Field, string> & { model: number };

export function storedOf(meeting: MeetingDocument): Stored {
  const { title, folder, kind, people, tags, tasks, notes, summaryDoc } = meeting;
  const values = { title, folder: folder ?? "", kind: kind ?? "", people, tags, tasks, notes, summaryDoc: summaryDoc ?? "" };
  return { ...Object.fromEntries(FIELDS.map(field => [field, JSON.stringify(values[field])])) as Record<Field, string>, model: meeting.summary?.updatedAt ?? 0 };
}

/** What the vault has once it took this change. */
export function storedAfter(stored: Stored, change: MeetingChange): Stored {
  const next = { ...stored };
  for (const field of FIELDS) if (change[field] !== undefined) next[field] = JSON.stringify(change[field]);
  return next;
}

/** A list that both sides changed: what the person added and took away, on what the vault has now. */
function mergeWords(before: string[], mine: string[], now: string[]): string[] {
  const kept = now.filter(word => mine.includes(word) || !before.includes(word));
  return [...kept, ...mine.filter(word => !before.includes(word) && !kept.includes(word))];
}

/** What of an edit can be saved, and what the vault changed since: that is left as it is. */
export function settle(before: Stored, edits: Edits, meeting: MeetingDocument): { save: MeetingChange; conflicts: Edits } {
  const now = storedOf(meeting);
  const save: MeetingChange = {};
  const conflicts: Edits = {};
  const put = <F extends Field>(to: Edits, field: F, value: Edits[F]) => { to[field] = value; };
  for (const field of FIELDS) {
    const mine = edits[field];
    if (mine === undefined || JSON.stringify(mine) === now[field]) continue;
    // Over a summary of the model that nobody edited, a new one of the model is a newer version too.
    const same = now[field] === before[field] && (field !== "summaryDoc" || now.summaryDoc !== '""' || now.model === before.model);
    if (same) put(save, field, mine as Edits[typeof field]);
    else if (field === "people" || field === "tags") {
      const merged = mergeWords(JSON.parse(before[field]) as string[], mine as string[], meeting[field]);
      if (JSON.stringify(merged) !== now[field]) save[field] = merged;
    } else put(conflicts, field, mine as Edits[typeof field]);
  }
  // The vault compares the notes once more as it writes them.
  if (save.notes !== undefined) save.expectedNotes = meeting.notes;
  return { save, conflicts };
}

/** The words of a summary, a block on each line. */
function summaryText(saved: string): string {
  type Node = { type?: string; text?: string; content?: Node[] };
  const inline = (node: Node): string => node.type === "hardBreak" ? "\n" : node.text ?? (node.content ?? []).map(inline).join("");
  const lines = (node: Node): string[] => node.type === "paragraph" || node.type === "heading" ? [inline(node)] : (node.content ?? []).flatMap(lines);
  try {
    return lines(JSON.parse(saved) as Node).filter(line => line.trim()).join("\n");
  } catch {
    return "";
  }
}

const taskText = (task: MeetingTask): string => {
  const about = [task.owner, task.due].filter(Boolean).join(", ");
  return `- ${task.text}${about ? ` (${about})` : ""}`;
};

/** The names of the folder and the type that the person chose, which the change holds as ids. */
export type Names = { folder: string; kind: string };

/** What the person can copy: the words alone, or each field under its name when there are several. */
export function wordsOf(edits: Edits, names: Names, label: (field: Field) => string): string {
  const words: Record<Field, () => string> = {
    title: () => edits.title ?? "", folder: () => names.folder, kind: () => names.kind, people: () => (edits.people ?? []).join(", "), tags: () => (edits.tags ?? []).join(", "),
    tasks: () => (edits.tasks ?? []).map(taskText).join("\n"), notes: () => edits.notes ?? "", summaryDoc: () => summaryText(edits.summaryDoc ?? ""),
  };
  const fields = FIELDS.filter(field => edits[field] !== undefined);
  return fields.length === 1 ? words[fields[0]]() : fields.map(field => `${label(field)}\n${words[field]()}`).join("\n\n");
}

/** Where an edit was made: one visit to one meeting (`key`), so what was typed in another visit never mixes with it. */
export type Visit = { key: string; id: string; label: string; stored: Stored; names: Names };
type Draft = Visit & { edits: Edits; error?: "save" | "conflict"; copied?: string; write?: Promise<boolean> };
export type DocumentDrafts = ReturnType<typeof createDocumentDrafts>;

export function createDocumentDrafts(host: {
  read(id: string): Promise<MeetingDocument>;
  write(id: string, change: MeetingChange): Promise<void>;
  label(field: Field): string;
  changed(): void;
  fail(error: unknown): void;
}) {
  const drafts = new Map<string, Draft>();
  let locked = false;
  /** The saves that were on their way when a document closed: whether each one arrived is known first. */
  let sent: Promise<unknown> = Promise.resolve();

  function save(draft: Draft): Promise<boolean> {
    const write = async (): Promise<boolean> => {
      const here = () => drafts.get(draft.key) === draft;
      try {
        await sent;
        const meeting = await host.read(draft.id);
        if (!here()) return false;
        const { save: change, conflicts } = settle(draft.stored, draft.edits, meeting);
        if (Object.keys(change).length > 0) await host.write(draft.id, change);
        if (!here()) return false;
        if (Object.keys(conflicts).length === 0) return drafts.delete(draft.key);
        draft.edits = conflicts;
        draft.error = "conflict";
      } catch (error) {
        if (!here()) return false;
        // The meeting is gone, and there is nothing to add this to.
        if (error === "meetingNotFound") return drafts.delete(draft.key);
        // A vault that locked again: it waits for the next unlock, as before.
        if (error === "meetingsLocked" || error === "vaultKeyMissing") return false;
        draft.error = error === "meetingNotesConflict" ? "conflict" : "save";
        if (draft.error === "save") host.fail(error);
      } finally {
        draft.write = undefined;
        host.changed();
      }
      return false;
    };
    return draft.write ??= write();
  }

  /** Saves these one after the other, the oldest first: a later edit of the same meeting then sees what the first one wrote. */
  async function saveEach(which: (draft: Draft) => boolean): Promise<void> {
    for (const draft of [...drafts.values()].filter(which)) await save(draft);
  }

  const words = (draft: Draft) => wordsOf(draft.edits, draft.names, host.label);
  const known = (key: string) => locked ? undefined : drafts.get(key);

  return {
    /** Waits for a save that is on its way before anything here is compared with the vault. */
    follow(saves: Promise<unknown>): void { sent = Promise.allSettled([sent, saves]); },
    /** Keeps an edit that was not saved. `sentBefore`: the vault refused it after the page closed, so what is here already is newer. */
    hold(visit: Visit, edits: MeetingChange, sentBefore = false): void {
      const mine = Object.fromEntries(FIELDS.filter(field => edits[field] !== undefined).map(field => [field, edits[field]])) as Edits;
      if (Object.keys(mine).length === 0) return;
      const draft = drafts.get(visit.key);
      if (draft) draft.edits = sentBefore ? { ...mine, ...draft.edits } : { ...draft.edits, ...mine };
      else drafts.set(visit.key, { ...visit, edits: mine });
      if (!locked) void saveEach(other => other.key === visit.key);
    },
    /** A save that was on its way arrived after the page closed: what waits was written over it. */
    arrived(key: string, change: MeetingChange): void {
      const draft = drafts.get(key);
      if (draft) draft.stored = storedAfter(draft.stored, change);
    },
    /** The vault locked. With `discard` the person locked it, after each edit was saved, copied or given up. */
    lock(discard: boolean): void {
      if (discard) drafts.clear();
      locked = true;
    },
    /** The vault opened: what waited is saved, and what cannot be is offered. It ends after the saves. */
    async release(): Promise<void> {
      if (locked) {
        locked = false;
        host.changed();
      }
      await saveEach(draft => !draft.error);
    },
    /** A meeting opens, so the vault did: what waited for it is saved first. True when something was tried. */
    async releaseOf(id: string): Promise<boolean> {
      const mine = (draft: Draft) => draft.id === id && !draft.error;
      if (![...drafts.values()].some(mine)) return false;
      await saveEach(mine);
      return true;
    },
    /** Tries everything once more; true when nothing is left that the person did not copy. */
    async saveAll(): Promise<boolean> {
      await saveEach(() => true);
      return [...drafts.values()].every(draft => draft.copied === words(draft));
    },
    /** What could not be saved, for the page that recovers it. Nothing while the vault is locked. */
    list: () => locked ? [] : [...drafts.values()].flatMap(({ key, id, label, error }) => error ? [{ key, id, label, error }] : []),
    text(key: string): string | undefined {
      const draft = known(key);
      return draft && words(draft);
    },
    retry(key: string): Promise<boolean> {
      const draft = known(key);
      return draft ? save(draft) : Promise.resolve(true);
    },
    copied(key: string, text: string): void {
      const draft = known(key);
      if (draft) draft.copied = text;
    },
  };
}
