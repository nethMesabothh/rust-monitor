import { useState, type ReactNode } from "react";
import { Search } from "lucide-react";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";

/** A list shows about this many rows, then scrolls inside its own box. */
export const VISIBLE_ROWS = 10;
/** Search and "select all" appear once a list has more than this many rows. */
const TOOLS_FROM = 2;

interface Props<T> {
  items: T[];
  /** What the search looks at. */
  text: (item: T) => string;
  /** The ids that "select all" ticks for this item (some lists, like copies, keep one back). */
  ids: (item: T) => number[];
  picked: Set<number>;
  setPicked: (next: Set<number>) => void;
  disabled?: boolean;
  /** Names the list for screen readers, e.g. "big files". */
  label: string;
  children: (visible: T[]) => ReactNode;
}

/** Search box, "select all" and a box that scrolls after 10 rows. Select all only touches the rows the search shows. */
export function ListBox<T>({ items, text, ids, picked, setPicked, disabled, label, children }: Props<T>) {
  const [query, setQuery] = useState("");
  const q = query.trim().toLowerCase();
  const visible = q ? items.filter((i) => text(i).toLowerCase().includes(q)) : items;
  const all = visible.flatMap(ids);
  const ticked = all.filter((id) => picked.has(id)).length;
  const toggleAll = () => {
    const next = new Set(picked);
    for (const id of all) {
      if (ticked === all.length) next.delete(id);
      else next.add(id);
    }
    setPicked(next);
  };
  const tools = items.flatMap(ids).length >= TOOLS_FROM;
  return (
    <div className="listbox">
      {tools && (
        <div className="listtools">
          <label className="selectall">
            <Checkbox
              aria-label={`Select all ${label}`}
              checked={all.length > 0 && ticked === all.length ? true : ticked > 0 ? "indeterminate" : false}
              disabled={disabled || all.length === 0}
              onCheckedChange={toggleAll}
            />
            All
          </label>
          <span className="searchbox">
            <Search size={14} strokeWidth={1.6} aria-hidden="true" />
            <Input type="search" className="h-8 w-52 pl-8 text-sm" placeholder="Search" aria-label={`Search ${label}`} value={query} onChange={(e) => setQuery(e.target.value)} />
          </span>
          {q && <span className="hint">{visible.length} of {items.length}</span>}
        </div>
      )}
      <div className="scrollbox" tabIndex={-1}>
        {visible.length === 0 ? <p className="quietline">Nothing matches.</p> : children(visible)}
      </div>
    </div>
  );
}
