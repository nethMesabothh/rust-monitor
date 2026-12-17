import { useState, type ReactNode } from "react";

const PATHS: Record<string, ReactNode> = {
  search: (<><circle cx="7" cy="7" r="4.5" /><path d="M10.5 10.5 14 14" /></>),
  trash: (<><path d="M3 4.5h10M6.5 4.5V3h3v1.5M4.5 4.5l.6 8.5h5.8l.6-8.5M7 7v4M9 7v4" /></>),
  folder: (<path d="M2 4.5h4l1.2 1.5H14v6.5H2z" />),
  file: (<><path d="M4 2h5l3 3v9H4z" /><path d="M9 2v3h3" /></>),
  download: (<><path d="M8 2.5v8M4.8 7.5 8 10.7l3.2-3.2M3 13.5h10" /></>),
  box: (<><path d="M2.5 5 8 2.5 13.5 5v6L8 13.5 2.5 11z" /><path d="M2.5 5 8 7.5 13.5 5M8 7.5v6" /></>),
  x: (<path d="M4 4l8 8M12 4l-8 8" />),
};

/** Small line icon. Decorative: the button or heading beside it carries the words. */
export function Icon({ name }: { name: keyof typeof PATHS | string }) {
  return (
    <svg className="icon" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor"
      strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" focusable="false">
      {PATHS[name]}
    </svg>
  );
}

/** A small "?" that shows or hides a longer explanation, so the page itself stays quiet. */
export function Info({ children }: { children: ReactNode }) {
  const [open, setOpen] = useState(false);
  return (
    <span className="info">
      <button type="button" className="infobtn" aria-label="More info" aria-expanded={open} onClick={() => setOpen(!open)}>?</button>
      {open && <span className="infotext" role="note">{children}</span>}
    </span>
  );
}
