import { everyProvider, type HubShare, type RemoteDevice, desktop, lendsProvider, lendsProviders } from "../bridge/desktop";
import { anyIcon } from "../ui/cards";
import { disclosure, h, fill, setText } from "../ui/dom";
import { only, setHidden, fadeText } from "../ui/motion";
import { infoTip, settingRow, switchControl, textLink } from "../ui/ui";
import { joinNames } from "./level-words";
import type { DevicesContext } from "./device-context";

/** How often what is shared with an open device is read again, in milliseconds. It tells whether its connections are ready. */
const sharePoll = 3000;
/** How long after a change of what is shared it is read again, so the connections that opened show as ready. */
const shareSettle = 1600;
/** What this part gives the others (the type is written out so the parts do not depend on each other's inferred types). */
export type ShareApi = {
  watchShares: () => void;
  /** What this device lends to one that it controls. `mutual` says that the device has permissions here, which hold the internet and the providers. */
  lendSection: (device: RemoteDevice) => { root: HTMLElement; update(current: RemoteDevice, mutual: boolean): void; };
};

export function mountDeviceShare(ctx: DevicesContext): ShareApi {
  const { host, deviceList, showsTab, list, t } = ctx;

  /** The devices whose change of what is shared is on its way, with how many. */
  const savingShares = new Map<string, number>();
  let shareTicker: number | undefined;

  /** What is kept back, with nothing said for what is shared, so an equal choice compares equal. */
  function cleanShare(share: HubShare): HubShare {
    const clean: HubShare = {};
    if (share.noPassThrough) clean.noPassThrough = true;
    if (share.noProviders?.length) clean.noProviders = [...share.noProviders];
    if (share.noBridged?.length) clean.noBridged = [...share.noBridged];
    return clean;
  }

  /**
   * Saves what this Mac keeps back from a device. The row shows the change at once, and a failure puts it back and says
   * why. Keeping something back ends its connections there at once.
   */
  async function saveShare(id: string, next: HubShare): Promise<void> {
    const device = ctx.overview?.devices.find(item => item.id === id);
    if (!device) return;
    const share = cleanShare(next);
    if (JSON.stringify(cleanShare(device.share)) === JSON.stringify(share)) {
      ctx.render();
      return;
    }
    const before = device.share;
    device.share = share;
    savingShares.set(id, (savingShares.get(id) ?? 0) + 1);
    ctx.render();
    try {
      await desktop.setHubShare(id, share);
      // The internet and the providers of a device that also controls this one are part of its permissions.
      if (ctx.overview?.thisDevice.controllers.some(item => item.id === id)) void ctx.refresh();
    } catch (error) {
      const current = ctx.overview?.devices.find(item => item.id === id);
      if (current) current.share = before;
      host.fail(error);
    }
    const left = (savingShares.get(id) ?? 1) - 1;
    if (left > 0) savingShares.set(id, left);
    else savingShares.delete(id);
    ctx.render();
    void readShares();
    window.setTimeout(() => void readShares(), shareSettle);
  }

  /** Reads what is kept back from each device again, and how many connections wait there. A device that saves now keeps its choice. */
  async function readShares(): Promise<void> {
    if (!ctx.overview) return;
    void readPassThrough();
    try {
      const next = await desktop.getDevices();
      for (const device of ctx.overview.devices) {
        const fresh = next.devices.find(item => item.id === device.id);
        if (!fresh || savingShares.has(device.id)) continue;
        device.share = fresh.share;
        device.shareChannels = fresh.shareChannels;
        device.shareServices = fresh.shareServices;
      }
      ctx.render();
    } catch {
      // The tab keeps what it showed.
    }
  }

  /** Whether Pass-through is on here. Until it is read, it counts as on, so the row does not flash as off. */
  let passOn: boolean | undefined;
  async function readPassThrough(): Promise<void> {
    try {
      const on = (await desktop.getStatuses()).proxy.mode !== "off";
      if (on === passOn) return;
      passOn = on;
      ctx.render();
    } catch {
      // The row keeps what it showed.
    }
  }

  function watchingShares(): boolean {
    return !deviceList.closest("[hidden]") && (ctx.overview?.devices ?? []).some(device => showsTab(`r:${device.id}`, "permissions", "tools"));
  }

  /** Reads the shares while a device shows its permissions. */
  function watchShares(): void {
    if (!watchingShares()) {
      if (shareTicker !== undefined) window.clearInterval(shareTicker);
      shareTicker = undefined;
      return;
    }
    if (passOn === undefined) void readPassThrough();
    shareTicker ??= window.setInterval(() => {
      if (watchingShares()) void readShares();
      else watchShares();
    }, sharePoll);
  }

  /** One thing this device can lend: a provider, or a service bridged from another device. */
  type Lent = { id: string; kind: "provider" | "bridged"; name: string; icon: string; device?: string; keyless?: boolean; /** On here, so it can be lent. */ here: boolean; /** Lent to this device (not kept back). */ lent: boolean };

  /**
   * What this device lends to one that it controls: its internet and its providers, a switch each, and under them the
   * providers one by one, for a person who keeps one back. For a device that also has permissions here, those hold the
   * two switches, so only the list one by one shows. The device never connects here: this one opens the connections.
   */
  function lendSection(device: RemoteDevice) {
    let latest = device;
    const goTurnOn = (route: string) => textLink({ label: t("hubShareTurnOn"), onClick: () => host.openRoute(route) });
    /** A switch, or, while the thing is off on this device, that it is and the way to turn it on. */
    function end(label: string, route: string, change: (on: boolean) => void) {
      const toggle = switchControl({ attributes: { "aria-label": label } });
      toggle.input.addEventListener("change", () => change(toggle.input.checked));
      const off = h("span", { class: "share-off" }, h("span", { class: "setting-note" }, t("hubShareOffHere")), goTurnOn(route));
      return {
        root: h("div", { class: "device-end" }, toggle.root, off),
        set(on: boolean, here: boolean): void {
          toggle.input.checked = on;
          only([toggle.root, off], [here ? toggle.root : off]);
        },
      };
    }

    function keep(key: "noProviders" | "noBridged", value: string, lent: boolean): void {
      // With no provider lent, turning one on lends that one only.
      const before = key === "noProviders" && !lendsProviders(latest.share) ? ctx.providerServers.map(server => server.id) : latest.share[key] ?? [];
      const kept = before.filter(item => item !== value);
      if (!lent) kept.push(value);
      void saveShare(latest.id, { ...latest.share, [key]: kept });
    }

    const internet = end(t("capPassThroughName"), "tool:proxy", on => void saveShare(latest.id, { ...latest.share, noPassThrough: !on }));
    const providers = end(t("capProvidersName"), "tool:proxy", on => void saveShare(latest.id, { ...latest.share, noProviders: on ? [] : [everyProvider] }));
    const providersNote = h("span", { class: "setting-note" });
    const status = h("span", { class: "device-state share-status", role: "status" });
    const tip = infoTip({ text: t("hubShareTip") });
    const both = h("div", {},
      h("div", { class: "permissions-count" }, h("span", { class: "share-title" }, t("lendTitle"), tip), status),
      settingRow({ icon: "globe", label: t("capPassThroughName"), note: t("lendInternetNote"), control: internet.root }),
      settingRow({ icon: "server", label: t("capProvidersName"), note: providersNote, control: providers.root }));

    const rows = h("div", { class: "device-rows" });
    const lentList = list<Lent>(rows, item => JSON.stringify([host.language(), item.kind, item.name, item.icon, item.device, item.keyless]), item => {
      const control = end(item.name, item.kind === "provider" ? `provider:${item.id}` : "tool:proxy", on => keep(item.kind === "provider" ? "noProviders" : "noBridged", item.id, on));
      const note = item.kind === "provider" ? t(item.keyless ? "hubShareProviderLocalNote" : "hubShareProviderNote") : fill(t("hubShareFromDevice"), { device: item.device ?? "" });
      const root = h("label", { class: "device-row share-row" },
        h("span", { class: "action-icon" }, anyIcon(item.icon)),
        h("div", { class: "device-row-text" }, h("strong", {}, item.name), h("span", { class: "setting-note" }, note)), control.root);
      return {
        root,
        update(current: Lent): void {
          root.toggleAttribute("data-off", !current.here);
          control.set(current.lent, current.here);
        },
      };
    });
    const eachCount = h("span", { class: "setting-note" });
    const eachName = h("strong");
    const each = disclosure({ label: [h("span", { class: "permission-fold-words" }, eachName, eachCount)] }, rows);
    const eachBox = h("div", { class: "permission-fold" }, each.trigger, each.root);

    return {
      root: h("section", { class: "lend-section" }, both, eachBox),
      update(current: RemoteDevice, mutual: boolean): void {
        latest = current;
        const share = current.share;
        const on = ctx.providerServers.filter(server => server.on);
        internet.set(!share.noPassThrough, passOn !== false);
        providers.set(lendsProviders(share), on.length > 0);
        setText(providersNote, on.length ? fill(t("lendProvidersNote"), { names: joinNames(t, on.map(server => server.name)) }) : t("lendProvidersNone"));
        setHidden(both, mutual);
        // Without the heading above it, the list says by itself what it holds.
        setText(eachName, t(mutual ? "lendChooseMutual" : "lendChoose"));
        const items: Lent[] = [
          ...ctx.providerServers.map(server => ({ ...server, kind: "provider" as const, here: server.on, lent: lendsProvider(share, server.id) })),
          // What comes from another device goes with the internet and the providers of this one.
          ...(current.shareBridged ?? []).filter(choice => choice.title === null ? !share.noPassThrough : lendsProviders(share)).map(choice => ({
            id: choice.name, kind: "bridged" as const, name: choice.title ?? t("hubSharePassThrough"), icon: choice.icon, device: choice.device, here: true, lent: !share.noBridged?.includes(choice.name),
          })),
        ];
        lentList.sync(items);
        // One provider says nothing that its switch above does not, unless it is the one kept back.
        setHidden(eachBox, !(items.length > 1 || (lendsProviders(share) && items.some(item => !item.lent))));
        fadeText(eachCount, fill(t("lendChooseCount"), { n: items.filter(item => item.lent && item.here).length, m: items.length }));
        const shared = current.shareServices > 0;
        const ready = shared && current.online === true && current.shareChannels > 0;
        // Nothing lent means nothing to connect, so the state stays quiet.
        setHidden(status, !shared);
        status.toggleAttribute("data-on", ready);
        status.toggleAttribute("data-warning", !ready && shared && current.online === true);
        fadeText(status, current.online === false ? t("hubShareOffline") : ready ? t("hubShareConnected") : t("hubShareConnecting"));
      },
    };
  }
  return { watchShares, lendSection };
}
