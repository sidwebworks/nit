# Less to read

nit puts the files worth reading first, and shows you only what changed since you last looked.

## Set aside

Lockfiles, generated code and changes that only reformat are set aside at the end of the file list, so they don't stand between you and the code. Settings → Diff says what is set aside and what is left out.

![The commit that made nit open source: 728 files, with the tests, docs and lockfiles set aside](/demos/large-changes)

## Viewed

`key:viewed` marks a file viewed. If it changes after that, nit shows you only the new change, and `key:next-changed-since-viewed` goes to the next file like that. `key:viewed-all` marks every shown file viewed, and `key:viewed-clear` clears every mark.

![Marking a file viewed, getting a new commit, and seeing only the line that commit changed](/demos/re-review)

On a pull request, files you mark viewed are marked on GitHub too, where only you see them. You can turn that off in Settings → Plugins → GitHub.

## A reading order

With nit Pro, the AI can suggest an order to read the files in. Ask for it at the top of the file list, or with Ask AI for a reading order in `kbd:Mod+k`.
