---
title: Overview
type: overview
tags: []
sources: ["[[llm-wiki-pattern]]"]
created: 2026-12-13
updated: 2026-12-13
---

# Overview

Hangar Backup keeps full, incremental and differential backups of Windows, Linux and macOS devices
on a server you run yourself, controlled from a web interface. The foundation is decided in
[[0001-foundation]], the order of work in [[0002-roadmap]].

## State of knowledge
- Decided: encrypted chunk store with complete file lists, key on the server, one agent program
  per platform without a window, schedule kept by the agent.
- Built: the wire types. Everything else is a skeleton.

## Open risks
- Speed, chunk size and sweep are not measured.
- Open files on Windows need Volume Shadow Copy.
- Change detection by size and times alone is unverified.
