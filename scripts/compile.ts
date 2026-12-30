// Builds nit as one executable: `bun scripts/compile.ts [os-arch ...]`, e.g. darwin-arm64 (the
// default is this machine). Vite builds the page into dist/ui, cargo embeds it in the Rust
// binary (crates/nit), and each result is packed as dist/release/nit-<os>-<arch>.tar.gz with its
// .sha256. The name carries no version, so releases/latest/download/nit-<os>-<arch>.tar.gz always
// points at the newest. scripts/release.ts builds all four on a Mac and publishes them.
//
// On a Mac every target builds: Intel with Apple's own toolchain, Linux with cargo-zigbuild (Zig
// as the C compiler and linker; mise.toml's release:local task brings both). The Intel build uses
// x86-64-v3 (.cargo/config.toml), which Rosetta can't run, so on a Mac it is checked by its format
// only. On Linux, Linux builds in a container, as it always has.
import { mkdirSync, readFileSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { $ } from "bun";
import { build } from "vite";
import pkg from "../package.json" with { type: "json" };
import { notices } from "./notices";

export const TARGETS = ["darwin-arm64", "darwin-x64", "linux-arm64", "linux-x64"] as const;
export type Target = (typeof TARGETS)[number];

// install.sh and `nit update` (crates/nit/src/app/release.rs) spell these by hand; a test there
// reads this file to keep them in step.
/** Where releases are published, on GitHub. */
export const REPO = "sidwebworks/nit";
/** A target's archive on a release. */
export const assetName = (target: Target) => `nit-${target}.tar.gz`;

const root = join(import.meta.dir, "..");
const crates = join(root, "crates");
export const out = join(root, "dist/release");
export const host = `${process.platform}-${process.arch}`;

export const TRIPLES: Record<Target, string> = {
  "darwin-arm64": "aarch64-apple-darwin",
  "darwin-x64": "x86_64-apple-darwin",
  "linux-arm64": "aarch64-unknown-linux-musl",
  "linux-x64": "x86_64-unknown-linux-musl",
};

/** nit Pro's build-time settings (crates/nit-app/src/license.rs), passed on to every build. */
export const LICENCE_ENV = [
  "NIT_DODO_MODE",
  "NIT_DODO_PRODUCT_YEAR",
  "NIT_DODO_PRODUCT_LIFETIME",
  "NIT_DODO_PRODUCT_SHARED",
  "NIT_RELEASED_AT",
  "NIT_LICENSE_SEAL",
  "NIT_BUY_URL",
] as const;
export type LicenceVar = (typeof LICENCE_ENV)[number];

/** The Rust version rust-toolchain.toml pins, which the Linux builds' container image matches. */
export function rustVersion() {
  const toolchain = Bun.TOML.parse(readFileSync(join(root, "rust-toolchain.toml"), "utf8")) as {
    toolchain?: { channel?: string };
  };
  const channel = toolchain.toolchain?.channel;
  if (!channel) throw new Error("rust-toolchain.toml names no [toolchain] channel");
  return channel;
}

/** The page, into dist/ui, where cargo embeds it from. */
export async function buildUi(logLevel: "warn" | "error" = "warn") {
  await build({
    configFile: join(root, "vite.config.ts"),
    logLevel,
    build: { outDir: join(root, "dist/ui"), emptyOutDir: true },
  });
}

/** Empties dist/release for a new set of archives. */
export function clean() {
  rmSync(out, { recursive: true, force: true });
  mkdirSync(join(out, "pkg"), { recursive: true });
}

const running = new Set<ReturnType<typeof Bun.spawn>>();

/** Stops the builds still running: one failed, and the rest would only keep the machine busy. */
export function stopAll() {
  for (const child of running) child.kill();
}

/** Runs a command; each line it prints goes to `onLine`, or straight through without one. */
async function run(cmd: string[], cwd: string, onLine?: (line: string) => void, env?: Record<string, string>) {
  const withEnv = env ? { ...process.env, ...env } : process.env;
  if (!onLine) {
    const code = await Bun.spawn(cmd, { cwd, env: withEnv, stdio: ["inherit", "inherit", "inherit"] }).exited;
    if (code !== 0) throw new Error(`${cmd.join(" ")} failed (${code})`);
    return;
  }
  const child = Bun.spawn(cmd, { cwd, env: withEnv, stdout: "pipe", stderr: "pipe" });
  running.add(child);
  const tail: string[] = [];
  const read = async (stream: ReadableStream<Uint8Array>) => {
    const decoder = new TextDecoder();
    let rest = "";
    for await (const chunk of stream) {
      const lines = (rest + decoder.decode(chunk, { stream: true })).split(/\r?\n/);
      rest = lines.pop() ?? "";
      for (const line of lines) {
        tail.push(line);
        if (tail.length > 40) tail.shift();
        onLine(line);
      }
    }
  };
  await Promise.all([read(child.stdout), read(child.stderr)]);
  const code = await child.exited;
  running.delete(child);
  if (code !== 0) throw new Error(`${cmd.join(" ")} failed (${code}):\n${tail.join("\n")}`);
}

/**
 * Builds nit for `target`, and the path of the binary. Builds that run at once each need their
 * own `targetDir`: cargo locks the folder it builds in, so they would wait on one another.
 */
export async function buildTarget(target: Target, onLine?: (line: string) => void, targetDir?: string) {
  const linux = target.startsWith("linux");
  if (linux && process.platform === "linux") return linuxInContainer(target, onLine);
  const dir = targetDir ?? join(crates, "target");
  const env = targetDir ? { CARGO_TARGET_DIR: targetDir } : undefined;
  if (target === host) {
    await run(["cargo", "build", "--release", "-p", "nit"], crates, onLine, env);
    return join(dir, "release/nit");
  }
  if (process.platform !== "darwin") throw new Error(`${target} builds on a Mac, or on its own platform`);
  const triple = TRIPLES[target];
  const cargo = linux ? ["cargo", "zigbuild"] : ["cargo", "build"];
  await run([...cargo, "--release", "-p", "nit", "--target", triple], crates, onLine, env);
  return join(dir, `${triple}/release/nit`);
}

// Linux builds are static (musl), so one binary runs on any distribution, however old its glibc.
// In the container, GCC's outline atomics on ARM need a libgcc helper a static link leaves out,
// so C is compiled without them.
async function linuxInContainer(target: Target, onLine?: (line: string) => void) {
  // PostgreSQL's parser (pg_query) reads its C headers with bindgen, which loads libclang as it
  // runs: clang-dev brings it. A static program cannot load a library, so what runs on the
  // builder is linked to musl's shared libc (scripts/host-rustc.sh); naming the target keeps
  // that apart from what goes into nit, which stays static.
  const triple = TRIPLES[target];
  // The container runs as root: what it writes back (the build and the crates it downloaded) is
  // given back to you, so the next build can read and replace it.
  const owner = `${process.getuid?.() ?? 0}:${process.getgid?.() ?? 0}`;
  const build = `apk add --no-cache musl-dev gcc g++ make perl pkgconf clang-dev >/dev/null && cargo build --release -p nit --target ${triple}; built=$?; chown -R ${owner} /src/crates/target/linux /usr/local/cargo/registry; exit $built`;
  // The crates cargo downloads, shared with this machine's own, so each build fetches only new ones.
  const registry = join(process.env["CARGO_HOME"] ?? join(homedir(), ".cargo"), "registry");
  mkdirSync(registry, { recursive: true });
  // nit Pro's build-time settings go into the container as they are set here (license.rs).
  const licence = LICENCE_ENV.filter((v) => process.env[v]).flatMap((v) => ["-e", v]);
  await run(
    ["docker", "run", "--rm", "-v", `${root}:/src`, "-v", `${registry}:/usr/local/cargo/registry`, "-w", "/src/crates",
      "-e", "CARGO_TARGET_DIR=/src/crates/target/linux", "-e", "RUSTC_WRAPPER=/src/scripts/host-rustc.sh",
      "-e", "CFLAGS_aarch64_unknown_linux_musl=-mno-outline-atomics", ...licence, `rust:${rustVersion()}-alpine`, "sh", "-c", build],
    root,
    onLine,
  );
  return join(crates, `target/linux/${triple}/release/nit`);
}

/**
 * Packs the binary as dist/release/nit-<target>.tar.gz with its .sha256, and that sum. It is put
 * together in dist/release/<stage> first (mise install:local takes dist/release/pkg/nit); packs at once
 * each need their own.
 */
export async function pack(target: Target, bin: string, stage = "pkg") {
  const pkgDir = join(out, stage);
  mkdirSync(pkgDir, { recursive: true });
  await $`cp ${bin} ${join(pkgDir, "nit")}`;
  // nit's licence and those of the third-party software in it travel beside the binary.
  await $`cp ${join(root, "LICENSE")} ${pkgDir}`;
  await Bun.write(join(pkgDir, "THIRD-PARTY-NOTICES.txt"), await notices());
  const name = assetName(target);
  await $`tar -czf ${join(out, name)} -C ${pkgDir} nit LICENSE THIRD-PARTY-NOTICES.txt`;
  const sum = (await $`shasum -a 256 ${name}`.cwd(out).text()).trim();
  await Bun.write(join(out, `${name}.sha256`), `${sum}\n`);
  return sum;
}

if (import.meta.main) {
  const asked = process.argv.slice(2);
  const targets = asked.length ? asked : [host];
  const unknown = targets.filter((t) => !(TARGETS as readonly string[]).includes(t));
  if (unknown.length) throw new Error(`no target ${unknown.join(", ")}: ${TARGETS.join(", ")}`);
  await buildUi();
  clean();
  for (const t of targets as Target[]) {
    console.log(`nit ${pkg.version}: ${await pack(t, await buildTarget(t))}`);
  }
}
