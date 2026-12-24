---
title: "ADR 0008: Waking from sleep and the agent replacing itself"
type: decision
status: accepted
superseded_by:
tags: [agent, windows, linux, macos, release, signing]
sources: []
created: 2026-12-24
updated: 2026-12-24
---

# ADR 0008: Waking from sleep and the agent replacing itself

## Waking

- One alarm per computer, owned by the agent: a waitable timer (Windows) and a `timerfd` (Linux)
  end with the process, so nothing has to be cleaned up and no other program's alarm is touched.
  Linux `/sys/class/rtc/rtc0/wakealarm` was rejected: there is one of it.
- Windows on Modern Standby is not offered waking: no documentation says these timers wake it.
- Linux is the only system where the agent suspends: `systemd.timer(5)` says of `WakeSystem=` that
  nothing suspends the system again. Only after the agent's own alarm, with nobody signed in, after
  2 idle minutes, and with `--check-inhibitors=yes`.
- The unit of the Linux service no longer has `ProtectClock=`, which removes `CAP_WAKE_ALARM`
  (`systemd.exec(5)`); `CAP_SYS_TIME` is dropped by name instead.

## Self-update

- Trust comes from an Ed25519 signature over name, version, size and SHA-256
  (`SignedProgram`), with the public key built in. The server is not trusted.
- More than one public key can be built in, so a spare key kept offline replaces a lost or stolen
  one. This has to be so from the first signed release on: an agent takes only what a key it was
  built with has signed.
- A signature names X.Y.Z only. So a pre-release is built without a key and not signed, and a
  signed version is never built again.
- The signature closes the way of the update, not every way: a server that was taken over can still
  have files written with the rights of the agent by a restore (`SECURITY.md`). The program, the
  next one and the one before are kept out of that.
- With a key the installer takes the icon from a server only when it is signed, too.
- The new program is tried before it gets the place (`update-probe`): that catches a program that
  does not start or does not reach the server without any change.
- After the change no watchdog process runs (systemd would end it with the service). The new agent
  counts its own starts before anything else and has 10 minutes to reach the server; either way
  it puts the old program back and ends with a failure, and the system's restart-on-failure starts
  the old one. A server that is down then costs one change back, not a loop.
- The program's name is never empty: the old one gets a second name (hard link), then the new one
  is renamed over the first. Windows allows that for a running program only with the second name
  (measured 2026-12-24 on Windows 11 build 26300).
- Signing is an example program of the protocol crate, so no release ships it and the message that
  is signed is defined once.

## Open

> [!question] Unverified
> Wake on real hardware on all three systems; that a Mac returns to sleep after `pmset schedule
> wake` and that `caffeinate` holds it; the values of "Allow wake timers" (1 = enabled); the update
> of a real installed service on each system.
