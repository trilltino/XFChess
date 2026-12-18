import { test, expect } from '@playwright/test';

// No extension is installed in this browser context; exercise only opening and closing the picker.

test.describe('Top nav', () => {
  test('Play link navigates to /play', async ({ page }) => {
    await page.goto('/home');
    await page.locator('nav.navbar').getByRole('link', { name: 'Play', exact: true }).click();
    await expect(page).toHaveURL(/\/play$/);
  });

  test('Fair play link navigates to /fair-play', async ({ page }) => {
    await page.goto('/home');
    await page.locator('nav.navbar').getByRole('link', { name: 'Fair play', exact: true }).click();
    await expect(page).toHaveURL(/\/fair-play$/);
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('Fair games for everyone');
  });

  test('logo navigates back to home', async ({ page }) => {
    await page.goto('/play');
    await page.locator('a.nav-logo').click();
    await expect(page).toHaveURL(/\/(home)?$/);
  });

  test('mobile menu toggle reveals nav links at narrow viewport', async ({ page }) => {
    await page.setViewportSize({ width: 375, height: 800 });
    await page.goto('/home');

    const navLinks = page.locator('.nav-links');
    const toggle = page.locator('.mobile-menu-toggle');

    await expect(navLinks).not.toHaveClass(/active/);
    await toggle.click();
    await expect(navLinks).toHaveClass(/active/);
    await toggle.click();
    await expect(navLinks).not.toHaveClass(/active/);
  });
});
