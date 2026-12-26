---
title: "ADR 0010: How the pages of the web interface are sorted"
type: decision
status: accepted
superseded_by:
tags: [web, design]
sources: []
created: 2026-12-26
updated: 2026-12-26
---

# ADR 0010: How the pages of the web interface are sorted

Part of 0.5.0, see [[0002-roadmap]]. The owner asked for every page to be simple, clear and well sorted.

## Rules for every page

- **One way back.** Above the title stands where the page belongs (`web/src/trail.ts`): overview, computer,
  job. The menu marks the same place: what belongs to a computer is under the overview, only the runs and
  restores of the history are under the history. No page has a back button of its own beside it.
- **Parts instead of a long page.** A computer has three: jobs, files, settings. Each part answers one
  question: what is backed up, how do I get something back, how does this computer behave. The settings use
  the same tabs.
- **First what matters.** What needs somebody stands on top, what is fine is folded up with its count. Long
  lists start short: 20 backups in the history, 10 on a job.
- **Choosing never reaches what is not shown.** "Choose all" in a shortened list means the rows on the
  screen, because deleting follows it.
- **Groups before single switches.** Notices go on and off in three groups; whoever wants it finer unfolds
  one. The wire format stays the list of single events.
- **Full width** (owner): no narrow column in the middle. Wide rooms are filled with a second column.

## Not chosen

- A component library: the look is the one of the Hangar family, and its tokens are in `styles.css`.
- An assistant for every task: a page with three clear parts needs no guide. The first start keeps its own.
