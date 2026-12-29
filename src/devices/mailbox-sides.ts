import type { MailboxConversation, MailboxItem, MailboxParty } from "../bridge/desktop-types";

// Two devices that control each other have one conversation. The app keeps it in two sides, by who opens the link, and
// here they become one, apart from the window so it can be tested without a page.

/** An item with the side it came by, which every action on it goes back to. The `key` tells apart two sides that use one id. */
export type Filed = MailboxItem & { party: MailboxParty; key: string };
/** What the app holds of one side now. */
export type Side = { party: MailboxParty; conversation: MailboxConversation };

/** The items of every side as one conversation by time, oldest first. Each side keeps its own order. */
export function mergeSides(sides: readonly Side[]): Filed[] {
  const queues = sides.map(({ party, conversation }) => conversation.items.map(item => ({ ...item, party, key: `${"device" in party ? "device" : "peer"}:${item.id}` })));
  const merged: Filed[] = [];
  for (;;) {
    const next = queues.filter(queue => queue.length > 0).reduce<Filed[] | undefined>((first, queue) => !first || queue[0].at < first[0].at ? queue : first, undefined);
    if (!next) return merged;
    merged.push(next.shift()!);
  }
}

/**
 * The side that a new message takes: this device's own link, unless that device keeps its mailbox off for this one and
 * takes messages the other way.
 */
export function sendingSide(sides: readonly Side[]): MailboxParty | undefined {
  const open = sides.find(({ party, conversation }) => !("device" in party) || conversation.granted !== false);
  return (open ?? sides[0])?.party;
}
