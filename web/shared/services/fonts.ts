/** The fonts installed on this machine, one family name each, as the boot script lists them. */
export const installedFonts = (): string[] => globalThis.nitFonts ?? [];
