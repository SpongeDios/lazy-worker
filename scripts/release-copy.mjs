// The copy of the repository where a release builds: a worktree in the cache of this Mac, on the commit that is released. The
// checkout stays free meanwhile, with its changes, and only takes the version commit.

import { execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { cache, versionFiles } from "./source-state.mjs";

const variable = "LAZY_WORKER_RELEASE_CHECKOUT";
const git = (cwd, ...args) => execFileSync("git", args, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();

/** The checkout that started this release, when this process is the one that runs in the copy. */
export const checkoutOfCopy = () => process.env[variable];

/** Files with changes that no commit has. */
const changes = (checkout, ...files) => git(checkout, "status", "--porcelain", "--", ...files);

/** Puts the last commit of `root` in the copy, with its dependencies, and returns the folder. */
export function prepareCopy(root, copy = path.join(cache, "release-source")) {
  git(root, "worktree", "prune");
  const commit = git(root, "rev-parse", "HEAD");
  if (fs.existsSync(path.join(copy, ".git"))) {
    // Only the files that differ are written, so cargo compiles only what changed.
    git(copy, "checkout", "--quiet", "--force", "--detach", commit);
  } else {
    fs.mkdirSync(path.dirname(copy), { recursive: true });
    git(root, "worktree", "add", "--quiet", "--detach", copy, commit);
  }
  const names = path.join(copy, ".release.local.json");
  fs.rmSync(names, { force: true });
  if (fs.existsSync(path.join(root, ".release.local.json"))) fs.symlinkSync(path.join(root, ".release.local.json"), names);
  return copy;
}

/** Installs the dependencies of the copy when they are not the ones of its lock file. */
function installDependencies(copy) {
  const mark = path.join(copy, "node_modules/.lazy-worker-lock");
  const lock = JSON.parse(fs.readFileSync(path.join(copy, "package-lock.json"), "utf8"));
  // Its own version changes in each release and says nothing about them.
  delete lock.version;
  delete lock.packages[""].version;
  const key = createHash("sha256").update(JSON.stringify(lock)).digest("hex");
  if (fs.existsSync(mark) && fs.readFileSync(mark, "utf8") === key) return;
  execFileSync("npm", ["ci", "--no-audit", "--no-fund"], { cwd: copy, stdio: ["ignore", "ignore", "inherit"] });
  fs.writeFileSync(mark, key);
}

/** Two releases would build in the same folders. */
function takeTurn() {
  const lock = path.join(cache, "release.pid");
  const other = fs.existsSync(lock) && Number(fs.readFileSync(lock, "utf8"));
  if (other) {
    let alive = true;
    try { process.kill(other, 0); } catch { alive = false; }
    if (alive) throw new Error(`another release is running (process ${other}).`);
  }
  fs.mkdirSync(cache, { recursive: true });
  fs.writeFileSync(lock, String(process.pid));
  process.on("exit", () => fs.rmSync(lock, { force: true }));
}

/** Runs this release in the copy, with the scripts of its commit, and returns its exit code. */
export async function runInCopy({ root, args, dryRun }) {
  if (!dryRun) {
    const branch = git(root, "rev-parse", "--abbrev-ref", "HEAD");
    if (branch !== "main") throw new Error(`releases come from main, and this is ${branch}.`);
    git(root, "fetch", "--quiet", "origin", "main");
    if (git(root, "rev-list", "--count", "HEAD..origin/main") !== "0") throw new Error("main is behind origin/main. Pull first.");
    const held = changes(root, ...versionFiles.map(([file]) => file));
    if (held) throw new Error(`these files take the new version, and they have changes:\n${held}\nCommit or stash them first.`);
  }
  if (changes(root)) console.log("Note: the changes that have no commit stay out of this release.");
  takeTurn();
  const copy = prepareCopy(root);
  installDependencies(copy);
  console.log(`Building ${git(copy, "log", "-1", "--format=%h %s")}\nin ${copy}. This checkout is free meanwhile.`);
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [path.join(copy, "scripts/release.mjs"), ...args],
      { cwd: copy, env: { ...process.env, [variable]: root }, stdio: "inherit" });
    // The one in the copy ends what it started. This one only waits for it.
    for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) {
      process.removeAllListeners(signal);
      process.on(signal, () => child.kill(signal));
    }
    child.on("error", reject);
    child.on("exit", code => resolve(code ?? 1));
  });
}

/** Moves main in the checkout to the version commit of the copy. Its changes stay as they are. */
export function takeVersionCommit({ root, checkout }) {
  const commit = git(root, "rev-parse", "HEAD");
  try {
    if (git(checkout, "rev-parse", "--abbrev-ref", "HEAD") !== "main") throw new Error("it is not on main any more");
    git(checkout, "merge", "--quiet", "--ff-only", commit);
  } catch (error) {
    throw new Error(`the checkout could not take the version commit: ${error.stderr?.trim() || error.message}. Nothing was built. Run the release again.`);
  }
}
