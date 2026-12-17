# Plan for v1.5: small fixes, update check, clean-up

Goal: free disk space safely, with one click, and be told when a new version exists.

## Done when

- [x] **Fix**: with one PC in personal mode, the Machines list is hidden (its details are already open).
- [x] **Update check**: the page says "New version 1.5.0 is out" when GitHub has a newer release.
- [ ] **Clean-up page**: a "Clean" tab lists safe places with their sizes. You tick what to remove, see the total, press
      Clean, and get a report: how much was freed, what was skipped because it was in use.
- [ ] Version says 1.5.0, docs updated, tests pass on Windows and Linux, the zip works on a clean folder.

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
