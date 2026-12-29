import type { AccessLevel, CapabilityId, Controller, DevicesOverview } from "./desktop-types";
import type { Message } from "../i18n/messages";

// Two devices can be paired in one way or in both. Every view that lists devices reads here what a device is to this one,
// so a device takes one place and says the same words everywhere.

/** `mutual`: each controls the other. `control`: this one controls it. `controlled`: it controls this one. `messages`: it may only use the mailbox here. `none`: it may do nothing here now. */
export type Relation = "mutual" | "control" | "controlled" | "messages" | "none";

export const relationWords: Record<Relation, Message> = {
  mutual: "relationMutual", control: "relationControl", controlled: "relationControlled", messages: "levelMessages", none: "relationNone",
};

/** What a level grants, less what takes nothing from this device: the mailbox, and lending this device its own internet. */
const harmless: readonly CapabilityId[] = ["mailbox", "hub"];
function controlsWith(level: AccessLevel): boolean {
  return level.kind === "full" || (level.kind === "custom" && level.capabilities.some(id => !harmless.includes(id)));
}

/** Whether a paired device can control something of this one, which leaving messages is not. */
export function canControl(controller: Pick<Controller, "permissions">): boolean {
  const { level, shell, files } = controller.permissions;
  return shell || files || controlsWith(level);
}

/** What a device is to this one: `mine` when this one controls it, and `peer` when it is paired the other way. */
export function relationOf(mine: boolean, peer: Pick<Controller, "permissions"> | undefined): Relation {
  if (peer && canControl(peer)) return mine ? "mutual" : "controlled";
  if (mine || !peer) return "control";
  const { level } = peer.permissions;
  return level.kind === "paired" || (level.kind === "custom" && level.capabilities.includes("mailbox")) ? "messages" : "none";
}

/** Whether no device can come in now, because remote access is off here. A system without an SSH server has none to turn off. */
export function controlPaused(overview: DevicesOverview, remoteLogin: boolean): boolean {
  const { remoteAccess } = overview.thisDevice;
  return remoteLogin && (remoteAccess.remoteLogin === "off" || remoteAccess.userAllowed === false);
}
