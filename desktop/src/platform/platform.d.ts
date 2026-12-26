// Every selected module implements these ordinary named exports.
export declare const platformName: "windows" | "macos" | "unsupported";
/** Recording, key storage and pasting exist in this build. */
export declare const supported: boolean;
/** Pasting into other apps needs the user's permission first. */
export declare const asksToType: boolean;
/** Where the operating system keeps the key. */
export declare const keyStore: string;
/** The app where the user changes a permission. */
export declare const systemSettings: string;
/** Within reach of one hand, and not in the way of other apps. */
export declare const defaultShortcut: string;
/** The same for YapYap Dev, so that both apps can be open. */
export declare const devShortcut: string;
/** For keyboards where F8 and friends control music. */
export declare const functionKeyHint: string | null;
/** What a shortcut needs, when the pressed keys can't be one. */
export declare const shortcutRule: string;
/** While choosing one, only Ctrl, Alt or the like reached the window. */
export declare const missingKeyHint: string;
/** Pasted by the test in Troubleshooting. */
export declare const insertionTestText: string;
/** A stored shortcut as it is printed on the keys. */
export declare function shortcutKeys(shortcut: string): string[];
/** The same, to be read out or copied. */
export declare function shortcutName(shortcut: string): string;
