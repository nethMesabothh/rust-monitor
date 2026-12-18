/** A shadcn/Radix checkbox is a button with aria-checked, not an <input>. */
export const isOn = (el: HTMLElement): boolean => el.getAttribute("aria-checked") === "true";
