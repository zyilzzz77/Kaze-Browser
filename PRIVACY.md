# Privacy policy: Zephium Cloud By Lydev

Last updated: 27 December 2026

Zephium Cloud By Lydev is the optional **Cloud & Sync** feature of this build
of the Zephium browser. It keeps a backup of your browser data in your own
Google Drive. It does nothing until you connect a Google account.

This policy covers that feature only.

## What it asks Google for

| Permission | What it is for |
| --- | --- |
| `drive.file` | Create, read, update and delete the backup files that Zephium itself made in your Drive. It cannot see any other file. |
| `openid`, email and profile | Show which Google account is connected: your name, address and picture. |

## What is stored, and where

Backups go straight from your computer to **your own Google Drive**, into a
folder named `Backup Settingan Zephium Version (…)`. Depending on what you
choose, they hold bookmarks, settings, Spaces and pinned tabs, your own ad
blocking rules, a list of extensions, and saved logins and payment cards.

- Logins and cards are encrypted on your computer with a passphrase that only
  you know, before they are uploaded. Neither Google nor the developer can read
  them, and nobody can recover them without that passphrase.
- The other files are not encrypted by Zephium. Google Drive protects them as
  it does your other files.
- Private windows are never backed up.
- The key that keeps you signed in is stored on your computer only, encrypted
  for your Windows account.

## What the developer receives

Nothing. There is no server of the developer's in between. Your Google data and
your backups are not collected, sold, shared with others, used for advertising
or used to train AI models.

Zephium Cloud By Lydev's use and transfer of information received from Google
APIs adheres to the
[Google API Services User Data Policy](https://developers.google.com/terms/api-services-user-data-policy),
including the Limited Use requirements.

## How to stop and delete

- **Disconnect** in Settings, Cloud & Sync removes the key from your computer
  and withdraws Zephium's access.
- You can withdraw it at any time at
  <https://myaccount.google.com/permissions> as well.
- Backups stay in your Drive until you delete their folder there.

## Changes and contact

Changes to this policy appear in this file, whose history is public. For
questions, open an issue at
<https://github.com/zyilzzz77/Zephium/issues>.
