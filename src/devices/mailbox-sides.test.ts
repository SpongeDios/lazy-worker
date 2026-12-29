import assert from "node:assert/strict";
import { test } from "node:test";
import type { MailboxItem } from "../bridge/desktop-types";
import { mergeSides, sendingSide, type Side } from "./mailbox-sides.ts";

const item = (id: string, at: number): MailboxItem => ({ id, at } as MailboxItem);
const side = (party: Side["party"], items: MailboxItem[], granted: boolean | null = null): Side =>
  ({ party, conversation: { items, folder: "", granted, check: null } });

test("the two sides of a conversation read as one, by time, and each item keeps its side", () => {
  const merged = mergeSides([side({ device: "a" }, [item("1", 10), item("2", 40)]), side({ peer: "a" }, [item("1", 20), item("3", 30)])]);
  assert.deepEqual(merged.map(({ key }) => key), ["device:1", "peer:1", "peer:3", "device:2"]);
  assert.deepEqual(merged[1].party, { peer: "a" });
});

test("a side keeps its own order when one of its items is older than the one before it", () => {
  const merged = mergeSides([side({ device: "a" }, [item("1", 50), item("2", 10)])]);
  assert.deepEqual(merged.map(({ id }) => id), ["1", "2"]);
});

test("a message goes over this device's own link, and the other way only while that one is off there", () => {
  const peer = side({ peer: "a" }, []);
  assert.deepEqual(sendingSide([side({ device: "a" }, [], true), peer]), { device: "a" });
  assert.deepEqual(sendingSide([side({ device: "a" }, [], null), peer]), { device: "a" });
  assert.deepEqual(sendingSide([side({ device: "a" }, [], false), peer]), { peer: "a" });
  assert.deepEqual(sendingSide([side({ device: "a" }, [], false)]), { device: "a" });
  assert.equal(sendingSide([]), undefined);
});
