/** The pages that present the app and say how to use it. People write them, so nothing keeps them true by itself. */
const pages = [
  { name: "README.md", holds: file => file === "README.md" },
  { name: "docs/user-guide.md", holds: file => file === "docs/user-guide.md" },
  { name: "site/", holds: file => file.startsWith("site/") },
];

/**
 * The pages that nobody touched since the last release although What's new did, from the files that changed between the two.
 * A release stops on them until a person reads them and says that they are still true (`--pages-checked`).
 */
export function pagesToRead(changed) {
  if (!changed.includes("src/app/changelog.ts")) return [];
  return pages.filter(page => !changed.some(page.holds)).map(page => page.name);
}
