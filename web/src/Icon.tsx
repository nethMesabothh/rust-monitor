import type { ReactNode } from "react";
import { Box, Copy, Download, File, Folder, RotateCcw, Search, Trash2, X, type LucideIcon } from "lucide-react";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";

const ICONS: Record<string, LucideIcon> = { restore: RotateCcw, copy: Copy, search: Search, trash: Trash2, folder: Folder, file: File, download: Download, box: Box, x: X };

/** Small line icon (from the lucide set). Decorative: the button or heading beside it carries the words. */
export function Icon({ name }: { name: string }) {
  const Shape = ICONS[name];
  return Shape ? <Shape className="icon" size={16} strokeWidth={1.6} aria-hidden="true" focusable="false" /> : null;
}

/**
 * A small "?" that opens a pop-up when you click it (not on hover). It stays inside the window and closes with Esc
 * or a click elsewhere. (shadcn/ui Popover, built on Radix.)
 */
export function Info({ children }: { children: ReactNode }) {
  return (
    <span className="info">
      <Popover>
        <PopoverTrigger asChild>
          <button type="button" className="infobtn" aria-label="More info">?</button>
        </PopoverTrigger>
        <PopoverContent side="top" collisionPadding={8} className="infopop w-auto max-w-88 p-3 text-xs leading-relaxed">
          {children}
        </PopoverContent>
      </Popover>
    </span>
  );
}
