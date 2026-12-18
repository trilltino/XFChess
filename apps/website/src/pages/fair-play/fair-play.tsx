import { SeoHead } from '../../components/SeoHead';
import { PAGE_METADATA } from '../../lib/seo/metadata';

type Section = { title: string; body: React.ReactNode[] };

const SECTIONS: Section[] = [
    {
        title: 'The rule',
        body: [
            'Play your own games, with your own head. No engine, no other person, no help from another window, device or book while you play.',
            'One person, one account. Do not play as two people, let someone else play for you, or agree results with your opponent, including losing on purpose.',
        ],
    },
    {
        title: 'What we check',
        body: [
            'Every game with money at stake is checked after it ends, and so are the first games of a new account. We also look at the games two accounts play against each other, and at reports from players.',
            'We do not say how a game is judged, so that nobody can play just inside the limits.',
        ],
    },
    {
        title: 'When you are paid',
        body: [
            'A wager whose check is clean is paid at once. One not checked yet waits up to 24 hours. A tournament pays its prizes once every game in it is checked; events with 5 SOL or 500 USDC or more in prizes also wait 48 hours for reports.',
            'A new wallet can play for up to 1 SOL per game until it has 20 checked games. Some events also ask for checked games before you can enter.',
        ],
    },
    {
        title: 'If a game is under review',
        body: [
            'The money is held and a person looks at the game. Being under review is not an accusation: most reviews end with the result standing.',
            'In the game, open Extras, then Fair play. You can explain anything we should know, and read our messages there.',
            'If nobody decides a held wager within 7 days, it is paid as it was played.',
        ],
    },
    {
        title: 'Decisions and appeals',
        body: [
            'A person, never the software, makes every decision. A decision can let the result stand, award the wager to the other player, settle it as a draw, remove a player from an event\'s prizes (the players below move up), or close the account.',
            'You can appeal a decision once, within 14 days, in the same place in the game. A person reads every appeal.',
            'We keep a written record of every decision and why. We never call anyone a cheater in public; we say an account was removed for fair play reasons.',
        ],
    },
    {
        title: 'Linked accounts',
        body: [
            'Wallets used on the same device, or where one sent the other its first money, count as linked. Linked wallets cannot play each other for money or enter the same event. Families and clubs share connections, so a link alone never closes an account.',
        ],
    },
    {
        title: 'What we keep',
        body: [
            'The moves and times of your games, what our checks found, reports, messages and decisions. To link accounts, a scrambled code for the device and network you played from (never the device id or address itself), and the wallet that first funded yours, which is public on Solana.',
            'We use these only to keep games fair and to decide reviews and appeals.',
        ],
    },
    {
        title: 'During the beta',
        body: [
            'XFChess runs on Solana devnet, so wagers and prizes use free test SOL and test USDC with no cash value. These rules may change before real money is involved.',
        ],
    },
];

export function FairPlay() {
    return (
        <main className="mp">
            <SeoHead meta={PAGE_METADATA.fairPlay} />
            <div className="mp-eyebrow">Fair play</div>
            <h1 className="mp-title">Fair games for everyone</h1>
            <p className="mp-lede">
                How we keep games with money at stake fair, what happens when a game is reviewed, and how to explain or appeal.
            </p>
            <div className="mp-rows">
                {SECTIONS.map(({ title, body }) => (
                    <div className="mp-row" key={title}>
                        <div className="mp-row-k">{title}</div>
                        <div>
                            {body.map((text, i) => (
                                <p className="mp-row-v" key={i}>{text}</p>
                            ))}
                        </div>
                    </div>
                ))}
            </div>
        </main>
    );
}
