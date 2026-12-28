import { defaultLauncherShortcut, desktop, type LauncherShortcut, type LauncherShortcutStatus } from "../bridge/desktop";
import type { Message } from "../i18n/messages";
import { h, setAttribute, setDisabled, setText } from "../ui/dom";
import { setHidden } from "../ui/motion";
import { formatShortcut, heldModifierParts, isModifierKey, shortcutFromEvent, shortcutParts } from "../ui/shortcut";
import type { SettingsHost } from "./settings";

export type ShortcutKey = "launcherShortcut" | "whiteboardShortcut";

/** The launcher also mirrors its field in onboarding. Each action owns its recording and registration status. */
export function mountShortcutRecorder(host: SettingsHost, key: ShortcutKey, choose: (key: ShortcutKey, value: LauncherShortcut) => void) {
  const isBoard = key === "whiteboardShortcut";
  const name = isBoard ? "whiteboard" : "launcher";
  const getStatus = isBoard ? desktop.getWhiteboardStatus : desktop.getLauncherStatus;
  const onFired = isBoard ? desktop.onWhiteboardHotkeyFired : desktop.onLauncherHotkeyFired;
  const enabled = document.getElementById(`${name}-enabled`) as HTMLInputElement;
  const fields = [...document.querySelectorAll<HTMLElement>(`[data-${name}-field]`)];
  const buttons = [...document.querySelectorAll<HTMLButtonElement>(`[data-${name}-shortcut]`)];
  const clearButtons = [...document.querySelectorAll<HTMLButtonElement>(`[data-${name}-clear]`)];
  const presetLists = [...document.querySelectorAll<HTMLElement>(`[data-${name}-presets]`)];
  const statusNotes = [...document.querySelectorAll<HTMLElement>(`[data-${name}-status]`)];
  let recordingShortcutButton: HTMLButtonElement | undefined;
  let heldModifiers: string[] = [];
  let status: LauncherShortcutStatus | undefined;
  let shortcutError: Message | undefined;
  let shortcutVerified = false;
  const drawn = new WeakMap<HTMLElement, string>();

  /**
   * Builds what is inside `box` only when `content` says something else. The app draws again every few seconds, and new nodes
   * each time would take the keyboard from a suggested shortcut and move a page that is scrolled to its end.
   */
  function draw(box: HTMLElement, content: unknown, build: () => HTMLElement[]): void {
    const signature = JSON.stringify(content);
    if (drawn.get(box) === signature) return;
    drawn.set(box, signature);
    box.replaceChildren(...build());
  }

  function sameShortcut(a: LauncherShortcut, b: LauncherShortcut): boolean {
    return a.alt === b.alt && a.cmd === b.cmd && a.ctrl === b.ctrl && a.shift === b.shift && a.key.toLowerCase() === b.key.toLowerCase();
  }

  function render(): void {
    const shortcut = host.preferences()[key];
    const loaded = host.loaded();
    const spaceWord = host.translate("launcherSpaceKey");
    const parts = shortcutParts(shortcut, spaceWord);
    const formatted = formatShortcut(shortcut, spaceWord);
    const hasKey = parts.length > 0;
    // Where a shortcut starts off, a choice of keys turns it on.
    const controlsDisabled = !loaded || (!shortcut.enabled && defaultLauncherShortcut.enabled);
    enabled.checked = shortcut.enabled;
    setDisabled(enabled, !loaded);
    for (const button of buttons) setDisabled(button, controlsDisabled);
    // Show keycaps when a key is saved and either the switch is off (dimmed in place) or cleanly registered.
    const showAssignedKey = hasKey && (
      !shortcut.enabled
      || status === undefined
      || (status.registered && status.conflict === undefined)
    );

    for (const field of fields) {
      const button = field.querySelector<HTMLButtonElement>(`[data-${name}-shortcut]`);
      const clearBtn = field.querySelector<HTMLButtonElement>(`[data-${name}-clear]`);
      const active = button !== null && recordingShortcutButton === button;
      field.dataset.recording = String(active);
      if (controlsDisabled) field.dataset.disabled = "true";
      else delete field.dataset.disabled;

      if (button) {
        const caps = (glyphs: string[]): HTMLElement[] => glyphs.map(glyph => h("kbd", { class: "shortcut-kbd" }, glyph));
        const words = (look: string, text: string): void => draw(button, [look, text], () => [h("span", { class: look }, text)]);
        if (active && heldModifiers.length > 0) {
          draw(button, ["held", heldModifiers], () => [...caps(heldModifiers), h("span", { class: "shortcut-ellipsis" }, "…")]);
        } else if (active) words("shortcut-listening", host.translate("launcherShortcutPress"));
        else if (showAssignedKey) draw(button, ["keys", parts], () => caps(parts));
        else words("shortcut-placeholder", host.translate("launcherShortcutSet"));
        button.title = host.translate("launcherShortcutClickHint");
        setAttribute(button, "aria-label", showAssignedKey ? formatted : host.translate("launcherShortcutSet"));
      }

      if (clearBtn) {
        const canClear = shortcut.enabled && showAssignedKey && !active;
        setHidden(clearBtn, !canClear);
        setDisabled(clearBtn, controlsDisabled);
        const clearLabel = host.translate("launcherShortcutClear");
        clearBtn.title = clearLabel;
        setAttribute(clearBtn, "aria-label", clearLabel);
      }
    }

    // Suggested base presets stay in place even when toggled off so toggling never jumps the layout.
    const presets = status?.presets ?? [];
    for (const container of presetLists) {
      if (controlsDisabled) container.dataset.disabled = "true";
      else delete container.dataset.disabled;
      const rows = presets.map(entry => ({
        shortcut: entry.shortcut,
        label: formatShortcut(entry.shortcut, spaceWord),
        selected: shortcut.enabled && showAssignedKey && sameShortcut(entry.shortcut, shortcut),
        conflicted: entry.conflict !== undefined,
        tag: entry.conflict === "system"
          ? host.translate("launcherConflictTag")
          : entry.conflict === "inUse"
            ? host.translate("launcherConflictInUseTag")
            : undefined,
      }));
      const title = host.translate("launcherSuggestedLabel");
      draw(container, [title, controlsDisabled, rows], () => rows.length === 0 ? [] : [
        h("span", { class: "shortcut-presets-label" }, title),
        ...rows.map(row => {
          const btn = h(
            "button",
            {
              type: "button",
              class: "shortcut-preset",
              "aria-pressed": String(row.selected),
              ...(row.conflicted ? { "data-conflict": "true" } : {}),
              disabled: controlsDisabled,
            },
            h("span", {}, row.label),
            row.tag ? h("span", { class: "shortcut-preset-tag" }, row.tag) : undefined,
          );
          btn.addEventListener("click", () => {
            stopShortcutRecording();
            shortcutError = undefined;
            shortcutVerified = false;
            applyShortcut({ ...row.shortcut, enabled: true });
          });
          return btn;
        }),
      ]);
    }

    // Inline status / conflict / verification message with reserved height so toggling never jumps.
    let statusText = "";
    let statusTone: "warning" | "ok" | "" = "";
    if (recordingShortcutButton) {
      statusText = host.translate("launcherShortcutRecordingHint");
    } else if (shortcutError) {
      statusText = host.translate(shortcutError);
      statusTone = "warning";
    } else if (!shortcut.enabled) {
      statusText = host.translate(isBoard ? "whiteboardShortcutOffHint" : "launcherShortcutOffHint");
    } else if (status?.conflict === "system") {
      statusText = host.translate("launcherConflictSystem").replace("{shortcut}", formatted);
      statusTone = "warning";
    } else if (status?.conflict === "inUse") {
      statusText = host.translate("launcherConflictApp").replace("{shortcut}", formatted);
      statusTone = "warning";
    } else if (status?.conflict === "unavailable") {
      statusText = host.translate("shortcutUnavailable");
      statusTone = "warning";
    } else if (shortcutVerified && showAssignedKey) {
      statusText = host.translate(isBoard ? "whiteboardShortcutVerified" : "launcherShortcutVerified").replace("{shortcut}", formatted);
      statusTone = "ok";
    } else if (loaded && showAssignedKey) {
      statusText = host.translate("launcherShortcutTestHint").replace("{shortcut}", formatted);
    } else if (loaded && status !== undefined) {
      statusText = host.translate("launcherShortcutEmptyHint");
    }

    for (const note of statusNotes) {
      setText(note, statusText);
      if (statusTone) note.dataset.tone = statusTone;
      else note.removeAttribute("data-tone");
      if (controlsDisabled && !statusTone) note.dataset.disabled = "true";
      else delete note.dataset.disabled;
    }
  }

  async function refresh(): Promise<void> {
    if (host.remote) return;
    try {
      status = await getStatus();
      render();
    } catch {
      // Keep last known status.
    }
  }

  if (!host.remote) {
    void onFired(() => {
      shortcutError = undefined;
      shortcutVerified = true;
      render();
    }).catch(() => {});
  }

  function clearShortcut(): void {
    stopShortcutRecording();
    applyShortcut({
      enabled: host.preferences()[key].enabled,
      alt: false,
      cmd: false,
      ctrl: false,
      shift: false,
      key: "",
    });
  }

  function onRecorderKeyDown(event: KeyboardEvent): void {
    if (!recordingShortcutButton) return;
    event.preventDefault();
    event.stopPropagation();
    if (event.key === "Escape") {
      stopShortcutRecording();
      return;
    }
    if ((event.key === "Backspace" || event.key === "Delete") && !event.altKey && !event.metaKey && !event.ctrlKey) {
      clearShortcut();
      return;
    }
    if (isModifierKey(event.code)) {
      heldModifiers = heldModifierParts(event);
      render();
      return;
    }
    const captured = shortcutFromEvent(event);
    if (!captured) {
      shortcutError = "shortcutInvalid";
      heldModifiers = [];
      stopShortcutRecording();
      return;
    }
    stopShortcutRecording();
    applyShortcut({ ...captured, enabled: true });
    render();
  }

  function onRecorderKeyUp(event: KeyboardEvent): void {
    if (!recordingShortcutButton) return;
    heldModifiers = heldModifierParts(event);
    render();
  }

  function onRecorderPointerDown(event: PointerEvent): void {
    if (!recordingShortcutButton) return;
    const target = event.target as HTMLElement | null;
    if (target?.closest(`[data-${name}-field]`)) return;
    stopShortcutRecording();
  }

  function startShortcutRecording(button: HTMLButtonElement): void {
    if (button.disabled) return;
    if (recordingShortcutButton === button) {
      stopShortcutRecording();
      return;
    }
    recordingShortcutButton = button;
    heldModifiers = [];
    shortcutError = undefined;
    window.addEventListener("keydown", onRecorderKeyDown, true);
    window.addEventListener("keyup", onRecorderKeyUp, true);
    window.addEventListener("pointerdown", onRecorderPointerDown, true);
    render();
    button.focus();
  }

  function stopShortcutRecording(): void {
    if (!recordingShortcutButton) return;
    recordingShortcutButton = undefined;
    heldModifiers = [];
    window.removeEventListener("keydown", onRecorderKeyDown, true);
    window.removeEventListener("keyup", onRecorderKeyUp, true);
    window.removeEventListener("pointerdown", onRecorderPointerDown, true);
    render();
  }

  function applyShortcut(next: LauncherShortcut): void {
    shortcutError = undefined;
    shortcutVerified = false;
    const other = host.preferences()[isBoard ? "launcherShortcut" : "whiteboardShortcut"];
    if (next.enabled && next.key && other.enabled && sameShortcut(next, other)) {
      shortcutError = "shortcutAlreadyAssigned";
      render();
      return;
    }
    choose(key, next);
  }

  enabled.addEventListener("change", () => {
    stopShortcutRecording();
    applyShortcut({ ...host.preferences()[key], enabled: enabled.checked });
  });

  for (const button of buttons) {
    button.addEventListener("click", event => {
      event.stopPropagation();
      startShortcutRecording(button);
    });
  }

  for (const clearBtn of clearButtons) {
    clearBtn.addEventListener("click", event => {
      event.stopPropagation();
      clearShortcut();
    });
  }

  return {
    refresh,
    render,
    result(message?: Message) {
      shortcutError = message;
      shortcutVerified = false;
      render();
    },
  };
}
