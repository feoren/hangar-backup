# Code signing and privacy

**Status: not active yet.** No release is signed with a code signing certificate so far. This page
says how signing is meant to work; it changes when signing starts.

## Code signing policy

Once the project has been accepted, Windows programs and packages will be signed like this: free code
signing provided by [SignPath.io](https://signpath.io), certificate by
[SignPath Foundation](https://signpath.org). The publisher shown by Windows is then SignPath
Foundation. The project has not been accepted yet.

- **What is signed:** only the programs and packages built from the source code in this repository,
  by its release workflow (`.github/workflows/release.yml`) on GitHub's runners, for a version tag.
- **Roles:** the maintainer of the repository, [feoren](https://github.com/feoren), is at present its
  only committer, reviewer and approver. Every release is approved by hand before it is signed.
- **Accounts:** whoever may approve a signature uses two-factor authentication for GitHub and
  SignPath.
- **Other signatures**, each only when set up: Linux packages and checksums with GPG, macOS programs
  and packages with an Apple Developer ID. Updates of the agent carry an Ed25519 signature of the
  project's own key. See [CONTRIBUTING.md](../CONTRIBUTING.md#signing-the-programs-and-packages).

Please report a signed file that does not come from this project as described in
[SECURITY.md](../SECURITY.md).

## Privacy

Hangar Backup is software you run yourself. The project operates no service for it, and the programs
send nothing to the project: no telemetry, no usage statistics, no crash reports.

- **Agent:** talks to the one server you connect it to with an invite, and sends it what backups are
  made of (file contents, names, times) and how the computer's backups stand. Programs you set up to
  run before or after a backup do whatever you wrote them to do.
- **Icon beside the clock:** shows pages that are part of the program, in the web view of the system
  (WebView2 on Windows, WKWebView on macOS), and opens your server in your browser. The web view is
  Microsoft's or Apple's and follows the settings of your system.
- **Server:** keeps the backups. It sends data elsewhere only where the administrator sets that up:
  the second copy to an S3 bucket, notices by mail, ntfy or a webhook, and a heartbeat without any
  data to a monitoring service.
- **Downloading** the software from GitHub, or the server image from GitHub's registry, is covered by
  GitHub's privacy statement.

To remove the software, see [installing with a package](agent.md#install-with-a-package) and the
[agent guide](agent.md).
