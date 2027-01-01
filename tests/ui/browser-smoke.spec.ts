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
  await page.getByRole('columnheader', { name: 'id' }).getByRole('button').click();
  await expect(page.getByRole('columnheader', { name: 'id ↑' })).toBeVisible();
  await page.getByLabel('Next page').click();
  await expect(page.getByText('51–55 of 55')).toBeVisible();
  await page.getByLabel('Edit row 1', { exact: true }).click();
  const dialog = page.getByRole('dialog');
  await dialog.getByLabel('name value', { exact: true }).fill('Revised name');
  await dialog.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(page.getByText('Revised name')).toBeVisible();
  await expect(page.getByRole('columnheader', { name: 'id ↑' })).toBeVisible();
  await expect(page.getByText('51–55 of 55')).toBeVisible();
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
