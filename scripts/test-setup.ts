import { plugin } from "bun";

// What every page test finds in place of a browser window (bunfig.toml): nit's store reads its
// first values from it as it loads. A test that is about one of these gives its own.
Object.assign(globalThis, {
  location: { pathname: "/" },
  matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
  requestAnimationFrame: (run: () => void) => setTimeout(run, 0),
  cancelAnimationFrame: (handle: number) => clearTimeout(handle),
});

// Vite finds the logos as it builds, which Bun doesn't do: a test has none of them.
plugin({
  name: "no-logos",
  setup: (build) => {
    build.onLoad({ filter: /\/AgentLogo\.tsx$/ }, async ({ path }) => ({
      contents: (await Bun.file(path).text()).replace("import.meta.glob", "(() => ({}))"),
      loader: "tsx",
    }));
  },
});
