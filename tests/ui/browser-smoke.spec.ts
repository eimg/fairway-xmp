import { expect, test } from '@playwright/test';

test('production preview cannot enable simulated services or create a shell', async ({ page }) => {
  await page.goto('http://127.0.0.1:1422/?ui-test=1');
  await expect(page.getByText('Interface preview — open the desktop app to manage services.')).toBeVisible();
  await expect(page.getByRole('button', { name: 'Start all', exact: true })).toBeDisabled();
  await expect(page.getByRole('region', { name: 'UI test controls' })).toHaveCount(0);
  await page.getByRole('button', { name: 'Terminal', exact: true }).click();
  await expect(page.getByText('Open the Fairway XMP desktop app to use the terminal.')).toBeVisible();
  await expect(page.locator('.terminal-host')).toHaveCount(0);
  await expect(page.getByLabel('New terminal', { exact: true })).toHaveCount(0);
});

test('row edits retain the page and SQL drafts stay with each database', async ({ page }) => {
  await page.goto('/');
  await page.getByLabel('Scenario', { exact: true }).selectOption('Running');
  await page.getByRole('button', { name: 'Browse Data', exact: true }).click();
  await page.getByRole('button', { name: 'students', exact: true }).click();
  await page.getByLabel('Next page').click();
  await expect(page.getByText('51–55 of 55')).toBeVisible();
  await page.getByLabel('Edit row 1', { exact: true }).click();
  const dialog = page.getByRole('dialog');
  await dialog.getByLabel('name value', { exact: true }).fill('Revised name');
  await dialog.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(page.getByText('Revised name')).toBeVisible();
  await expect(page.getByText('51–55 of 55')).toBeVisible();
  await page.getByLabel('Rows per page').selectOption('20');
  await expect(page.getByText('1–20 of 55')).toBeVisible();
  await page.getByRole('tab', { name: 'SQL query' }).click();
  const sql = page.locator('#db-sql');
  await sql.fill('SELECT 42');
  const db = page.getByLabel('Database', { exact: true });
  await db.selectOption('school');
  await expect(sql).toHaveValue('SELECT VERSION();');
  await sql.fill('SELECT 100');
  await db.selectOption('fairway');
  await expect(sql).toHaveValue('SELECT 42');
});

test('partial startup, classroom recipe and verified recovery controls', async ({ page }) => {
  await page.goto('/');
  const button = (name: string) => page.getByRole('button', { name, exact: true });
  await page.getByLabel('Scenario', { exact: true }).selectOption('Partially running');
  await button('Start remaining').click();
  await expect(button('Stop all')).toBeEnabled();
  await button('Project setup').click();
  await button('Open project').click();
  await button('Save classroom recipe').click();
  await expect(page.getByText(/Saved fairway.json/)).toBeVisible();
  await button('Check legacy teaching account').click();
  await expect(button('Remove global grants')).toBeDisabled();
  await button('Backups').click();
  await expect(button('Save schedule')).toBeEnabled();
  await page.getByLabel('Backup frequency').selectOption('7');
  await button('Save schedule').click();
  await expect(page.getByText('Schedule saved.')).toBeVisible();
  await button('Verify').click();
  await expect(page.getByText(/Databases • fairway/)).toBeVisible();
  await button('Restore…').click();
  await expect(button('Restore all databases')).toBeDisabled();
});

test('a conflict requires review and a trial import leaves confirmation empty', async ({ page }) => {
  const button = (name: string) => page.getByRole('button', { name, exact: true });
  await page.goto('/');
  await page.getByLabel('Scenario', { exact: true }).selectOption('Port conflict');
  await button('Project setup').click();
  await button('Check ports').click();
  await expect(page.getByText('Website 8800 → 8810')).toBeVisible();
  await button('Apply and start all').click();
  await expect(page.getByText('Simulated operation completed.')).toBeVisible();
  await button('Browse Data').click();
  await button('Database actions').click();
  await page.getByText('Import SQL file…', { exact: true }).click();
  const dialog = page.getByRole('dialog');
  await button('Test import on empty server').click();
  await expect(dialog.getByText(/Tables and views after import/)).toContainText('students');
  await expect(dialog.getByRole('button', { name: 'Import SQL', exact: true })).toBeDisabled();
});
