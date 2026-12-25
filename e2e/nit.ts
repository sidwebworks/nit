// A debug nit of the test's own, and the repositories it reviews. Nothing here touches your nit,
// your keychain, your GitHub sign-in or your git config: every folder is a new temporary one.

import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";

const NIT = resolve(import.meta.dirname, "../crates/target/debug/nit");

/** Git with no config of yours, so commits read the same on every machine. */
const GIT_ENV = {
  GIT_CONFIG_GLOBAL: "/dev/null",
  GIT_CONFIG_NOSYSTEM: "1",
  GIT_AUTHOR_NAME: "Ann",
  GIT_AUTHOR_EMAIL: "ann@example.com",
  GIT_COMMITTER_NAME: "Ann",
  GIT_COMMITTER_EMAIL: "ann@example.com",
};

function freePort(): Promise<number> {
  return new Promise((done, fail) => {
    const server = createServer();
    server.once("error", fail);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      server.close(() => done(typeof address === "object" && address ? address.port : 0));
    });
  });
}

export interface Nit {
  /** Where the page is: http://nit.localhost:<port>. */
  url: string;
  /** The folder its config.toml is in, so a test can make it read-only. */
  configDir: string;
  /** The first folder on its PATH, so a test can put a program there. */
  binDir: string;
  /**
   * Opens a review of `repo` against `base` (main) and returns the link that signs a browser in
   * and lands on it: it works once, within two minutes.
   */
  review(repo: Repo, base?: string): string;
  stop(): void;
}

/** A nit on a free port, with its own data, settings and keychain, talking to `github`. */
export async function startNit(github: string): Promise<Nit> {
  const home = mkdtempSync(join(tmpdir(), "nit-e2e-"));
  const config = join(home, "config");
  const bin = join(home, "bin");
  mkdirSync(join(config, "nit"), { recursive: true });
  mkdirSync(bin);
  writeFileSync(
    join(config, "nit/config.toml"),
    [
      "[appearance]",
      "menu-bar = false",
      "[notifications]",
      "enabled = false",
      "[github]",
      "poll-seconds = 0",
      "[ai]",
      "start-language-servers = false",
      "fetch-sources = false",
      "",
    ].join("\n"),
  );
  // nit reads the GitHub token from gh: this one hands out a token only the fake GitHub takes.
  writeFileSync(join(bin, "gh"), "#!/bin/sh\necho e2e-token\n");
  chmodSync(join(bin, "gh"), 0o755);

  const port = await freePort();
  const env = {
    HOME: home,
    PATH: `${bin}:/usr/bin:/bin:/usr/sbin:/sbin`,
    TMPDIR: tmpdir(),
    ...GIT_ENV,
    NIT_PORT: String(port),
    NIT_DATA_DIR: join(home, "data"),
    NIT_KEYCHAIN_DIR: join(home, "keychain"),
    XDG_CONFIG_HOME: config,
    GH_CONFIG_DIR: join(home, "gh"),
    NIT_TEST_GITHUB: github,
    NIT_NO_OPEN: "1",
    NIT_NO_UPDATE_CHECK: "1",
  };
  const nit = (cwd: string, args: string[]) =>
    execFileSync(NIT, args, { cwd, env, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });

  return {
    url: `http://nit.localhost:${port}`,
    configDir: join(config, "nit"),
    binDir: bin,
    review(repo, base = "main") {
      const said = nit(repo.dir, [base]);
      const link = said.match(/http:\/\/\S+\/auth\/\S+/)?.[0];
      if (!link) throw new Error(`nit opened no review:\n${said}`);
      return link;
    },
    stop() {
      try {
        nit(home, ["stop"]);
      } finally {
        rmSync(home, { recursive: true, force: true });
      }
    },
  };
}

export interface Repo {
  dir: string;
  /** Its name on GitHub: `acme/<a name of its own>`. */
  name: string;
  /** Writes these files (path → text) and commits them on the branch checked out. */
  commit(files: Record<string, string>, message?: string): string;
  /** Writes these files without committing them. */
  write(files: Record<string, string>): void;
  git(...args: string[]): string;
  remove(): void;
}

/**
 * A repository whose origin is a new one under github.com/acme: `main` holds `base`, and `feat`,
 * checked out, holds `feat` on top of it.
 */
export function makeRepo(base: Record<string, string>, feat: Record<string, string>): Repo {
  const dir = mkdtempSync(join(tmpdir(), "nit-e2e-repo-"));
  const git = (...args: string[]) =>
    execFileSync("git", args, { cwd: dir, env: { ...process.env, ...GIT_ENV }, encoding: "utf8" }).trim();
  const write = (files: Record<string, string>) => {
    for (const [path, text] of Object.entries(files)) {
      mkdirSync(dirname(join(dir, path)), { recursive: true });
      writeFileSync(join(dir, path), text);
    }
  };
  const commit = (files: Record<string, string>, message = "Change") => {
    write(files);
    git("add", "-A");
    git("commit", "-q", "-m", message);
    return git("rev-parse", "HEAD");
  };
  git("init", "-q", "-b", "main");
  // A name of its own: nit keeps what you did in a review (viewed marks, drafts) by repository.
  const name = `acme/${dir.split("-").pop()}`;
  git("remote", "add", "origin", `https://github.com/${name}.git`);
  commit(base, "Base");
  // Pushed, as main is: nit fetches nothing it already has.
  git("update-ref", "refs/remotes/origin/main", "HEAD");
  git("checkout", "-q", "-b", "feat");
  commit(feat, "Feature");
  return { dir, name, commit, write, git, remove: () => rmSync(dir, { recursive: true, force: true }) };
}
