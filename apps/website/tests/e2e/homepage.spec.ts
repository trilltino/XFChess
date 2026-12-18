import { test, expect } from '@playwright/test';


test.describe('Homepage', () => {
  test('renders the hero and all three feature sections', async ({ page }) => {
    await page.goto('/home');

    await expect(
      page.getByAltText('XFChess — Competitive Chess Server')
    ).toBeVisible();

    await expect(page.getByRole('heading', { name: 'Stake Your Rating' })).toBeVisible();
    await expect(page.getByRole('heading', { name: '2D or 3D' })).toBeVisible();
    await expect(page.getByRole('heading', { name: 'Open Source' })).toBeVisible();
  });

  test('top nav is visible with Play and Features links, without tournaments', async ({ page }) => {
    await page.goto('/home');

    const nav = page.locator('nav.navbar');
    await expect(nav).toBeVisible();
    await expect(nav.getByRole('link', { name: 'Play', exact: true })).toBeVisible();
    await expect(nav.getByRole('link', { name: 'Fair play', exact: true })).toBeVisible();
    await expect(nav.getByRole('link', { name: 'Tournaments' })).toHaveCount(0);
    await expect(nav.getByRole('link', { name: 'Features' })).toBeVisible();
  });
});
