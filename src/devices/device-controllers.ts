import { type Controller, type AccessLevel, desktop, type DeclaredCapability, levelAllows, type MailboxWith } from "../bridge/desktop";
import { canControl, controlPaused, type Relation, relationOf } from "../bridge/relation";
import type { FilesUntil } from "../bridge/files";
import { permissionsPanel, sensitiveSummary } from "./device-permissions";
import { levelName } from "./level-words";
import { collapse, fill, h, icon, setText } from "../ui/dom";
import { fadeText, setHidden } from "../ui/motion";
import { actionButton, notice, tip } from "../ui/ui";
import type { Message } from "../i18n/messages";
import { formatClock, formatMoment, isToday } from "../ui/time";
import type { DevicesContext } from "./device-context";
import { type Row, type WarningItem } from "./device-context";
import {
  type DurationKind, type FilesConfig, type SensitiveId, type SensitiveRow, type SensitiveState, minutesFor, sensitiveGroup,
  sensitiveIcon, sensitiveIds, sensitiveLabel, sensitiveRow, sensitiveStore, type SensitiveStore, untilText,
} from "./device-sensitive";

/** How long after its end a grant counts as ended by itself: the app ends it on its next tick. */
const END_GRACE = 90;
/** How long the line of an ended grant stays, in seconds. */
const ENDED_KEEP = 7 * 86400;
/** What a device may do here, on its own page. */
export type PermissionsView = {
  root: HTMLElement;
  /** The way to take its access back, which goes last on the page. */
  remove: HTMLElement;
  /** `mine` says that this device also controls it. */
  update(controller: Controller, mine: boolean): void;
  dispose(): void;
};
/** What this part gives the others (the type is written out so the parts do not depend on each other's inferred types). */
export type ControllersApi = {
  setPermissions: (controller: Controller, level: AccessLevel) => Promise<void>;
  controllerRow: (controller: Controller) => Row<Controller>;
  warningRow: (warning: WarningItem) => Row<WarningItem>;
  registry: () => DeclaredCapability[];
  /** Notes the grants the app holds now, tells once in the bell that one ended by itself, and reads again at the next end. */
  trackGrants: (controllers: Controller[]) => void;
  /** The permissions of the device `id` here. `reveal` shows them on its page. */
  /** `apart` is for a second view of the same device, which its owner updates: links to a permission open the page. */
  permissionsView: (id: string, reveal: () => void, options?: { title?: Message; fold?: boolean; apart?: boolean }) => PermissionsView;
  /** Opens the page of a device on what it may do here, lit at `focus` when given. */
  openPermissions: (peer: string, focus?: SensitiveId) => void;
  /** Takes back everything the device may do here, and its pairing in that direction. */
  removeController: (controller: Controller) => Promise<void>;
  controllerOf: (id: string) => Controller | undefined;
  /** What a device is to this one, and whether what it may do waits because remote access is off here. */
  relation: (id: string) => Relation;
  paused: () => boolean;
  /** When a device last came in, in words: `Connected now`, `Last access 1 d ago`, or none yet. */
  accessText: (controller: Controller) => string;
  /** The sides of the one conversation with a device. */
  mailboxWith: (id: string) => MailboxWith;
  sensitive: SensitiveStore;
};

/** What Files of a controller reaches now, as the app keeps it. */
function filesOf(controller: Controller): FilesConfig | undefined {
  const files = controller.files;
  return files ? { scope: files.scope, folders: files.scope === "folders" ? files.folders : [], mode: files.mode } : undefined;
}

export function mountControllers(ctx: DevicesContext): ControllersApi {
  const { host, t, mailboxOf, fileGrants, oneLine, kindIcon, elapsed, confirmAsk } = ctx;
  const store = sensitiveStore();
  /** A change of a sensitive permission on its way, shown before the app answers, by `<device>:<permission>`. */
  const optimistic = new Map<string, SensitiveState>();
  let nextEnd: number | undefined;

  /** Saves the level of a device, Screen included. A level without the mailbox drops what waits for that device. */
  async function setPermissions(controller: Controller, level: AccessLevel): Promise<void> {
    try {
      await desktop.setPeerPermissions(controller.id, { level });
    } catch (error) {
      host.fail(error);
      throw error;
    } finally {
      await ctx.refresh();
    }
  }

  /** The capabilities that a level can grant, as the app lists them. */
  function registry(): DeclaredCapability[] {
    return ctx.overview?.thisDevice.capabilities ?? [];
  }

  const controllerOf = (id: string): Controller | undefined => ctx.overview?.thisDevice.controllers.find(item => item.id === id);

  async function removeController(controller: Controller): Promise<void> {
    try {
      await desktop.removePeer(controller.id);
      store.forget(controller.id);
    } catch (error) {
      host.fail(error);
    }
    await ctx.refresh();
  }

  // ---- Files and Terminal ----

  /** What the row of a sensitive permission shows for a device: the app's grant, a change on its way, or that it ended. */
  function sensitiveState(controller: Controller, id: SensitiveId): SensitiveState {
    const waiting = optimistic.get(`${controller.id}:${id}`);
    if (waiting) return waiting;
    const until = id === "shell" ? controller.shell?.until : controller.files?.until;
    const record = store.record(controller.id, id);
    if (until !== undefined) {
      return { on: true, until, kind: record?.end === until ? record.kind : undefined, files: filesOf(controller) };
    }
    const ended = record && typeof record.end === "number" && record.end <= Date.now() / 1000 + END_GRACE ? record.end : undefined;
    return { on: false, expiredAt: ended };
  }

  /** Gives a sensitive permission for `kind`, or a new end to one that is on. Files without a place opens its window first. */
  async function grant(controller: Controller, id: SensitiveId, kind: DurationKind, from: HTMLElement, again: boolean): Promise<void> {
    const minutes = minutesFor(kind);
    if (minutes === undefined) return;
    const key = `${controller.id}:${id}`;
    if (id === "files") {
      const config = filesOf(controller) ?? store.lastFiles();
      if (!config) {
        optimistic.set(key, { on: true, kind, busy: true });
        renderAll();
        chooseFiles(controller, from, kind, minutes, undefined, false);
        return;
      }
      optimistic.set(key, { on: true, kind, files: config, busy: true });
      renderAll();
      try {
        const granted = await desktop.grantFiles(controller.id, config.scope, config.folders, config.mode, minutes);
        store.granted(controller.id, id, granted.until, kind, again);
        endNotice(controller.id);
        store.setLastFiles(config);
        store.setLastKind(id, kind);
      } catch (error) {
        host.fail(error);
      }
    } else {
      optimistic.set(key, { on: true, kind, busy: true });
      renderAll();
      try {
        const granted = await desktop.grantShell(controller.id, minutes);
        if (granted) store.granted(controller.id, id, granted.until, kind, again);
        endNotice(controller.id);
        store.setLastKind(id, kind);
      } catch (error) {
        host.fail(error);
      }
    }
    optimistic.delete(key);
    await ctx.refresh();
  }

  /** Opens the window of Files to choose where, then grants for `minutes`. Closing it without a choice keeps Files as it was. */
  function chooseFiles(controller: Controller, from: HTMLElement, kind: DurationKind | undefined, minutes: number | null,
    initial: FilesConfig | undefined, again: boolean): void {
    const key = `${controller.id}:files`;
    fileGrants.open({ id: controller.id, name: controller.name }, from, {
      minutes, initial,
      onDone: config => {
        optimistic.delete(key);
        store.setLastFiles(config);
        if (kind) store.setLastKind("files", kind);
        store.granted(controller.id, "files", minutes === null ? "untilOff" : Math.floor(Date.now() / 1000) + minutes * 60, kind, again);
        endNotice(controller.id);
      },
      onCancel: () => {
        optimistic.delete(key);
        renderAll();
      },
    });
  }

  /** Takes a sensitive permission back now. Its sessions and transfers end. */
  async function revoke(controller: Controller, id: SensitiveId): Promise<void> {
    const key = `${controller.id}:${id}`;
    optimistic.set(key, { on: false, busy: true });
    renderAll();
    try {
      if (id === "shell") await desktop.revokeShell(controller.id);
      else await desktop.revokeFiles(controller.id);
      store.forget(controller.id, id);
    } catch (error) {
      host.fail(error);
    }
    optimistic.delete(key);
    await ctx.refresh();
  }

  const paused = (): boolean => ctx.overview !== undefined && controlPaused(ctx.overview, desktop.system.can.remoteLogin);
  const relation = (id: string): Relation => relationOf(ctx.overview?.devices.some(device => device.id === id) === true, controllerOf(id));
  const accessText = (controller: Controller): string => controller.connected ? t("connectedNow")
    : controller.lastAccess === null ? t("noAccessYet") : fill(t("lastAccess"), { age: elapsed(controller.lastAccess) });
  const mailboxWith = (id: string): MailboxWith => ({
    id, device: ctx.overview?.devices.some(device => device.id === id) === true, peer: controllerOf(id)?.permissions.mailbox === true,
  });

  /** Every page that shows permissions now, by its device, so a change on its way shows without waiting for the app. */
  const views = new Map<string, { draw(): void; show(focus?: SensitiveId): void }>();
  /** The rows of this device's Access tab, by device. */
  const rowRenders = new Map<string, () => void>();
  function renderAll(): void {
    for (const view of views.values()) view.draw();
    for (const render of rowRenders.values()) render();
  }

  function permissionsView(id: string, reveal: () => void, options: { title?: Message; fold?: boolean; apart?: boolean } = {}): PermissionsView {
    const rows = Object.fromEntries(sensitiveIds.map(kind => [kind, sensitiveRow(host, kind, {
      onSwitch: (on, input) => {
        const controller = controllerOf(id);
        if (!controller) return;
        if (on) void grant(controller, kind, store.lastKind(kind), input, false);
        else void revoke(controller, kind);
      },
      onDuration: (duration, from) => {
        const controller = controllerOf(id);
        if (controller) void grant(controller, kind, duration, from, true);
      },
      onFolders: kind === "files" ? from => {
        const controller = controllerOf(id);
        const until = controller?.files?.until;
        if (!controller || until === undefined) return;
        // New folders keep the end that Files has now.
        const minutes = until === "untilOff" ? null : Math.max(1, Math.ceil((until - Date.now() / 1000) / 60));
        chooseFiles(controller, from, undefined, minutes, filesOf(controller), true);
      } : undefined,
    })])) as Record<SensitiveId, SensitiveRow>;
    const panel = permissionsPanel(t, {
      title: options.title, fold: options.fold, sensitive: sensitiveGroup(t, sensitiveIds.map(kind => rows[kind])).root,
      onChange: level => {
        const controller = controllerOf(id);
        return controller && setPermissions(controller, level).catch(() => undefined);
      },
      onMessages: async () => {
        for (const kind of sensitiveIds) {
          const controller = controllerOf(id);
          if (controller && sensitiveState(controller, kind).on) await revoke(controller, kind);
        }
      },
      // A level without the mailbox deletes what waits for that device, so it asks first when something does.
      question: level => {
        const pending = mailboxOf({ peer: id })?.pending ?? 0;
        return controllerOf(id)?.permissions.mailbox && !levelAllows(level, "mailbox") && pending > 0
          ? { question: t("mailboxOffConfirm"), detail: fill(t("mailboxOffDetail"), { n: pending }) } : undefined;
      },
    });
    // With remote access off nobody comes in: what it controls here waits, dimmed, and the line leads to the way to turn it
    // on. What this device lends to one that it controls goes out over its own link, so those switches stay in use.
    const pausedText = h("span");
    const pausedGo = actionButton({ icon: "power", label: t("controllersPausedGo"), onClick: () => ctx.showAccess() });
    const pausedBox = collapse(notice({ icon: "lock-keyhole", text: pausedText, tone: "warning", class: "permissions-paused", action: pausedGo }));
    const root = h("div", { class: "permissions-view" }, pausedBox.root, panel.root);

    const removeText = h("p", { class: "setting-note" });
    const remove = actionButton({ icon: "user-minus", tone: "danger", label: t("removeAccess"), onClick: () => removeAsk.open(remove) });
    const removeAsk = confirmAsk(t("removeConfirm"), t("removeAccess"), () => {
      const controller = controllerOf(id);
      if (controller) void removeController(controller);
    }, () => {}, { icon: "user-minus" });

    let current: Controller | undefined;
    let mine = false;
    function draw(): void {
      if (!current) return;
      const overview = ctx.overview?.thisDevice;
      const on = sensitiveIds.filter(kind => sensitiveState(current!, kind).on);
      const waits = paused();
      for (const kind of sensitiveIds) rows[kind].set(sensitiveState(current, kind));
      panel.update({
        level: current.permissions.level, offered: registry().map(({ id: capability }) => capability), recommended: overview?.recommendedLevel ?? { kind: "paired" },
        sensitive: on.length > 0, sensitiveWords: sensitiveSummary(t, sensitiveIds.map(sensitiveLabel), on.map(sensitiveLabel)),
        paused: waits ? { lends: mine } : undefined,
      });
      pausedBox.set(waits);
      setText(pausedText, fill(t(mine ? "permsPausedMutual" : "permsPaused"), { name: current.name }));
      setText(removeText, fill(t(mine ? "removeAccessMutual" : canControl(current) ? "removeAccessControlled" : "removeAccessMessages"), { name: current.name }));
    }
    const view = {
      draw,
      show(focus?: SensitiveId): void {
        reveal();
        endNotice(id);
        if (focus) window.setTimeout(() => rows[focus]?.highlight(), 280);
      },
    };
    if (!options.apart) views.set(id, view);
    return {
      root,
      remove: h("div", { class: "permissions-remove" }, removeText, remove),
      update(controller, controls) {
        current = controller;
        mine = controls;
        draw();
      },
      dispose() {
        if (views.get(id) === view) views.delete(id);
      },
    };
  }

  function openPermissions(peer: string, focus?: SensitiveId): void {
    ctx.select(`r:${peer}`);
    views.get(peer)?.show(focus);
  }

  /** The end of a mark in a row, as it follows the name: `no limit`, `until 18:00`. */
  function markWhen(until: FilesUntil): string {
    const when = untilText(t, host.language(), until);
    return when.charAt(0).toLocaleLowerCase(host.language()) + when.slice(1);
  }

  /** The words of a mark: what it is, until when, and since when this device gave it, when it knows. */
  function markTip(controller: Controller, id: SensitiveId, words: string): string {
    const since = store.record(controller.id, id)?.since;
    if (since === undefined) return words;
    const time = formatClock(since, host.language());
    return `${words}. ${fill(t(isToday(since) ? "sensSinceToday" : "sensSinceDay"), { time })}`;
  }

  /** One line for a device that can come in: when it did, what sensitive it has, and the name of what it may do. It leads to its page. */
  function controllerRow(controller: Controller): Row<Controller> {
    let current = controller;
    const detail = h("span", { class: "setting-note" });
    const marks = sensitiveIds.map(id => {
      const words = h("span", { class: "mark-words" });
      const mark = tip({ class: "sensitive-mark", attributes: { "data-sensitive": id } }, icon(sensitiveIcon(id)), words);
      return { id, words, mark };
    });
    const level = h("span", { class: "controller-level" });
    const root = h("button", { type: "button", class: "device-row controller-row" },
      kindIcon(controller.kind), h("span", { class: "device-row-text" }, oneLine(h("strong", {}, controller.name)), detail),
      h("span", { class: "sensitive-marks" }, ...marks.map(({ mark }) => mark)), level, icon("chevron-right"));
    root.addEventListener("click", () => openPermissions(current.id));
    function render(): void {
      const states = marks.map(entry => ({ ...entry, state: sensitiveState(current, entry.id) }));
      fadeText(detail, paused() ? t("eachNotNow") : accessText(current));
      fadeText(level, t(levelName(current.permissions.level, ctx.overview?.thisDevice.recommendedLevel, states.some(({ state }) => state.on))));
      for (const { id, words, mark, state } of states) {
        const on = state.on && state.until !== undefined;
        setHidden(mark, !on);
        if (!on) continue;
        const label = `${t(sensitiveLabel(id))} · ${markWhen(state.until!)}`;
        fadeText(words, label);
        ctx.setTip(mark, markTip(current, id, label));
      }
    }
    rowRenders.set(controller.id, render);
    return {
      root,
      update(next) {
        current = next;
        rowRenders.set(next.id, render);
        render();
      },
      dispose() {
        rowRenders.delete(current.id);
      },
    };
  }

  /**
   * Notes the grants the app holds now. A grant that is gone after its end ended by itself: the bell tells it once,
   * and its row says so until it is given again. A grant that went before its end was taken back, so it is forgotten.
   * A device has one notice, which names every permission that ended and goes when one of them is given again.
   */
  const noticeRoute = (peer: string) => `permissions:${peer}`;
  const endNotice = (peer: string) => void desktop.dismissNotificationRoute(noticeRoute(peer), "info").catch(() => undefined);
  function trackGrants(controllers: Controller[]): void {
    const now = Date.now() / 1000;
    const known = new Set(controllers.map(({ id }) => id));
    for (const peer of store.peers()) {
      if (known.has(peer)) continue;
      store.forget(peer);
      endNotice(peer);
    }
    let soonest: number | undefined;
    for (const controller of controllers) {
      const ended: SensitiveId[] = [];
      let news = false;
      for (const id of sensitiveIds) {
        const until = id === "shell" ? controller.shell?.until : controller.files?.until;
        if (until !== undefined) {
          if (store.record(controller.id, id)?.told) endNotice(controller.id);
          store.seen(controller.id, id, until);
          if (typeof until === "number" && until > now) soonest = Math.min(soonest ?? until, until);
          continue;
        }
        const record = store.record(controller.id, id);
        if (!record) continue;
        if (typeof record.end !== "number" || record.end > now + END_GRACE || now - record.end > ENDED_KEEP) {
          store.forget(controller.id, id);
          continue;
        }
        if (optimistic.has(`${controller.id}:${id}`)) continue;
        ended.push(id);
        if (record.told) continue;
        store.told(controller.id, id);
        news = true;
      }
      if (news) {
        const detail: Message = ended.length > 1 ? "permissionsExpiredBoth" : ended[0] === "shell" ? "permissionsExpiredShell" : "permissionsExpiredFiles";
        void desktop.recordNotification("info", "permissionsExpiredNotice", { device: controller.name, detail }, noticeRoute(controller.id)).catch(() => undefined);
      }
    }
    // The list reads again a moment after the next end, so a grant that ends goes off while the view shows it.
    if (soonest !== nextEnd) {
      nextEnd = soonest;
      window.clearTimeout(endTimer);
      if (soonest !== undefined) {
        endTimer = window.setTimeout(() => {
          nextEnd = undefined;
          void ctx.refresh();
        }, Math.min(2 ** 31 - 1, (soonest - now) * 1000 + 3000));
      }
    }
  }
  let endTimer: number | undefined;

  /** A change to the keys file that a shell may have made. It stays until the person dismisses it. */
  function warningRow(warning: WarningItem): Row<WarningItem> {
    let current = warning;
    const dismiss = ctx.iconButton(t("keysDismiss"), "x");
    dismiss.button.addEventListener("click", () => {
      void desktop.dismissKeysWarning(Number(current.id)).catch(error => host.fail(error)).then(() => ctx.refresh());
    });
    const text = h("span", { class: "setting-note" });
    return {
      root: h("div", { class: "device-row keys-warning", role: "alert" },
        icon("triangle-alert"), h("div", { class: "device-row-text" }, text), dismiss.root),
      update(next) {
        current = next;
        setText(text, `${fill(t("keysChanged"), { name: next.name })} · ${formatMoment(next.time, host.language())}`);
      },
    };
  }
  return { setPermissions, controllerRow, warningRow, registry, trackGrants, permissionsView, openPermissions, removeController, controllerOf, relation, paused, accessText, mailboxWith, sensitive: store };
}
