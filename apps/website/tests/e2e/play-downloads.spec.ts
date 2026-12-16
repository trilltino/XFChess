import { test, expect } from '@playwright/test';

// Mock release API and download responses to verify platform asset selection
// and the release-page fallback without network dependencies.

const RELEASES_URL = 'https://github.com/trilltino/XFChess/releases';

const FAKE_RELEASE = {
  assets: [
    { name: 'XFChess-Setup-1.2.3.exe', browser_download_url: 'https://example.com/download/win.exe' },
    { name: 'XFChess-1.2.3.dmg', browser_download_url: 'https://example.com/download/mac.dmg' },
    { name: 'XFChess-linux-x86_64-1.2.3.tar.gz', browser_download_url: 'https://example.com/download/linux.tar.gz' },
    { name: 'XFChess-chromeos-x86_64-1.2.3.tar.gz', browser_download_url: 'https://example.com/download/chromeos.tar.gz' },
    { name: 'XFChess-android-arm64-1.2.3.apk', browser_download_url: 'https://example.com/download/android.apk' },
  ],
};

async function mockLatestRelease(page: import('@playwright/test').Page, status = 200) {
  await page.route('https://api.github.com/repos/trilltino/XFChess/releases/latest', (route) =>
    route.fulfill({
      status,
      contentType: 'application/json',
      body: JSON.stringify(status === 200 ? FAKE_RELEASE : {}),
    })
  );
  // The redirect target itself must resolve to something so the navigation
  // completes instead of hanging on a real network lookup.
  await page.route('https://example.com/download/**', (route) =>
    route.fulfill({ status: 200, contentType: 'text/plain', body: 'ok' })
  );
}

test.describe('Play page platform downloads', () => {
  test('Windows button redirects to the matching release asset', async ({ page }) => {
    await mockLatestRelease(page);
    await page.goto('/play');
    await page.locator('button', { hasText: 'Windows' }).click();
    await expect(page).toHaveURL('https://example.com/download/win.exe');
  });

  test('macOS button redirects to the matching release asset', async ({ page }) => {
    await mockLatestRelease(page);
    await page.goto('/play');
    await page.locator('button', { hasText: 'macOS' }).click();
    await expect(page).toHaveURL('https://example.com/download/mac.dmg');
  });

  test('Linux button redirects to the matching release asset', async ({ page }) => {
    await mockLatestRelease(page);
    await page.goto('/play');
    await page.locator('button', { hasText: 'Linux' }).click();
    await expect(page).toHaveURL('https://example.com/download/linux.tar.gz');
  });

  test('Chrome OS button redirects to the matching release asset', async ({ page }) => {
    await mockLatestRelease(page);
    await page.goto('/play');
    await page.locator('button', { hasText: 'Chrome OS' }).click();
    await expect(page).toHaveURL('https://example.com/download/chromeos.tar.gz');
  });

  test('Android button redirects to the APK', async ({ page }) => {
    await mockLatestRelease(page);
    await page.goto('/play');
    await page.locator('button', { hasText: 'Android' }).click();
    await expect(page).toHaveURL('https://example.com/download/android.apk');
  });

  test('falls back to the releases page when the GitHub API call fails', async ({ page }) => {
    await mockLatestRelease(page, 500);
    await page.goto('/play');
    await page.locator('button', { hasText: 'Windows' }).click();
    await expect(page).toHaveURL(RELEASES_URL);
  });

  test('Instructions link points at the install docs', async ({ page }) => {
    await page.goto('/play');
    const link = page.getByRole('link', { name: 'Instructions' });
    await expect(link).toHaveAttribute(
      'href',
      'https://github.com/trilltino/XFChess/blob/main/INSTALLATION.md'
    );
    await expect(link).toHaveAttribute('target', '_blank');
  });
});
