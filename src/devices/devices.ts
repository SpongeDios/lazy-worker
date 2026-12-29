import "./devices.css";
import { createContext, type DevicesContext, type Host } from "./device-context";
import { mountDeviceUi } from "./device-ui";
import { mountDeviceNav } from "./device-nav";
import { mountDeviceLive } from "./device-live";
import { mountActionRows } from "./device-action-rows";
import { mountDeviceApps } from "./device-apps";
import { mountDeviceShare } from "./device-share";
import { mountRemoteDevice } from "./device-remote";
import { mountControllers } from "./device-controllers";
import { mountThisDevice } from "./device-this";
import { mountDeviceAccess } from "./device-access";
import { mountDeviceLeaving } from "./device-leaving";
import { mountConnectDevice } from "./device-connect";
import { mountAllowControl } from "./device-pairing";
import { mountDeviceCards } from "./device-cards";
import { mountDeviceUpdates } from "./device-updates";
import { mountDevicesView } from "./device-view";

/**
 * The Devices view: one context (`DevicesContext`) holds the state and what each part offers the others, and each part
 * mounts in turn. A part uses at once only what an earlier part gave it, and what a later part gives only inside a function.
 */
export function mountDevices(host: Host) {
  const ctx = createContext(host) as DevicesContext;
  Object.assign(ctx, mountDeviceUi(ctx));
  Object.assign(ctx, mountDeviceNav(ctx));
  Object.assign(ctx, mountDeviceLive(ctx));
  Object.assign(ctx, mountActionRows(ctx));
  Object.assign(ctx, mountDeviceApps(ctx));
  Object.assign(ctx, mountDeviceShare(ctx));
  Object.assign(ctx, mountControllers(ctx));
  Object.assign(ctx, mountRemoteDevice(ctx));
  Object.assign(ctx, mountThisDevice(ctx));
  Object.assign(ctx, mountDeviceAccess(ctx));
  Object.assign(ctx, mountDeviceLeaving(ctx));
  Object.assign(ctx, mountConnectDevice(ctx));
  Object.assign(ctx, mountAllowControl(ctx));
  Object.assign(ctx, mountDeviceCards(ctx));
  Object.assign(ctx, mountDeviceUpdates(ctx));
  const view = mountDevicesView(ctx);
  Object.assign(ctx, view);
  const { refresh, render, reset, readMailboxes } = view;
  /** Selects a paired device, or this device itself (`this`). */
  function showDevice(id: string): void {
    ctx.select(id === "this" ? "this" : `r:${id}`);
  }
  /** From AI apps, go straight to what this device lends to the chosen one, which is part of its permissions here. */
  function showShare(id: string): void {
    const device = ctx.overview?.devices.find(entry => entry.id === id);
    if (!device || device.refusal != null || ctx.overview?.leaving.some(entry => entry.id === id)) return;
    showDevice(id);
    ctx.detailHost.querySelector<HTMLButtonElement>('.device-pane[data-open] [data-tab="permissions"]')?.click();
  }
  /** Opens the page of a device on what it may do here, lit at `focus`. */
  function showPermissions(peer: string, focus?: "files" | "shell"): void {
    if (ctx.controllerOf(peer)) ctx.openPermissions(peer, focus);
    else void ctx.refresh().then(() => ctx.openPermissions(peer, focus));
  }
  return { refresh, render, reset, readMailboxes, showAccess: ctx.showAccess, showDevice, showShare, showPermissions };
}
