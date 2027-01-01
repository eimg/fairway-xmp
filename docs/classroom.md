# Set up a class project in Fairway XMP 1.0.0

## For teachers

1. Open **Project setup → Open project**. Choose the assignment folder containing `composer.json`. Check the suggested web root and routing. A project with `public/index.php` defaults to the public folder and front-controller routing.
2. Choose **Save classroom recipe** or run `fairway project export ./assignment`. Fairway creates `fairway.json` once. Review the file and commit it with the assignment. Keep private configuration, certificates and database credentials out of source control.
3. If needed, edit the recipe in your editor. This example assumes a reviewed `seed.sql` next to the manifest.

```json
{
  "version": 1,
  "webRoot": "public",
  "frontController": true,
  "php": "^8.2",
  "extensions": ["pdo_mysql"],
  "database": "mysql",
  "seed": "seed.sql"
}
```

Use `.` for the project root. Database choices are `mysql`, `sqlite` and `none`. Omit `seed` when no import is needed. The web root and optional seed must resolve inside the project. The manifest accepts only the documented fields. Fairway never runs project code, installs dependencies or imports a seed during inspection.

## For students

1. Choose the assignment folder. Review the checks or run `fairway project check ./assignment`. The PHP check covers common Composer ranges and the bundled list of extensions. Confirm complex constraints and actual installed packages with Composer. Changing PHP affects all sites. Use **Copy readiness report** to share the checks without paths or passwords.
2. Choose **Check ports**. If necessary, stop services, check again, review the URLs and choose **Apply and start all**. Update local settings for affected ports. When only part of the environment is running, **Start remaining** keeps already running services.
3. For MySQL, start the service and choose a database name. Create it only for a new project. Use **Copy connection** for existing databases too. Paste into a private local `.env` and clear the clipboard afterwards. The same credentials work in phpMyAdmin. To try a trusted seed, open **Browse Data → Database actions → Import SQL file**. Test it on an empty server first. Only confirm an import after reviewing its target and contents. SQLite projects can open their own database file in Browse Data.
4. Review the application before running Composer or opening the website. Choose **Review site**, check the proposed domain and web root, then save. Start the web server and open the site from **Manage Sites**. Choosing a registered root again opens the existing site for review.
5. Keep project files and database backups in a second location. See [Recovery](backup-and-restore.md).

## Moving existing classes to project accounts

New installations give the familiar `fairway` account access to the teaching database only. Upgrades keep existing grants. Use **Check legacy teaching account** to check global grants and identify likely users among registered sites. This is a best-effort check for a literal `DB_USERNAME=fairway` near the web root. Check other applications, custom PHP settings and scripts separately. Replace credentials for each project and test the application. Confirm retirement only when those projects work. Reconnect clients afterwards. Retirement retains access to the teaching schema.

The CLI equivalents are `fairway db credentials DATABASE`, `fairway db teaching-access` and `fairway db teaching-access --retire --yes`. The credentials command prints a password. Avoid shared terminals, logs and screenshots.
