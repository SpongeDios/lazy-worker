// What every sample shares: the address query that selects a sample state, and the version of the app.
import { isTauri } from "@tauri-apps/api/core";
import { version } from "../../../src-tauri/tauri.conf.json";

/** The pictures of the app name one version for ever (`scripts/picture-clock.mjs`), so a release alone does not age them. */
export const previewVersion = (typeof localStorage === "undefined" ? null : localStorage.getItem("lazy-worker-preview-version")) ?? version;
/** True in the app, false in a browser preview. */
export const native = isTauri();
/** The address query. A preview picks a sample state with it, such as `?remote=studio` or `?meetings=empty`. */
export const previewQuery = new URLSearchParams(location.search);
/** `?session-offset=<seconds>` makes every running time of a preview that much longer, to check long times. */
export const previewSessionOffset = Number(previewQuery.get("session-offset")) || 0;
