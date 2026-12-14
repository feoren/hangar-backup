---
title: Overview
type: overview
tags: []
sources: ["[[llm-wiki-pattern]]", "[[source-mapped-file-times]]"]
created: 2026-12-13
updated: 2026-12-14
---

# Overview

Hangar Backup keeps full, incremental and differential backups of Windows, Linux and macOS devices
on a server you run yourself, controlled from a web interface. The foundation is decided in
[[0001-foundation]], the order of work in [[0002-roadmap]].

## State of knowledge
- Decided: encrypted chunk store with complete file lists, key on the server, one agent program
  per platform without a window, schedule kept by the agent.
- Built: the wire types, the server's store (master key, encrypted chunks and file lists, runs in
  SQLite, sweep), sign-in, invites and device tokens over TLS with an own certificate, jobs,
  full, incremental and differential backups by the agent that go on after a break, restores to a
  folder or the original place, single files as a download, and the web interface for all of it in
  12 languages. The schedule, retention and the service are missing.

## Open risks
- Speed, chunk size and sweep are not measured. Every chunk is flushed to the disk on its own,
  which may be slow on spinning disks.
- The database is the only list of snapshots and has no copy yet ([[0001-foundation]]).
- Open files on Windows need Volume Shadow Copy.
- Change detection is tested on Windows and Linux, not on macOS and not on network drives.
  On Windows it misses writes to files mapped into memory ([[source-mapped-file-times]]).
