# Plan for v1.5: small fixes, update check, clean-up

Goal: free disk space safely, with one click, and be told when a new version exists.

## Done when

- [x] **Fix**: with one PC in personal mode, the Machines list is hidden (its details are already open).
- [x] **Update check**: the page says "New version 1.5.0 is out" when GitHub has a newer release.
- [x] **Free up space** (on the Disk page, under the drives): lists safe places with their sizes. You tick what to
      delete, see the total, confirm, and get a report: how much was freed, what was skipped because it was in use.
- [x] **Big things** (on the Disk page, below "Free up space"): tabs for project folders (`node_modules`, Rust
      `target`), big files, old downloads, copies of the same file, and Docker (shown only). Details below.
- [x] Version says 1.5.0, docs updated, tests pass on Windows and Linux, the zip works on a clean folder.

## What research says (so we do not promise too much)

- Clearing temp files and caches **frees space**. It does **not** make Windows faster by itself.
- Deleting the Prefetch folder can make apps open slower, so we never touch it. Registry cleaners: skipped.
- Clearing a browser cache makes the next visit to a site a little slower, once.
- Dev caches (npm, pip, Cargo, Gradle, Maven) come back by themselves, but the next build downloads again.
- Windows skips files that are in use. So do we.

## Clean-up: what it may remove (a fixed list, never a path from the page)

| Place | Rule |
|---|---|
| Your temp folder (%TEMP%) | Only files older than 1 day. The folder itself stays. |
| Recycle Bin | Emptied with the Windows call for it |
| Crash dumps and error reports (in your profile) | Contents only |
| Browser caches (Chrome, Edge, Firefox) | Cache folders only. Never passwords, cookies, history or bookmarks. |
| Dev caches: npm, pip, Cargo downloads | Off by default. Slower next build. |
| Thumbnail cache | Skipped if Windows has it open |

Not included: Windows folders that need an administrator (Windows\Temp, update cache, Windows.old), Prefetch,
registry, Downloads, your documents and projects. The disk scan page still only shows big files, it never deletes.

## Rules

- **You press every button.** Nothing is cleaned on its own or on a timer.
- **Show before delete.** You see the sizes and the total first, then confirm.
- **Fixed places only.** The server knows the list. It never takes a path from the page.
- **Safe deleting:** stays inside the place, never follows shortcuts/links out of it, never removes the place
  itself, skips files in use, has a time limit.
- **Honest wording (your rule):** anything that removes files says **Delete** on the button and in the text
  ("Delete cache files", "Delete temp files"). We never write "make your PC faster", because deleting only frees space.
- Only on your PC, with your token.

## Steps

1. Update check (built).
2. Clean-up: scan sizes only (read only).
3. Clean-up: the delete, with tests on a temp folder we make ourselves, never on your real files.
4. Wrap-up: version 1.5.0, docs, release.

## Update check (built)

- The page asks the local monitor, which asks GitHub's public release list at most every 6 hours.
  Nothing about you or your PC is sent. It never downloads anything: a button opens the release page.
- Turn it off with `"check_updates": false` in settings.json.
- It only works once the GitHub project is **public** (your decision: make it public).

## Finder (new in 1.5.0): find big, duplicate and unused things

Same rules as before: you press every button, you see sizes first, the server knows the places (the page only
sends ids, never paths), nothing is followed through links, and files in use are skipped.

| Part | What it finds | What you can do |
|---|---|---|
| Big files | The biggest files in your user folder, with the date they last changed | Move to the Recycle Bin |
| Duplicates | Files with the same content in Downloads, Documents, Desktop, Pictures, Videos, Music (5 MB and up) | Tick the extra copies. **At least one copy always stays** (the server refuses otherwise). Move to the Recycle Bin. |
| Old downloads | Files in Downloads not changed for 90 days (installers, zips, ISOs first) | Move to the Recycle Bin |
| Dev leftovers | `node_modules` folders (next to a package.json) and Rust `target` folders (next to a Cargo.toml), with the date of last change | Delete (they come back with npm install / cargo build) |
| Docker | How big Docker's disk file is, and what `docker system df` says if Docker is installed | **Show only.** Pruning and shrinking Docker is risky, so we explain the steps instead of doing them. |

### Why Recycle Bin for your own files and real Delete for caches
- Caches, `node_modules` and `target` come back by themselves. Real **Delete** is fine, and the button says Delete.
- Big files, duplicates and downloads are YOURS. They go to the Recycle Bin (you can still get them back), and the
  button says "Move to Recycle Bin". The Recycle Bin line in "Free up space" empties it for good.

### Safety for duplicates
- Compared by content (size, then the start of the file, then the whole file), not by name.
- Never auto-ticked. You choose which copy to remove.
- Before moving a file the server checks again that it still exists, has the same size and date, is not a link,
  and is inside one of the known folders.

### Docker (what research says)
- Docker Desktop keeps everything in one file, `docker_data.vhdx`. Cleaning inside Docker (`docker system prune`)
  frees space inside that file but does **not** make the file smaller on your drive. Shrinking needs a separate step
  (quit Docker, `wsl --shutdown`, then compact the file). So the page shows the file size and the steps.
- Source: [Docker forum](https://forums.docker.com/t/one-click-script-to-shrink-docker-data-vhdx-on-windows-prune-fstrim-diskpart-compact/152616),
  [Windows OS Hub](https://woshub.com/shrink-wsl2-and-docker-desktop-vhdx-files-in-windows/).

### Steps (all done)
1. Dev leftovers (node_modules, target) and Docker size: show them, delete the dev ones.
2. Big files and old downloads: list, Move to Recycle Bin.
3. Duplicates: find, tick the extra copies, Move to Recycle Bin.
4. Wrap-up: version 1.5.0, docs, release.

### How it ended up (differences from the plan above)
- "Free up space" is a section on the **Disk** page, not a separate tab.
- Copies are searched only when you press **Find copies** (it has to read your files, so it is slower).
- Long lists show 10 rows and scroll; they have **All** (select all) and a search box. "All" on copies ticks every
  copy except the oldest.
- Page parts now come from shadcn/ui (Radix): confirm pop-up, click-only "?" pop-up, tabs, checkboxes.
- Not tried on a real PC: Windows' own prompt for a file too big for the Recycle Bin.
