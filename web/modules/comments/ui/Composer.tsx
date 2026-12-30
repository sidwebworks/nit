import { Tabs } from "@base-ui/react/tabs";
import { type RefObject, useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  applyEdit,
  continueList,
  type Edit,
  formatAsCode,
  insertLink,
  pasteLink,
  prefixLines,
  type TextSelection,
  wrapSelection,
} from "~/modules/markdown/markdown-edit";
import { Markdown } from "~/modules/markdown/ui/Markdown";
import { isPosting } from "~/modules/pull-request/review-post-machine";
import { IReviewPostService } from "~/modules/pull-request/review-post-service";
import { disposableTimeout, scheduleAtNextFrame } from "~/shared/lib/async";
import type { Draft } from "~/shared/server/wire";
import { useService } from "~/shared/state/service";
import { useStore } from "~/shared/state/state";
import { Button, ButtonKey, IconButton } from "~/ui/Button";
import { useFocusOnceDrawn } from "~/ui/focus";
import {
  Bold,
  Check,
  Code,
  Italic,
  Link,
  List,
  NumberedListLeft,
  Quote,
  TaskList,
  TextSize,
  WarningCircle,
} from "~/ui/icons";
import { MessageSlot } from "~/ui/Message";
import { SuggestionLines } from "~/ui/SuggestionDiff";
import { Tooltip } from "~/ui/Tooltip";
import { hasContent } from "../drafts";
import { IDraftsService } from "../drafts-service";
import { ISuggestionService } from "../suggestion-service";
import { useAutoGrow } from "./AgentThread";
import { Card, useCanPostNow, useOnPullRequest, where } from "./Card";

type Tool = { label: string; keys?: string; icon: React.ReactNode; run: (s: TextSelection) => Edit };

const TOOLS: Tool[][] = [
  [
    { label: "Heading", icon: <TextSize />, run: (s) => prefixLines(s, "### ") },
    { label: "Bold", keys: "Mod+b", icon: <Bold />, run: (s) => wrapSelection(s, "**") },
    { label: "Italic", keys: "Mod+i", icon: <Italic />, run: (s) => wrapSelection(s, "_") },
  ],
  [
    { label: "Quote", keys: "Mod+Shift+.", icon: <Quote />, run: (s) => prefixLines(s, "> ") },
    { label: "Code", keys: "Mod+e", icon: <Code />, run: formatAsCode },
    { label: "Link", keys: "Mod+k", icon: <Link />, run: (s) => insertLink(s) },
  ],
  [
    { label: "Bulleted list", keys: "Mod+Shift+8", icon: <List />, run: (s) => prefixLines(s, "- ") },
    {
      label: "Numbered list",
      keys: "Mod+Shift+7",
      icon: <NumberedListLeft />,
      run: (s) => prefixLines(s, (i) => `${i + 1}. `),
    },
    { label: "Task list", icon: <TaskList />, run: (s) => prefixLines(s, "- [ ] ") },
  ],
];

/** GitHub's comment shortcuts, matched on the physical key so ⇧ doesn't change the character. */
function shortcut(e: React.KeyboardEvent): ((s: TextSelection) => Edit) | null {
  if (!(e.metaKey || e.ctrlKey) || e.altKey) return null;
  const k = e.key.toLowerCase();
  if (!e.shiftKey) {
    if (k === "b") return (s) => wrapSelection(s, "**");
    if (k === "i") return (s) => wrapSelection(s, "_");
    if (k === "e") return formatAsCode;
    if (k === "k") return (s) => insertLink(s);
    return null;
  }
  if (e.code === "Period") return (s) => prefixLines(s, "> ");
  if (e.code === "Digit8") return (s) => prefixLines(s, "- ");
  if (e.code === "Digit7") return (s) => prefixLines(s, (i) => `${i + 1}. `);
  return null;
}

/** How long the composer's footer says why a key did nothing there. */
const HINT_MS = 3000;

/** What a key that can't act says in the footer, for a moment (a new object each press). */
function useHint() {
  const [hint, setHint] = useState<{ text: string } | null>(null);
  useEffect(() => {
    if (!hint) return;
    const clearing = disposableTimeout(() => setHint(null), HINT_MS);
    return () => clearing.dispose();
  }, [hint]);
  return { hint: hint?.text, say: (text: string) => setHint({ text }) };
}

/** Focuses the box once Pierre has drawn it, with the caret after what is in it. */
const useFocusAtEnd = (box: RefObject<HTMLTextAreaElement | null>) =>
  useFocusOnceDrawn(box, (el) => el.setSelectionRange(el.value.length, el.value.length));

type ComposerAction = "comment-now" | "finish" | "leave" | "preview" | "suggest";

/** The composer's own keys, which work anywhere in it: in the box, its tabs and its buttons. */
function actionFor(e: React.KeyboardEvent, canPostNow: boolean): ComposerAction | null {
  const mod = e.metaKey || e.ctrlKey;
  if (e.key === "Escape") return "leave";
  if (!mod) return null;
  if (e.key === "Enter") return canPostNow && e.altKey ? "comment-now" : "finish";
  if (!e.shiftKey) return null;
  const key = e.key.toLowerCase();
  if (key === "p") return "preview";
  return key === "s" ? "suggest" : null;
}

const selectionIn = (el: HTMLTextAreaElement): TextSelection => ({
  value: el.value,
  start: el.selectionStart,
  end: el.selectionEnd,
});

/** Enter in a list starts its next item; anywhere else it is the box's own. */
function continueOnEnter(e: React.KeyboardEvent, el: HTMLTextAreaElement) {
  if (e.key !== "Enter" || e.shiftKey || e.metaKey || e.ctrlKey || e.nativeEvent.isComposing) return;
  const next = continueList(selectionIn(el));
  if (!next) return;
  e.preventDefault();
  applyEdit(el, next);
}

const onPaste = (e: React.ClipboardEvent<HTMLTextAreaElement>) => {
  const next = pasteLink(selectionIn(e.currentTarget), e.clipboardData.getData("text/plain"));
  if (!next) return;
  e.preventDefault();
  applyEdit(e.currentTarget, next);
};

const canSuggestOn = (draft: Draft) => draft.side === "additions" && draft.start > 0;

export function Composer({ draft, bare }: { draft: Draft; bare: boolean }) {
  const suggestions = useService(ISuggestionService);
  const draftsService = useService(IDraftsService);
  const post = useService(IReviewPostService);
  const bodyRef = useRef<HTMLTextAreaElement>(null);
  const previewRef = useRef<HTMLDivElement>(null);
  const [preview, setPreview] = useState(false);
  const { hint, say } = useHint();
  const canPostNow = useCanPostNow();
  const posting = useStore(isPosting);
  useAutoGrow(bodyRef, draft.body);
  useFocusAtEnd(bodyRef);

  // Whichever of the two is showing has the focus as soon as it is drawn: the box's keys would go to
  // the page from anywhere else.
  const showing = preview ? previewRef : bodyRef;
  useLayoutEffect(() => showing.current?.focus({ preventScroll: true }), [showing]);
  const removeSuggestion = () => {
    showing.current?.focus({ preventScroll: true });
    draftsService.updateDraft(draft.id, { suggestion: null });
  };

  const edit = (run: (s: TextSelection) => Edit) => {
    const el = bodyRef.current;
    if (!el) return;
    if (preview) setPreview(false);
    scheduleAtNextFrame(() => applyEdit(el, run(selectionIn(el))));
  };

  // A suggestion is typed into the diff itself (suggestion-service.ts), not into a box here.
  const editSuggestion = () => {
    if (canSuggestOn(draft)) void suggestions.startSuggestion(draft.id);
    else say(draft.start === 0 ? "No suggestion on a file comment" : "No suggestion on removed lines");
  };

  const act: Record<ComposerAction, () => void> = {
    // The Comment now button waits while another post is on its way: so does its key.
    "comment-now": () => (posting ? say("Another post is on its way") : void post.commentNow(draft.id)),
    finish: () => draftsService.finishEditing(true),
    leave: () => draftsService.finishEditing(false),
    preview: () => setPreview((p) => !p),
    suggest: editSuggestion,
  };
  const onKeyDown = (e: React.KeyboardEvent) => {
    const action = actionFor(e, canPostNow);
    if (action) {
      e.preventDefault();
      // The page has keys of its own for these three.
      if (action !== "preview" && action !== "suggest") e.stopPropagation();
      act[action]();
      return;
    }
    if (e.target !== bodyRef.current) return;
    const run = shortcut(e);
    if (!run) return continueOnEnter(e, bodyRef.current);
    e.preventDefault();
    edit(run);
  };

  // Room to write in; less of it once a suggestion says most of what you mean.
  const least = draft.suggestion === null ? "min-h-19" : "min-h-14";
  return (
    <fieldset
      aria-label="Comment draft"
      data-md-editor
      onKeyDown={onKeyDown}
      // A reply is written in its thread's card, which is the box: a second one inside it says nothing.
      className={`@container/composer min-w-0 ${
        bare
          ? "relative before:absolute before:top-0 before:left-0 before:h-px before:w-screen before:bg-line"
          : "border-y border-line bg-canvas focus-within:border-accent"
      }`}
    >
      {/* Everything in the box starts 12px in: the tabs' names, the text, the code, the footer. */}
      <div className="flex h-9 items-center gap-2 pr-1.5 pl-1">
        <WriteOrPreview preview={preview} onChange={setPreview} />
        <span className="min-w-0 truncate text-caption text-ink-3">{where(draft)}</span>
        <Tools hidden={preview} onEdit={edit} />
      </div>
      {preview ? (
        <div ref={previewRef} tabIndex={-1} className={`px-3 pt-1 pb-2.5 outline-none ${least}`}>
          {draft.body.trim() ? <Markdown source={draft.body} /> : <p className="text-ink-3">Nothing to preview.</p>}
        </div>
      ) : (
        <textarea
          ref={bodyRef}
          value={draft.body}
          onChange={(e) => draftsService.updateDraft(draft.id, { body: e.target.value })}
          onPaste={onPaste}
          placeholder="Leave a comment. Markdown works. Start with nit:, question: or blocking: to label it."
          aria-label="Comment"
          rows={2}
          className={`block max-h-[50vh] w-full resize-none bg-transparent px-3 pt-1 pb-2.5 text-reading text-ink outline-none [field-sizing:content] placeholder:text-ink-3 ${least}`}
        />
      )}
      {draft.suggestion !== null ? (
        <section aria-label="Suggested change">
          <div className="flex h-8 items-center gap-0.5 pr-1.5 pl-3 shadow-hairline-t">
            <h4 className="mr-auto text-caption font-medium text-ink-2">Suggested change</h4>
            <Tooltip label="Type it in the diff, on the line itself" keys="Mod+Shift+s" side="top">
              <Button tone="ghost" size="sm" onClick={editSuggestion}>
                Edit
              </Button>
            </Tooltip>
            <Button tone="ghost" size="sm" className="hover:text-red" onClick={removeSuggestion}>
              Remove
            </Button>
          </div>
          <SuggestionLines before={draft.anchor} after={draft.suggestion.split("\n")} />
        </section>
      ) : null}
      <ComposerFoot draft={draft} hint={hint} onSuggest={editSuggestion} />
    </fieldset>
  );
}

function WriteOrPreview({ preview, onChange }: { preview: boolean; onChange: (preview: boolean) => void }) {
  return (
    <Tabs.Root value={preview ? "preview" : "write"} onValueChange={(v) => onChange(v === "preview")}>
      <Tabs.List aria-label="Editor mode" className="flex shrink-0 items-center gap-0.5">
        {(["write", "preview"] as const).map((t) => (
          <Tooltip
            key={t}
            label={t === "write" ? "Write the comment" : "See it as it will read"}
            keys="Mod+Shift+p"
            side="top"
          >
            <Tabs.Tab
              value={t}
              className="h-6 rounded-chip px-2 text-caption font-medium text-ink-3 capitalize hover:text-ink data-active:bg-selected data-active:text-ink"
            >
              {t}
            </Tabs.Tab>
          </Tooltip>
        ))}
      </Tabs.List>
    </Tabs.Root>
  );
}

/** The box can be 390px wide beside a split diff: the last tools give way first, and their keys still work. */
const GIVES_WAY = ["", "ml-2 @max-[20rem]/composer:hidden", "ml-2 @max-[28rem]/composer:hidden"];

function Tools({ hidden, onEdit }: { hidden: boolean; onEdit: (run: (s: TextSelection) => Edit) => void }) {
  return (
    <div className={`ml-auto flex shrink-0 items-center ${hidden ? "invisible" : ""}`}>
      {TOOLS.map((group, i) => (
        <div key={group[0]?.label ?? i} className={`flex items-center ${GIVES_WAY[i] ?? GIVES_WAY[2]}`}>
          {group.map((t) => (
            <IconButton
              key={t.label}
              label={t.label}
              {...(t.keys !== undefined ? { keys: t.keys } : {})}
              side="top"
              size="sm"
              onClick={() => onEdit(t.run)}
              tabIndex={-1}
            >
              {t.icon}
            </IconButton>
          ))}
        </div>
      ))}
    </div>
  );
}

/** Whether it is saved, or why a key did nothing; then the ways to end it. */
function ComposerFoot({ draft, hint, onSuggest }: { draft: Draft; hint: string | undefined; onSuggest: () => void }) {
  const draftsService = useService(IDraftsService);
  const saving = useStore((s) => s.saving[draft.id]);
  const canPostNow = useCanPostNow();
  const said = hasContent(draft);
  return (
    <div className="flex h-10 items-center gap-1 pr-1.5 pl-1 text-caption whitespace-nowrap text-ink-3">
      {hint ? (
        <output className="min-w-0 truncate px-2 text-ink-2">{hint}</output>
      ) : (
        <>
          {canSuggestOn(draft) && draft.suggestion === null ? (
            <Button tone="ghost" size="sm" onClick={onSuggest}>
              Suggest a change{" "}
              <span className={canPostNow ? "@max-[46rem]/composer:hidden" : "@max-[32rem]/composer:hidden"}>
                <ButtonKey k="Mod+Shift+s" />
              </span>
            </Button>
          ) : null}
          <SaveState {...(saving ? { state: saving } : {})} hasContent={said} />
        </>
      )}
      <span className="ml-auto" />
      <Button tone="ghost" onClick={() => draftsService.discardEditing(draft.id)} size="sm">
        {said && !draft.proposal ? "Discard" : "Cancel"}
      </Button>
      <Finish draft={draft} hasContent={said} />
    </div>
  );
}

/** On a pull request a comment posts now or with your review; elsewhere it is only done. */
function Finish({ draft, hasContent }: { draft: Draft; hasContent: boolean }) {
  const draftsService = useService(IDraftsService);
  const post = useService(IReviewPostService);
  const onPr = useOnPullRequest();
  const canPostNow = useCanPostNow();
  const posting = useStore(isPosting);
  if (!onPr)
    return (
      <Button tone="primary" onClick={() => draftsService.finishEditing(true)} size="sm">
        Done <ButtonKey tone="primary" k="Mod+Enter" />
      </Button>
    );
  return (
    <>
      {canPostNow ? (
        <Tooltip
          label={posting ? "Another post is on its way" : "Post this comment on its own, now"}
          keys="Alt+Mod+Enter"
          side="top"
        >
          <Button
            tone="ghost"
            disabled={!hasContent || posting}
            explained={posting}
            onClick={() => post.commentNow(draft.id)}
            size="sm"
          >
            Comment now{" "}
            <span className="@max-[40rem]/composer:hidden">
              <ButtonKey k="Mod+Alt+Enter" />
            </span>
          </Button>
        </Tooltip>
      ) : null}
      <Tooltip
        label={
          canPostNow
            ? "Keep it pending: it posts when you submit your review"
            : "Keep it pending: it posts with your review, once nit is signed in to GitHub"
        }
        keys="Mod+Enter"
        side="top"
      >
        <Button tone="primary" onClick={() => draftsService.finishEditing(true)} size="sm">
          Add to review <ButtonKey tone="primary" k="Mod+Enter" />
        </Button>
      </Tooltip>
    </>
  );
}

function SaveState({ state, hasContent }: { state?: "saving" | "error"; hasContent: boolean }) {
  if (state === "error")
    return (
      <output className="flex shrink-0 items-center gap-1 px-2 text-red">
        <WarningCircle width={14} height={14} /> Not saved, retrying
      </output>
    );
  if (!hasContent) return null;
  return (
    <output className="flex shrink-0 items-center gap-1 px-2">
      {state === "saving" ? (
        "Saving…"
      ) : (
        <>
          <Check width={14} height={14} /> Saved
        </>
      )}
    </output>
  );
}

export function DraftAnnotation({ id }: { id: string }) {
  return (
    <MessageSlot>
      <DraftView id={id} />
    </MessageSlot>
  );
}

/** A draft as its composer (while editing) or its card. Also used inside thread cards for replies. */
export function DraftView({ id, bare = false }: { id: string; bare?: boolean }) {
  const draft = useStore((s) => s.drafts.find((d) => d.id === id));
  const editing = useStore((s) => s.editing === id);
  const focused = useStore((s) => s.focused === id);
  if (!draft) return null;
  return editing ? <Composer draft={draft} bare={bare} /> : <Card draft={draft} focused={focused} bare={bare} />;
}
