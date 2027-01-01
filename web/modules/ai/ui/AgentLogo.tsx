import { Terminal } from "~/ui/icons";

/** Each by its file's name. Files of their own, not text in the page's code: a page draws a few of them. */
const FILES = import.meta.glob<string>("../../../assets/agents/*.svg", {
  eager: true,
  query: "?no-inline",
  import: "default",
});

/** The logo of an agent or a provider, in the colour of the text beside it (Claude's has its own); a terminal when it has none. */
export function AgentLogo({ logo, size = 16 }: { logo: string; size?: number }) {
  const file = FILES[`../../../assets/agents/${logo}.svg`];
  if (!file) return <Terminal aria-hidden width={size} height={size} className="shrink-0" />;
  return (
    <span
      aria-hidden
      className={`shrink-0 ${logo === "claude" ? "bg-[#d97757]" : "bg-current"}`}
      style={{ width: size, height: size, mask: `url("${file}") center / contain no-repeat` }}
    />
  );
}

/** A logo on a tile of its own, as a language's is. */
export const AgentMark = ({ logo, size = "sm" }: { logo: string; size?: "sm" | "lg" }) => (
  <span
    className={`flex shrink-0 items-center justify-center rounded-control bg-inset text-ink ${size === "lg" ? "size-10" : "size-8"}`}
  >
    <AgentLogo logo={logo} size={size === "lg" ? 20 : 16} />
  </span>
);
