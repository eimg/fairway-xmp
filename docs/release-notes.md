# Fairway XMP 1.0.0

Unreleased. The published downloads are still 0.2.2.

- Check an assignment folder and share a portable classroom recipe. Review proposed site settings, port changes and project-specific MySQL credentials.
- Run SQL, imports and row operations under a database-specific account. Preview imports on an empty local server. Existing global teaching grants require explicit retirement.
- Open a table in one request, keep drafts per database, retain the page after edits and read large SQLite cells in chunks. Full-value checks guard against stale edits.
- Schedule full backups, copy them to another drive and verify them on a separate MySQL instance. Confirm a full recovery with services stopped. Fairway retains the previous data directory.
- Start remaining services, reduce idle terminal polling and separate service health checks from slower metadata refreshes.
- Block remote email images until an origin is approved for that message.
- Add Windows UTF-8 client checks and optional Authenticode signing before updater signing.

See [Classroom setup](classroom.md) for migration instructions and [Backup and restore](backup-and-restore.md) for recovery limits.

## Supported platforms

- Windows 10 22H2 or Windows 11, x64.
- macOS 15 or later on Apple Silicon.
- Linux x86_64 with glibc 2.35 or newer.

## Release checks

Before publishing, run installer and upgrade checks on all targets. Verify publisher identity, Unicode exports and recovery on Windows, then verify the signed desktop updates. Linux updates remain manual.
