# Trademarks

The code of the Hangar Backup server and agent is open source under the [MIT License](LICENSE). The license
covers the code, not the brand: the name **Hangar** as the name of this product, the Hangar logo
and the app icon identify the official app and service, and they stay with the project.

This policy keeps it clear for everyone which build is the official one. It is not meant to stop
you from using, changing or sharing the code.

## Always fine

- Saying that your project works with, is built for or is based on Hangar, in plain words
  ("a theme for Hangar", "based on Hangar"), as long as it does not look official.
- Writing about Hangar, in articles, videos, talks and reviews, with the name and the logo shown
  as they are.
- Building the unchanged code from this repository for your own use, or packaging it unchanged
  for a Linux distribution or a package manager, under the name Hangar.

## Needs a new name

If you publish a modified version (a fork) or offer a service built from it, give it its own name
and its own icon. In particular:

- do not call it Hangar or use a name or logo that can be mistaken for it;
- remove the Hangar logo and the app icon (`src-tauri/app-icon.svg` and the icons generated from
  it) and change the app identifier (`identifier` in `src-tauri/tauri.conf.json`);
- point the updater, the account and the team service at your own endpoints, or turn them off,
  so your users never receive official updates or reach the official service by mistake.

You may still say that your fork is based on Hangar, as above.

## Questions

Unsure whether a use is fine? Open an issue and ask before you publish.
