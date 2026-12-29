import assert from "node:assert/strict";
import test from "node:test";
import type { MeetingChange, MeetingDocument } from "../bridge/desktop-types.ts";
import { createDocumentDrafts, settle, storedAfter, storedOf, type Visit, wordsOf } from "./document-drafts.ts";

const meetingOf = (id: string, extra: Partial<MeetingDocument> = {}): MeetingDocument => ({
  id, title: "Tiles", folder: null, kind: null, people: ["Ines"], tags: ["kitchen"], tasks: [], notes: "old", summaryDoc: null, summary: { updatedAt: 1 }, ...extra,
}) as unknown as MeetingDocument;
const visitOf = (meeting: MeetingDocument, visit = 1): Visit => ({ key: `${meeting.id}:${visit}`, id: meeting.id, label: meeting.title, stored: storedOf(meeting), names: { folder: "Works", kind: "Planning" } });

/** A vault of two meetings that locks, and that can hold a write until the test lets it go. */
function vault() {
  const meetings = new Map([meetingOf("a"), meetingOf("b", { title: "Doors" })].map(meeting => [meeting.id, meeting]));
  const state = { locked: false, broken: false, writes: [] as [string, MeetingChange][], failures: [] as unknown[] };
  const drafts = createDocumentDrafts({
    read: async id => {
      if (state.locked) throw "meetingsLocked";
      const meeting = meetings.get(id);
      if (!meeting) throw "meetingNotFound";
      return structuredClone(meeting);
    },
    write: async (id, change) => {
      if (state.locked) throw "meetingsLocked";
      if (state.broken) throw "vaultFailed";
      state.writes.push([id, change]);
      const { expectedNotes, ...rest } = change;
      Object.assign(meetings.get(id)!, rest);
    },
    label: field => field, changed: () => {}, fail: error => state.failures.push(error),
  });
  return { meetings, state, drafts };
}

test("what is still as it was is saved, and a newer version is left alone", () => {
  const before = meetingOf("a");
  const edits = { title: "Blue tiles", notes: "new", summaryDoc: "{}" };
  assert.deepEqual(settle(storedOf(before), edits, before), { save: { ...edits, expectedNotes: "old" }, conflicts: {} });
  const after = meetingOf("a", { title: "Grey tiles", summary: { updatedAt: 2 } as never });
  assert.deepEqual(settle(storedOf(before), edits, after), { save: { notes: "new", expectedNotes: "old" }, conflicts: { title: "Blue tiles", summaryDoc: "{}" } });
  // Over a summary that the person had edited, the summary of the model does not show.
  const edited = meetingOf("a", { summaryDoc: "[]" });
  assert.deepEqual(settle(storedOf(edited), { summaryDoc: "{}" }, { ...edited, summary: { updatedAt: 9 } as never }).save, { summaryDoc: "{}" });
  // It arrived after all.
  assert.deepEqual(settle(storedOf(before), { title: "Blue tiles" }, meetingOf("a", { title: "Blue tiles" })), { save: {}, conflicts: {} });
});

test("words that both sides changed are joined", () => {
  const before = meetingOf("a", { tags: ["kitchen", "old"] });
  const now = meetingOf("a", { tags: ["kitchen", "old", "budget"] });
  assert.deepEqual(settle(storedOf(before), { tags: ["kitchen", "urgent"] }, now).save.tags, ["kitchen", "budget", "urgent"]);
});

test("a lock keeps the edits of each meeting out of sight, and the unlock saves each in its own", async () => {
  const { meetings, state, drafts } = vault();
  state.locked = true;
  drafts.lock(false);
  drafts.hold(visitOf(meetings.get("a")!), { notes: "tiles", title: "Blue tiles" });
  drafts.hold(visitOf(meetings.get("b")!, 2), { notes: "doors" });
  assert.deepEqual(drafts.list(), []);
  assert.equal(drafts.text("a:1"), undefined);
  state.locked = false;
  await drafts.release();
  assert.deepEqual([meetings.get("a")!.notes, meetings.get("a")!.title, meetings.get("b")!.notes, meetings.get("b")!.title], ["tiles", "Blue tiles", "doors", "Doors"]);
  assert.equal(drafts.list().length, 0);
});

test("a save that was on its way when the lock came is not lost, and never covers what was typed after it", async () => {
  const { meetings, state, drafts } = vault();
  const visit = visitOf(meetings.get("a")!);
  let answer!: () => void;
  const sent = new Promise<void>(resolve => { answer = resolve; }).then(() => drafts.hold(visit, { title: "Blu", tags: ["blue"] }, true));
  drafts.lock(false);
  drafts.follow(sent);
  drafts.hold(visit, { title: "Blue tiles" });
  const released = drafts.release();
  await new Promise(resolve => setTimeout(resolve, 5));
  assert.equal(state.writes.length, 0, "the unlock waits to know whether the save arrived");
  answer();
  await released;
  assert.equal(meetings.get("a")!.title, "Blue tiles");
  assert.deepEqual(meetings.get("a")!.tags, ["blue"]);
});

test("a save that did arrive is no change of others", async () => {
  const { meetings, drafts } = vault();
  const visit = visitOf(meetings.get("a")!);
  drafts.lock(false);
  drafts.hold(visit, { title: "Blue tiles" });
  meetings.get("a")!.title = "Blu";
  drafts.arrived(visit.key, { title: "Blu" });
  await drafts.release();
  assert.equal(meetings.get("a")!.title, "Blue tiles");
  assert.equal(storedAfter(visit.stored, { title: "Blu" }).title, '"Blu"');
});

test("a newer version is never written over: the edit is offered, and a lock by the person waits until it is copied", async () => {
  const { meetings, state, drafts } = vault();
  drafts.lock(false);
  drafts.hold(visitOf(meetings.get("a")!), { title: "Blue tiles" });
  meetings.get("a")!.title = "Grey tiles";
  await drafts.release();
  assert.equal(meetings.get("a")!.title, "Grey tiles");
  assert.deepEqual(drafts.list(), [{ key: "a:1", id: "a", label: "Tiles", error: "conflict" }]);
  assert.equal(drafts.text("a:1"), "Blue tiles");
  assert.equal(await drafts.saveAll(), false);
  drafts.copied("a:1", "Blue tiles");
  assert.equal(await drafts.saveAll(), true);
  drafts.lock(true);
  await drafts.release();
  assert.deepEqual([drafts.list().length, state.writes.length], [0, 0]);
});

test("a vault that fails, that locks again, or a meeting that is gone", async () => {
  const { meetings, state, drafts } = vault();
  drafts.lock(false);
  drafts.hold(visitOf(meetings.get("a")!), { notes: "tiles" });
  state.locked = true;
  await drafts.release();
  assert.deepEqual([drafts.list().length, state.failures.length], [0, 0], "still locked: it waits, and nobody is told");
  drafts.lock(false);
  state.locked = false;
  state.broken = true;
  await drafts.release();
  assert.deepEqual([drafts.list()[0].error, state.failures], ["save", ["vaultFailed"]]);
  state.broken = false;
  assert.equal(await drafts.retry("a:1"), true);
  assert.equal(meetings.get("a")!.notes, "tiles");
  drafts.lock(false);
  drafts.hold(visitOf(meetings.get("b")!), { notes: "doors" });
  meetings.delete("b");
  assert.equal(await drafts.releaseOf("b"), true);
  await drafts.release();
  assert.equal(drafts.list().length, 0);
});

test("the words to copy", () => {
  const names = { folder: "Works", kind: "" };
  const summaryDoc = JSON.stringify({ type: "doc", content: [{ type: "heading", content: [{ type: "text", text: "Agreed" }] }, { type: "bulletList", content: [{ type: "listItem", content: [{ type: "paragraph", content: [{ type: "text", text: "Blue " }, { type: "text", text: "tiles" }] }] }] }] });
  assert.equal(wordsOf({ summaryDoc }, names, field => field), "Agreed\nBlue tiles");
  assert.equal(wordsOf({ folder: "f1", tasks: [{ text: "Order", owner: "Ines", due: null, done: false, sources: [], unsourced: true }] }, names, field => field), "folder\nWorks\n\ntasks\n- Order (Ines)");
});
