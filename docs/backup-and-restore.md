# Back up and restore student databases

For task instructions, see [Back up databases](https://eimg.github.io/fairway-xmp/#backups) and [Restore MySQL databases from a backup](https://eimg.github.io/fairway-xmp/#restore).

Fairway's SQL backups contain student databases, tables, views, routines, events, and triggers. They exclude MySQL's system databases and account tables. Projects in `fairway/www` need their own file backup.

## Create and keep a backup

1. Start MySQL. In the desktop panel, choose **Back up databases**; on Linux, run `fairway backup`.
2. Wait for the completed-backup message and keep the resulting `.sql` file. A `.partial` file is unfinished and must not be used as a completed backup.
3. Copy important backups to another drive or location. The default backups directory lives beside your database data, so it is not protection against losing that disk.

Each export gets a unique name. A failed export is reported as an error and its partial file is removed; a previous backup is kept. Concurrent application operations are serialized. Database dumps have a 15-minute deadline. Explicit Quit cancels a manual desktop backup before stopping services; cancellation stops the dump client, preserving MySQL and earlier backups. Completed backup contents and their published filenames are flushed before success is reported. SQLite backups likewise use an unfinished `.partial` file until publication succeeds.

## Verify and recover in 1.0.0

Open **Backups** to see full SQL dumps, individual exports, SQLite snapshots and physical upgrade folders. Use **Copy to folder** for a completed file. Copy an entire physical backup folder with its instructions. Files can contain private data. Copies kept elsewhere need the manual path below.

- Automatic backups are off by default. A running supervisor checks every minute. Backups run when MySQL is ready and the interval has elapsed. `fairway backups schedule 1 7` keeps seven daily copies. Use 7 for weekly or 0 to disable. Retention accepts 0 for unlimited or 3, 7, 14 or 30. Only unchanged scheduled files are eligible for removal.
- Choose **Verify** for a full backup recorded locally by this installation. Fairway checks its SHA-256 digest and MySQL family, loads it on another loopback port with events disabled, compares database names and verifies the generated project logins. Verification needs space for a second database directory. It checks that the dump loads, without testing application behavior or authenticating an unknown file.
- Review the database list. Save newer work separately. Stop all services, choose **Restore**, and type the entire backup filename. Fairway stages the dump again and switches directories only after a successful import and shutdown. It keeps the previous database under `recovery/previous-…`. An interrupted directory move is checked on startup. Start MySQL and test your projects. Custom users, grants and legacy global permissions are excluded. Check any objects that require custom definers.
- The CLI sequence is `fairway backups list`, `fairway backups verify FILENAME`, `fairway stop all`, `fairway backups restore FILENAME --yes`, then `fairway start mysql`. Use the filename from the list, without its directory.
- Use Browse Data for individual database imports. Open a SQLite copy as a separate file. For a backup from another installation, use the manual procedure only with a trusted file and a separate, empty profile. A manual import into an existing database can overwrite current work.

## Manual full recovery

Use the same MySQL family that produced the backup, normally the current Fairway installation. Start MySQL and close applications that write to these databases. Before importing over existing databases, back up their current contents and copy that backup somewhere safe: the SQL dump can replace tables with matching names.

Use the bundled MySQL client with Fairway's private local client configuration. This supports dumps containing views, routines, triggers, and their original definers. The configuration keeps the administrator password out of command arguments; never share `admin.cnf` or the `credentials` file. Don't add `--force`: stop and investigate SQL errors rather than treating a partial import as complete.

### macOS

In Terminal, replace the backup path with your actual file:

```sh
"/Applications/Fairway XMP.app/Contents/Resources/runtime/mysql/bin/mysql" \
  --defaults-file="$HOME/Library/Application Support/dev.fairway.environment/config/admin.cnf" \
  --default-character-set=utf8mb4 < "/path/to/fairway-backup.sql"
```

### Windows

Open **Command Prompt**, not PowerShell, for the `<` file-redirection syntax below. Locate the installed application directory using its shortcut's **Open file location**. Replace `C:\path\to\Fairway XMP` and the backup filename:

```bat
"C:\path\to\Fairway XMP\runtime\mysql\bin\mysql.exe" --defaults-file="%LOCALAPPDATA%\dev.fairway.environment\config\admin.cnf" --default-character-set=utf8mb4 < "C:\Backups\fairway-backup.sql"
```

### Linux

For the default installation and data directories:

```sh
"$HOME/.local/share/fairway-xmp/current/runtime/mysql/bin/mysql" \
  --defaults-file="${XDG_DATA_HOME:-$HOME/.local/share}/dev.fairway.environment/config/admin.cnf" \
  --default-character-set=utf8mb4 < "/path/to/fairway-backup.sql"
```

For a custom installation prefix, replace the MySQL executable path accordingly. Keep the saved data directory and configured port in `admin.cnf`; don't substitute another installation's configuration.

## Verify recovery

Open phpMyAdmin and check database names, expected tables, row counts, and representative records. Open a real PHP project that reads the restored data. If the project uses views, triggers, routines, or events, verify those objects too. Keep the original backup until these checks pass.

The native smoke test imports its SQL dump through the bundled client into a **fresh isolated MySQL instance**. It verifies multiple databases, data, a view, foreign-key enforcement, a trigger, a procedure, a function, a disabled event, and a PHP response. It also checks repeated exports preserve previous files and failed export setup leaves no `.partial` files.

The physical `mysql-8.4-before-9.7-*` upgrade backup is different from a SQL export. Follow its included README, using the matching previous MySQL version and restoring credentials/settings/version markers together. Never open that physical backup with the newer server.
