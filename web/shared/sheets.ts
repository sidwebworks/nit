import { type Beside, getState, type Page, readyGitHub, type SettingsPage, type State, setState } from "./state/state";

/** What the right pane shows, one at a time: the outline when nothing else is beside the code. */
export type Pane = "outline" | Beside;

export const paneOf = (s: Pick<State, "beside">): Pane => s.beside ?? "outline";

/** Whether the right pane is on screen. The outline is a file's, so it is there only beside one. */
export const isRightPaneShown = (s: State) =>
  !s.focusMode &&
  (s.beside !== null ||
    ((s.narrow ? s.overlay === "outline" : s.outlineOpen) &&
      s.page === "files" &&
      (s.files.length > 0 || s.browse !== null)));

/**
 * The store with one of the right pane's tabs shown, and the pane with it: out of focus mode, which
 * hides it, and out of the conflict view, which has no panes. Every writer that opens a tab uses it.
 */
export const paneShown = (s: State, pane: Pane): Partial<State> => ({
  beside: pane === "outline" ? null : pane,
  focusMode: false,
  overlay: s.narrow && pane === "outline" ? "outline" : null,
  ...(pane === "outline" && !s.narrow ? { outlineOpen: true } : {}),
  ...(s.view === "conflicts" ? { view: "review" as const } : {}),
});

/** Shows one of the right pane's tabs, and the pane with it. */
export const showPane = (pane: Pane) => setState((s) => paneShown(s, pane));

/** Shows the right pane, or puts it away with whatever it shows. */
export function toggleRightPane() {
  if (!isRightPaneShown(getState())) return showPane(getState().page === "files" ? "outline" : "comments");
  setState((s) => ({ beside: null, overlay: null, ...(s.narrow ? {} : { outlineOpen: false }) }));
}

/** Goes to a page of the review. */
export const showPage = (page: Page) => setState({ page, focusMode: false, overlay: null });

/**
 * Where your review is submitted from: the box, for a pull request nit has read or one GitHub hasn't
 * answered about yet (a branch opened from its folder has none here until it does); the Overview, which
 * says why, for a pull request nit couldn't read; your comments on a branch without one.
 */
export function placeToSubmit({ github, data }: Pick<State, "github" | "data">): "box" | "overview" | "comments" {
  const isAwaited = !github && !!data?.web && (!!data.web.pr || data.web.kind === "github");
  if (readyGitHub({ github }) || isAwaited) return "box";
  const isUnread = !!data?.web?.pr || (github?.status === "unavailable" && !!github.unanswered);
  return isUnread ? "overview" : "comments";
}

/** Goes where your review is submitted from; `toggle` closes the box or your comments when they are open. */
export function openToSubmit(toggle = false) {
  const s = getState();
  const place = placeToSubmit(s);
  if (place === "box") setState({ submitOpen: toggle ? !s.submitOpen : true });
  else if (place === "overview") showPage("overview");
  else if (toggle && s.beside === "comments") toggleRightPane();
  else showPane("comments");
}

/** ⌘⇧↵: the box that submits your review, or where it says why there is none. */
export const toggleReview = () => openToSubmit(true);

/** The store with Settings open at `page`: for a service, which sets its own slice. */
export const atSettings = (page: SettingsPage) => ({ settingsOpen: true, settingsPage: page });

/** Opens Settings at `page`. */
export const openSettings = (page: SettingsPage) => setState(atSettings(page));

/** The store with Settings open at Plugins, with a plugin's drawer open. */
export const atPlugin = (name: string) => ({ ...atSettings("plugins"), settingsDrawer: name });

/** Opens Settings at Plugins, with a plugin's drawer open. */
export const openPluginSettings = (name: string) => setState(atPlugin(name));

/** Opens Settings at Language servers, with a language's drawer open; the list alone for none. */
export const openLanguageServers = (language: string | null) =>
  setState({ settingsOpen: true, settingsPage: "language-servers", settingsDrawer: language });
