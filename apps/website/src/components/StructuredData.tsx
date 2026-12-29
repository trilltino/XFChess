import { SITE_URL, SITE_NAME } from '../lib/seo/metadata';

/** Renders JSON-LD as an inline script for the current page. */

function JsonLd({ data }: { data: Record<string, unknown> }) {
  return (
    <script type="application/ld+json">
      {JSON.stringify(data)}
    </script>
  );
}

/** Organization schema; mount once site-wide. */
export function OrganizationSchema() {
  return (
    <JsonLd
      data={{
        '@context': 'https://schema.org',
        '@type': 'Organization',
        name: SITE_NAME,
        url: SITE_URL,
        logo: `${SITE_URL}/og-image.png`,
        sameAs: [
          'https://x.com/xfchessdotcom',
          'https://github.com/trilltino/XFChess',
          'https://www.youtube.com/@xfchessdotcom',
        ],
      }}
    />
  );
}

/** VideoGame schema — mount on /home and /play only. */
export function VideoGameSchema() {
  return (
    <JsonLd
      data={{
        '@context': 'https://schema.org',
        '@type': 'VideoGame',
        name: SITE_NAME,
        description:
          'Free, open source 3D chess against the computer, friends or online opponents, with free Solana devnet test USDC that has no cash value.',
        url: SITE_URL,
        genre: ['Strategy', 'Board Game'],
        gamePlatform: ['Windows', 'macOS', 'Linux'],
        operatingSystem: ['Windows', 'macOS', 'Linux'],
        applicationCategory: 'Game',
      }}
    />
  );
}

/** SportsEvent for real tournament data. startDate is ISO 8601; omit unknown fields. */
export function TournamentEventSchema({
  id,
  name,
  startDate,
  status,
}: {
  id: string | number;
  name: string;
  startDate?: string;
  status?: 'scheduled' | 'active' | 'completed' | 'cancelled';
}) {
  const eventStatusMap: Record<string, string> = {
    scheduled: 'https://schema.org/EventScheduled',
    active: 'https://schema.org/EventScheduled',
    completed: 'https://schema.org/EventScheduled',
    cancelled: 'https://schema.org/EventCancelled',
  };

  return (
    <JsonLd
      data={{
        '@context': 'https://schema.org',
        '@type': 'SportsEvent',
        name,
        url: `${SITE_URL}/tournament/${id}`,
        ...(startDate ? { startDate } : {}),
        ...(status ? { eventStatus: eventStatusMap[status] } : {}),
        eventAttendanceMode: 'https://schema.org/OnlineEventAttendanceMode',
        location: {
          '@type': 'VirtualLocation',
          url: `${SITE_URL}/tournament/${id}`,
        },
        organizer: {
          '@type': 'Organization',
          name: SITE_NAME,
          url: SITE_URL,
        },
      }}
    />
  );
}

/** BreadcrumbList schema — mount on the /tournament/:id/* page family. */
export function TournamentBreadcrumbSchema({
  id,
  name,
  currentLabel,
}: {
  id: string | number;
  name: string;
  currentLabel: string;
}) {
  return (
    <JsonLd
      data={{
        '@context': 'https://schema.org',
        '@type': 'BreadcrumbList',
        itemListElement: [
          { '@type': 'ListItem', position: 1, name: 'Tournaments', item: `${SITE_URL}/tournaments` },
          { '@type': 'ListItem', position: 2, name, item: `${SITE_URL}/tournament/${id}` },
          { '@type': 'ListItem', position: 3, name: currentLabel },
        ],
      }}
    />
  );
}
