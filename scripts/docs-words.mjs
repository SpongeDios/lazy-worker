// The bold words of the guides that are not of the app, for `docs.test.mjs`. A word that no guide uses any more fails the
// test too, so this list never hides an old name of a control.

/** Places and words of macOS, Windows and Ubuntu. */
const ofMac = ["Remote Login", "Allow full disk access for remote users", "Full Disk Access", "Screen & System Audio Recording",
  "Security & Privacy", "System Preferences"];
const ofWindows = ["Apps", "Installed apps", "More info", "Smart App Control"];
const ofUbuntu = ["Remote Desktop", "Allow Remote Interaction", "Remember This Selection"];
const processors = ["x64", "ARM64"];

/** Keys, and the signs that a button or a badge shows. */
const keys = ["A", "E", "G", "V", "?", "+", "−", "Backspace", "Enter", "Esc", "F1–F12", "Option", "Return", "Shift+Enter", "Shift+Tab", "Tab",
  "↵", "⌘1 / ⌘2 / ⌘3", "⌘O", "⌘R", "⌘Return", "⌘Z", "⌘⇧Z", "⌥Space", "⌥⇧D", "⌥⇧H", "⌥⇧X"];
const signs = ["i", "×", "…", "⋯", "···", "aa | Aa"];

export const notInterface = {
  "README.md": [...ofWindows, ...processors, "Open With…", "App Center", "About This Mac", "System Details", "System type", "Windows Security",
    // Emphasis, and the parts of the page itself.
    "one calm, native macOS workspace", "AI coding tools", "App & browser control", "Meeting tools", "Working across two Macs", "XChaCha20-Poly1305",
    "Download the installer", "Download the notarized installer", "Download the package",
    "A Mac controls", "A Windows device controls", "An Ubuntu device controls", "the other device needs its remote access on"],
  "docs/user-guide.md": [...ofMac, ...ofWindows, ...ofUbuntu, ...processors, ...keys, ...signs,
    "Control Panel", "Power Options", "Choose what closing the lid does", "Uninstall",
    // Values that change: names, counts, folders and files.
    "Claude", "OpenRouter", "Mail - iMac", "1/3", "×7", "37 of 512", "Documents, Downloads · can change files", "{device} · Offline",
    "Downloads/Lazy Worker/<device name>", "~/Lazy Worker", "report 2.pdf",
    // Openings of a paragraph.
    "On Ubuntu", "Boards and screen annotations"],
  "docs/install.md": ["Apps", "Installed apps", "More info"],
};
