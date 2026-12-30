import { Debouncer } from "@tanstack/pacer/debouncer";
import { disposablePacer } from "~/shared/lib/async";
import { Emitter, type Event, onDom } from "~/shared/lib/event";
import { Disposable } from "~/shared/lib/lifecycle";
import type { At } from "~/shared/server/api";
import type { PackagesProblem } from "~/shared/server/repo";
import { createServiceId } from "~/shared/state/service";

/**
 * Resting the pointer on an identifier shows what the language server knows about it: its type
 * and its docs, like an editor's hover. On a removed line the server asks about the name where the
 * change kept it, or shows the base's declaration of a name the change took away.
 * The first card waits 300ms so passing over code shows nothing; once one is
 * open, the next word's card follows at once. The card stays while the pointer moves into it.
 */
export type HoverCard = HoverAnswer & {
  element: Element;
  rect: DOMRect;
  /** Put there by a click (a package's card), so resting on the word doesn't replace it. */
  isPinned: boolean;
};

/** What the card says about a word. */
export type HoverAnswer = {
  /** Its type and docs; empty when the card says only `why`. */
  markdown: string;
  /** What about the checkout's packages makes this answer poor, if anything. */
  packages?: PackagesProblem | null;
  /** Why the language server said nothing, when nit can tell (the word comes from a package it can't see). */
  why?: string | null;
};

export interface IHoverService {
  readonly onDidChangeCard: Event<void>;
  /** The card showing now, if one is. */
  readonly card: HoverCard | null;
  /** The pointer is on a word: its card follows once the pointer rests. */
  enterWord(element: Element, at: At, col: number): void;
  /** The pointer left a word (or the card, as `null`): the card goes unless the pointer went into it. */
  leaveWord(element: Element | null): void;
  /** A card a click asked for: it stays while the pointer is on the word or in it. */
  pinCard(element: Element, markdown: string): void;
  /**
   * New text for the card a click pinned on this word, if it is still the one showing: an answer
   * that arrives after the card was put away doesn't bring it back.
   */
  updatePinnedCard(element: Element, markdown: string): void;
  setPointerInCard(isInCard: boolean): void;
  readonly onDidChangeExpandedCard: Event<void>;
  /** The card opened in a bigger dialog, if one is: no hover cards open while it shows. */
  readonly expandedCard: HoverCard | null;
  /** Opens the card showing now in a bigger dialog, and puts the small one away. */
  expandCard(): void;
  closeExpandedCard(): void;
}

export const IHoverService = createServiceId<IHoverService>("hoverService");

const FIRST_CARD_DELAY_MS = 300;
const HIDE_DELAY_MS = 150;
/** The card's class: the component draws it, and a click inside it doesn't put the card away (styles/overlays.css). */
export const HOVER_CARD_CLASS = "hover-card";
/** Marks the word the card is about while it shows, as an editor does. */
const HOVERED_ATTRIBUTE = "data-nit-hover";

export class HoverService extends Disposable implements IHoverService {
  private readonly didChangeCard = this.register(new Emitter<void>());
  readonly onDidChangeCard = this.didChangeCard.event;

  private readonly didChangeExpandedCard = this.register(new Emitter<void>());
  readonly onDidChangeExpandedCard = this.didChangeExpandedCard.event;

  private shownCard: HoverCard | null = null;
  private expandedCardValue: HoverCard | null = null;
  private hoveredElement: Element | null = null;
  private isPointerInCard = false;
  /** Counts what was asked of the card: an answer to an older ask is dropped. */
  private askCount = 0;

  /** Asks about the word once the pointer has rested on it: 300ms for the first card, at once after. */
  private readonly showDebouncer = this.register(
    disposablePacer(
      new Debouncer(
        async (element: Element, at: At, col: number) => {
          // Any word: the type checker knows properties and keywords nit's own reading doesn't,
          // and says nothing for comments, strings and punctuation.
          const askNumber = ++this.askCount;
          const answer = await this.fetchAnswer(at, col);
          // Left the word, or a click pinned or expanded a card meanwhile: that stands.
          if (askNumber !== this.askCount || this.hoveredElement !== element) return;
          this.showCard(answer ? { ...answer, element, rect: element.getBoundingClientRect(), isPinned: false } : null);
        },
        { wait: () => (this.shownCard ? 0 : FIRST_CARD_DELAY_MS) },
      ),
    ),
  );

  /** Puts the card away a moment after the pointer leaves the word, unless it went into the card. */
  private readonly hideDebouncer = this.register(
    disposablePacer(
      new Debouncer(
        () => {
          if (!this.isPointerInCard && this.hoveredElement === null) this.showCard(null);
        },
        { wait: HIDE_DELAY_MS },
      ),
    ),
  );

  /**
   * `fetchAnswer` says what the language server knows about the word, or null when it says
   * nothing; `target` is where scrolling, typing and clicking are heard (the window).
   */
  constructor(
    private readonly fetchAnswer: (at: At, col: number) => Promise<HoverAnswer | null>,
    target: EventTarget = window,
  ) {
    super();
    // Scrolling, typing or clicking anywhere but the card puts it away.
    const hideUnlessInCard = (event: globalThis.Event) => {
      if ((event.target as Element | null)?.closest?.(`.${HOVER_CARD_CLASS}`)) return;
      // Esc with a card showing closes the card and nothing else: the review's own Esc (which
      // would clear the selection or the cursor line) doesn't also hear it.
      if (this.shownCard && (event as KeyboardEvent).key === "Escape") event.stopPropagation();
      this.cancelPending();
      this.showCard(null);
    };
    for (const type of ["wheel", "keydown", "pointerdown"]) this.register(onDom(target, type, hideUnlessInCard, true));
  }

  get card() {
    return this.shownCard;
  }

  get expandedCard() {
    return this.expandedCardValue;
  }

  expandCard() {
    const card = this.shownCard;
    if (!card) return;
    this.cancelPending();
    this.showCard(null);
    this.expandedCardValue = card;
    this.didChangeExpandedCard.fire();
  }

  closeExpandedCard() {
    if (!this.expandedCardValue) return;
    this.expandedCardValue = null;
    this.hoveredElement = null;
    this.didChangeExpandedCard.fire();
  }

  enterWord(element: Element, at: At, col: number) {
    // Resting on the code behind the expanded card opens nothing.
    if (this.expandedCardValue) return;
    this.hoveredElement = element;
    this.cancelPending();
    if (this.shownCard?.element === element && this.shownCard.isPinned) return;
    this.showDebouncer.maybeExecute(element, at, col);
  }

  leaveWord(element: Element | null) {
    if (this.hoveredElement === element) this.hoveredElement = null;
    this.cancelPending();
    this.hideDebouncer.maybeExecute();
  }

  pinCard(element: Element, markdown: string) {
    if (this.expandedCardValue) return;
    this.cancelPending();
    this.hoveredElement = element;
    this.showCard({ element, rect: element.getBoundingClientRect(), markdown, isPinned: true });
  }

  updatePinnedCard(element: Element, markdown: string) {
    if (this.shownCard?.isPinned && this.shownCard.element === element) this.pinCard(element, markdown);
  }

  setPointerInCard(isInCard: boolean) {
    this.isPointerInCard = isInCard;
  }

  private cancelPending() {
    this.askCount++;
    this.showDebouncer.cancel();
    this.hideDebouncer.cancel();
  }

  private showCard(next: HoverCard | null) {
    if (next === this.shownCard) return;
    this.shownCard?.element.removeAttribute(HOVERED_ATTRIBUTE);
    next?.element.setAttribute(HOVERED_ATTRIBUTE, "");
    this.shownCard = next;
    this.didChangeCard.fire();
  }
}
