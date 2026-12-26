# Release checks

What Wiki checks by hand on the release build. Each release's notes repeat its list.

## Next release (through S2b)

- Changes: click a changed file. Its diff shows in the History panel under "History ›". 0.1.0 is expected to show nothing here; this was found only in the fake shell.
- From that diff, use "History ›" or `Escape`: the graph comes back with the same commit selected and the same scroll position.
- Update from 0.1.0 with Graft already open in a project: the History panel appears where the graph was (the view was renamed from `graph` to `workbench`, so a saved layout may still name the old one).
- With two projects: each keeps its own page when you switch between them.
