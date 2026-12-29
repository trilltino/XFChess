/** Per-route SEO metadata registry with explicit public-route indexing. */

const SITE_URL = 'https://xfchess.com';
const DEFAULT_OG_IMAGE = `${SITE_URL}/og-image.png`;
const SITE_NAME = 'XFChess';

export interface PageMetadata {
  title: string;
  description: string;
  /** Path only (e.g. "/tournaments") — canonical/OG URLs are derived from it. */
  path: string;
  ogImage?: string;
  noindex?: boolean;
}

function page(path: string, title: string, description: string, ogImage?: string): PageMetadata {
  return { path, title: `${SITE_NAME} | ${title}`, description, ogImage, noindex: false };
}

/** Static registry for the public routes. */
export const PAGE_METADATA: Record<string, PageMetadata> = {
  home: page(
    '/home',
    'Competitive Chess Server',
    'Free, open source 3D chess for Windows, macOS and Linux. Play the computer, challenge friends, or find an opponent online.',
  ),
  play: page(
    '/play',
    'Play Now',
    'Download XFChess for Windows, macOS, or Linux and start playing in minutes. No wallet needed.',
  ),
  tournaments: page(
    '/tournaments',
    'Tournaments',
    'Browse live and upcoming XFChess tournaments on Solana devnet.',
  ),
  howToPlay: page(
    '/how-to-play',
    'How to Play',
    'Install XFChess, learn the controls, and play the computer, a friend, or a game for devnet test USDC.',
  ),
  features: page(
    '/features',
    'Features',
    'Computer opponents, online games with friends, and chess using free Solana devnet test USDC with no cash value — see what XFChess offers.',
  ),
};

export function canonicalUrl(path: string): string {
  return `${SITE_URL}${path}`;
}

export function ogImageUrl(meta: PageMetadata): string {
  return meta.ogImage ?? DEFAULT_OG_IMAGE;
}

export { SITE_URL, SITE_NAME, DEFAULT_OG_IMAGE };
