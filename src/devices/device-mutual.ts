import { type AccessLevel, type RemoteDevice, desktop } from "../bridge/desktop";
import { canControl } from "../bridge/relation";
import type { Message } from "../i18n/messages";
import { collapse, fill, h, setAttribute, setText } from "../ui/dom";
import { fadeText, only } from "../ui/motion";
import { actionButton, settingRow, switchControl } from "../ui/ui";
import type { DevicesContext } from "./device-context";
import type { PermissionsView } from "./device-controllers";

// Mutual control, at the end of a pairing whose code was typed here: one switch lets the device that just paired control
// this one too, with no second code. The person decides it here, at the device that gives the access. It is on only when
// that device can control something here: one that was paired before and only leaves messages is not mutual control yet.

/** Why a second way needs a code of its own. Any other failure can be tried again with the switch. */
const needsCode: Record<string, Message> = { pairBackUnsupported: "mutualOld", pairBackClosed: "mutualLate" };
/** An old entry with another key has to go first, here or there. */
const oldEntry: Record<string, Message> = { pairingKnownHere: "pairKnownHere", pairingKnownThere: "pairKnownThere" };

export type MutualSection = {
  root: HTMLElement;
  /** Starts over for a device that just paired. */
  show(device: RemoteDevice): void;
  render(): void;
  /** Leaves the device: the window closed or went back. */
  clear(): void;
};

export function mutualSection(ctx: DevicesContext, options: { /** Remote access is off here, so nobody can come in yet. */ accessMissing(): boolean; showCode(): void }): MutualSection {
  const { t, host, bind } = ctx;
  let device: RemoteDevice | undefined;
  let view: PermissionsView | undefined;
  /** The way the switch goes now, while the other device is asked. */
  let going: "on" | "off" | undefined;
  let problem: { text: Message; code: boolean } | undefined;
  /** What a device that was here before without control could do, which turning the switch off gives back. `known` says that its first state was read. */
  let before: AccessLevel | undefined;
  let known = false;

  const words = h("span", { class: "setting-note" });
  const toggle = switchControl({ attributes: { "data-mutual": "" } });
  const showCode = actionButton({ icon: "lock-keyhole-open", label: bind(h("span"), "mutualShowCode"), onClick: options.showCode });
  const enableWords = h("span");
  const enable = actionButton({ icon: "shield-check", label: enableWords, onClick: () => { void ctx.enableAccess(enable).then(render); render(); } });
  const row = settingRow({
    icon: "arrow-left-right", label: bind(h("span"), "relationMutual"), note: words, class: "mutual-row",
    control: h("div", { class: "device-end" }, toggle.root, showCode, enable),
  });
  row.setAttribute("aria-live", "polite");
  const choices = h("div", { class: "mutual-choices" });
  const box = collapse(choices);
  const root = h("section", { class: "mutual-section" }, row, box.root);

  toggle.input.addEventListener("change", () => { void change(toggle.input.checked); });

  async function change(on: boolean): Promise<void> {
    const target = device;
    if (!target || going) return;
    going = on ? "on" : "off";
    problem = undefined;
    render();
    try {
      if (on) await desktop.pairBack(target.id, ctx.overview?.thisDevice.recommendedLevel ?? { kind: "paired" });
      else if (before) await giveBack(target.id, before);
      else await desktop.removePeer(target.id);
    } catch (error) {
      const text = typeof error === "string" && Object.prototype.hasOwnProperty.call(needsCode, error) ? needsCode[error] : undefined;
      if (device === target && on) problem = { text: text ?? (typeof error === "string" ? oldEntry[error] : undefined) ?? "mutualFailed", code: text !== undefined };
      else host.fail(error);
    }
    await ctx.refresh();
    going = undefined;
    render();
  }

  /** Leaves a device with what it could do before the switch went on, so it stays paired. */
  async function giveBack(id: string, level: AccessLevel): Promise<void> {
    const peer = ctx.controllerOf(id);
    if (peer?.shell) await desktop.revokeShell(id);
    if (peer?.files) await desktop.revokeFiles(id);
    await desktop.setPeerPermissions(id, { level });
  }

  function render(): void {
    if (!device) return;
    const peer = ctx.controllerOf(device.id);
    const controls = peer !== undefined && canControl(peer);
    if (peer && !known && going === undefined) {
      known = true;
      before = controls ? undefined : peer.permissions.level;
    }
    const on = going === "on" || (going === undefined && controls);
    const missing = !controls && options.accessMissing();
    const note: Message = missing ? "mutualAccess" : going === "on" ? "mutualWaiting" : problem ? problem.text : on ? "mutualOn" : "mutualOff";
    fadeText(words, fill(t(note), { name: device.name }));
    words.toggleAttribute("data-warning", problem !== undefined && !missing);
    only([toggle.root, showCode, enable], [missing ? enable : problem?.code ? showCode : toggle.root]);
    setText(enableWords, t(ctx.enabling ? "remoteAccessEnabling" : "remoteAccessEnable"));
    enable.disabled = ctx.enabling;
    setAttribute(toggle.input, "aria-label", t("relationMutual"));
    if (toggle.input.checked !== on) toggle.input.checked = on;
    toggle.input.disabled = going !== undefined;
    setAttribute(toggle.input, "aria-busy", String(going !== undefined));
    if (peer) view?.update(peer, true);
    // Its permissions stay in sight for a device that only leaves messages, because they also turn mutual control on and off.
    box.set(peer !== undefined && !missing && going === undefined);
  }

  function clear(): void {
    view?.dispose();
    view = undefined;
    choices.replaceChildren();
    device = undefined;
    problem = undefined;
    before = undefined;
    known = false;
  }

  return {
    root, render, clear,
    show(next) {
      clear();
      device = next;
      view = ctx.permissionsView(next.id, () => {}, { title: "permsWill", fold: true, apart: true });
      choices.append(view.root);
      render();
    },
  };
}
