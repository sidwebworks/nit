import { onDom } from "~/shared/lib/event";
import { Disposable } from "~/shared/lib/lifecycle";
import type { At } from "~/shared/server/api";
import { createServiceId } from "~/shared/state/service";
import type { IHoverService } from "./hover-service";

/** ⌘ (Ctrl elsewhere) held over a word underlines it, like an editor's go-to-definition link. */
export const isLinkModifier = (event: MouseEvent | KeyboardEvent) => event.metaKey || event.ctrlKey;

/**
 * The underline follows the key as well as the pointer: pressing ⌘ over a word underlines it at
 * once, and letting go removes it. Only identifiers get it (tree-sitter's, per line, asked once),
 * like an editor: keywords, strings, comments and punctuation aren't links. A package's name is
 * one too: it opens the package's card.
 */
export interface ITokenLinkService {
  /** The pointer is on a word; it also asks the hover service for the word's card. */
  enterToken(element: Element, event: PointerEvent, at: At, col: number): void;
  leaveToken(element: Element): void;
  /** ⌘-click goes to a definition only from an identifier. */
  isIdentifierAt(at: At, col: number): Promise<boolean>;
}

export const ITokenLinkService = createServiceId<ITokenLinkService>("tokenLinkService");

const LINK_ATTRIBUTE = "data-nit-link";

type HoveredToken = { element: Element; at: At; col: number };

export class TokenLinkService extends Disposable implements ITokenLinkService {
  private hoveredToken: HoveredToken | null = null;
  private isModifierHeld = false;

  /**
   * `findIdentifiers` lists the identifiers on a line; `isPackageAt` says whether the word names
   * a package; `target` is where the modifier key is heard (the window).
   */
  constructor(
    private readonly hover: IHoverService,
    private readonly findIdentifiers: (at: At) => Promise<{ name: string; col: number }[]>,
    private readonly isPackageAt: (element: Element, path: string, col: number) => boolean,
    target: EventTarget = window,
  ) {
    super();
    const followModifier = (event: KeyboardEvent) => {
      if (isLinkModifier(event) === this.isModifierHeld) return;
      this.isModifierHeld = isLinkModifier(event);
      void this.paintLink();
    };
    this.register(onDom(target, "keydown", followModifier as (event: globalThis.Event) => void));
    this.register(onDom(target, "keyup", followModifier as (event: globalThis.Event) => void));
    this.register(
      onDom(target, "blur", () => {
        this.isModifierHeld = false;
        void this.paintLink();
      }),
    );
  }

  enterToken(element: Element, event: PointerEvent, at: At, col: number) {
    this.hoveredToken?.element.removeAttribute(LINK_ATTRIBUTE);
    this.hoveredToken = { element, at, col };
    this.isModifierHeld = isLinkModifier(event);
    void this.paintLink();
    this.hover.enterWord(element, at, col);
  }

  leaveToken(element: Element) {
    element.removeAttribute(LINK_ATTRIBUTE);
    if (this.hoveredToken?.element === element) this.hoveredToken = null;
    this.hover.leaveWord(element);
  }

  async isIdentifierAt(at: At, col: number) {
    return (await this.findIdentifiers(at)).some((i) => col >= i.col && col < i.col + i.name.length);
  }

  private async paintLink() {
    const token = this.hoveredToken;
    if (!token) return;
    if (!this.isModifierHeld) return token.element.removeAttribute(LINK_ATTRIBUTE);
    // An identifier goes to its definition; a package's name opens its card.
    const isLink =
      this.isPackageAt(token.element, token.at.path, token.col) || (await this.isIdentifierAt(token.at, token.col));
    if (this.hoveredToken === token && this.isModifierHeld) token.element.toggleAttribute(LINK_ATTRIBUTE, isLink);
  }
}
